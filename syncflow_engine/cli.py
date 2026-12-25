"""Command-line interface: ``python -m syncflow_engine <command>``.

This is a thin presentation wrapper over the Rust sync engine, which is
the single source of truth for sync semantics (see
``docs/adr/0003-rust-source-of-truth.md``). Every engine operation goes
through the generated UniFFI Python bindings loaded by
:mod:`syncflow_engine._native`; Python keeps only argument parsing,
output formatting, confirmations, and the update checker.

The native library is loaded lazily, on first engine use, so
``--version``, ``--help``, ``check-update``, ``update`` and
``encryption-status`` work without it. Engine commands without a
staged library fail with an error naming the fix
(``python3 scripts/build-python-cli.py``).

Exit codes: 0 = success, 1 = sync finished with failures or unresolved
conflicts (or a plan containing conflicts), 2 = usage error / aborted /
invalid input. Mirror mode prints a warning and requires confirmation
(``--yes`` or an interactive prompt) before it will delete anything.

Breaking changes from the former pure-Python engine:

- Hash algorithm is BLAKE3 (was BLAKE2b-256): manifest/checkpoint
  hashes differ from the old Python engine, so the first Rust-engine
  sync re-plans against old checkpoints as if files changed.
- Peer sync uses TLS when --cert/--key (serve) or --cafile (pair,
  peer-sync) are given.
"""

from __future__ import annotations

import argparse
import json
import re
import signal
import socket
import sys
import time
from pathlib import Path
from urllib.parse import parse_qs, urlencode, urlsplit
from typing import Optional, Sequence

from ._native import NativeEngineUnavailable, load_engine
from ._version import __version__
from .update import (
    UpdateError,
    current_platform,
    extracted_dir_name,
    fetch_latest_release,
    is_newer,
    stage_update,
)

# Mirrors DEFAULT_PEER_PORT / DEFAULT_DISCOVERY_PORT in the Rust
# engine's network module; duplicated here only so --help and argument
# defaults do not require loading the native library.
DEFAULT_PEER_PORT = 49320
DEFAULT_DISCOVERY_PORT = 49321

# Conflict resolutions accepted by the engine's resolve_conflict.
RESOLUTIONS = ("keep-both", "keep-source", "keep-destination")

_ARROWS = {
    "SOURCE_TO_DESTINATION": "source -> destination",
    "DESTINATION_TO_SOURCE": "destination -> source",
    "DELETE_DESTINATION": "delete from destination (to trash)",
    "DELETE_SOURCE": "delete from source (to trash)",
}

# Library data categories in display order (the engine returns them as
# an unordered map).
_DATA_CATEGORIES = ("Photos", "Videos", "Documents", "Music", "Other")


def format_bytes(count: int) -> str:
    """Human-readable byte count, e.g. ``1.5 GiB`` (presentation only)."""
    value = float(count)
    for unit in ("B", "KiB", "MiB", "GiB", "TiB"):
        if abs(value) < 1024 or unit == "TiB":
            return f"{value:.0f} {unit}" if unit == "B" else f"{value:.1f} {unit}"
        value /= 1024
    return f"{value:.1f} TiB"


# ---------------------------------------------------------------------------
# Engine access / presentation helpers
# ---------------------------------------------------------------------------

def _load():
    """(bindings module, SyncEngine) -- loads the native lib on first use."""
    return load_engine()


def _path(value: str) -> str:
    """Expand ``~`` in a user-supplied path before handing it to the FFI."""
    return str(Path(value).expanduser())


def _state_dir(engine, args: argparse.Namespace) -> str:
    """Resolve --state-dir in Python; default via the engine.

    An explicit override is ``expanduser``-ed (and created, as the old
    Python ``default_state_dir`` did); without one the engine's
    ``default_state_dir()`` applies ``$SYNCFLOW_HOME`` or ``~/.syncflow``.
    """
    if args.state_dir:
        path = Path(args.state_dir).expanduser()
        path.mkdir(parents=True, exist_ok=True)
        return str(path)
    return engine.default_state_dir()


def _mode(module, cli_name: str):
    return {
        "backup": module.SyncMode.BACKUP,
        "mirror": module.SyncMode.MIRROR,
        "two-way": module.SyncMode.TWO_WAY,
    }[cli_name]


def _mode_cli_name(mode) -> str:
    return {
        "BACKUP": "backup",
        "MIRROR": "mirror",
        "TWO_WAY": "two-way",
    }.get(mode.name, mode.name.lower().replace("_", "-"))


def _tls(module, cert=None, key=None, cafile=None, insecure=False):
    """PeerTlsFiles when any TLS option was given, else None (plaintext)."""
    if not (cert or key or cafile or insecure):
        return None
    return module.PeerTlsFiles(
        cert_file=_path(cert) if cert else None,
        key_file=_path(key) if key else None,
        ca_file=_path(cafile) if cafile else None,
        insecure=insecure,
    )


def _lan_address(bind_host: str) -> str:
    """The address another device should dial (no packets are sent)."""
    if bind_host not in ("0.0.0.0", "::", ""):
        return bind_host
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as probe:
        try:
            probe.connect(("192.0.2.1", 9))
            return probe.getsockname()[0]
        except OSError:
            return "127.0.0.1"


