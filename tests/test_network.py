"""Peer sync over localhost: discovery, pairing, auth, transfer, resume, TLS."""

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from syncflow_engine import (
    AuthenticationError,
    DeviceRegistry,
    DiscoveryResponder,
    PairingError,
    PeerClient,
    PeerServer,
    SyncMode,
    discover_peers,
)
from syncflow_engine.hashing import hash_bytes
from syncflow_engine.network import client_tls_context, server_tls_context
from syncflow_engine.transfer import staging_paths
from syncflow_engine.util import write_json_atomic


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


class PeerSyncTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.client_dir = base / "phone"
        self.server_dir = base / "mac"
        self.client_dir.mkdir()
        self.server_dir.mkdir()
        self.registry = DeviceRegistry(base / "server-state")
        self.server = PeerServer(
            self.server_dir, self.registry, host="127.0.0.1", port=0,
            name="Test Mac", pairing_code="123-456",
        ).start()
        self.client = PeerClient(
            "127.0.0.1", self.server.port, device_name="Galaxy S25",
            platform="android",
        )

    def tearDown(self):
        self.server.stop()
        self.tmp.cleanup()

    def pair(self):
        return self.client.pair("123456")  # formatting-insensitive

    def test_discovery_loopback(self):
        try:
            with DiscoveryResponder("Test Mac", self.server.port,
                                    host="127.0.0.1", udp_port=0) as responder:
                peers = discover_peers(
                    timeout=2.0, port=responder.port, target="127.0.0.1"
                )
        except PermissionError:
            self.skipTest("UDP not permitted in this sandbox (runs in CI)")
        self.assertEqual(len(peers), 1)
        self.assertEqual(peers[0]["name"], "Test Mac")
        self.assertEqual(peers[0]["tcp_port"], self.server.port)

    def test_discovery_simulated(self):
        """Discovery parsing/dedup with a fake UDP socket (always runs)."""
        import json as json_module
        import socket as socket_module
        from unittest import mock

        import syncflow_engine.network as network

        announce = json_module.dumps(
            {"type": "announce", "name": "Sim Mac", "tcp_port": 49320,
             "protocol": 1}
        ).encode()
        replies = [(announce, ("192.168.1.20", 49321)),
                   (announce, ("192.168.1.20", 49321))]  # duplicate

        class FakeSocket:
            def setsockopt(self, *args):
                pass

            def settimeout(self, timeout):
                pass

            def sendto(self, data, addr):
                self.sent = (data, addr)

            def recvfrom(self, size):
                if replies:
                    return replies.pop(0)
                raise socket_module.timeout()

            def close(self):
                pass

        with mock.patch.object(
            network.socket, "socket", lambda *a, **k: FakeSocket()
        ):
            peers = discover_peers(timeout=0.1)
        self.assertEqual(len(peers), 1)  # deduplicated
        self.assertEqual(peers[0]["name"], "Sim Mac")
        self.assertEqual(peers[0]["host"], "192.168.1.20")

    def test_pairing_wrong_code_rejected_right_code_issues_token(self):
        with self.assertRaises(PairingError):
            self.client.pair("999-999")
        paired = self.pair()
        self.assertTrue(paired["device_id"])
        self.assertTrue(paired["token"])
        devices = self.registry.list()
        self.assertEqual(len(devices), 1)
        self.assertEqual(devices[0].trust, "trusted")
        self.assertEqual(devices[0].name, "Galaxy S25")
        # Token plaintext never stored server-side.
        stored = (Path(self.tmp.name) / "server-state" / "devices.json").read_text()
        self.assertNotIn(paired["token"], stored)

    def test_unauthenticated_and_revoked_rejected(self):
        write(self.client_dir, "a.txt", b"alpha")
        with self.assertRaises(AuthenticationError):
            self.client.sync(
                self.client_dir, SyncMode.BACKUP,
                device_id="nonexistent", token="bogus",
            )
        paired = self.pair()
        self.registry.revoke(paired["device_id"])
        with self.assertRaises(AuthenticationError):
            self.client.sync(
                self.client_dir, SyncMode.BACKUP,
                device_id=paired["device_id"], token=paired["token"],
            )
        self.assertFalse((self.server_dir / "a.txt").exists())

    def test_authenticated_backup_transfer_with_progress(self):
        paired = self.pair()
        write(self.client_dir, "notes.txt", b"hello peer")
        write(self.client_dir, "Photos/big.jpg", b"j" * 700_000)
        events = []
        report = self.client.sync(
            self.client_dir, SyncMode.BACKUP,
            device_id=paired["device_id"], token=paired["token"],
            progress=events.append,
        )
        self.assertTrue(report["success"], report)
        self.assertEqual(report["counts"]["applied"], 2)
        self.assertEqual((self.server_dir / "notes.txt").read_bytes(), b"hello peer")
        self.assertEqual(
            (self.server_dir / "Photos/big.jpg").read_bytes(), b"j" * 700_000
        )
        self.assertTrue(any(e.get("event") == "sending" for e in events))
        # Second run: everything unchanged via checkpoint/manifest diff.
        report2 = self.client.sync(
            self.client_dir, SyncMode.BACKUP,
            device_id=paired["device_id"], token=paired["token"],
        )
        self.assertEqual(report2["counts"]["unchanged"], 2)

    def test_resume_from_preseeded_partial_on_server(self):
        paired = self.pair()
        content = bytes(range(256)) * 128  # 32 KiB
        write(self.client_dir, "video.mp4", content)
        half = len(content) // 2
        staging = self.server_dir / ".syncflow" / "staging"
        staging.mkdir(parents=True)
        part, sidecar = staging_paths(staging, "video.mp4")
        part.write_bytes(content[:half])
        write_json_atomic(
            sidecar,
            {
                "relative_path": "video.mp4",
                "source_size": len(content),
                "source_hash": hash_bytes(content),
                "bytes_written": half,
                "updated_at": "2026-12-22T00:00:00+00:00",
            },
        )
        report = self.client.sync(
            self.client_dir, SyncMode.BACKUP,
            device_id=paired["device_id"], token=paired["token"],
        )
        self.assertTrue(report["success"], report)
        applied = [r for r in report["results"] if r["status"] == "applied"]
        self.assertEqual(applied[0]["resumed_from_bytes"], half)
        self.assertEqual((self.server_dir / "video.mp4").read_bytes(), content)

    def test_two_way_both_directions_and_conflict(self):
        paired = self.pair()
        write(self.client_dir, "from-phone.txt", b"phone")
        write(self.server_dir, "from-mac.txt", b"mac")
        write(self.client_dir, "shared.txt", b"ancestor")
        report = self.client.sync(
            self.client_dir, SyncMode.TWO_WAY,
            device_id=paired["device_id"], token=paired["token"],
        )
        self.assertTrue(report["success"], report)
        self.assertEqual((self.server_dir / "from-phone.txt").read_bytes(), b"phone")
        self.assertEqual((self.client_dir / "from-mac.txt").read_bytes(), b"mac")
        self.assertEqual((self.server_dir / "shared.txt").read_bytes(), b"ancestor")

        # Both sides edit shared.txt -> conflict, both versions preserved.
        write(self.client_dir, "shared.txt", b"phone edit")
        write(self.server_dir, "shared.txt", b"mac edit")
        report = self.client.sync(
            self.client_dir, SyncMode.TWO_WAY,
            device_id=paired["device_id"], token=paired["token"],
        )
        self.assertFalse(report["success"])
        self.assertEqual(report["counts"]["conflict"], 1)
        self.assertEqual((self.server_dir / "shared.txt").read_bytes(), b"mac edit")
        copies = list(self.server_dir.glob("shared.syncflow-conflict-*.txt"))
        self.assertEqual(len(copies), 1)
        self.assertEqual(copies[0].read_bytes(), b"phone edit")


