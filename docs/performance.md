# Performance benchmark

> **Pre-migration history below.** The recorded results in this
> document compare the former Python reference engine against the Rust
> engine and predate [ADR 0003](adr/0003-rust-source-of-truth.md)
> (Rust is now the single source of truth; the Python engine is
> deleted and the Python CLI is a thin UniFFI wrapper). The current
> `scripts/benchmark.py` measures **the Rust engine only**, through
> the same UniFFI Python bindings the CLI uses. The historical
> Python-vs-Rust numbers are kept because the structural findings
> (per-chunk/per-file fsync cost dominates initial sync; resync
> re-hashes everything) still describe the one remaining engine —
> read the Rust column as the baseline, not as a comparison.

Repeatable benchmark for the Rust engine (`crates/sync-engine`), plus
the first recorded (pre-migration) results. This is the measurement harness for the product plan's §16
performance targets and its rule that chunk size, hashing strategy and
scan strategy must be benchmarked, not assumed. It measures the local
directory-to-directory engine only: no USB, Wi-Fi, phone or portable-SSD
hardware is involved yet, so these numbers are a baseline for engine
overhead, not a prediction of device-to-SSD throughput.

**Headline finding (historical run):** on the filesystem measured here, initial sync is
not bound by hashing or copying. It is bound by the per-chunk durability
work in the transfer layer — every chunk is fsynced and followed by an
atomic sidecar-checkpoint rewrite (tmp file + fsync + rename + directory
fsync), and every file additionally gets an initial sidecar write before
its first chunk. That fixed cost (~40 ms per chunk/file on this VM's
overlay filesystem) is ~95% of initial-sync time, makes 256 KiB chunks
~3.5× slower than 1 MiB for large files, and makes small-file sync cost
~90 ms/file regardless of chunk size. The Rust engine hashes ~6.5×
faster than Python (BLAKE3 vs BLAKE2b) and scans ~5.7× faster, but
initial sync is only ~1.1× faster because both engines pay the same
per-chunk/per-file fsync cost. Details and caveats below — the absolute
sync numbers are filesystem-specific and must be re-measured on a real
SSD (and exFAT) before they drive product decisions.

## How to run

```sh
# Dev profile (default): 10,000 small files + 4 × 256 MiB, Rust engine.
python3 scripts/benchmark.py --workdir /path/on/the/disk/you/want/to/measure

# Tiny smoke profile (seconds on a fast filesystem):
python3 scripts/benchmark.py --profile smoke

# Full profile: 50,000 small files + 8 × 1 GiB (plan §16 test library).
# Expect tens of minutes and ~18 GiB peak disk use; run it on real
# hardware, not a shared VM.
python3 scripts/benchmark.py --profile full --workdir /mnt/ssd/bench

# Machine-readable report as well as the printed table:
python3 scripts/benchmark.py --output-json results.json
```

Notes:

- The script builds + stages a **release** cdylib first (via
  `scripts/build-python-cli.py`) and measures the engine through the
  UniFFI Python bindings, exactly as the CLI drives it. `cargo` must
  be on `PATH`. `--no-build` skips the build and uses the native
  library as found — only safe if that is already a release build.
  Never benchmark a debug build.
- `--workdir` chooses where generated data lives. The default is a fresh
  temporary directory, which on many systems is tmpfs (RAM) — fsync is
  nearly free there, so sync numbers will look unrealistically good (see
  the tmpfs comparison below). Point `--workdir` at the disk you actually
  want to measure.
- Safety: the script refuses a work directory inside the repository tree
  (even with `--force`), refuses a non-empty work directory unless
  `--force` is given (and then only removes its own known
  subdirectories, refusing if anything else is present), and refuses when
  free space looks insufficient for the profile unless `--force` is
  given. Generated data is deleted at the end unless `--keep` is passed,
  and is never committed.
- Every phase verifies its result (scan file/byte totals, plan counts,
  destination tree after initial sync, zero applied actions on the
  no-change resync) and the run fails loudly on a mismatch, so a fast
  but wrong run cannot be recorded by accident.
- `--dry-run` prints the profile and runs the safety checks without
  generating anything. `python3 scripts/benchmark.py --help` lists all
  overrides (`--small-files`, `--large-size-mib`, `--seed`, reps, …).

## Methodology

**Dataset.** Deterministic synthetic library, identical across
runs/machines for a given seed (default `20261223`):