def _pairing_link(host: str, port: int, code: str) -> str:
    return "syncflow://pair?" + urlencode(
        {"host": host, "port": port, "code": code})


def _apply_pairing_link(args: argparse.Namespace) -> None:
    """Accept either `pair HOST PORT CODE` or `pair syncflow://pair?...`."""
    if args.host.startswith("syncflow://"):
        query = parse_qs(urlsplit(args.host).query)
        try:
            args.host = query["host"][0]
            args.port = _port(query["port"][0])
            args.code = query["code"][0]
        except (KeyError, argparse.ArgumentTypeError) as exc:
            raise ValueError("invalid pairing link") from exc
    elif args.port is None or args.code is None:
        raise ValueError("pair needs HOST PORT CODE or a syncflow:// link")


def _device_name(name: Optional[str]) -> str:
    return name or socket.gethostname() or "SyncFlow device"


def _format_plan(plan, verbose: bool = False) -> list[str]:
    lines = [
        f"Plan ({_mode_cli_name(plan.mode)}): {plan.source_root}  <->  "
        f"{plan.dest_root}"
    ]
    for action in plan.actions:
        kind = action.kind.name.lower()
        if kind == "unchanged" and not verbose:
            continue
        arrow = _ARROWS.get(action.direction.name, "") if action.direction else ""
        suffix = f"  [{arrow}]" if arrow else ""
        lines.append(f"  {kind.upper():9} {action.path}{suffix} — {action.reason}")
    counts = plan.counts
    lines.append(
        "Summary: "
        + ", ".join(f"{kind}={counts.get(kind, 0)}" for kind in
                    ("add", "update", "delete", "unchanged", "conflict"))
    )
    return lines


def _confirm_mirror(module, engine, source, destination, mode,
                    exclusions, yes) -> bool:
    """Mirror warning + deletion confirmation. False means abort."""
    if mode is not module.SyncMode.MIRROR:
        return True
    plan = engine.plan_directories(source, destination, mode, list(exclusions))
    print("WARNING: mirror mode makes the destination reflect the source.")
    deletions = [a for a in plan.actions if a.kind.name == "DELETE"]
    if not deletions:
        return True
    print(f"It will move {len(deletions)} destination file(s) to trash:")
    for action in deletions:
        print(f"  DELETE    {action.path}")
    if yes:
        return True
    if not sys.stdin.isatty():
        print("Aborted: re-run with --yes to confirm mirror deletions.",
              file=sys.stderr)
        return False
    answer = input("Proceed with these deletions? [y/N] ").strip().lower()
    if answer not in ("y", "yes"):
        print("Aborted; nothing was changed.")
        return False
    return True


def _print_sync_result(result, mode_cli_name: str, verbose: bool = False) -> int:
    for item in result.results:
        status = item.status.name.lower()
        if status == "unchanged" and not verbose:
            continue
        print(f"  {status.upper():9} {item.action.path} — {item.detail}")
        if item.preserved_path:
            print(f"            preserved previous copy at {item.preserved_path}")
        if item.conflict_copy:
            print(f"            conflict copy at {item.conflict_copy}")
    counts = result.counts
    print(
        f"Sync ({mode_cli_name}) finished: applied={counts.get('applied', 0)}, "
        f"unchanged={counts.get('unchanged', 0)}, "
        f"conflicts={counts.get('conflict', 0)}, "
        f"failed={counts.get('failed', 0)}, "
        f"cancelled={counts.get('cancelled', 0)}"
    )
    if result.checkpoint_path:
        print(f"Checkpoint updated: {result.checkpoint_path}")
    else:
        print("Checkpoint NOT updated (run did not fully succeed); "
              "unresolved files will be re-planned next run.")
    print(f"History record: {result.history_path}")
    if not result.success:
        print("Sync completed with issues — see conflicts/failures above.",
              file=sys.stderr)
        return 1
    return 0


# ---------------------------------------------------------------------------
# Commands
# ---------------------------------------------------------------------------

def _cmd_init_library(args: argparse.Namespace) -> int:
    _module, engine = _load()
    info = engine.init_library(_path(args.path), args.name)
    if info.created:
        print(f"Initialized SyncFlow library '{info.name}' at {info.root}")
    else:
        print(f"Recognized existing SyncFlow library '{info.name}' at {info.root}")
    metadata_root = Path(info.root) / "SyncFlow"
    print(f"  library_id:     {info.library_id}")
    print(f"  schema_version: {info.schema_version}")
    print(f"  created_at:     {info.created_at}")
    print(f"  metadata:       {metadata_root}")
    print(f"  data:           {metadata_root / 'data'}")
    return 0


