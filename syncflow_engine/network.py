"""Network peer sync: discovery, pairing, authenticated transfer.

Implements plan Scenario D's local-Wi-Fi path (§2, §8): two SyncFlow
endpoints discover each other by UDP broadcast, pair with a short code
(exchanged out of band, like the QR flow in §8.3), then run the same
backup/mirror/two-way semantics as local sync over a TCP protocol:

1. ``hello`` / ``hello_ack`` — protocol version and server identity.
2. ``auth`` with a pairing token (verified against the salted hash in the
   device registry) or ``pair`` with the short code, which registers the
   device and returns a token exactly once.
3. ``sync_request`` with the client's manifest; the server scans its root,
   diffs against the last verified checkpoint for that device, and returns
   the plan. Files then flow in whichever direction the plan requires, in
   chunks, resuming from staging ``.part`` offsets, hash-verified before
   atomic rename — the same rules as :mod:`.sync`.
4. ``sync_complete`` with per-file results. The server advances the
   checkpoint and writes journal/history only on a fully successful run.

Discovery is never authentication (§8.3): an unauthenticated peer can learn
that a SyncFlow device exists, nothing more. Optional TLS (stdlib ``ssl``)
wraps the TCP connection when certificate/key files are supplied. The
remote-internet path reuses this protocol over a private network
(Tailscale/WireGuard) or a relay (iroh) — that choice is still open, see
``docs/adr/0002-remote-connectivity.md``. No custom NAT traversal is built.
"""

from __future__ import annotations

import json
import os
import socket
import ssl
import struct
import threading
import uuid
from pathlib import Path, PurePosixPath
from typing import Any, Callable, Optional, Sequence

from .devices import DeviceRegistry, pairing_codes_match
from .endpoints import LocalDirectoryEndpoint
from .hashing import hash_file
from .models import (
    ADD,
    CONFLICT,
    DELETE,
    DELETE_DEST,
    DELETE_SOURCE,
    DEST_TO_SOURCE,
    SOURCE_TO_DEST,
    UNCHANGED,
    UPDATE,
    ActionResult,
    Manifest,
    PlanAction,
    SyncMode,
)
from .planning import build_plan
from .state import default_state_dir
from .sync import (
    _apply_exclusions,
    _checkpoint_entries,
    _checkpoint_path,
    _filtered_checkpoint,
    load_checkpoint,
)
from .transfer import (
    IntegrityError,
    _resume_offset,
    _write_sidecar,
    move_into_place,
    preserve_file,
    staging_paths,
)
from .util import read_json, timestamp_slug, utc_now_iso, write_json_atomic

PROTOCOL_VERSION = 1
DEFAULT_PEER_PORT = 49320
DEFAULT_DISCOVERY_PORT = 49321
NETWORK_CHUNK_SIZE = 256 * 1024
_MAX_HEADER_BYTES = 64 * 1024 * 1024

ProgressCallback = Callable[[dict[str, Any]], None]


class PeerError(Exception):
    """Base error for peer protocol failures."""


class AuthenticationError(PeerError):
    """The peer rejected our credentials (or we rejected theirs)."""


class PairingError(PeerError):
    """Pairing failed, e.g. wrong code or pairing not offered."""


# --------------------------------------------------------------------------
# Framing: 4-byte big-endian length + JSON header; chunk payloads follow
# their header as raw bytes.
# --------------------------------------------------------------------------

class _FrameIO:
    def __init__(self, sock: socket.socket) -> None:
        self.sock = sock
        self._buffer = b""

    def send_msg(self, message: dict[str, Any]) -> None:
        payload = json.dumps(message).encode("utf-8")
        self.sock.sendall(struct.pack(">I", len(payload)) + payload)

    def send_chunk(self, path: str, offset: int, data: bytes) -> None:
        self.send_msg(
            {"type": "chunk", "path": path, "offset": offset, "length": len(data)}
        )
        self.sock.sendall(data)

    def _recv_exact(self, count: int) -> bytes:
        chunks = []
        remaining = count
        while remaining > 0:
            chunk = self.sock.recv(min(remaining, 1024 * 1024))
            if not chunk:
                raise PeerError("connection closed by peer")
            chunks.append(chunk)
            remaining -= len(chunk)
        return b"".join(chunks)

    def recv_msg(self) -> dict[str, Any]:
        (length,) = struct.unpack(">I", self._recv_exact(4))
        if length > _MAX_HEADER_BYTES:
            raise PeerError(f"oversized protocol header: {length} bytes")
        return json.loads(self._recv_exact(length).decode("utf-8"))

    def recv_chunk_data(self, length: int) -> bytes:
        return self._recv_exact(length)