| Profile | Small files | Large files |
|---|---|---|
| `smoke` | 200 | 1 × 16 MiB |
| `dev` (default) | 10,000 | 4 × 256 MiB |
| `full` | 50,000 | 8 × 1 GiB |

(The chunk-comparison dataset column of the pre-migration benchmark is
gone with that phase — see below.)

Small-file sizes are drawn from the seed: 70% in 1–16 KiB, 25% in
16–128 KiB, 5% in 128 KiB–1 MiB (mean ~53 KiB), spread 100 per
directory. Content is SHAKE-256 output keyed by seed and file index:
deterministic, unique per file, and incompressible, so filesystem
compression or deduplication cannot flatter the numbers. Files are real,
fully written and fsynced — never sparse (sparse files would mostly
measure hashing/copying zeros).

**Phases** (backup mode), as the current Rust-only script runs them:

- `scan` — index the source into a manifest. Scanning walks the tree and
  hashes every file; there is no mtime/size shortcut today. Repeated
  (`--scan-reps`, default 2), median reported.
- `plan` — `plan_directories` against a non-existent destination
  (includes scanning both sides).
- `hash` — `hash_file` (BLAKE3) on one large file, best of
  `--hash-reps` (default 3), single-threaded as implemented.
- `initial-sync` — first sync into a fresh destination at the engine's
  default 1 MiB chunk size (scan + chunked copy with per-chunk
  fsync/sidecar + hash verification + journal/history/checkpoint).
- `no-change-resync` — sync again with nothing changed. Nothing
  transfers, but both sides are re-scanned and re-hashed, so the MiB
  column counts 2× the dataset.

Two pre-migration phases are gone because the UniFFI bindings do not
expose them: `plan-pure` (pure `build_plan` on pre-scanned manifests)
and the transfer chunk-size comparison (chunk size is an
engine-internal default, not a bindings parameter). Their historical
results below still stand as recorded; re-measuring them means growing
the UniFFI surface or reviving a native bench driver.

The engine runs in-process through the bindings, so timings exclude
process start-up; they include the (negligible) UniFFI call overhead
the CLI also pays.

## Recorded run (2026-12-23, pre-migration: Python vs Rust)

The `dev` profile was scaled down for this machine (see "Why not the
full dev profile here" below). Exact command (the old two-engine script, hence `--chunk-*` flags that
no longer exist), run three times; the table
is the third run (load average 1.1 at start, `--chunk-reps 2`), and the
spread across all three runs is reported under Caveats:

```sh
python3 scripts/benchmark.py --profile dev \
  --small-files 500 --large-files 2 --large-size-mib 128 \
  --chunk-files 1 --chunk-file-mib 128 --chunk-reps 2 \
  --workdir ~/workspace/bench-recorded \
  --output-json bench-recorded-results.json
```

Dataset: 502 files, 280.2 MiB (500 small ≈ 24 MiB + 2 × 128 MiB).
Generation took 19.8 s (fsyncing 502 files); total wall time 249 s
including all phases for both engines and the chunk comparison.

Machine: shared Linux VM, AMD EPYC 9D25, 4 vCPUs, 7.8 GiB RAM, kernel
7.0.0-58, Python 3.12.3, rustc 1.100.1 (release build). Work directory on
the VM's home volume: overlay filesystem over btrfs
(`compress-force=zstd:3`, `ssd`, `noatime`) — not a directly attached
SSD, and source and destination share the same volume. The dataset fits
in page cache and is scanned repeatedly before syncing, so reads are
warm-cache; writes go through the overlay/btrfs stack with fsync.

### Phases (mixed dataset, 502 files / 280.2 MiB)

| Engine | Phase | Seconds | MiB/s | Files/s |
|---|---|---:|---:|---:|
| Python | scan | 0.646 | 434 | 777 |
| Rust | scan | 0.114 | 2,466 | 4,419 |
| Python | plan | 0.623 | 450 | 806 |
| Rust | plan | 0.116 | 2,412 | 4,322 |
| Python | plan-pure | 0.0007 | – | 684,390 |
| Rust | plan-pure | 0.0003 | – | 1,993,025 |
| Python | hash (128 MiB, best of 3) | 0.259 | 494 | – |
| Rust | hash (128 MiB, best of 3) | 0.040 | 3,190 | – |
| Python | initial-sync (1 MiB chunks) | 47.9 | 5.9 | 10.5 |
| Rust | initial-sync (1 MiB chunks) | 42.6 | 6.6 | 11.8 |
| Python | no-change-resync | 1.381 | 406¹ | 364 |
| Rust | no-change-resync | 0.360 | 1,556¹ | 1,394 |