def _cmd_status(args: argparse.Namespace) -> int:
    _module, engine = _load()
    path = _path(args.path)
    if engine.recognize_library(path) is None:
        print(
            f"{args.path} is not a SyncFlow library (no SyncFlow/library.json).\n"
            f"Create one with: python -m syncflow_engine init-library {args.path}",
            file=sys.stderr,
        )
        return 2
    status = engine.library_status(path)
    print(f"Library '{status.name}' at {status.root}")
    print(f"  library_id:     {status.library_id}")
    print(f"  schema_version: {status.schema_version}")
    print(f"  created_at:     {status.created_at}")
    print("  data files by category:")
    categories = status.data_categories
    ordered = [c for c in _DATA_CATEGORIES if c in categories]
    ordered += sorted(c for c in categories if c not in _DATA_CATEGORIES)
    for category in ordered:
        print(f"    {category:10} {categories[category]}")
    print(f"  categorized:    {status.data_files} files, {status.data_bytes} bytes")
    print(f"  user files:     {status.user_files} files, {status.user_bytes} bytes "
          "(library root, excluding SyncFlow metadata)")
    print(f"  history runs:   {status.history_runs}")
    info = engine.storage_info(path)
    warning = "  WARNING: low space" if info.low_space else ""
    print(f"  volume:         {format_bytes(info.free_bytes)} free of "
          f"{format_bytes(info.total_bytes)} ({info.free_percent:.1f}%){warning}")
    return 0


def _manifest_dict(manifest) -> dict:
    """Serialize a manifest record to the established manifest JSON shape."""
    return {
        "schema_version": manifest.schema_version,
        "hash_algorithm": manifest.hash_algorithm,
        "root": manifest.root,
        "scanned_at": manifest.scanned_at,
        "entries": {
            path: {
                "path": entry.path,
                "size": entry.size,
                "mtime": entry.mtime,
                "hash": entry.hash,
            }
            for path, entry in sorted(manifest.entries.items())
        },
    }


def _cmd_scan(args: argparse.Namespace) -> int:
    _module, engine = _load()
    manifest = engine.scan_directory(_path(args.path))
    if args.output:
        output = Path(args.output).expanduser()
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(
            json.dumps(_manifest_dict(manifest), indent=2, sort_keys=True) + "\n",
            encoding="utf-8",
        )
        print(f"Wrote manifest for {len(manifest.entries)} files to {args.output}")
    if args.json:
        print(json.dumps(_manifest_dict(manifest), indent=2, sort_keys=True))
    elif not args.output:
        total_bytes = 0
        for path in sorted(manifest.entries):
            entry = manifest.entries[path]
            total_bytes += entry.size
            print(f"{entry.path}  ({entry.size} bytes, {entry.hash[:12]}…)")
        print(f"{len(manifest.entries)} files, {total_bytes} bytes "
              f"under {manifest.root}")
    return 0


def _cmd_plan(args: argparse.Namespace) -> int:
    module, engine = _load()
    mode = _mode(module, args.mode)
    plan = engine.plan_directories(
        _path(args.source), _path(args.destination), mode,
        list(args.exclude or ()),
    )
    if mode is module.SyncMode.MIRROR:
        print("WARNING: mirror mode makes the destination reflect the source; "
              "destination files missing from the source will be moved to trash.")
    for line in _format_plan(plan, verbose=args.verbose):
        print(line)
    conflicts = plan.counts.get("conflict", 0)
    if conflicts:
        print(f"{conflicts} conflict(s) need manual resolution.")
        return 1
    return 0


def _cmd_sync(args: argparse.Namespace) -> int:
    module, engine = _load()
    mode = _mode(module, args.mode)
    source, destination = _path(args.source), _path(args.destination)
    exclusions = list(args.exclude or ())
    if not _confirm_mirror(module, engine, source, destination, mode,
                           exclusions, args.yes):
        return 2
    result = engine.sync_directories(source, destination, mode, exclusions)
    return _print_sync_result(result, args.mode, verbose=args.verbose)


def _cmd_duplicates(args: argparse.Namespace) -> int:
    _module, engine = _load()
    manifest = engine.scan_directory(_path(args.path))
    groups = engine.find_exact_duplicates(manifest)
    collisions = engine.find_name_collisions(manifest)
    print(f"Exact duplicates (identical content) under {manifest.root}:")
    if not groups:
        print("  none")
    for group in groups:
        print(f"  {group.hash[:12]}…  {group.size} bytes x{len(group.paths)}")
        for path in group.paths:
            print(f"    {path}")
    print("Name collisions (same filename, different content — not duplicates):")
    if not collisions:
        print("  none")
    for collision in collisions:
        print(f"  {collision.name}")
        for path in collision.paths:
            print(f"    {path}")
    return 0


def _cmd_history(args: argparse.Namespace) -> int:
    _module, engine = _load()
    records = engine.sync_history(_path(args.path))
    if not records:
        print(f"No sync history recorded for {args.path}.")
        return 0
    for record in records:
        counts = record.counts
        outcome = "success" if record.success else "ISSUES"
        print(
            f"{record.started_at or '?'}  {record.mode or '?':8} "
            f"{outcome:7} applied={counts.get('applied', 0)} "
            f"unchanged={counts.get('unchanged', 0)} "
            f"conflicts={counts.get('conflict', 0)} "
            f"failed={counts.get('failed', 0)}  "
            f"{record.source or '?'} -> {record.destination or '?'}"
        )
    return 0