# --------------------------------------------------------------------------
# TLS helpers
# --------------------------------------------------------------------------

def server_tls_context(certfile: Path, keyfile: Path) -> ssl.SSLContext:
    """TLS context for a peer server from PEM cert/key files."""
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(certfile=str(certfile), keyfile=str(keyfile))
    return context


def client_tls_context(
    cafile: Optional[Path] = None, insecure: bool = False
) -> ssl.SSLContext:
    """TLS context for a peer client.

    With ``cafile`` the server certificate is verified against that CA
    (e.g. a self-signed cert pinned at pairing time). ``insecure=True``
    disables verification — encryption without authentication; only for
    testing, never as a default.
    """
    if insecure:
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.check_hostname = False
        context.verify_mode = ssl.CERT_NONE
        return context
    return ssl.create_default_context(cafile=str(cafile) if cafile else None)


# --------------------------------------------------------------------------
# Discovery (UDP broadcast; discovery is not authentication)
# --------------------------------------------------------------------------

class DiscoveryResponder:
    """Answers UDP discovery probes with this device's name and TCP port."""

    def __init__(
        self,
        name: str,
        tcp_port: int,
        host: str = "0.0.0.0",
        udp_port: int = DEFAULT_DISCOVERY_PORT,
    ) -> None:
        self.name = name
        self.tcp_port = tcp_port
        self._sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        self._sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._sock.bind((host, udp_port))
        self._sock.settimeout(0.2)
        self.port = self._sock.getsockname()[1]
        self._stop = threading.Event()
        self._thread: Optional[threading.Thread] = None

    def start(self) -> "DiscoveryResponder":
        self._thread = threading.Thread(
            target=self._serve, daemon=True, name="syncflow-discovery"
        )
        self._thread.start()
        return self

    def stop(self) -> None:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=2)
        self._sock.close()

    def __enter__(self) -> "DiscoveryResponder":
        return self.start()

    def __exit__(self, *exc) -> None:
        self.stop()

    def _serve(self) -> None:
        while not self._stop.is_set():
            try:
                data, addr = self._sock.recvfrom(4096)
            except socket.timeout:
                continue
            except OSError:
                return
            try:
                message = json.loads(data.decode("utf-8"))
            except (ValueError, UnicodeDecodeError):
                continue
            if message.get("type") == "discover":
                reply = json.dumps(
                    {
                        "type": "announce",
                        "name": self.name,
                        "tcp_port": self.tcp_port,
                        "protocol": PROTOCOL_VERSION,
                    }
                ).encode("utf-8")
                try:
                    self._sock.sendto(reply, addr)
                except OSError:
                    pass


def discover_peers(
    timeout: float = 2.0,
    port: int = DEFAULT_DISCOVERY_PORT,
    target: str = "255.255.255.255",
) -> list[dict[str, Any]]:
    """Broadcast a discovery probe and collect announcements.

    Returns ``[{name, host, tcp_port, protocol}, ...]``. ``target`` can be a
    specific host (loopback in tests, a Tailscale IP remotely).
    """
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    if target.endswith(".255"):
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
    sock.settimeout(timeout)
    try:
        sock.sendto(
            json.dumps({"type": "discover", "protocol": PROTOCOL_VERSION}).encode(),
            (target, port),
        )
        peers: dict[tuple[str, int], dict[str, Any]] = {}
        while True:
            try:
                data, addr = sock.recvfrom(4096)
            except socket.timeout:
                break
            try:
                message = json.loads(data.decode("utf-8"))
            except (ValueError, UnicodeDecodeError):
                continue
            if message.get("type") == "announce":
                peer = {
                    "name": message.get("name", "unknown"),
                    "host": addr[0],
                    "tcp_port": int(message.get("tcp_port", DEFAULT_PEER_PORT)),
                    "protocol": message.get("protocol"),
                }
                peers[(peer["host"], peer["tcp_port"])] = peer
        return sorted(peers.values(), key=lambda p: (p["name"], p["host"]))
    finally:
        sock.close()


