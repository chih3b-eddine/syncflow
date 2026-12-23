"""Command-line interface: ``python -m syncflow_engine <command>``.

Exit codes: 0 = success, 1 = sync finished with failures or unresolved
conflicts (or a plan containing conflicts), 2 = usage error / aborted /
invalid input. Mirror mode prints a warning and requires confirmation
(``--yes`` or an interactive prompt) before it will delete anything.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Optional, Sequence

from .conflicts import RESOLUTIONS, list_conflicts, resolve_conflict
from .devices import DeviceRegistry, generate_pairing_code
from .duplicates import find_exact_duplicates, find_name_collisions
from .encryption import encryption_status
from .library import init_library, library_status, recognize_library
from .models import CONFLICT, DELETE, UNCHANGED, SyncMode, SyncPlan
from .network import (
    DEFAULT_DISCOVERY_PORT,
    DEFAULT_PEER_PORT,
    DiscoveryResponder,
    PeerClient,
    PeerError,
    PeerServer,
    client_tls_context,
    discover_peers,
    load_peer_credentials,
    save_peer_credentials,
    server_tls_context,
)
from .queue import TransferQueue
from .relationships import RelationshipStore
from .retention import prune_preserved
from .scanning import scan_directory
from .search import search_directory
from .state import default_state_dir
from .storage import format_bytes, storage_info
from ._version import __version__
from .sync import load_history, plan_directories, sync_directories
from .update import UpdateError, fetch_latest_release, is_newer, stage_update

_ARROWS = {
    "source_to_destination": "source -> destination",
    "destination_to_source": "destination -> source",
    "destination": "delete from destination (to trash)",
    "source": "delete from source (to trash)",
}


def _format_plan(plan: SyncPlan, verbose: bool = False) -> list[str]:
    lines = [
        f"Plan ({plan.mode.cli_name}): {plan.source_root}  <->  {plan.dest_root}"
    ]
    for action in plan.actions:
        if action.kind == UNCHANGED and not verbose:
            continue
        arrow = _ARROWS.get(action.direction or "", "")
        suffix = f"  [{arrow}]" if arrow else ""
        lines.append(f"  {action.kind.upper():9} {action.path}{suffix} — {action.reason}")
    counts = plan.counts()
    lines.append(
        "Summary: "
        + ", ".join(f"{kind}={counts[kind]}" for kind in
                    ("add", "update", "delete", "unchanged", "conflict"))
    )
    return lines


def _cmd_init_library(args: argparse.Namespace) -> int:
    info = init_library(Path(args.path), name=args.name)
    if info.created:
        print(f"Initialized SyncFlow library '{info.name}' at {info.root}")
    else:
        print(f"Recognized existing SyncFlow library '{info.name}' at {info.root}")
    print(f"  library_id:     {info.library_id}")
    print(f"  schema_version: {info.schema_version}")
    print(f"  created_at:     {info.created_at}")
    print(f"  metadata:       {info.metadata_root}")
    print(f"  data:           {info.data_root}")
    return 0


def _cmd_status(args: argparse.Namespace) -> int:
    path = Path(args.path)
    if recognize_library(path) is None:
        print(
            f"{path} is not a SyncFlow library (no SyncFlow/library.json).\n"
            f"Create one with: python -m syncflow_engine init-library {path}",
            file=sys.stderr,
        )
        return 2
    status = library_status(path)
    print(f"Library '{status['name']}' at {status['root']}")
    print(f"  library_id:     {status['library_id']}")
    print(f"  schema_version: {status['schema_version']}")
    print(f"  created_at:     {status['created_at']}")
    print("  data files by category:")
    for category, count in status["data_categories"].items():
        print(f"    {category:10} {count}")
    print(f"  categorized:    {status['data_files']} files, {status['data_bytes']} bytes")
    print(f"  user files:     {status['user_files']} files, {status['user_bytes']} bytes "
          "(library root, excluding SyncFlow metadata)")
    print(f"  history runs:   {status['history_runs']}")
    info = storage_info(path)
    warning = "  WARNING: low space" if info.low_space else ""
    print(f"  volume:         {format_bytes(info.free_bytes)} free of "
          f"{format_bytes(info.total_bytes)} ({info.free_percent:.1f}%){warning}")
    return 0


def _cmd_scan(args: argparse.Namespace) -> int:
    manifest = scan_directory(Path(args.path))
    if args.output:
        manifest.save(Path(args.output))
        print(f"Wrote manifest for {len(manifest.entries)} files to {args.output}")
    if args.json:
        print(json.dumps(manifest.to_dict(), indent=2, sort_keys=True))
    elif not args.output:
        for entry in manifest.entries.values():
            print(f"{entry.path}  ({entry.size} bytes, {entry.hash[:12]}…)")
        print(f"{len(manifest.entries)} files, {manifest.total_bytes} bytes "
              f"under {manifest.root}")
    return 0


def _cmd_plan(args: argparse.Namespace) -> int:
    mode = SyncMode.from_cli(args.mode)
    plan = plan_directories(
        Path(args.source), Path(args.destination), mode,
        exclusions=args.exclude or (),
    )
    if mode is SyncMode.MIRROR:
        print("WARNING: mirror mode makes the destination reflect the source; "
              "destination files missing from the source will be moved to trash.")
    for line in _format_plan(plan, verbose=args.verbose):
        print(line)
    if plan.conflicts:
        print(f"{len(plan.conflicts)} conflict(s) need manual resolution.")
        return 1
    return 0


def _confirm_mirror(source, destination, mode, exclusions, yes) -> bool:
    """Mirror warning + deletion confirmation. False means abort."""
    if mode is not SyncMode.MIRROR:
        return True
    plan = plan_directories(source, destination, mode, exclusions=exclusions)
    print("WARNING: mirror mode makes the destination reflect the source.")
    if not plan.deletions:
        return True
    print(f"It will move {len(plan.deletions)} destination file(s) to trash:")
    for action in plan.deletions:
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


def _print_sync_result(result, mode, verbose: bool = False) -> int:
    for item in result.results:
        if item.status == "unchanged" and not verbose:
            continue
        print(f"  {item.status.upper():9} {item.action.path} — {item.detail}")
        if item.preserved_path:
            print(f"            preserved previous copy at {item.preserved_path}")
        if item.conflict_copy:
            print(f"            conflict copy at {item.conflict_copy}")
    counts = result.counts()
    print(
        f"Sync ({mode.cli_name}) finished: applied={counts['applied']}, "
        f"unchanged={counts['unchanged']}, conflicts={counts['conflict']}, "
        f"failed={counts['failed']}, cancelled={counts['cancelled']}"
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


def _cmd_sync(args: argparse.Namespace) -> int:
    mode = SyncMode.from_cli(args.mode)
    source, destination = Path(args.source), Path(args.destination)
    exclusions = args.exclude or ()
    if not _confirm_mirror(source, destination, mode, exclusions, args.yes):
        return 2
    result = sync_directories(source, destination, mode, exclusions=exclusions)
    return _print_sync_result(result, mode, verbose=args.verbose)


def _cmd_duplicates(args: argparse.Namespace) -> int:
    manifest = scan_directory(Path(args.path))
    groups = find_exact_duplicates(manifest)
    collisions = find_name_collisions(manifest)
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
    records = load_history(Path(args.path))
    if not records:
        print(f"No sync history recorded for {args.path}.")
        return 0
    for record in records:
        counts = record.get("counts", {})
        outcome = "success" if record.get("success") else "ISSUES"
        print(
            f"{record.get('started_at', '?')}  {record.get('mode', '?'):8} "
            f"{outcome:7} applied={counts.get('applied', 0)} "
            f"unchanged={counts.get('unchanged', 0)} "
            f"conflicts={counts.get('conflict', 0)} "
            f"failed={counts.get('failed', 0)}  "
            f"{record.get('source', '?')} -> {record.get('destination', '?')}"
        )
    return 0


def _state_dir(args: argparse.Namespace) -> Path:
    return default_state_dir(Path(args.state_dir) if args.state_dir else None)


def _cmd_relationship(args: argparse.Namespace) -> int:
    store = RelationshipStore(_state_dir(args))
    if args.action == "create":
        rel = store.create(
            name=args.name, source=Path(args.source),
            destination=Path(args.destination),
            mode=SyncMode.from_cli(args.mode),
            exclusions=args.exclude or (), schedule=args.schedule,
        )
        print(f"Created relationship '{rel.name}' ({rel.id[:8]}) "
              f"{rel.source} -> {rel.destination} [{rel.mode.cli_name}]")
        return 0
    if args.action == "list":
        relationships = store.list()
        if not relationships:
            print("No relationships defined.")
        for rel in relationships:
            schedule = f", schedule: {rel.schedule}" if rel.schedule else ""
            last = f", last: {rel.last_status} at {rel.last_run_at}" \
                if rel.last_run_at else ""
            print(f"{rel.id[:8]}  {rel.name}  [{rel.mode.cli_name}]  "
                  f"{rel.source} -> {rel.destination}{schedule}{last}")
            if rel.exclusions:
                print(f"          exclusions: {', '.join(rel.exclusions)}")
        return 0
    if args.action == "delete":
        rel = store.delete(args.target)
        print(f"Deleted relationship '{rel.name}' (synced files untouched).")
        return 0
    if args.action == "run":
        rel = store.get(args.target)
        if not _confirm_mirror(
            Path(rel.source), Path(rel.destination), rel.mode,
            rel.exclusions, args.yes,
        ):
            return 2
        result = store.run(rel.id)
        return _print_sync_result(result, rel.mode, verbose=args.verbose)
    return 2


def _cmd_device(args: argparse.Namespace) -> int:
    registry = DeviceRegistry(_state_dir(args))
    if args.action == "list":
        devices = registry.list()
        if not devices:
            print("No devices registered.")
        for device in devices:
            print(f"{device.id[:8]}  {device.name}  [{device.platform}]  "
                  f"trust={device.trust}  last_seen={device.last_seen_at or '-'}")
        return 0
    if args.action == "register":
        device = registry.register(args.name, platform=args.platform)
        print(f"Registered device '{device.name}' ({device.id[:8]}), "
              f"trust={device.trust} (pair to trust it).")
        return 0
    if args.action == "rename":
        device = registry.rename(args.target, args.name)
        print(f"Renamed device {device.id[:8]} to '{device.name}'.")
        return 0
    if args.action == "revoke":
        device = registry.revoke(args.target)
        print(f"Revoked trust for '{device.name}'; its token is invalidated.")
        return 0
    return 2


def _cmd_queue(args: argparse.Namespace) -> int:
    queue = TransferQueue(_state_dir(args))
    if args.action == "enqueue-relationship":
        store = RelationshipStore(_state_dir(args))
        rel = store.get(args.target)
        job = queue.enqueue_relationship(rel.id, label=rel.name)
        print(f"Queued job {job.id[:8]}: {job.label}")
        return 0
    if args.action == "enqueue":
        job = queue.enqueue_sync(
            Path(args.source), Path(args.destination),
            SyncMode.from_cli(args.mode), exclusions=args.exclude or (),
        )
        print(f"Queued job {job.id[:8]}: {job.label}")
        return 0
    if args.action == "list":
        jobs = queue.jobs()
        if not jobs:
            print("Queue is empty.")
        for job in jobs:
            print(f"{job.id[:8]}  {job.state:9} {job.label}  {job.detail}")
        return 0
    if args.action == "run":
        def show(job, item):
            if item.status != "unchanged":
                print(f"  [{job.label}] {item.status.upper():9} "
                      f"{item.action.path} — {item.detail}")
        jobs = queue.run_all(progress=show)
        failed = [j for j in jobs if j.state == "failed"]
        for job in jobs:
            print(f"{job.id[:8]}  {job.state:9} {job.label}  {job.detail}")
        return 1 if failed else 0
    if args.action in ("pause", "resume", "cancel"):
        # Controls act on a queue running in this process (library use);
        # from the CLI they apply to queued jobs (cancel) and report state.
        job = getattr(queue, args.action)(args.target)
        print(f"Job {job.id[:8]}: {job.state}")
        return 0
    return 2


def _cmd_prune(args: argparse.Namespace) -> int:
    report = prune_preserved(
        Path(args.path),
        max_versions_per_file=args.max_versions,
        max_age_days=args.max_age_days,
        include_trash=not args.no_trash,
        dry_run=args.dry_run,
    )
    verb = "Would remove" if report.dry_run else "Removed"
    for path in report.removed:
        print(f"  {path}")
    print(f"{verb} {len(report.removed)} preserved copies "
          f"({format_bytes(report.bytes_reclaimed)}), kept {report.kept}.")
    return 0


def _cmd_conflicts(args: argparse.Namespace) -> int:
    if args.action == "list":
        conflicts = list_conflicts(Path(args.path))
        if not conflicts:
            print("No unresolved conflicts.")
        for conflict in conflicts:
            print(f"{conflict.original_path}\n"
                  f"  conflict copy: {conflict.conflict_copy}")
        return 1 if conflicts else 0
    if args.action == "resolve":
        record = resolve_conflict(Path(args.path), args.copy, args.resolution)
        print(f"Resolved {record['original_path']} via {args.resolution}: "
              f"result at {record['resulting_path']}")
        if record.get("preserved_path"):
            print(f"  preserved copy: {record['preserved_path']}")
        print(f"  recorded in history: {record['history_path']}")
        return 0
    return 2


def _cmd_search(args: argparse.Namespace) -> int:
    results = search_directory(
        Path(args.path), query=args.query, extension=args.ext,
        min_size=args.min_size, max_size=args.max_size,
    )
    for entry in results:
        print(f"{entry.path}  ({format_bytes(entry.size)})")
    print(f"{len(results)} match(es) under {args.path}")
    return 0


def _cmd_storage(args: argparse.Namespace) -> int:
    info = storage_info(Path(args.path))
    print(f"{info.path}: {format_bytes(info.free_bytes)} free of "
          f"{format_bytes(info.total_bytes)} "
          f"({info.free_percent:.1f}% free, "
          f"{format_bytes(info.used_bytes)} used)")
    if info.low_space:
        print("WARNING: low space on this volume.", file=sys.stderr)
        return 1
    return 0


def _cmd_discover(args: argparse.Namespace) -> int:
    peers = discover_peers(
        timeout=args.timeout, port=args.port, target=args.target
    )
    if not peers:
        print("No SyncFlow peers discovered.")
        return 1
    for peer in peers:
        print(f"{peer['name']}  {peer['host']}:{peer['tcp_port']}")
    return 0


def _cmd_serve(args: argparse.Namespace) -> int:
    registry = DeviceRegistry(_state_dir(args))
    pairing_code = generate_pairing_code() if args.pair else None
    tls = None
    if args.cert and args.key:
        tls = server_tls_context(Path(args.cert), Path(args.key))
    server = PeerServer(
        Path(args.path), registry, host=args.host, port=args.port,
        name=args.name, pairing_code=pairing_code, tls_context=tls,
        progress=lambda e: print(f"  peer event: {e}"),
    ).start()
    responder = DiscoveryResponder(
        server.name, server.port, udp_port=args.discovery_port
    ).start()
    print(f"Serving {args.path} as '{server.name}' on {args.host}:{server.port}"
          f"{' (TLS)' if tls else ''}. Ctrl-C to stop.", flush=True)
    if pairing_code:
        print(f"Pairing code: {pairing_code}  "
              "(enter it on the other device; shown only here)", flush=True)
    try:
        while True:
            server._thread.join(timeout=1)
            if not server._thread.is_alive():
                break
    except KeyboardInterrupt:
        print("\nStopping peer server.")
    finally:
        responder.stop()
        server.stop()
    return 0


def _cmd_pair(args: argparse.Namespace) -> int:
    tls = None
    if args.cafile or args.insecure:
        tls = client_tls_context(
            Path(args.cafile) if args.cafile else None, insecure=args.insecure
        )
    client = PeerClient(
        args.host, args.port, device_name=args.name, tls_context=tls
    )
    paired = client.pair(args.code)
    path = save_peer_credentials(
        args.host, args.port, paired["device_id"], paired["token"],
        server_name=paired.get("server_name") or "",
        state_dir=_state_dir(args),
    )
    print(f"Paired with '{paired.get('server_name')}' "
          f"({args.host}:{args.port}); credentials saved to {path} (0600).")
    return 0


def _cmd_peer_sync(args: argparse.Namespace) -> int:
    device_id, token = args.device_id, args.token
    if not device_id or not token:
        saved = load_peer_credentials(args.host, args.port, _state_dir(args))
        if not saved:
            print("No saved pairing for this peer; run `pair` first or pass "
                  "--device-id/--token.", file=sys.stderr)
            return 2
        device_id, token = saved["device_id"], saved["token"]
    tls = None
    if args.cafile or args.insecure:
        tls = client_tls_context(
            Path(args.cafile) if args.cafile else None, insecure=args.insecure
        )
    client = PeerClient(
        args.host, args.port, device_name=args.name, tls_context=tls
    )

    def show(event):
        if event.get("event") == "action":
            result = event["result"]
            if result["status"] != "unchanged":
                print(f"  {result['status'].upper():9} {result['path']} "
                      f"— {result['detail']}")

    report = client.sync(
        Path(args.source), SyncMode.from_cli(args.mode),
        device_id=device_id, token=token,
        exclusions=args.exclude or (), progress=show,
    )
    counts = report["counts"]
    print(f"Peer sync ({args.mode}) finished: applied={counts['applied']}, "
          f"unchanged={counts['unchanged']}, conflicts={counts['conflict']}, "
          f"failed={counts['failed']}")
    return 0 if report["success"] else 1


def _cmd_encryption_status(args: argparse.Namespace) -> int:
    for key, value in encryption_status().items():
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
    print(f"SyncFlow {release.version} (you have {__version__})")
    if release.html_url:
        print(f"  {release.html_url}")
    print(f"This downloads the Python zipapp, verifies its SHA-256 "
          f"against the release SHA256SUMS, and stages it in:\n  {dest}")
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
    print("To install, replace the syncflow .pyz you run with the staged "
          "file, e.g.:")
    print(f"  mv {staged} ~/bin/syncflow.pyz   # adjust to your install")
    print(f"Or try it first:  python3 {staged} --version")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="syncflow_engine",
        description="SyncFlow engine: portable library, verified resumable "
                    "sync, relationships, devices, queue and peer sync.",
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
    q = queue_sub.add_parser("enqueue")
    q.add_argument("source"); q.add_argument("destination")
    q.add_argument("--mode", default="backup",
                   choices=["backup", "mirror", "two-way"])
    q.add_argument("--exclude", action="append", metavar="GLOB")
    queue_sub.add_parser("list")
    queue_sub.add_parser("run")
    for action in ("pause", "resume", "cancel"):
        q = queue_sub.add_parser(action); q.add_argument("target", help="job id")
    p.set_defaults(func=_cmd_queue)

    # Retention / conflicts / search / storage
    p = sub.add_parser("prune", help="prune preserved versions/trash by policy")
    p.add_argument("path")
    p.add_argument("--max-versions", type=int,
                   help="keep at most N newest copies per file")
    p.add_argument("--max-age-days", type=float,
                   help="remove copies older than this many days")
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
    p.add_argument("--ext"); p.add_argument("--min-size", type=int)
    p.add_argument("--max-size", type=int)
    p.set_defaults(func=_cmd_search)

    p = sub.add_parser("storage", help="volume capacity / free space")
    p.add_argument("path")
    p.set_defaults(func=_cmd_storage)

    # Peer sync
    p = sub.add_parser("discover", help="discover SyncFlow peers (UDP broadcast)")
    p.add_argument("--timeout", type=float, default=2.0)
    p.add_argument("--port", type=int, default=DEFAULT_DISCOVERY_PORT)
    p.add_argument("--target", default="255.255.255.255")
    p.set_defaults(func=_cmd_discover)

    p = sub.add_parser("serve", help="serve a folder to paired peers")
    p.add_argument("path")
    p.add_argument("--host", default="0.0.0.0")
    p.add_argument("--port", type=int, default=DEFAULT_PEER_PORT)
    p.add_argument("--discovery-port", type=int, default=DEFAULT_DISCOVERY_PORT)
    p.add_argument("--name")
    p.add_argument("--pair", action="store_true",
                   help="offer pairing with a printed short code")
    p.add_argument("--cert"); p.add_argument("--key")
    p.set_defaults(func=_cmd_serve)

    for name, func, help_text in (
        ("pair", _cmd_pair, "pair with a peer using its short code"),
        ("peer-sync", _cmd_peer_sync, "sync a folder with a paired peer"),
    ):
        p = sub.add_parser(name, help=help_text)
        if name == "peer-sync":
            p.add_argument("source")
        p.add_argument("host"); p.add_argument("port", type=int)
        if name == "pair":
            p.add_argument("code")
        else:
            p.add_argument("--mode", default="backup",
                           choices=["backup", "mirror", "two-way"])
            p.add_argument("--device-id"); p.add_argument("--token")
            p.add_argument("--exclude", action="append", metavar="GLOB")
        p.add_argument("--name", help="this device's name")
        p.add_argument("--cafile", help="CA/cert file to verify peer TLS")
        p.add_argument("--insecure", action="store_true",
                       help="TLS without certificate verification (testing only)")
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


def main(argv: Optional[Sequence[str]] = None) -> int:
    """CLI entry point. Returns a process exit code."""
    args = build_parser().parse_args(argv)
    try:
        return args.func(args)
    except (OSError, ValueError, KeyError, PeerError) as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