def _cmd_relationship(args: argparse.Namespace) -> int:
    module, engine = _load()
    state_dir = _state_dir(engine, args)
    if args.action == "create":
        rel = engine.create_relationship(
            state_dir, args.name, _path(args.source), _path(args.destination),
            _mode(module, args.mode), list(args.exclude or ()), args.schedule,
        )
        print(f"Created relationship '{rel.name}' ({rel.id[:8]}) "
              f"{rel.source} -> {rel.destination} [{_mode_cli_name(rel.mode)}]")
        return 0
    if args.action == "list":
        relationships = engine.list_relationships(state_dir)
        if not relationships:
            print("No relationships defined.")
        for rel in relationships:
            schedule = f", schedule: {rel.schedule}" if rel.schedule else ""
            last = f", last: {rel.last_status} at {rel.last_run_at}" \
                if rel.last_run_at else ""
            print(f"{rel.id[:8]}  {rel.name}  [{_mode_cli_name(rel.mode)}]  "
                  f"{rel.source} -> {rel.destination}{schedule}{last}")
            if rel.exclusions:
                print(f"          exclusions: {', '.join(rel.exclusions)}")
        return 0
    if args.action == "delete":
        rel = engine.delete_relationship(state_dir, args.target)
        print(f"Deleted relationship '{rel.name}' (synced files untouched).")
        return 0
    if args.action == "run":
        rel = engine.get_relationship(state_dir, args.target)
        if not _confirm_mirror(
            module, engine, rel.source, rel.destination, rel.mode,
            rel.exclusions, args.yes,
        ):
            return 2
        result = engine.run_relationship(state_dir, rel.id)
        return _print_sync_result(
            result, _mode_cli_name(rel.mode), verbose=args.verbose)
    return 2


def _cmd_device(args: argparse.Namespace) -> int:
    _module, engine = _load()
    state_dir = _state_dir(engine, args)
    if args.action == "list":
        devices = engine.list_devices(state_dir)
        if not devices:
            print("No devices registered.")
        for device in devices:
            print(f"{device.id[:8]}  {device.name}  [{device.platform}]  "
                  f"trust={device.trust}  last_seen={device.last_seen_at or '-'}")
        return 0
    if args.action == "register":
        device = engine.register_device(state_dir, args.name, args.platform)
        print(f"Registered device '{device.name}' ({device.id[:8]}), "
              f"trust={device.trust} (pair to trust it).")
        return 0
    if args.action == "rename":
        device = engine.rename_device(state_dir, args.target, args.name)
        print(f"Renamed device {device.id[:8]} to '{device.name}'.")
        return 0
    if args.action == "revoke":
        device = engine.revoke_device(state_dir, args.target)
        print(f"Revoked trust for '{device.name}'; its token is invalidated.")
        return 0
    return 2


def _cmd_queue(args: argparse.Namespace) -> int:
    module, engine = _load()
    state_dir = _state_dir(engine, args)
    if args.action == "enqueue-relationship":
        rel = engine.get_relationship(state_dir, args.target)
        # Mirror deletions are confirmed at enqueue time (the queue
        # itself runs unattended); same gate as sync/relationship run.
        if not _confirm_mirror(module, engine, rel.source,
                               rel.destination, rel.mode,
                               rel.exclusions, args.yes):
            return 2
        job = engine.enqueue_relationship(state_dir, rel.id, rel.name)
        print(f"Queued job {job.id[:8]}: {job.label}")
        return 0
    if args.action == "enqueue":
        # Resolve now, as the old Python queue did, so the job still
        # points at the same directories when run from another cwd.
        source = str(Path(args.source).expanduser().resolve())
        destination = str(Path(args.destination).expanduser().resolve())
        if not _confirm_mirror(module, engine, source, destination,
                               _mode(module, args.mode),
                               list(args.exclude or ()), args.yes):
            return 2
        job = engine.enqueue_sync(
            state_dir, source, destination, _mode(module, args.mode),
            list(args.exclude or ()), "",
        )
        print(f"Queued job {job.id[:8]}: {job.label}")
        return 0
    if args.action == "list":
        jobs = engine.list_queue_jobs(state_dir)
        if not jobs:
            print("Queue is empty.")
        for job in jobs:
            print(f"{job.id[:8]}  {job.state:9} {job.label}  {job.detail}")
        return 0
    if args.action == "run":
        # The FFI run_queue has no per-file progress callback, so only
        # the per-job summary lines are printed (the old CLI also
        # streamed each applied file).
        jobs = engine.run_queue(state_dir)
        failed = [j for j in jobs if j.state == "failed"]
        for job in jobs:
            print(f"{job.id[:8]}  {job.state:9} {job.label}  {job.detail}")
        return 1 if failed else 0
    if args.action in ("pause", "resume", "cancel"):
        # Controls act on a queue running in this process (library use);
        # from the CLI they apply to queued jobs (cancel) and report state.
        control = {
            "pause": engine.pause_queue_job,
            "resume": engine.resume_queue_job,
            "cancel": engine.cancel_queue_job,
        }[args.action]
        job = control(state_dir, args.target)
        print(f"Job {job.id[:8]}: {job.state}")
        return 0
    return 2


def _cmd_prune(args: argparse.Namespace) -> int:
    _module, engine = _load()
    report = engine.prune_preserved(
        _path(args.path),
        args.max_versions,
        args.max_age_days,
        not args.no_trash, args.max_bytes,
        args.dry_run,
    )
    verb = "Would remove" if report.dry_run else "Removed"
    for path in report.removed:
        print(f"  {path}")
    print(f"{verb} {len(report.removed)} preserved copies "
          f"({format_bytes(report.bytes_reclaimed)}), kept {report.kept}.")
    return 0