# --------------------------------------------------------------------------
# Client-side peer credentials (state dir, 0600; Keychain/Keystore in apps)
# --------------------------------------------------------------------------

def save_peer_credentials(
    host: str, port: int, device_id: str, token: str,
    server_name: str = "", state_dir: Optional[Path] = None,
) -> Path:
    """Store credentials issued at pairing. File permissions are 0600."""
    path = default_state_dir(state_dir) / "peers.json"
    peers = read_json(path) if path.is_file() else {}
    peers[f"{host}:{port}"] = {
        "host": host, "port": port, "device_id": device_id,
        "token": token, "server_name": server_name,
        "paired_at": utc_now_iso(),
    }
    write_json_atomic(path, peers)
    os.chmod(path, 0o600)
    return path


def load_peer_credentials(
    host: str, port: int, state_dir: Optional[Path] = None
) -> Optional[dict[str, Any]]:
    path = default_state_dir(state_dir) / "peers.json"
    if not path.is_file():
        return None
    return read_json(path).get(f"{host}:{port}")


# --------------------------------------------------------------------------
# Server
# --------------------------------------------------------------------------

class PeerServer:
    """Serves one root directory to paired peers over TCP.

    ``pairing_code``: while set, new devices may pair by presenting it.
    Clear it (``server.pairing_code = None``) to stop accepting pairings.
    """

    def __init__(
        self,
        root: Path,
        registry: DeviceRegistry,
        host: str = "0.0.0.0",
        port: int = DEFAULT_PEER_PORT,
        name: Optional[str] = None,
        pairing_code: Optional[str] = None,
        tls_context: Optional[ssl.SSLContext] = None,
        progress: Optional[ProgressCallback] = None,
    ) -> None:
        self.endpoint = LocalDirectoryEndpoint(Path(root))
        self.registry = registry
        self.host = host
        self.name = name or socket.gethostname()
        self.pairing_code = pairing_code
        self.tls_context = tls_context
        self.progress = progress
        self._listen = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        self._listen.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        self._listen.bind((host, port))
        self._listen.listen(8)
        self._listen.settimeout(0.2)
        self.port = self._listen.getsockname()[1]
        self._stop = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._sync_lock = threading.Lock()  # serialized writes (plan §6.5)

    def start(self) -> "PeerServer":
        self._thread = threading.Thread(
            target=self._accept_loop, daemon=True, name="syncflow-peer-server"
        )
        self._thread.start()
        return self

    def stop(self) -> None:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=2)
        self._listen.close()

    def __enter__(self) -> "PeerServer":
        return self.start()

    def __exit__(self, *exc) -> None:
        self.stop()

    def _accept_loop(self) -> None:
        while not self._stop.is_set():
            try:
                conn, _addr = self._listen.accept()
            except socket.timeout:
                continue
            except OSError:
                return
            threading.Thread(
                target=self._handle, args=(conn,), daemon=True
            ).start()

    def _emit(self, event: dict[str, Any]) -> None:
        if self.progress is not None:
            self.progress(event)

    def _handle(self, conn: socket.socket) -> None:
        try:
            conn.settimeout(120)
            if self.tls_context is not None:
                conn = self.tls_context.wrap_socket(conn, server_side=True)
            io = _FrameIO(conn)
            hello = io.recv_msg()
            if hello.get("type") != "hello" or hello.get("protocol") != PROTOCOL_VERSION:
                io.send_msg({"type": "rejected", "reason": "unsupported protocol"})
                return
            io.send_msg(
                {
                    "type": "hello_ack",
                    "server_name": self.name,
                    "protocol": PROTOCOL_VERSION,
                    "pairing_available": self.pairing_code is not None,
                }
            )
            device = self._authenticate(io)
            if device is None:
                return  # rejection already sent
            while True:
                message = io.recv_msg()
                if message.get("type") == "bye":
                    return
                if message.get("type") == "sync_request":
                    with self._sync_lock:
                        self._serve_sync(io, device, message)
                else:
                    io.send_msg(
                        {"type": "error", "reason": f"unexpected {message.get('type')}"}
                    )
                    return
        except (PeerError, OSError, ssl.SSLError, ValueError, KeyError):
            return
        finally:
            try:
                conn.close()
            except OSError:
                pass

    def _authenticate(self, io: _FrameIO) -> Optional[dict[str, Any]]:
        message = io.recv_msg()
        if message.get("type") == "pair":
            if self.pairing_code is None:
                io.send_msg({"type": "rejected", "reason": "pairing not offered"})
                return None
            if not pairing_codes_match(
                self.pairing_code, str(message.get("code", ""))
            ):
                io.send_msg({"type": "rejected", "reason": "wrong pairing code"})
                return None
            device = self.registry.register(
                name=str(message.get("device_name", "unknown device")),
                platform=str(message.get("platform", "unknown")),
            )
            token = self.registry.issue_token(device.id)
            io.send_msg(
                {"type": "paired", "device_id": device.id, "token": token}
            )
            self._emit({"event": "paired", "device": device.name})
            return {"id": device.id, "name": device.name}
        if message.get("type") == "auth":
            device_id = str(message.get("device_id", ""))
            if self.registry.verify_token(device_id, str(message.get("token", ""))):
                device = self.registry.get(device_id)
                io.send_msg({"type": "auth_ok", "device_id": device_id})
                return {"id": device.id, "name": device.name}
            io.send_msg({"type": "rejected", "reason": "authentication failed"})
            return None
        io.send_msg({"type": "rejected", "reason": "authentication required"})
        return None

    # -- sync session ----------------------------------------------------
    def _serve_sync(
        self, io: _FrameIO, device: dict[str, Any], request: dict[str, Any]
    ) -> None:
        mode = SyncMode.from_cli(str(request.get("mode", "backup")))
        exclusions = [str(p) for p in request.get("exclusions", [])]
        client_manifest = Manifest.from_dict(request.get("manifest", {}))
        dest = self.endpoint
        dest.root.mkdir(parents=True, exist_ok=True)
        metadata = dest.metadata_root
        for subdir in ("manifests/checkpoints", "history", "journal",
                       "versions", "trash", "staging"):
            (metadata / subdir).mkdir(parents=True, exist_ok=True)

        peer_key = Path(f"peer-{device['id']}")
        checkpoint = _filtered_checkpoint(
            load_checkpoint(metadata, peer_key, dest.root, mode), exclusions
        )
        plan = build_plan(
            _apply_exclusions(client_manifest, exclusions),
            _apply_exclusions(dest.scan(), exclusions),
            mode,
            checkpoint,
        )
        transaction_id = str(uuid.uuid4())
        stamp = f"{timestamp_slug()}-{transaction_id[:8]}"
        started_at = utc_now_iso()
        journal_path = metadata / "journal" / f"{stamp}.json"
        journal = {
            "transaction_id": transaction_id, "status": "in_progress",
            "mode": mode.cli_name, "transport": "peer-tcp",
            "source": f"peer:{device['name']} ({device['id']})",
            "destination": str(dest.root), "started_at": started_at,
            "planned_actions": [
                a.to_dict() for a in plan.actions if a.kind != UNCHANGED
            ],
        }
        write_json_atomic(journal_path, journal)
        io.send_msg(
            {"type": "plan", "actions": [a.to_dict() for a in plan.actions]}
        )

        results: list[ActionResult] = []
        for action in plan.actions:
            result = self._execute(io, action, metadata, stamp)
            results.append(result)
            self._emit(
                {"event": "action", "path": action.path, "status": result.status}
            )
            io.send_msg(
                {"type": "action_result", "result": result.to_dict()}
            )

        counts = {"applied": 0, "unchanged": 0, "conflict": 0,
                  "failed": 0, "cancelled": 0}
        for item in results:
            counts[item.status] = counts.get(item.status, 0) + 1
        success = counts["failed"] == 0 and counts["conflict"] == 0
        finished_at = utc_now_iso()
        checkpoint_updated = False
        if success:
            write_json_atomic(
                _checkpoint_path(metadata, peer_key, dest.root, mode),
                {
                    "schema_version": 1, "mode": mode.cli_name,
                    "source": f"peer:{device['id']}",
                    "destination": str(dest.root),
                    "transaction_id": transaction_id,
                    "updated_at": finished_at,
                    "entries": {
                        rel: entry.to_dict()
                        for rel, entry in sorted(
                            _checkpoint_entries(plan).items()
                        )
                    },
                },
            )
            checkpoint_updated = True
        history_path = metadata / "history" / f"{stamp}.json"
        write_json_atomic(
            history_path,
            {
                "transaction_id": transaction_id, "mode": mode.cli_name,
                "transport": "peer-tcp",
                "source": f"peer:{device['name']} ({device['id']})",
                "destination": str(dest.root),
                "started_at": started_at, "finished_at": finished_at,
                "success": success, "counts": counts,
                "checkpoint_updated": checkpoint_updated,
                "actions": [
                    r.to_dict() for r in results if r.action.kind != UNCHANGED
                ],
            },
        )
        journal.update(
            {
                "status": "completed" if success else "completed_with_issues",
                "finished_at": finished_at, "counts": counts,
                "checkpoint_updated": checkpoint_updated,
                "history_record": str(history_path),
            }
        )
        write_json_atomic(journal_path, journal)
        io.send_msg(
            {
                "type": "sync_complete", "success": success, "counts": counts,
                "results": [r.to_dict() for r in results],
                "transaction_id": transaction_id,
            }
        )

    def _execute(
        self, io: _FrameIO, action: PlanAction, metadata: Path, stamp: str
    ) -> ActionResult:
        try:
            if action.kind == UNCHANGED:
                return ActionResult(action, "unchanged", action.reason)
            if action.kind == CONFLICT:
                return self._execute_conflict(io, action, metadata, stamp)
            if action.kind == DELETE:
                if action.direction == DELETE_DEST:
                    target = self.endpoint.resolve(action.path)
                    if not target.is_file():
                        return ActionResult(
                            action, "applied", "already absent on server"
                        )
                    preserved = preserve_file(
                        target, metadata / "trash" / stamp, action.path
                    )
                    return ActionResult(
                        action, "applied", "moved to server trash",
                        preserved_path=str(preserved),
                    )
                io.send_msg({"type": "delete_file", "path": action.path})
                reply = io.recv_msg()
                ok = reply.get("type") == "file_result" and reply.get("ok")
                return ActionResult(
                    action, "applied" if ok else "failed",
                    "moved to client trash" if ok else str(reply.get("detail")),
                )
            if action.kind in (ADD, UPDATE):
                if action.direction == SOURCE_TO_DEST:
                    return self._receive_file(io, action, metadata, stamp)
                return self._send_file(io, action)
            return ActionResult(action, "failed", f"unknown kind {action.kind}")
        except Exception as exc:
            return ActionResult(action, "failed", f"{type(exc).__name__}: {exc}")

    def _receive_file(
        self,
        io: _FrameIO,
        action: PlanAction,
        metadata: Path,
        stamp: str,
        target_rel: Optional[str] = None,
    ) -> ActionResult:
        """Request a file from the client into staging, verify, rename."""
        entry = action.source_entry
        assert entry is not None
        target_rel = target_rel or action.path
        part_path, sidecar_path = staging_paths(
            metadata / "staging", target_rel
        )
        part_path.parent.mkdir(parents=True, exist_ok=True)
        offset = _resume_offset(
            part_path, sidecar_path, target_rel, entry.size, entry.hash
        )
        _write_sidecar(sidecar_path, target_rel, entry.size, entry.hash, offset)
        io.send_msg(
            {
                "type": "request_file", "path": action.path,
                "offset": offset, "size": entry.size, "hash": entry.hash,
            }
        )
        received = offset
        with open(part_path, "ab" if offset else "wb") as fh:
            while True:
                message = io.recv_msg()
                if message.get("type") == "chunk":
                    data = io.recv_chunk_data(int(message["length"]))
                    fh.write(data)
                    received += len(data)
                    self._emit(
                        {"event": "receiving", "path": action.path,
                         "received": received, "size": entry.size}
                    )
                elif message.get("type") == "file_end":
                    break
                else:
                    raise PeerError(f"unexpected {message.get('type')} mid-transfer")
            fh.flush()
            os.fsync(fh.fileno())
        if received != entry.size or hash_file(part_path) != entry.hash:
            part_path.unlink(missing_ok=True)
            sidecar_path.unlink(missing_ok=True)
            raise IntegrityError(
                f"hash verification failed for {action.path} over peer "
                "transfer; partial discarded, destination untouched"
            )
        target_path = self.endpoint.resolve(target_rel)
        preserved = None
        if target_path.is_file() and target_rel == action.path:
            preserved = preserve_file(
                target_path, metadata / "versions" / stamp, action.path
            )
        move_into_place(part_path, target_path)
        sidecar_path.unlink(missing_ok=True)
        os.utime(target_path, (entry.mtime, entry.mtime))
        detail = "transferred over peer connection and hash-verified"
        if offset:
            detail += f"; resumed from byte {offset}"
        return ActionResult(
            action, "applied", detail, resumed_from_bytes=offset,
            preserved_path=str(preserved) if preserved else None,
        )

    def _send_file(self, io: _FrameIO, action: PlanAction) -> ActionResult:
        entry = action.dest_entry
        assert entry is not None
        io.send_msg(
            {
                "type": "send_file", "path": action.path, "size": entry.size,
                "hash": entry.hash, "mtime": entry.mtime,
            }
        )
        ready = io.recv_msg()
        if ready.get("type") != "ready":
            raise PeerError(f"expected ready, got {ready.get('type')}")
        offset = int(ready.get("offset", 0))
        source_path = self.endpoint.resolve(action.path)
        sent = offset
        with open(source_path, "rb") as fh:
            fh.seek(offset)
            while sent < entry.size:
                chunk = fh.read(min(NETWORK_CHUNK_SIZE, entry.size - sent))
                if not chunk:
                    break
                io.send_chunk(action.path, sent, chunk)
                sent += len(chunk)
                self._emit(
                    {"event": "sending", "path": action.path,
                     "sent": sent, "size": entry.size}
                )
        io.send_msg({"type": "file_end", "path": action.path})
        reply = io.recv_msg()
        ok = reply.get("type") == "file_result" and reply.get("ok")
        return ActionResult(
            action, "applied" if ok else "failed",
            "sent to peer and hash-verified there" if ok
            else str(reply.get("detail", "peer rejected file")),
            resumed_from_bytes=offset,
        )

    def _execute_conflict(
        self, io: _FrameIO, action: PlanAction, metadata: Path, stamp: str
    ) -> ActionResult:
        if action.source_entry is not None and action.dest_entry is not None:
            rel = PurePosixPath(action.path)
            conflict_rel = rel.with_name(
                f"{rel.stem}.syncflow-conflict-{stamp}{rel.suffix}"
            ).as_posix()
            received = self._receive_file(
                io, action, metadata, stamp, target_rel=conflict_rel
            )
            return ActionResult(
                action, "conflict",
                f"{action.reason}; server version kept, peer version saved "
                f"as {conflict_rel} — resolve manually",
                resumed_from_bytes=received.resumed_from_bytes,
                conflict_copy=str(self.endpoint.resolve(conflict_rel)),
            )
        survivor = "peer" if action.source_entry is not None else "server"
        return ActionResult(
            action, "conflict",
            f"{action.reason}; {survivor} version kept untouched",
        )


