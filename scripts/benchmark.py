#!/usr/bin/env python3
"""Repeatable performance benchmark for the SyncFlow engines.

Generates a synthetic library (many small files plus a few large ones) with
deterministic, incompressible pseudo-random content, then measures both
engines on the *same* dataset:

- ``scan``             -- index the source into a manifest (walks + hashes
                          every file; there is no mtime shortcut today)
- ``plan``             -- ``plan_directories`` against an empty destination
                          (includes scanning both sides)
- ``plan-pure``        -- ``build_plan`` alone on pre-scanned manifests
- ``hash``             -- hash one large file repeatedly (throughput ceiling)
- ``initial-sync``     -- first sync into a fresh destination, 1 MiB chunks
- ``no-change-resync`` -- sync again with nothing changed (re-scans and
                          re-hashes both sides; transfers nothing)
- chunk comparison     -- initial sync of a large-files-only dataset at
                          several transfer chunk sizes (default
                          256 KiB / 1 MiB / 4 MiB), fresh destination each

The Python reference engine runs in-process; the Rust engine runs through
the ``bench`` example binary (``crates/sync-engine/examples/bench.rs``),
which times operations inside its own process so start-up is excluded.
This script builds that example in release mode unless told otherwise --
never benchmark a debug build.

Usage (from the repository root)::

    python3 scripts/benchmark.py                    # dev profile, both engines
    python3 scripts/benchmark.py --profile smoke    # tiny, ~seconds
    python3 scripts/benchmark.py --profile full     # 50k files + multi-GB
    python3 scripts/benchmark.py --engines python --output-json results.json
    python3 scripts/benchmark.py --workdir /mnt/ssd/bench --keep

Profiles (override any dimension with the matching flag):

===========  ============  ==============  ================================
profile      small files   large files     chunk-comparison dataset
===========  ============  ==============  ================================
smoke        200           1 x 16 MiB      1 x 16 MiB
dev          10,000        4 x 256 MiB     2 x 256 MiB   (default)
full         50,000        8 x 1 GiB       4 x 1 GiB
===========  ============  ==============  ================================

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

Results are printed as tables; ``--output-json PATH`` also writes the full
machine-readable report (profile, environment, per-phase seconds and
counts). See ``docs/performance.md`` for recorded results, methodology,
caveats and interpretation. Python 3.11+ standard library only.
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

from syncflow_engine import SyncMode, plan_directories, scan_directory, sync_directories  # noqa: E402
from syncflow_engine.hashing import hash_file as py_hash_file  # noqa: E402
from syncflow_engine.models import Manifest  # noqa: E402
from syncflow_engine.planning import build_plan as py_build_plan  # noqa: E402

MIB = 1024 * 1024
DEFAULT_CHUNK_BYTES = MIB  # matches both engines' DEFAULT_CHUNK_SIZE

PROFILES = {
    "smoke": {"small_files": 200, "large_files": 1, "large_size_mib": 16,
              "chunk_files": 1, "chunk_file_mib": 16},
    "dev": {"small_files": 10_000, "large_files": 4, "large_size_mib": 256,
            "chunk_files": 2, "chunk_file_mib": 256},
    "full": {"small_files": 50_000, "large_files": 8, "large_size_mib": 1024,
             "chunk_files": 4, "chunk_file_mib": 1024},
}

# Subdirectories this script owns inside the work directory. Cleanup and
# --force reuse only ever delete these names (plus the marker file).
OWNED_NAMES = {
    "source", "chunk-source",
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


def generate_chunk_dataset(root: Path, seed: int, files: int,
                           file_mib: int) -> dict:
    """Create the large-files-only dataset used for chunk-size comparison."""
    for j in range(files):
        _write_file(root / f"chunk-large-{j:02d}.bin",
                    f"syncflow-bench:{seed}:chunk:{j}", file_mib * MIB)
    return {"files": files, "bytes": files * file_mib * MIB,
            "file_mib": file_mib}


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
            f"(source + destinations). Pick a smaller profile, free "
            f"space, or re-run with --force to try anyway.")
    if free < needed_bytes:
        print(f"WARNING: {free / MIB:.0f} MiB free < estimated "
              f"{needed_bytes / MIB:.0f} MiB needed; continuing (--force).",
              file=sys.stderr)
    return free


# --------------------------------------------------------------------------
# Rust example binary
# --------------------------------------------------------------------------

def rust_binary_path() -> Path:
    name = "bench.exe" if os.name == "nt" else "bench"
    return REPO_ROOT / "crates" / "target" / "release" / "examples" / name


def build_rust_bench() -> tuple[Path, float]:
    cargo = shutil.which("cargo")
    if cargo is None:
        raise BenchmarkError(
            "cargo not found on PATH, so the Rust bench example cannot be "
            "built. Install Rust (https://rustup.rs) or point PATH at an "
            "existing toolchain, pass --rust-bin PATH to a prebuilt bench "
            "binary, or run with --engines python.")
    started = time.perf_counter()
    proc = subprocess.run(
        [cargo, "build", "--release", "--example", "bench",
         "--manifest-path", str(REPO_ROOT / "crates" / "Cargo.toml")],
        capture_output=True, text=True)
    elapsed = time.perf_counter() - started
    if proc.returncode != 0:
        raise BenchmarkError(
            f"cargo build --release --example bench failed:\n"
            f"{proc.stdout}\n{proc.stderr}")
    binary = rust_binary_path()
    if not binary.is_file():
        raise BenchmarkError(f"expected bench binary at {binary} after build")
    return binary, elapsed


def run_rust(binary: Path, *args: str) -> dict:
    started = time.perf_counter()
    proc = subprocess.run([str(binary), *args],
                          capture_output=True, text=True)
    wall = time.perf_counter() - started
    if proc.returncode != 0:
        raise BenchmarkError(
            f"rust bench {' '.join(args)} failed (exit {proc.returncode}): "
            f"{proc.stderr.strip()}")
    lines = [line for line in proc.stdout.splitlines() if line.strip()]
    if not lines:
        raise BenchmarkError(f"rust bench {' '.join(args)} printed nothing")
    report = json.loads(lines[-1])
    report["wall_seconds"] = wall  # includes process start; not the headline
    return report


# --------------------------------------------------------------------------
# Phase runners (each returns a result dict; verification included)
# --------------------------------------------------------------------------

def _check(condition: bool, message: str) -> None:
    if not condition:
        raise BenchmarkError(f"verification failed: {message}")


def phase_scan(engine: str, source: Path, dataset: dict,
               rust_bin: Path | None) -> float:
    if engine == "python":
        started = time.perf_counter()
        manifest = scan_directory(source)
        seconds = time.perf_counter() - started
        files, total = len(manifest.entries), manifest.total_bytes
    else:
        assert rust_bin is not None
        report = run_rust(rust_bin, "scan", str(source))
        seconds, files, total = report["seconds"], report["files"], report["bytes"]
    _check(files == dataset["files"] and total == dataset["bytes"],
           f"{engine} scan saw {files} files/{total} bytes, expected "
           f"{dataset['files']}/{dataset['bytes']}")
    return seconds


def phase_plan(engine: str, source: Path, plan_dest: Path, dataset: dict,
               mode: SyncMode, rust_bin: Path | None) -> tuple[float, dict]:
    if engine == "python":
        started = time.perf_counter()
        plan = plan_directories(source, plan_dest, mode)
        seconds, counts = time.perf_counter() - started, plan.counts()
    else:
        assert rust_bin is not None
        report = run_rust(rust_bin, "plan", str(source), str(plan_dest),
                          mode.cli_name)
        seconds, counts = report["seconds"], report["counts"]
    _check(counts.get("add") == dataset["files"],
           f"{engine} plan against empty dest: counts={counts}, expected "
           f"add={dataset['files']}")
    return seconds, counts


def phase_plan_pure(engine: str, source: Path, plan_dest: Path,
                    dataset: dict, mode: SyncMode,
                    rust_bin: Path | None, repetitions: int = 50) -> float:
    if engine == "python":
        source_manifest = scan_directory(source)  # untimed setup
        dest_manifest = Manifest(root=str(plan_dest))
        started = time.perf_counter()
        plan = py_build_plan(source_manifest, dest_manifest, mode, None)
        for _ in range(repetitions - 1):
            plan = py_build_plan(source_manifest, dest_manifest, mode, None)
        seconds = (time.perf_counter() - started) / repetitions
        actions = len(plan.actions)
    else:
        assert rust_bin is not None
        report = run_rust(rust_bin, "plan-pure", str(source), str(plan_dest),
                          mode.cli_name, str(repetitions))
        seconds, actions = report["seconds"], report["actions"]
    _check(actions == dataset["files"],
           f"{engine} plan-pure produced {actions} actions, expected "
           f"{dataset['files']}")
    return seconds


def phase_hash(engine: str, large_file: Path, repetitions: int,
               rust_bin: Path | None) -> tuple[float, list[float]]:
    if engine == "python":
        runs = []
        for _ in range(repetitions):
            started = time.perf_counter()
            py_hash_file(large_file)
            runs.append(time.perf_counter() - started)
        return min(runs), runs
    assert rust_bin is not None
    report = run_rust(rust_bin, "hash", str(large_file), str(repetitions))
    return report["seconds"], report["runs_seconds"]


def phase_sync(engine: str, source: Path, dest: Path, mode: SyncMode,
               chunk_bytes: int, rust_bin: Path | None) -> tuple[float, dict]:
    if engine == "python":
        started = time.perf_counter()
        result = sync_directories(source, dest, mode, chunk_size=chunk_bytes)
        seconds, counts, success = (time.perf_counter() - started,
                                    result.counts(), result.success)
    else:
        assert rust_bin is not None
        report = run_rust(rust_bin, "sync", str(source), str(dest),
                          str(chunk_bytes), mode.cli_name)
        seconds, counts, success = (report["seconds"], report["counts"],
                                    report["success"])
    _check(success, f"{engine} sync {source} -> {dest} not successful: {counts}")
    return seconds, counts


# --------------------------------------------------------------------------
# Reporting
# --------------------------------------------------------------------------

def _rate(numerator: float, seconds: float) -> float:
    return numerator / seconds if seconds > 0 else float("inf")


def print_table(title: str, rows: list[dict], show_chunk: bool = False) -> None:
    print(f"\n{title}")
    header = (f"{'engine':<8} {'phase':<18} {'seconds':>10} {'files':>8} "
              f"{'MiB':>10} {'MiB/s':>10} {'files/s':>10}")
    if show_chunk:
        header = (f"{'engine':<8} {'chunk':>9} {'seconds':>10} {'files':>8} "
                  f"{'MiB':>10} {'MiB/s':>10} {'files/s':>10}")
    print(header)
    print("-" * len(header))
    for row in rows:
        mib = row["bytes"] / MIB
        label = (f"{row['chunk_bytes'] // 1024} KiB" if show_chunk
                 else row["phase"])
        print(f"{row['engine']:<8} {label:<18}" if not show_chunk else
              f"{row['engine']:<8} {label:>9}", end="")
        mib_rate = (f"{_rate(mib, row['seconds']):>10.1f}"
                    if row["bytes"] else f"{'-':>10}")
        print(f" {row['seconds']:>10.3f} {row['files']:>8} {mib:>10.1f} "
              f"{mib_rate} "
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

def parse_chunk_sizes(text: str) -> list[int]:
    sizes = []
    for part in text.split(","):
        part = part.strip()
        if not part:
            continue
        lowered = part.lower()
        try:
            if lowered.endswith("kib"):
                sizes.append(int(lowered[:-3]) * 1024)
            elif lowered.endswith("mib"):
                sizes.append(int(lowered[:-3]) * MIB)
            else:
                sizes.append(int(part))
        except ValueError:
            raise BenchmarkError(
                f"cannot parse chunk size {part!r}; use bytes or e.g. "
                f"256KiB,1MiB,4MiB") from None
    if not sizes or any(size <= 0 for size in sizes):
        raise BenchmarkError("chunk sizes must be positive")
    return sizes


def run_benchmark(args: argparse.Namespace) -> dict:
    profile = dict(PROFILES[args.profile])
    for key in ("small_files", "large_files", "large_size_mib",
                "chunk_files", "chunk_file_mib"):
        override = getattr(args, key)
        if override is not None:
            profile[key] = override
    engines = (["python", "rust"] if args.engines == "both"
               else [args.engines])
    mode = SyncMode.from_cli(args.mode)
    chunk_sizes = parse_chunk_sizes(args.transfer_chunk_sizes)
    # Rough upper bound for the mixed dataset (small-file mean ~53 KiB).
    est_source = (profile["small_files"] * 64 * 1024
                  + profile["large_files"] * profile["large_size_mib"] * MIB)
    est_chunk = profile["chunk_files"] * profile["chunk_file_mib"] * MIB
    # Peak: source + one destination per engine; then source + chunk
    # source + one chunk destination (mixed destinations are deleted
    # before the chunk phase unless --keep).
    est_peak = int(max(est_source * (1 + len(engines)),
                       est_source + 2 * est_chunk) * 1.1)

    print(f"SyncFlow benchmark profile: {args.profile} "
          f"(seed={args.seed}, mode={mode.cli_name}, engines={engines})")
    print(f"  small files: {profile['small_files']} "
          f"(1 KiB-1 MiB, mean ~53 KiB, 100/dir)")
    print(f"  large files: {profile['large_files']} x "
          f"{profile['large_size_mib']} MiB")
    if not args.skip_chunk_comparison:
        print(f"  chunk dataset: {profile['chunk_files']} x "
              f"{profile['chunk_file_mib']} MiB; chunk sizes: "
              f"{', '.join(f'{s // 1024} KiB' for s in chunk_sizes)}; "
              f"reps: {args.chunk_reps}")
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
        "mode": mode.cli_name,
        "engines": engines,
        "workdir": str(workdir),
        "environment": {
            "platform": platform.platform(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
        },
        "phases": [],
        "chunk_comparison": [],
    }
    wall_started = time.perf_counter()
    try:
        free = check_free_space(workdir, est_peak, args.force)
        report["environment"]["free_bytes_at_start"] = free
        (workdir / ".syncflow-benchmark.json").write_text(
            json.dumps({"profile": profile, "seed": args.seed}, indent=2),
            encoding="utf-8")

        rust_bin: Path | None = None
        if "rust" in engines:
            if args.rust_bin:
                rust_bin = Path(args.rust_bin).expanduser().resolve()
                if not rust_bin.is_file():
                    raise BenchmarkError(f"--rust-bin not found: {rust_bin}")
                report["rust_build_seconds"] = None
            elif args.no_build_rust:
                rust_bin = rust_binary_path()
                if not rust_bin.is_file():
                    raise BenchmarkError(
                        f"--no-build-rust but no bench binary at {rust_bin}; "
                        f"build it with: cargo build --release --example "
                        f"bench (from crates/)")
                report["rust_build_seconds"] = None
            else:
                print("Building Rust bench example (release)...")
                rust_bin, build_seconds = build_rust_bench()
                report["rust_build_seconds"] = build_seconds
                print(f"  built in {build_seconds:.1f}s: {rust_bin}")

        source = workdir / "source"
        print("Generating dataset (deterministic SHAKE-256 content, "
              "fsynced)...")
        gen_started = time.perf_counter()
        dataset = generate_dataset(source, args.seed, profile["small_files"],
                                   profile["large_files"],
                                   profile["large_size_mib"])
        chunk_source = workdir / "chunk-source"
        chunk_dataset = None
        if not args.skip_chunk_comparison:
            chunk_dataset = generate_chunk_dataset(
                chunk_source, args.seed, profile["chunk_files"],
                profile["chunk_file_mib"])
        report["generation_seconds"] = time.perf_counter() - gen_started
        report["dataset"] = dataset
        report["chunk_dataset"] = chunk_dataset
        print(f"  source: {dataset['files']} files, "
              f"{dataset['bytes'] / MIB:.1f} MiB "
              f"(generated in {report['generation_seconds']:.1f}s)")

        phases: list[dict] = report["phases"]

        # Scan: interleave engines per repetition so cache state is shared
        # as evenly as possible; headline is the median.
        scan_runs: dict[str, list[float]] = {e: [] for e in engines}
        for _ in range(args.scan_reps):
            for engine in engines:
                scan_runs[engine].append(
                    phase_scan(engine, source, dataset, rust_bin))
        for engine in engines:
            phases.append({
                "engine": engine, "phase": "scan",
                "seconds": statistics.median(scan_runs[engine]),
                "runs_seconds": scan_runs[engine],
                "files": dataset["files"], "bytes": dataset["bytes"],
                "note": "walk + hash every file in source",
            })

        for engine in engines:
            plan_dest = workdir / f"plan-dest-{engine}"  # must not exist
            seconds, counts = phase_plan(engine, source, plan_dest, dataset,
                                         mode, rust_bin)
            phases.append({
                "engine": engine, "phase": "plan", "seconds": seconds,
                "files": dataset["files"], "bytes": dataset["bytes"],
                "counts": counts,
                "note": "plan_directories vs empty dest (scans both sides)",
            })
            seconds = phase_plan_pure(engine, source, plan_dest, dataset,
                                      mode, rust_bin)
            phases.append({
                "engine": engine, "phase": "plan-pure", "seconds": seconds,
                "files": dataset["files"], "bytes": 0,
                "note": "build_plan only, per call, pre-scanned manifests",
            })

        if profile["large_files"] > 0:
            large_file = source / "large" / "large-00.bin"
            for engine in engines:
                seconds, runs = phase_hash(engine, large_file,
                                           args.hash_reps, rust_bin)
                phases.append({
                    "engine": engine, "phase": "hash", "seconds": seconds,
                    "runs_seconds": runs, "files": 1,
                    "bytes": profile["large_size_mib"] * MIB,
                    "note": f"hash_file on one {profile['large_size_mib']} "
                            f"MiB file, best of {args.hash_reps}",
                })

        for engine in engines:
            dest = workdir / f"dest-{engine}"
            seconds, counts = phase_sync(engine, source, dest, mode,
                                         DEFAULT_CHUNK_BYTES, rust_bin)
            _check(counts.get("applied") == dataset["files"],
                   f"{engine} initial sync counts={counts}")
            dest_files, dest_bytes = count_tree(dest)
            _check((dest_files, dest_bytes)
                   == (dataset["files"], dataset["bytes"]),
                   f"{engine} destination holds {dest_files} files/"
                   f"{dest_bytes} bytes after initial sync")
            phases.append({
                "engine": engine, "phase": "initial-sync",
                "seconds": seconds, "files": dataset["files"],
                "bytes": dataset["bytes"], "counts": counts,
                "chunk_bytes": DEFAULT_CHUNK_BYTES,
                "note": "fresh destination; scan + copy + verify",
            })
            seconds, counts = phase_sync(engine, source, dest, mode,
                                         DEFAULT_CHUNK_BYTES, rust_bin)
            _check(counts.get("applied") == 0
                   and counts.get("unchanged") == dataset["files"],
                   f"{engine} no-change resync counts={counts}")
            phases.append({
                "engine": engine, "phase": "no-change-resync",
                "seconds": seconds, "files": dataset["files"],
                # Both sides are scanned and hashed; nothing transfers.
                "bytes": 2 * dataset["bytes"], "counts": counts,
                "chunk_bytes": DEFAULT_CHUNK_BYTES,
                "note": "bytes = 2x dataset (both sides re-hashed)",
            })
            if not args.keep:
                shutil.rmtree(dest, ignore_errors=True)

        if chunk_dataset is not None:
            for chunk_bytes in chunk_sizes:
                runs_by_engine: dict[str, list[float]] = {
                    e: [] for e in engines}
                counts_by_engine: dict[str, dict] = {}
                for rep in range(args.chunk_reps):
                    # Alternate engine order per repetition: whichever
                    # engine runs second inherits the first one's dirty
                    # page-cache writeback, which otherwise biases the
                    # comparison. Use --chunk-reps 2+ to balance it.
                    order = engines if rep % 2 == 0 else engines[::-1]
                    for engine in order:
                        dest = workdir / f"dest-chunk-{engine}"
                        shutil.rmtree(dest, ignore_errors=True)
                        seconds, counts = phase_sync(
                            engine, chunk_source, dest, mode, chunk_bytes,
                            rust_bin)
                        _check(counts.get("applied")
                               == chunk_dataset["files"],
                               f"{engine} chunk sync counts={counts}")
                        runs_by_engine[engine].append(seconds)
                        counts_by_engine[engine] = counts
                        if not args.keep:
                            shutil.rmtree(dest, ignore_errors=True)
                for engine in engines:
                    runs = runs_by_engine[engine]
                    report["chunk_comparison"].append({
                        "engine": engine, "phase": "chunk-sync",
                        "chunk_bytes": chunk_bytes,
                        "seconds": statistics.median(runs),
                        "runs_seconds": runs,
                        "files": chunk_dataset["files"],
                        "bytes": chunk_dataset["bytes"],
                        "counts": counts_by_engine[engine],
                        "note": "initial sync of large-files-only dataset, "
                                "fresh destination per run, engine order "
                                "alternated per repetition",
                    })
    finally:
        report["wall_seconds"] = time.perf_counter() - wall_started
        if not args.keep:
            cleanup_workdir(workdir, temp_owned)

    print_table("Phases (mixed dataset; resync MiB counts both sides "
                "re-hashed)", report["phases"])
    if report["chunk_comparison"]:
        print_table("Chunk-size comparison (large-files-only initial sync)",
                    report["chunk_comparison"], show_chunk=True)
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
        description="Benchmark the SyncFlow Python and Rust engines on a "
                    "deterministic synthetic library. See the module "
                    "docstring and docs/performance.md.")
    parser.add_argument("--profile", choices=sorted(PROFILES), default="dev",
                        help="dataset profile (default: dev)")
    parser.add_argument("--small-files", type=int,
                        help="override profile small-file count")
    parser.add_argument("--large-files", type=int,
                        help="override profile large-file count")
    parser.add_argument("--large-size-mib", type=int,
                        help="override profile large-file size (MiB each)")
    parser.add_argument("--chunk-files", type=int,
                        help="override chunk-dataset file count")
    parser.add_argument("--chunk-file-mib", type=int,
                        help="override chunk-dataset file size (MiB each)")
    parser.add_argument("--transfer-chunk-sizes", default="256KiB,1MiB,4MiB",
                        help="chunk sizes to compare (default: "
                             "256KiB,1MiB,4MiB)")
    parser.add_argument("--engines", choices=("both", "python", "rust"),
                        default="both", help="engines to measure")
    parser.add_argument("--mode", default="backup",
                        choices=("backup", "mirror", "two-way"),
                        help="sync mode (default: backup)")
    parser.add_argument("--seed", type=int, default=20261223,
                        help="dataset seed (default: 20261223)")
    parser.add_argument("--scan-reps", type=int, default=2,
                        help="scan repetitions, median reported")
    parser.add_argument("--hash-reps", type=int, default=3,
                        help="hash repetitions, best reported")
    parser.add_argument("--chunk-reps", type=int, default=1,
                        help="chunk-sync repetitions per size/engine, "
                             "median reported")
    parser.add_argument("--skip-chunk-comparison", action="store_true",
                        help="skip the chunk-size comparison phase")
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
    parser.add_argument("--rust-bin",
                        help="path to a prebuilt bench example binary "
                             "(skips the cargo build)")
    parser.add_argument("--no-build-rust", action="store_true",
                        help="use the existing release bench binary; do "
                             "not run cargo")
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