_CONFLICT_COPY_RE = re.compile(
    r"^(?P<stem>.+)\.syncflow-conflict-[^/]+?(?P<suffix>\.[^./]+)?$")


def _cmd_conflicts(args: argparse.Namespace) -> int:
    _module, engine = _load()
    if args.action == "list":
        conflicts = engine.list_conflicts(_path(args.path))
        if not conflicts:
            print("No unresolved conflicts.")
        for conflict in conflicts:
            print(f"{conflict.original_path}\n"
                  f"  conflict copy: {conflict.conflict_copy}")
        return 1 if conflicts else 0
    if args.action == "resolve":
        # The FFI returns only the resulting path; the preserved-copy
        # and history-record lines the old CLI printed are not exposed.
        resulting_path = engine.resolve_conflict(
            _path(args.path), args.copy, args.resolution)
        match = _CONFLICT_COPY_RE.match(args.copy)
        original = (
            match.group("stem") + (match.group("suffix") or "")
            if match else args.copy
        )
        print(f"Resolved {original} via {args.resolution}: "
              f"result at {resulting_path}")
        return 0
    return 2


def _cmd_search(args: argparse.Namespace) -> int:
    _module, engine = _load()
    results = engine.search_directory(
        _path(args.path), args.query, args.ext,
        args.min_size, args.max_size,
    )
    for entry in results:
        print(f"{entry.path}  ({format_bytes(entry.size)})")
    print(f"{len(results)} match(es) under {args.path}")
    return 0


def _cmd_storage(args: argparse.Namespace) -> int:
    _module, engine = _load()
    info = engine.storage_info(_path(args.path))
    print(f"{info.path}: {format_bytes(info.free_bytes)} free of "
          f"{format_bytes(info.total_bytes)} "
          f"({info.free_percent:.1f}% free, "
          f"{format_bytes(info.used_bytes)} used)")
    if info.low_space:
        print("WARNING: low space on this volume.", file=sys.stderr)
        return 1
    return 0


def _cmd_discover(args: argparse.Namespace) -> int:
    if args.timeout < 0:
        raise ValueError("discovery timeout must not be negative")
    module, _engine = _load()
    peers = module.discover_peers(
        int(round(args.timeout * 1000)), args.port, args.target
    )
    if not peers:
        print("No SyncFlow peers discovered.")
        return 1
    for peer in peers:
        print(f"{peer.name}  {peer.host}:{peer.tcp_port}")
    return 0


def _cmd_serve(args: argparse.Namespace) -> int:
    module, engine = _load()
    state_dir = _state_dir(engine, args)
    name = _device_name(args.name)
    pairing_code = module.generate_pairing_code() if args.pair else None
    server = module.start_peer_server(
        _path(args.path), state_dir, args.host, args.port,
        name, pairing_code,
        _tls(module, cert=args.cert, key=args.key),
    )
    try:
        responder = module.start_discovery_responder(
            name, server.port(), args.host, args.discovery_port
        )
    except BaseException:
        server.stop()
        raise
    # A server started in the background by a shell inherits SIGINT
    # ignored; restore the default handler so Ctrl-C always stops it.
    try:
        signal.signal(signal.SIGINT, signal.default_int_handler)
    except (ValueError, OSError):
        pass  # not the main thread (embedded/test caller)
    print(f"Serving {args.path} as '{name}' on {args.host}:{server.port()}"
          ". Ctrl-C to stop.", flush=True)
    if pairing_code:
        print(f"Pairing code: {pairing_code}  "
              "(enter it on the other device; shown only here)", flush=True)
        link = _pairing_link(
            _lan_address(args.host), server.port(), pairing_code)
        print(f"Pairing link: {link}", flush=True)
        if args.qr:
            print(module.render_pairing_qr(link), flush=True)
    try:
        while True:
            time.sleep(0.5)
    except KeyboardInterrupt:
        print("\nStopping peer server.")
    finally:
        responder.stop()
        server.stop()
    return 0


def _peer_connection(module, args):
    return module.PeerConnectionConfig(
        host=args.host,
        port=args.port,
        device_name=_device_name(args.name),
        platform="unknown",
        tls=_tls(module, cafile=args.cafile, insecure=args.insecure),
    )


def _cmd_pair(args: argparse.Namespace) -> int:
    _apply_pairing_link(args)
    module, engine = _load()
    state_dir = _state_dir(engine, args)
    paired = module.pair_with_peer(_peer_connection(module, args), args.code)
    path = module.save_peer_credentials(
        state_dir, args.host, args.port, paired.device_id, paired.token,
        paired.server_name or "",
    )
    print(f"Paired with '{paired.server_name}' "
          f"({args.host}:{args.port}); credentials saved to {path} (0600).")
    return 0