¹ Resync MiB/s counts both sides re-hashed (560.4 MiB) with zero bytes
transferred.

### Chunk-size comparison (1 × 128 MiB initial sync, median of 2)

| Engine | 256 KiB | 1 MiB | 4 MiB |
|---|---:|---:|---:|
| Python | 21.7 s (5.9 MiB/s) | 6.2 s (20.6 MiB/s) | 4.7 s (27.2 MiB/s) |
| Rust | 21.4 s (6.0 MiB/s) | 6.6 s (19.5 MiB/s) | 5.6 s (22.9 MiB/s) |

### Why not the full dev profile here

At the measured ~90 ms/file initial-sync cost on this filesystem, the
default dev profile (10,004 files) would take roughly
`11,024 chunks + 10,004 initial sidecars ≈ 21,000` fixed durability
operations ≈ 12–16 minutes of initial sync **per engine**, plus ~7
minutes just fsyncing generated files — far beyond a 10-minute budget,
and the extra time would only re-measure the same per-operation fsync
latency. The scaled profile keeps the same file-size mix and phase
structure, so per-file/per-chunk rates extrapolate linearly (formula
below). On a filesystem with cheap fsync the full dev profile is the
right default; that is what it is for.

## Interpretation

**Where the time goes.** Planning is free: `plan-pure` classifies 502
paths in 0.3–0.7 ms, extrapolating to ~25 ms (Rust) / ~73 ms (Python)
at 50,000 files. `plan` costs the same as `scan` because planning *is*
scanning — both sides are walked and fully hashed. Hashing is fast and
Rust/BLAKE3 is ~6.5× Python/BLAKE2b (3,190 vs 494 MiB/s warm-cache,
single-threaded); scan rates track hash rates closely (2,466 vs
434 MiB/s), so scan is hash-bound, not walk-bound, at this file mix.

Initial sync is a different regime entirely: 42–48 s for 280 MiB
(~6 MiB/s) while the same engines scan that dataset in 0.1–0.6 s. The
dataset needs 756 chunks at 1 MiB (500 small files = 1 chunk each, plus
256 large-file chunks) and 502 initial sidecar writes. At the
~40 ms/chunk fixed cost measured in the chunk comparison (512 chunks →
21.5 s; 128 chunks → 6.4 s), those ~1,260 durability operations account
for essentially the whole 42–48 s. Copying and verification hashing are
rounding errors by comparison. Python and Rust land within ~12% of each
other because the bottleneck is identical filesystem work, not engine
CPU.

A direct control experiment confirms the cause: the identical `smoke`
dataset (201 files, 25.5 MiB, Python engine) initial-syncs in **0.256 s
on tmpfs** (99.5 MiB/s, chunk size makes no difference: 192/197/201
MiB/s at 256 KiB/1 MiB/4 MiB) versus **14.3 s on this VM's overlay/btrfs
volume** (1.8 MiB/s). Same code, same data — a 55× difference from
fsync cost alone. A micro-probe on the overlay volume measured
~18 ms for create+write+fsync of a small file and ~58 ms for one atomic
JSON sidecar write (tmp + fsync + rename + directory fsync), versus
~3 ms for fsyncing an already-written file.

**Chunk-size conclusion.** 256 KiB is clearly too small under the
current per-chunk durability policy: ~3.5× slower than 1 MiB for large
files in both engines, purely from paying the fixed cost 4× as often.
4 MiB beats 1 MiB by a smaller, noisier margin here (1.2–1.3× in the
recorded run; up to 2.8× in an earlier run) because scan + verification
hashing + actual data write form a floor that chunk size cannot remove.
Recommendation: **keep the 1 MiB default; do not go below it.** Revisit
4 MiB (or size-adaptive chunking, e.g. 4 MiB only for very large files)
only after the per-chunk cost itself is reduced and on real SSD/exFAT
hardware, weighing resume granularity — a larger chunk means up to a
chunk of re-transfer after an interruption — and buffer memory on
phones. Note chunk size does nothing for small files (one chunk each);
small-file sync is per-file-cost-bound, not chunk-bound.