@unittest.skipUnless(shutil.which("openssl"), "openssl CLI needed for test cert")
class PeerTlsTests(unittest.TestCase):
    def test_pair_and_sync_over_tls(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            cert, key = base / "cert.pem", base / "key.pem"
            subprocess.run(
                [
                    "openssl", "req", "-x509", "-newkey", "rsa:2048",
                    "-keyout", str(key), "-out", str(cert), "-days", "1",
                    "-nodes", "-subj", "/CN=127.0.0.1",
                    "-addext", "subjectAltName=IP:127.0.0.1",
                ],
                check=True, capture_output=True,
            )
            server_dir, client_dir = base / "mac", base / "phone"
            server_dir.mkdir(); client_dir.mkdir()
            write(client_dir, "secret.txt", b"over tls")
            registry = DeviceRegistry(base / "state")
            server = PeerServer(
                server_dir, registry, host="127.0.0.1", port=0,
                name="TLS Mac", pairing_code="654-321",
                tls_context=server_tls_context(cert, key),
            ).start()
            try:
                client = PeerClient(
                    "127.0.0.1", server.port, device_name="S25",
                    tls_context=client_tls_context(cafile=cert),
                )
                paired = client.pair("654321")
                report = client.sync(
                    client_dir, SyncMode.BACKUP,
                    device_id=paired["device_id"], token=paired["token"],
                )
                self.assertTrue(report["success"], report)
                self.assertEqual(
                    (server_dir / "secret.txt").read_bytes(), b"over tls"
                )
            finally:
                server.stop()


if __name__ == "__main__":
    unittest.main()