def _cmd_peer_sync(args: argparse.Namespace) -> int:
    module, engine = _load()
    state_dir = _state_dir(engine, args)
    device_id, token = args.device_id, args.token
    if not device_id or not token:
        saved = module.load_peer_credentials(state_dir, args.host, args.port)
        if saved is None:
            print("No saved pairing for this peer; run `pair` first or pass "
                  "--device-id/--token.", file=sys.stderr)
            return 2
        device_id, token = saved.device_id, saved.token
    report = module.sync_with_peer(
        _peer_connection(module, args),
        _path(args.source),
        _mode(module, args.mode),
        device_id,
        token,
        list(args.exclude or ()),
    )
    for result in report.results:
        status = result.status.name.lower()
        if status != "unchanged":
            print(f"  {status.upper():9} {result.path} — {result.detail}")
    counts = report.counts
    print(f"Peer sync ({args.mode}) finished: "
          f"applied={counts.get('applied', 0)}, "
          f"unchanged={counts.get('unchanged', 0)}, "
          f"conflicts={counts.get('conflict', 0)}, "
          f"failed={counts.get('failed', 0)}")
    return 0 if report.success else 1


def _cmd_encryption_status(args: argparse.Namespace) -> int:
    # Static text (no engine needed): encryption at rest is a pending
    # decision, not something to fake. See the ADR.
    status = {
        "at_rest": "not implemented (decision pending, plan §19)",
        "provider": "none (plaintext)",
        "adr": "docs/adr/0001-encryption-at-rest.md",
        "in_transit": "optional TLS (--cert/--key, --cafile); "
                      "plaintext unless requested",
    }
    for key, value in status.items():
        print(f"{key}: {value}")
    return 0


def _cmd_check_update(args: argparse.Namespace) -> int:
    try:
        release = fetch_latest_release(timeout=args.timeout)
    except UpdateError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    newer = is_newer(release.version)
    if args.json:
        print(json.dumps({
            "current_version": __version__,
            "latest_version": release.version,
            "update_available": newer,
            "release_url": release.html_url,
        }, indent=2, sort_keys=True))
    elif newer:
        print(f"SyncFlow {release.version} is available "
              f"(you have {__version__}).")
        if release.html_url:
            print(f"  {release.html_url}")
        print("Run `syncflow update` to download and stage it.")
    else:
        print(f"SyncFlow {__version__} is up to date "
              f"(latest release: {release.version}).")
    return 0


def _cmd_update(args: argparse.Namespace) -> int:
    try:
        release = fetch_latest_release(timeout=args.timeout)
    except UpdateError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    if not is_newer(release.version) and not args.force:
        print(f"SyncFlow {__version__} is already up to date "
              f"(latest release: {release.version}). "
              "Use --force to stage it anyway.")
        return 0
    dest = Path(args.dest) if args.dest else (
        Path.cwd() / f"syncflow-{release.version}")
    plat = current_platform()
    print(f"SyncFlow {release.version} (you have {__version__})")
    if release.html_url:
        print(f"  {release.html_url}")
    print(f"This downloads the Python CLI tarball for this platform "
          f"({plat or 'unknown'}; it bundles the Rust engine's native "
          f"library), verifies its SHA-256 against the release "
          f"SHA256SUMS, and stages it in:\n  {dest}")
    print("It does NOT replace the copy you are running.")
    if not args.yes:
        try:
            answer = input("Continue? [y/N] ").strip().lower()
        except EOFError:
            answer = ""
        if answer not in ("y", "yes"):
            print("Aborted; nothing downloaded.")
            return 2
    try:
        staged = stage_update(release, dest)
    except UpdateError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    print(f"Staged and verified: {staged}")
    extracted = dest / extracted_dir_name(staged.name)
    print("To install, extract the tarball and run its launcher "
          "(keep the extracted directory together):")
    print(f"  tar -xzf {staged} -C {dest}")
    print(f"  {extracted}/syncflow --version")
    print("Then point your PATH/symlink at that launcher, replacing "
          "the copy you run now.")
    return 0


# ---------------------------------------------------------------------------
# Argument parsing
# ---------------------------------------------------------------------------

def _port(value: str) -> int:
    port = int(value)
    if not 0 <= port <= 65535:
        raise argparse.ArgumentTypeError(
            f"port must be between 0 and 65535: {value}")
    return port