**No-change resync** costs a full re-hash of both sides (Python 1.38 s
≈ 2 × scan; Rust 0.36 s), because scanning has no mtime/size shortcut
and the checkpoint is not used to skip hashing unchanged files. At
50,000 files / multi-GB this is the everyday "nothing changed" cost on
every reconnect, and on a phone hashing from a USB SSD it will be
bounded by the slower of hash rate and device read rate. This is the
largest user-visible inefficiency after per-chunk fsync, and plan §9
already anticipates the fix ("avoid unnecessary full-file rehashing when
reliable cached metadata can be used, but revalidate when needed").

**Extrapolation.** On a given filesystem, initial sync is well modelled
by `time ≈ (files + chunks) × fixed_cost + bytes / copy_rate`, with
`fixed_cost ≈ 35–45 ms` and the second term negligible on this VM.
That gives, for this VM only: dev profile ≈ 12–16 min/engine, full
profile (50,008 files, ~108,000 fixed operations) ≈ 65–80 min/engine.
These are statements about this overlay filesystem's fsync latency, not
about the engines or about a real SSD, where `fixed_cost` should be
orders of magnitude smaller — measure it there with the same script.

## Recommendations (not implemented here)

1. **Reduce per-chunk durability cost** in the transfer layer: e.g.
   fsync data per chunk but update the sidecar every N chunks or on a
   time interval (resume then re-validates/truncates to the last
   checkpointed offset), or make the sidecar an append-only journal.
   This trades a bounded amount of re-transfer after a crash for a
   large throughput gain, and helps every chunk size. Similarly, the
   initial sidecar write before chunk 1 of every file is pure overhead
   for small files.
2. **Incremental scan**: use checkpoint/manifest metadata (size + mtime,
   with a hash-revalidation policy) to avoid re-hashing unchanged files
   on resync. Biggest win for the common no-change reconnect.
3. **Keep 1 MiB chunks** (above); re-benchmark 4 MiB after (1) and on
   target hardware/filesystems (portable SSD, exFAT — fsync semantics
   and costs differ from btrfs/overlay and from APFS/ext4).
4. **Parallelism where the safety rules allow it**: writes are
   deliberately serialized (plan §3.4), but scan/hash are read-only and
   could use multiple cores (e.g. parallel walk, BLAKE3's parallel
   hashing) — worthwhile once fsync no longer dominates, and for cold
   scans of large libraries.
5. **Re-run `full` on real hardware** (S25 + portable SSD over USB,
   Mac + SSD, local Wi-Fi) per plan §16 before setting acceptance
   targets; this VM baseline cannot substitute for that.

## Caveats

- **Shared VM, noisy neighbours.** The three identical recorded-profile
  runs show the spread: initial-sync Python 118.1 / 47.7 / 47.9 s and
  Rust 62.6 / 44.2 / 42.6 s; hash throughput Python 118 / 500 / 494
  MiB/s and Rust 700 / 3,178 / 3,190 MiB/s (first run started at load
  average 5.7 on 4 vCPUs, the others at ~1.1–1.6). CPU-bound phases
  (hash/scan) move with load; fsync-bound phases (initial sync, chunk
  comparison) are comparatively stable. Treat single-run CPU numbers as
  ±several× under load and prefer the quieter runs.
- **Filesystem, not SSD.** Overlay-over-btrfs with forced zstd
  compression on a shared VM is not a portable SSD, not exFAT, and not
  phone flash. Absolute sync rates (~6 MiB/s) say almost nothing about
  target hardware; the *structure* (per-chunk/per-file fixed cost
  dominates; 256 KiB ≪ 1 MiB; resync re-hashes everything) is the
  portable result. Incompressible content means btrfs compression could
  not help, but it still spends CPU trying.
- **Warm page cache, same volume.** Source and destination are on one
  volume and the dataset (280 MiB) fits in RAM, so reads are cache hits
  and "copy" never crosses a device boundary. Cold-cache and
  cross-device (USB/Wi-Fi) numbers will be worse for scan/hash and
  different for sync.
- **Ordering (pre-migration run).** Scan repetitions interleaved engines and chunk
  repetitions alternate engine order, but initial-sync always runs
  Python first, so Rust inherits Python's writeback debt (and a warmer
  source cache). The ~12% Python/Rust initial-sync gap is within this
  bias plus run-to-run spread; do not read it as an engine ranking.
- **Single-threaded, backup mode, one dataset shape.** The engine is
  single-threaded as implemented; mirror/two-way planning cost is the
  same order as backup. Real libraries (deeper trees, many empty/small
  files, already-compressed media) will shift the mix — use the
  profile overrides to model them.
- **Generation is not free.** Creating the dataset fsyncs every file
  (19.8 s for 502 files here) and is reported separately from phase
  timings; it is included in total wall time.