# --------------------------------------------------------------------------
# Client
# --------------------------------------------------------------------------

class PeerClient:
    """Connects to a :class:`PeerServer` to pair and sync a local folder."""

    def __init__(
        self,
        host: str,
        port: int = DEFAULT_PEER_PORT,
        device_name: Optional[str] = None,
        platform: str = "unknown",
        tls_context: Optional[ssl.SSLContext] = None,
        timeout: float = 60.0,
    ) -> None:
        self.host = host
        self.port = port
        self.device_name = device_name or socket.gethostname()
        self.platform = platform
        self.tls_context = tls_context
        self.timeout = timeout
        self.server_name: Optional[str] = None

    def _open(self) -> _FrameIO:
        sock = socket.create_connection((self.host, self.port), timeout=self.timeout)
        sock.settimeout(self.timeout)
        if self.tls_context is not None:
            sock = self.tls_context.wrap_socket(sock, server_hostname=self.host)
        io = _FrameIO(sock)
        io.send_msg(
            {
                "type": "hello", "protocol": PROTOCOL_VERSION,
                "device_name": self.device_name, "platform": self.platform,
            }
        )
        ack = io.recv_msg()
        if ack.get("type") != "hello_ack":
            sock.close()
            raise PeerError(f"unexpected handshake reply: {ack}")
        self.server_name = ack.get("server_name")
        return io

    def pair(self, code: str) -> dict[str, Any]:
        """Pair using the short code shown by the server.

        Returns ``{device_id, token, server_name}``. Store the token in the
        platform key store (or :func:`save_peer_credentials` headlessly).
        """
        io = self._open()
        try:
            io.send_msg(
                {
                    "type": "pair", "code": code,
                    "device_name": self.device_name, "platform": self.platform,
                }
            )
            reply = io.recv_msg()
            if reply.get("type") != "paired":
                raise PairingError(
                    f"pairing rejected: {reply.get('reason', reply)}"
                )
            return {
                "device_id": reply["device_id"], "token": reply["token"],
                "server_name": self.server_name,
            }
        finally:
            io.sock.close()

    def sync(
        self,
        source_dir: Path,
        mode: SyncMode,
        device_id: str,
        token: str,
        exclusions: Sequence[str] = (),
        progress: Optional[ProgressCallback] = None,
    ) -> dict[str, Any]:
        """Sync ``source_dir`` with the peer; returns the completion report."""
        endpoint = LocalDirectoryEndpoint(Path(source_dir))
        manifest = _apply_exclusions(endpoint.scan(), exclusions)
        metadata = endpoint.metadata_root
        io = self._open()
        try:
            io.send_msg(
                {"type": "auth", "device_id": device_id, "token": token}
            )
            reply = io.recv_msg()
            if reply.get("type") != "auth_ok":
                raise AuthenticationError(
                    f"authentication rejected: {reply.get('reason', reply)}"
                )
            io.send_msg(
                {
                    "type": "sync_request", "mode": mode.cli_name,
                    "exclusions": list(exclusions),
                    "manifest": manifest.to_dict(),
                }
            )
            report: Optional[dict[str, Any]] = None
            while report is None:
                message = io.recv_msg()
                kind = message.get("type")
                if kind == "plan":
                    if progress:
                        progress({"event": "plan", "actions": message["actions"]})
                elif kind == "request_file":
                    self._upload(io, endpoint, message, progress)
                elif kind == "send_file":
                    self._download(io, endpoint, metadata, message, progress)
                elif kind == "delete_file":
                    self._delete_local(io, endpoint, metadata, message)
                elif kind == "action_result":
                    if progress:
                        progress(
                            {"event": "action", "result": message["result"]}
                        )
                elif kind == "sync_complete":
                    report = message
                elif kind in ("rejected", "error"):
                    raise PeerError(
                        f"peer error: {message.get('reason', message)}"
                    )
                else:
                    raise PeerError(f"unexpected message {kind!r}")
            io.send_msg({"type": "bye"})
        finally:
            io.sock.close()
        assert report is not None
        self._record_history(endpoint, metadata, mode, report)
        return report

    def _upload(
        self, io: _FrameIO, endpoint: LocalDirectoryEndpoint,
        message: dict[str, Any], progress: Optional[ProgressCallback],
    ) -> None:
        path = message["path"]
        offset = int(message.get("offset", 0))
        size = int(message["size"])
        sent = offset
        with open(endpoint.resolve(path), "rb") as fh:
            fh.seek(offset)
            while sent < size:
                chunk = fh.read(min(NETWORK_CHUNK_SIZE, size - sent))
                if not chunk:
                    break
                io.send_chunk(path, sent, chunk)
                sent += len(chunk)
                if progress:
                    progress(
                        {"event": "sending", "path": path,
                         "sent": sent, "size": size}
                    )
        io.send_msg({"type": "file_end", "path": path})

    def _download(
        self, io: _FrameIO, endpoint: LocalDirectoryEndpoint,
        metadata: Path, message: dict[str, Any],
        progress: Optional[ProgressCallback],
    ) -> None:
        path = message["path"]
        size, expected_hash = int(message["size"]), str(message["hash"])
        mtime = float(message.get("mtime", 0))
        for subdir in ("staging", "versions", "trash", "history"):
            (metadata / subdir).mkdir(parents=True, exist_ok=True)
        part_path, sidecar_path = staging_paths(metadata / "staging", path)
        offset = _resume_offset(part_path, sidecar_path, path, size, expected_hash)
        _write_sidecar(sidecar_path, path, size, expected_hash, offset)
        io.send_msg({"type": "ready", "path": path, "offset": offset})
        received = offset
        try:
            with open(part_path, "ab" if offset else "wb") as fh:
                while True:
                    chunk_msg = io.recv_msg()
                    if chunk_msg.get("type") == "chunk":
                        data = io.recv_chunk_data(int(chunk_msg["length"]))
                        fh.write(data)
                        received += len(data)
                        if progress:
                            progress(
                                {"event": "receiving", "path": path,
                                 "received": received, "size": size}
                            )
                    elif chunk_msg.get("type") == "file_end":
                        break
                    else:
                        raise PeerError(
                            f"unexpected {chunk_msg.get('type')} mid-transfer"
                        )
                fh.flush()
                os.fsync(fh.fileno())
            if received != size or hash_file(part_path) != expected_hash:
                part_path.unlink(missing_ok=True)
                sidecar_path.unlink(missing_ok=True)
                raise IntegrityError(
                    f"hash verification failed for {path} from peer"
                )
            target = endpoint.resolve(path)
            if target.is_file():
                stamp = f"{timestamp_slug()}-{uuid.uuid4().hex[:8]}"
                preserve_file(target, metadata / "versions" / stamp, path)
            move_into_place(part_path, target)
            sidecar_path.unlink(missing_ok=True)
            if mtime:
                os.utime(target, (mtime, mtime))
            io.send_msg({"type": "file_result", "path": path, "ok": True})
        except Exception as exc:
            io.send_msg(
                {
                    "type": "file_result", "path": path, "ok": False,
                    "detail": f"{type(exc).__name__}: {exc}",
                }
            )

    def _delete_local(
        self, io: _FrameIO, endpoint: LocalDirectoryEndpoint,
        metadata: Path, message: dict[str, Any],
    ) -> None:
        path = message["path"]
        try:
            target = endpoint.resolve(path)
            if target.is_file():
                stamp = f"{timestamp_slug()}-{uuid.uuid4().hex[:8]}"
                preserve_file(target, metadata / "trash" / stamp, path)
            io.send_msg({"type": "file_result", "path": path, "ok": True})
        except Exception as exc:
            io.send_msg(
                {
                    "type": "file_result", "path": path, "ok": False,
                    "detail": f"{type(exc).__name__}: {exc}",
                }
            )

    def _record_history(
        self, endpoint: LocalDirectoryEndpoint, metadata: Path,
        mode: SyncMode, report: dict[str, Any],
    ) -> None:
        try:
            (metadata / "history").mkdir(parents=True, exist_ok=True)
            stamp = f"{timestamp_slug()}-{uuid.uuid4().hex[:8]}"
            write_json_atomic(
                metadata / "history" / f"{stamp}.json",
                {
                    "transaction_id": report.get("transaction_id"),
                    "mode": mode.cli_name, "transport": "peer-tcp",
                    "source": str(endpoint.root),
                    "destination": f"peer:{self.server_name} "
                                   f"({self.host}:{self.port})",
                    "started_at": utc_now_iso(),
                    "finished_at": utc_now_iso(),
                    "success": bool(report.get("success")),
                    "counts": report.get("counts", {}),
                    "checkpoint_updated": bool(report.get("success")),
                    "actions": [
                        r for r in report.get("results", [])
                        if r.get("kind") != UNCHANGED
                    ],
                },
            )
        except OSError:
            pass  # history is best-effort on the client; server record stands