def _non_negative_int(value: str) -> int:
    number = int(value)
    if number < 0:
        raise argparse.ArgumentTypeError(f"must not be negative: {value}")
    return number


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="syncflow_engine",
        description="SyncFlow CLI: thin Python wrapper over the Rust "
                    "sync engine (portable library, verified resumable "
                    "sync, relationships, devices, queue and peer sync).",
    )
    parser.add_argument(
        "--version", action="version",
        version=f"syncflow {__version__}",
        help="print the SyncFlow version and exit",
    )
    parser.add_argument(
        "--state-dir",
        help="device state directory (relationships/devices/queue/peers); "
             "default $SYNCFLOW_HOME or ~/.syncflow",
    )
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("init-library", help="initialize or recognize a SyncFlow library")
    p.add_argument("path", help="library root directory (SSD stand-in)")
    p.add_argument("--name", help="library name (only used when first created)")
    p.set_defaults(func=_cmd_init_library)

    p = sub.add_parser("status", help="show library info and file counts")
    p.add_argument("path")
    p.set_defaults(func=_cmd_status)

    p = sub.add_parser("scan", help="index a directory into a manifest")
    p.add_argument("path")
    p.add_argument("--output", help="write the manifest JSON to this file")
    p.add_argument("--json", action="store_true", help="print the manifest as JSON")
    p.set_defaults(func=_cmd_scan)

    for name, func, help_text in (
        ("plan", _cmd_plan, "dry-run: classify add/update/delete/unchanged/conflict"),
        ("sync", _cmd_sync, "execute a sync"),
    ):
        p = sub.add_parser(name, help=help_text)
        p.add_argument("source")
        p.add_argument("destination")
        p.add_argument("--mode", default="backup",
                       choices=["backup", "mirror", "two-way"],
                       help="sync mode (default: backup)")
        p.add_argument("--verbose", action="store_true",
                       help="also list unchanged files")
        p.add_argument("--exclude", action="append", metavar="GLOB",
                       help="exclude paths matching this glob (repeatable)")
        if name == "sync":
            p.add_argument("--yes", action="store_true",
                           help="confirm mirror-mode deletions without prompting")
        p.set_defaults(func=func)

    p = sub.add_parser("duplicates",
                       help="report exact duplicates and name collisions")
    p.add_argument("path")
    p.set_defaults(func=_cmd_duplicates)

    p = sub.add_parser("history", help="show recorded sync runs for a destination")
    p.add_argument("path", help="library root or destination directory")
    p.set_defaults(func=_cmd_history)

    # Relationships
    p = sub.add_parser("relationship", help="persistent sync relationships")
    rel_sub = p.add_subparsers(dest="action", required=True)
    q = rel_sub.add_parser("create")
    q.add_argument("name"); q.add_argument("source"); q.add_argument("destination")
    q.add_argument("--mode", default="backup",
                   choices=["backup", "mirror", "two-way"])
    q.add_argument("--exclude", action="append", metavar="GLOB")
    q.add_argument("--schedule", help='e.g. "daily 23:00" (stored; run via cron/apps)')
    rel_sub.add_parser("list")
    q = rel_sub.add_parser("delete"); q.add_argument("target", help="id or name")
    q = rel_sub.add_parser("run"); q.add_argument("target", help="id or name")
    q.add_argument("--yes", action="store_true")
    q.add_argument("--verbose", action="store_true")
    p.set_defaults(func=_cmd_relationship)

    # Devices
    p = sub.add_parser("device", help="trusted-device registry")
    dev_sub = p.add_subparsers(dest="action", required=True)
    dev_sub.add_parser("list")
    q = dev_sub.add_parser("register"); q.add_argument("name")
    q.add_argument("--platform", default="unknown")
    q = dev_sub.add_parser("rename"); q.add_argument("target"); q.add_argument("name")
    q = dev_sub.add_parser("revoke"); q.add_argument("target")
    p.set_defaults(func=_cmd_device)

    # Transfer queue
    p = sub.add_parser("queue", help="transfer queue (pause/resume/cancel)")
    queue_sub = p.add_subparsers(dest="action", required=True)
    q = queue_sub.add_parser("enqueue-relationship"); q.add_argument("target")
    q.add_argument("--yes", action="store_true",
                   help="confirm mirror-mode deletions without prompting")
    q = queue_sub.add_parser("enqueue")
    q.add_argument("source"); q.add_argument("destination")
    q.add_argument("--mode", default="backup",
                   choices=["backup", "mirror", "two-way"])
    q.add_argument("--exclude", action="append", metavar="GLOB")
    q.add_argument("--yes", action="store_true",
                   help="confirm mirror-mode deletions without prompting")
    queue_sub.add_parser("list")
    queue_sub.add_parser("run")
    for action in ("pause", "resume", "cancel"):
        q = queue_sub.add_parser(action); q.add_argument("target", help="job id")
    p.set_defaults(func=_cmd_queue)

    # Retention / conflicts / search / storage
    p = sub.add_parser("prune", help="prune preserved versions/trash by policy")
    p.add_argument("path")
    p.add_argument("--max-versions", type=_non_negative_int,
                   help="keep at most N newest copies per file")
    p.add_argument("--max-age-days", type=float,
                   help="remove copies older than this many days")
    p.add_argument("--max-bytes", type=_non_negative_int,
                   help="total size quota for preserved copies")
    p.add_argument("--no-trash", action="store_true", help="only prune versions/")
    p.add_argument("--dry-run", action="store_true")
    p.set_defaults(func=_cmd_prune)

    p = sub.add_parser("conflicts", help="list/resolve sync conflicts")
    conf_sub = p.add_subparsers(dest="action", required=True)
    q = conf_sub.add_parser("list"); q.add_argument("path")
    q = conf_sub.add_parser("resolve")
    q.add_argument("path"); q.add_argument("copy", help="conflict-copy relative path")
    q.add_argument("--resolution", required=True, choices=list(RESOLUTIONS))
    p.set_defaults(func=_cmd_conflicts)

    p = sub.add_parser("search", help="search/filter indexed files")
    p.add_argument("path"); p.add_argument("query", nargs="?")
    p.add_argument("--ext")
    p.add_argument("--min-size", type=_non_negative_int)
    p.add_argument("--max-size", type=_non_negative_int)
    p.set_defaults(func=_cmd_search)

    p = sub.add_parser("storage", help="volume capacity / free space")
    p.add_argument("path")
    p.set_defaults(func=_cmd_storage)

    # Peer sync. TLS is used when the certificate flags are given.
    p = sub.add_parser("discover", help="discover SyncFlow peers (UDP broadcast)")
    p.add_argument("--timeout", type=float, default=2.0)
    p.add_argument("--port", type=_port, default=DEFAULT_DISCOVERY_PORT)
    p.add_argument("--target", default="255.255.255.255")
    p.set_defaults(func=_cmd_discover)

    p = sub.add_parser("serve", help="serve a folder to paired peers")
    p.add_argument("path")
    p.add_argument("--host", default="0.0.0.0")
    p.add_argument("--port", type=_port, default=DEFAULT_PEER_PORT)
    p.add_argument("--discovery-port", type=_port, default=DEFAULT_DISCOVERY_PORT)
    p.add_argument("--name")
    p.add_argument("--pair", action="store_true",
                   help="offer pairing with a printed short code")
    p.add_argument("--qr", action="store_true",
                   help="with --pair, also show the pairing link as a QR code")
    p.add_argument("--cert",
                   help="PEM certificate; enables TLS (needs --key)")
    p.add_argument("--key",
                   help="PEM private key for --cert")
    p.set_defaults(func=_cmd_serve)

    for name, func, help_text in (
        ("pair", _cmd_pair, "pair with a peer using its short code"),
        ("peer-sync", _cmd_peer_sync, "sync a folder with a paired peer"),
    ):
        p = sub.add_parser(name, help=help_text)
        if name == "peer-sync":
            p.add_argument("source")
        if name == "pair":
            p.add_argument("host", help="address, or a syncflow:// link")
            p.add_argument("port", type=_port, nargs="?")
            p.add_argument("code", nargs="?")
        else:
            p.add_argument("host"); p.add_argument("port", type=_port)
            p.add_argument("--mode", default="backup",
                           choices=["backup", "mirror", "two-way"])
            p.add_argument("--device-id"); p.add_argument("--token")
            p.add_argument("--exclude", action="append", metavar="GLOB")
        p.add_argument("--name", help="this device's name")
        p.add_argument("--cafile",
                   help="server certificate or CA to trust; enables TLS")
        p.add_argument("--insecure", action="store_true",
                       help="TLS without verifying the server (testing only)")
        p.set_defaults(func=func)

    p = sub.add_parser("encryption-status",
                       help="encryption-at-rest status and ADR pointer")
    p.set_defaults(func=_cmd_encryption_status)

    # Updates (GitHub Releases; docs/releasing.md). Check-only by
    # default; `update` stages a verified download, never self-replaces.
    p = sub.add_parser("check-update",
                       help="check GitHub Releases for a newer SyncFlow")
    p.add_argument("--json", action="store_true")
    p.add_argument("--timeout", type=float, default=10.0)
    p.set_defaults(func=_cmd_check_update)

    p = sub.add_parser(
        "update",
        help="download + verify + stage the latest release (no "
             "self-replacement; confirmation required)")
    p.add_argument("--dest",
                   help="directory to stage into "
                        "(default ./syncflow-<version>)")
    p.add_argument("--yes", action="store_true",
                   help="skip the confirmation prompt")
    p.add_argument("--force", action="store_true",
                   help="stage even if already up to date")
    p.add_argument("--timeout", type=float, default=10.0)
    p.set_defaults(func=_cmd_update)

    return parser


