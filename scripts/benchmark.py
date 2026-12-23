#!/usr/bin/env python3
"""Repeatable performance benchmark for the SyncFlow Rust engine.

The Rust engine (``crates/sync-engine``) is the single source of truth
for sync semantics (docs/adr/0003-rust-source-of-truth.md); this script
measures it through the same UniFFI Python bindings the CLI uses
(``syncflow_engine._native.load_engine``). There is no second engine to
compare against any more — the historical Python-vs-Rust numbers in
``docs/performance.md`` predate the migration.

Generates a synthetic library (many small files plus a few large ones)
with deterministic, incompressible pseudo-random content, then measures:

- ``scan``             -- index the source into a manifest (walks + hashes
                          every file; there is no mtime shortcut today)
- ``plan``             -- ``plan_directories`` against an empty destination
                          (includes scanning both sides)
- ``hash``             -- hash one large file repeatedly (throughput ceiling)
- ``initial-sync``     -- first sync into a fresh destination
- ``no-change-resync`` -- sync again with nothing changed (re-scans and
                          re-hashes both sides; transfers nothing)

Phases the old two-engine benchmark had but the bindings do not expose
(pure ``build_plan`` on pre-scanned manifests, transfer chunk-size
comparison) are gone: chunk size is an engine-internal default (1 MiB),
not a bindings parameter. Re-adding them means growing the UniFFI
surface or reviving a native bench driver — see docs/performance.md.

By default the script first builds + stages a **release** cdylib via
``scripts/build-python-cli.py`` — never benchmark a debug build.
``--no-build`` skips that and uses whatever library the loader finds
(staged or dev-checkout), with a warning: if that is a debug build the
numbers are meaningless.

Usage (from the repository root)::

    python3 scripts/benchmark.py                    # dev profile
    python3 scripts/benchmark.py --profile smoke    # tiny, ~seconds
    python3 scripts/benchmark.py --profile full     # 50k files + multi-GB
    python3 scripts/benchmark.py --workdir /mnt/ssd/bench --keep

Profiles (override any dimension with the matching flag):

===========  ============  ==============
profile      small files   large files
===========  ============  ==============
smoke        200           1 x 16 MiB
dev          10,000        4 x 256 MiB     (default)
full         50,000        8 x 1 GiB
===========  ============  ==============

Small-file sizes are drawn deterministically from the seed: 70% in
1-16 KiB, 25% in 16-128 KiB, 5% in 128 KiB-1 MiB (mean ~53 KiB), spread
100 per directory. Content is SHAKE-256 output keyed by seed and file
index: deterministic across runs and machines, unique per file, and
incompressible, so filesystem compression or deduplication cannot flatter
the numbers. Files are real, fully written and fsynced -- never sparse
(sparse files would mostly measure hashing/copying zeros). Generated data
lives in a temporary directory (or ``--workdir``) and is deleted at the
end unless ``--keep`` is given; it is never committed.

Safety: the script refuses to run with a work directory inside the
repository tree (even with ``--force`` -- generated data must never land
in the repo), refuses a non-empty work directory unless ``--force`` is
given (and then only removes its own known subdirectories, refusing if
anything else is present), and refuses when free space looks insufficient
for the profile unless ``--force`` is given.

Results are printed as a table; ``--output-json PATH`` also writes the
full machine-readable report (profile, environment, per-phase seconds
and counts). See ``docs/performance.md`` for recorded results,
methodology, caveats and interpretation. Python 3.11+ standard library
only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(REPO_ROOT))

MIB = 1024 * 1024

PROFILES = {
    "smoke": {"small_files": 200, "large_files": 1, "large_size_mib": 16},
    "dev": {"small_files": 10_000, "large_files": 4, "large_size_mib": 256},
    "full": {"small_files": 50_000, "large_files": 8, "large_size_mib": 1024},
}

# Subdirectories this script owns inside the work directory. Cleanup and
# --force reuse only ever delete these names (plus the marker file).
# The *-python/*-rust names are leftovers of the pre-migration
# two-engine benchmark, kept so an old work directory can be reused.
OWNED_NAMES = {
    "source", "chunk-source",
    "dest", "plan-dest",
    "dest-python", "dest-rust",
    "dest-chunk-python", "dest-chunk-rust",
    "plan-dest-python", "plan-dest-rust",
    ".syncflow-benchmark.json",
}


class BenchmarkError(RuntimeError):
    """Fatal benchmark problem (safety refusal or verification failure)."""


# --------------------------------------------------------------------------
# Dataset generation
# --------------------------------------------------------------------------

def _content_block(key: str, length: int) -> bytes:
    """Deterministic incompressible bytes for ``key`` (SHAKE-256 output)."""
    return hashlib.shake_256(key.encode("utf-8")).digest(length)


def _write_file(path: Path, key: str, size: int) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    block = 4 * MIB
    with open(path, "wb") as fh:
        offset = 0
        index = 0
        while offset < size:
            length = min(block, size - offset)
            fh.write(_content_block(f"{key}:{index}", length))
            offset += length
            index += 1
        fh.flush()
        os.fsync(fh.fileno())


def small_file_size(rng: random.Random) -> int:
    draw = rng.random()
    if draw < 0.70:
        return rng.randint(1024, 16 * 1024)
    if draw < 0.95:
        return rng.randint(16 * 1024, 128 * 1024)
    return rng.randint(128 * 1024, MIB)


def generate_dataset(root: Path, seed: int, small_files: int,
                     large_files: int, large_size_mib: int) -> dict:
    """Create the mixed source library; return its file/byte totals."""
    rng = random.Random(seed)
    total_bytes = 0
    for i in range(small_files):
        size = small_file_size(rng)
        _write_file(root / "small" / f"{i // 100:04d}" / f"file-{i:06d}.bin",
                    f"syncflow-bench:{seed}:small:{i}", size)
        total_bytes += size
    for j in range(large_files):
        size = large_size_mib * MIB
        _write_file(root / "large" / f"large-{j:02d}.bin",
                    f"syncflow-bench:{seed}:large:{j}", size)
        total_bytes += size
    return {"files": small_files + large_files, "bytes": total_bytes,
            "small_files": small_files, "large_files": large_files,
            "large_size_mib": large_size_mib}


def count_tree(root: Path) -> tuple[int, int]:
    """(files, bytes) under ``root``, excluding engine metadata dirs."""
    files = 0
    total = 0
    for dirpath, dirnames, filenames in os.walk(root):
        if Path(dirpath) == root:
            dirnames[:] = [d for d in dirnames
                           if d not in (".syncflow", "SyncFlow")]
        for name in filenames:
            files += 1
            total += (Path(dirpath) / name).stat().st_size
    return files, total


# --------------------------------------------------------------------------
# Safety / work directory handling
# --------------------------------------------------------------------------

def _is_within(path: Path, parent: Path) -> bool:
    return path == parent or parent in path.parents


def prepare_workdir(requested: str | None, force: bool) -> tuple[Path, bool]:
    """Validate/create the work directory. Returns (path, is_temp_owned)."""
    if requested is None:
        return Path(tempfile.mkdtemp(prefix="syncflow-bench-")), True
    workdir = Path(requested).expanduser().resolve()
    if _is_within(workdir, REPO_ROOT):
        raise BenchmarkError(
            f"refusing to generate benchmark data inside the repository "
            f"tree: {workdir} (repo: {REPO_ROOT}). Pick a directory "
            f"outside the repo, e.g. under the system temp dir or on the "
            f"SSD you want to measure. --force does not override this.")
    if _is_within(REPO_ROOT, workdir):
        raise BenchmarkError(
            f"refusing work directory {workdir}: the repository is inside "
            f"it, so cleanup could endanger the checkout.")
    if workdir.exists() and not workdir.is_dir():
        raise BenchmarkError(f"work directory is not a directory: {workdir}")
    if workdir.is_dir():
        entries = {entry.name for entry in workdir.iterdir()}
        if entries and not force:
            raise BenchmarkError(
                f"work directory is not empty: {workdir} "
                f"(contains {sorted(entries)[:5]}...). Re-run with "
                f"--force to reuse it (only benchmark-owned entries are "
                f"removed), or pick an empty/new directory.")
        unknown = entries - OWNED_NAMES
        if unknown:
            raise BenchmarkError(
                f"refusing to reuse {workdir}: it contains entries this "
                f"benchmark does not own ({sorted(unknown)[:5]}). Nothing "
                f"was deleted; pick an empty directory.")
        for name in entries:
            target = workdir / name
            if target.is_dir() and not target.is_symlink():
                shutil.rmtree(target)
            else:
                target.unlink()
    else:
        workdir.mkdir(parents=True)
    return workdir, False


def cleanup_workdir(workdir: Path, temp_owned: bool) -> None:
    if temp_owned:
        shutil.rmtree(workdir, ignore_errors=True)
        return
    for name in OWNED_NAMES:
        target = workdir / name
        if target.is_dir() and not target.is_symlink():
            shutil.rmtree(target, ignore_errors=True)
        elif target.exists() or target.is_symlink():
            target.unlink(missing_ok=True)


def check_free_space(workdir: Path, needed_bytes: int, force: bool) -> int:
    free = shutil.disk_usage(workdir).free
    if free < needed_bytes and not force:
        raise BenchmarkError(
            f"only {free / MIB:.0f} MiB free at {workdir}, but this "
            f"profile needs roughly {needed_bytes / MIB:.0f} MiB at peak "
            f"(source + destination). Pick a smaller profile, free "
            f"space, or re-run with --force to try anyway.")
    if free < needed_bytes:
        print(f"WARNING: {free / MIB:.0f} MiB free < estimated "
              f"{needed_bytes / MIB:.0f} MiB needed; continuing (--force).",
              file=sys.stderr)
    return free


# --------------------------------------------------------------------------
# Engine loading (Rust via UniFFI bindings, release build)
# --------------------------------------------------------------------------

def build_and_load_engine(no_build: bool):
    """Return (bindings module, SyncEngine, build_seconds or None)."""
    build_seconds = None
    if no_build:
        print("WARNING: --no-build: using the native library as found; "
              "if it is a debug build these numbers are meaningless.",
              file=sys.stderr)
    else:
        print("Building + staging Rust engine (release) via "
              "scripts/build-python-cli.py...")
        started = time.perf_counter()
        proc = subprocess.run(
            [sys.executable,
             str(REPO_ROOT / "scripts" / "build-python-cli.py")],
            capture_output=True, text=True)
        build_seconds = time.perf_counter() - started
        if proc.returncode != 0:
            raise BenchmarkError(
                "scripts/build-python-cli.py failed; fix the build or "
                f"pass --no-build:\n{proc.stdout}\n{proc.stderr}")
        print(f"  built + staged in {build_seconds:.1f}s")
    try:
        from syncflow_engine._native import load_engine
        module, engine = load_engine()
    except Exception as exc:  # NativeEngineUnavailable or load failure
        raise BenchmarkError(f"could not load the Rust engine: {exc}") \
            from exc
    return module, engine, build_seconds


# --------------------------------------------------------------------------
# Phase runners (each returns a result dict; verification included)
# --------------------------------------------------------------------------

def _check(condition: bool, message: str) -> None:
    if not condition:
        raise BenchmarkError(f"verification failed: {message}")


def phase_scan(engine, source: Path, dataset: dict) -> float:
    started = time.perf_counter()
    manifest = engine.scan_directory(str(source))
    seconds = time.perf_counter() - started
    files = len(manifest.entries)
    total = sum(entry.size for entry in manifest.entries.values())
    _check(files == dataset["files"] and total == dataset["bytes"],
           f"scan saw {files} files/{total} bytes, expected "
           f"{dataset['files']}/{dataset['bytes']}")
    return seconds


def phase_plan(engine, source: Path, plan_dest: Path, dataset: dict,
               mode) -> tuple[float, dict]:
    started = time.perf_counter()
    plan = engine.plan_directories(str(source), str(plan_dest), mode, [])
    seconds = time.perf_counter() - started
    counts = dict(plan.counts)
    _check(counts.get("add") == dataset["files"],
           f"plan against empty dest: counts={counts}, expected "
           f"add={dataset['files']}")
    return seconds, counts


def phase_hash(engine, large_file: Path,
               repetitions: int) -> tuple[float, list[float]]:
    runs = []
    for _ in range(repetitions):
        started = time.perf_counter()
        engine.hash_file(str(large_file))
        runs.append(time.perf_counter() - started)
    return min(runs), runs


def phase_sync(engine, source: Path, dest: Path,
               mode) -> tuple[float, dict]:
    started = time.perf_counter()
    result = engine.sync_directories(str(source), str(dest), mode, [])
    seconds = time.perf_counter() - started
    counts = dict(result.counts)
    _check(result.success,
           f"sync {source} -> {dest} not successful: {counts}")
    return seconds, counts


# --------------------------------------------------------------------------
# Reporting
# --------------------------------------------------------------------------

def _rate(numerator: float, seconds: float) -> float:
    return numerator / seconds if seconds > 0 else float("inf")


def print_table(title: str, rows: list[dict]) -> None:
    print(f"\n{title}")
    header = (f"{'phase':<18} {'seconds':>10} {'files':>8} "
              f"{'MiB':>10} {'MiB/s':>10} {'files/s':>10}")
    print(header)
    print("-" * len(header))
    for row in rows:
        mib = row["bytes"] / MIB
        mib_rate = (f"{_rate(mib, row['seconds']):>10.1f}"
                    if row["bytes"] else f"{'-':>10}")
        print(f"{row['phase']:<18} {row['seconds']:>10.3f} "
              f"{row['files']:>8} {mib:>10.1f} {mib_rate} "
              f"{_rate(row['files'], row['seconds']):>10.1f}")


def git_commit() -> str | None:
    try:
        proc = subprocess.run(
            ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"],
            capture_output=True, text=True, timeout=10)
        return proc.stdout.strip() or None if proc.returncode == 0 else None
    except (OSError, subprocess.SubprocessError):
        return None


# --------------------------------------------------------------------------
# Orchestration
# --------------------------------------------------------------------------

def run_benchmark(args: argparse.Namespace) -> dict:
    profile = dict(PROFILES[args.profile])
    for key in ("small_files", "large_files", "large_size_mib"):
        override = getattr(args, key)
        if override is not None:
            profile[key] = override
    # Rough upper bound for the mixed dataset (small-file mean ~53 KiB).
    est_source = (profile["small_files"] * 64 * 1024
                  + profile["large_files"] * profile["large_size_mib"] * MIB)
    # Peak: source + one destination.
    est_peak = int(est_source * 2 * 1.1)

    print(f"SyncFlow benchmark profile: {args.profile} "
          f"(seed={args.seed}, mode={args.mode}, "
          f"engine=rust via UniFFI Python bindings)")
    print(f"  small files: {profile['small_files']} "
          f"(1 KiB-1 MiB, mean ~53 KiB, 100/dir)")
    print(f"  large files: {profile['large_files']} x "
          f"{profile['large_size_mib']} MiB")
    print(f"  scan reps: {args.scan_reps} (median), "
          f"hash reps: {args.hash_reps} (best)")
    print(f"  estimated peak disk use: ~{est_peak / MIB:.0f} MiB")

    workdir, temp_owned = prepare_workdir(args.workdir, args.force)
    print(f"  work directory: {workdir}"
          f"{' (temporary)' if temp_owned else ''}"
          f"{' [kept]' if args.keep else ''}")
    if args.output_json:
        output = Path(args.output_json).expanduser().resolve()
        if _is_within(output, workdir) and not args.keep:
            cleanup_workdir(workdir, temp_owned)
            raise BenchmarkError(
                "--output-json is inside the work directory, which is "
                "deleted at the end; move it or pass --keep.")
    if args.dry_run:
        print("Dry run: safety checks passed, nothing generated.")
        cleanup_workdir(workdir, temp_owned)
        return {"dry_run": True, "profile": profile}

    report: dict = {
        "tool": "scripts/benchmark.py",
        "started_at": datetime.now(timezone.utc).isoformat(),
        "git_commit": git_commit(),
        "profile_name": args.profile,
        "profile": profile,
        "seed": args.seed,
        "mode": args.mode,
        "engine": "rust (via UniFFI Python bindings)",
        "workdir": str(workdir),
        "environment": {
            "platform": platform.platform(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
        },
        "phases": [],
    }
    wall_started = time.perf_counter()
    try:
        free = check_free_space(workdir, est_peak, args.force)
        report["environment"]["free_bytes_at_start"] = free
        (workdir / ".syncflow-benchmark.json").write_text(
            json.dumps({"profile": profile, "seed": args.seed}, indent=2),
            encoding="utf-8")

        module, engine, build_seconds = build_and_load_engine(args.no_build)
        report["rust_build_seconds"] = build_seconds
        mode = {
            "backup": module.SyncMode.BACKUP,
            "mirror": module.SyncMode.MIRROR,
            "two-way": module.SyncMode.TWO_WAY,
        }[args.mode]

        source = workdir / "source"
        print("Generating dataset (deterministic SHAKE-256 content, "
              "fsynced)...")
        gen_started = time.perf_counter()
        dataset = generate_dataset(source, args.seed, profile["small_files"],
                                   profile["large_files"],
                                   profile["large_size_mib"])
        report["generation_seconds"] = time.perf_counter() - gen_started
        report["dataset"] = dataset
        print(f"  source: {dataset['files']} files, "
              f"{dataset['bytes'] / MIB:.1f} MiB "
              f"(generated in {report['generation_seconds']:.1f}s)")

        phases: list[dict] = report["phases"]

        scan_runs = [phase_scan(engine, source, dataset)
                     for _ in range(args.scan_reps)]
        phases.append({
            "phase": "scan",
            "seconds": statistics.median(scan_runs),
            "runs_seconds": scan_runs,
            "files": dataset["files"], "bytes": dataset["bytes"],
            "note": "walk + hash every file in source",
        })

        plan_dest = workdir / "plan-dest"  # must not exist
        seconds, counts = phase_plan(engine, source, plan_dest, dataset,
                                     mode)
        phases.append({
            "phase": "plan", "seconds": seconds,
            "files": dataset["files"], "bytes": dataset["bytes"],
            "counts": counts,
            "note": "plan_directories vs empty dest (scans both sides)",
        })

        if profile["large_files"] > 0:
            large_file = source / "large" / "large-00.bin"
            seconds, runs = phase_hash(engine, large_file, args.hash_reps)
            phases.append({
                "phase": "hash", "seconds": seconds,
                "runs_seconds": runs, "files": 1,
                "bytes": profile["large_size_mib"] * MIB,
                "note": f"hash_file (BLAKE3) on one "
                        f"{profile['large_size_mib']} MiB file, best of "
                        f"{args.hash_reps}",
            })

        dest = workdir / "dest"
        seconds, counts = phase_sync(engine, source, dest, mode)
        _check(counts.get("applied") == dataset["files"],
               f"initial sync counts={counts}")
        dest_files, dest_bytes = count_tree(dest)
        _check((dest_files, dest_bytes)
               == (dataset["files"], dataset["bytes"]),
               f"destination holds {dest_files} files/{dest_bytes} "
               f"bytes after initial sync")
        phases.append({
            "phase": "initial-sync",
            "seconds": seconds, "files": dataset["files"],
            "bytes": dataset["bytes"], "counts": counts,
            "note": "fresh destination; scan + copy + verify",
        })
        seconds, counts = phase_sync(engine, source, dest, mode)
        _check(counts.get("applied") == 0
               and counts.get("unchanged") == dataset["files"],
               f"no-change resync counts={counts}")
        phases.append({
            "phase": "no-change-resync",
            "seconds": seconds, "files": dataset["files"],
            # Both sides are scanned and hashed; nothing transfers.
            "bytes": 2 * dataset["bytes"], "counts": counts,
            "note": "bytes = 2x dataset (both sides re-hashed)",
        })
    finally:
        report["wall_seconds"] = time.perf_counter() - wall_started
        if not args.keep:
            cleanup_workdir(workdir, temp_owned)

    print_table("Phases (mixed dataset; resync MiB counts both sides "
                "re-hashed)", report["phases"])
    print(f"\nTotal wall time: {report['wall_seconds']:.1f}s "
          f"(generation {report.get('generation_seconds', 0):.1f}s"
          + (f", rust build {report['rust_build_seconds']:.1f}s"
             if report.get("rust_build_seconds") else "")
          + ")")
    if args.keep:
        print(f"Data kept in {workdir}")
    else:
        print("Generated data deleted.")
    return report


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Benchmark the SyncFlow Rust engine (via its UniFFI "
                    "Python bindings) on a deterministic synthetic "
                    "library. See the module docstring and "
                    "docs/performance.md.")
    parser.add_argument("--profile", choices=sorted(PROFILES), default="dev",
                        help="dataset profile (default: dev)")
    parser.add_argument("--small-files", type=int,
                        help="override profile small-file count")
    parser.add_argument("--large-files", type=int,
                        help="override profile large-file count")
    parser.add_argument("--large-size-mib", type=int,
                        help="override profile large-file size (MiB each)")
    parser.add_argument("--mode", default="backup",
                        choices=("backup", "mirror", "two-way"),
                        help="sync mode (default: backup)")
    parser.add_argument("--seed", type=int, default=20261223,
                        help="dataset seed (default: 20261223)")
    parser.add_argument("--scan-reps", type=int, default=2,
                        help="scan repetitions, median reported")
    parser.add_argument("--hash-reps", type=int, default=3,
                        help="hash repetitions, best reported")
    parser.add_argument("--workdir",
                        help="directory for generated data (default: a "
                             "fresh temporary directory). Must be outside "
                             "the repository tree.")
    parser.add_argument("--force", action="store_true",
                        help="reuse a non-empty work directory (only "
                             "benchmark-owned entries are removed) and "
                             "ignore the free-space estimate")
    parser.add_argument("--keep", action="store_true",
                        help="keep generated data after the run")
    parser.add_argument("--output-json",
                        help="also write the full report as JSON to PATH")
    parser.add_argument("--no-build", action="store_true",
                        help="skip building/staging a release cdylib; use "
                             "the native library as found (must not be a "
                             "debug build)")
    parser.add_argument("--dry-run", action="store_true",
                        help="print the profile and run safety checks "
                             "only; generate nothing")
    return parser


def main(argv: list[str] | None = None) -> int:
    args = build_parser().parse_args(argv)
    try:
        report = run_benchmark(args)
    except BenchmarkError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2
    if args.output_json and not report.get("dry_run"):
        output = Path(args.output_json).expanduser()
        output.parent.mkdir(parents=True, exist_ok=True)
        output.write_text(json.dumps(report, indent=2) + "\n",
                          encoding="utf-8")
        print(f"JSON report written to {output}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