# ---------------------------------------------------------------------------
# Error mapping
# ---------------------------------------------------------------------------

# The generated bindings raise variant subclasses (SyncError.Io, ...)
# whose str() is "detail='...'"; reconstruct the Rust Display shape
# ("io error: ...") from the variant name and .detail.
_ENGINE_ERROR_PREFIXES = {
    "Io": "io error",
    "Json": "json error",
    "Integrity": "integrity error",
    "InvalidInput": "invalid input",
    "Cancelled": "cancelled",
    "LeaseHeld": "destination lease held",
    "Authentication": "authentication error",
    "Pairing": "pairing error",
    "Protocol": "peer protocol error",
    "Tls": "TLS error",
}


def _is_engine_error(exc: BaseException) -> bool:
    """True for SyncError/PeerSyncError variants from the bindings."""
    return any(
        base.__name__ in ("SyncError", "PeerSyncError")
        for base in type(exc).__mro__
    ) and hasattr(exc, "detail")


def _format_engine_error(exc: BaseException) -> str:
    prefix = _ENGINE_ERROR_PREFIXES.get(type(exc).__name__)
    message = getattr(exc, "detail", str(exc))
    # PeerSyncError.LeaseHeld displays as "lease held", SyncError's as
    # "destination lease held"; both are acceptable here, but keep the
    # peer wording when the base class says so.
    if type(exc).__name__ == "LeaseHeld" and any(
        base.__name__ == "PeerSyncError" for base in type(exc).__mro__
    ):
        prefix = "lease held"
    return f"{prefix}: {message}" if prefix else str(message)


def main(argv: Optional[Sequence[str]] = None) -> int:
    """CLI entry point. Returns a process exit code."""
    args = build_parser().parse_args(argv)
    try:
        return args.func(args)
    except NativeEngineUnavailable as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    except (OSError, ValueError, KeyError, OverflowError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    except Exception as exc:
        if _is_engine_error(exc):
            print(f"error: {_format_engine_error(exc)}", file=sys.stderr)
            return 2
        raise
