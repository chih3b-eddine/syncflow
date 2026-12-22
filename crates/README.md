# Shared Rust engine

The Rust workspace for SyncFlow's shared synchronization engine (product
plan `docs/product-plan.md` §5.2, §17 Phase 2, §18). This is the logic
every endpoint shares — Android, macOS and the portable SSD library —
while the native apps own platform file access, permissions, discovery
and UI.

The engine reproduces the semantics of the tested Python reference
engine in `syncflow_engine/`; that package's tests are the behavioral
specification for this port. Where the two differ deliberately (hash
algorithm), it is called out below.

## Workspace layout

The workspace root is this directory (`crates/`):

```text
crates/
  Cargo.toml                  workspace (members = ["sync-engine"], resolver = "2")
  README.md                   this file
  sync-engine/
    Cargo.toml                crate `sync-engine`, lib name `sync_engine`, edition 2021
    src/
      lib.rs                  public API re-exports + crate docs
      error.rs                Error enum (Io / Json / Integrity / InvalidInput) + Result<T>
      model.rs                FileEntry, Manifest, SyncMode, PlanAction, SyncPlan, SyncResult
      hash.rs                 BLAKE3 file/bytes hashing
      scan.rs                 directory scan -> Manifest, OS-noise ignore rules
      plan.rs                 pure build_plan classification (backup / mirror / two-way)
      transfer.rs             staging .part + sidecar, resumable copy, verify, atomic rename
      sync.rs                 sync_directories / plan_directories, checkpoint, journal, history
      duplicates.rs           exact duplicate groups + name collisions
      library.rs              portable library init/recognize/status (plan §6)
      util.rs                 (private) timestamps, atomic JSON writes, UUIDv4 generation
    tests/
      sync_engine.rs          integration tests mirroring the Python test suite
    uniffi/
      syncflow.udl            UniFFI interface definition — contract only, not built (see below)
```

## Module map to the plan §18 crate list

Plan §18 sketches six crates. They are folded into modules of the single
`sync-engine` crate for now, so there are no empty placeholder crates;
a module can be promoted to a crate when it gains a second consumer or
a platform dependency.

| Plan §18 crate | Where it lives now | Status |
|---|---|---|
| `sync-engine/` | `src/plan.rs`, `src/sync.rs`, `src/model.rs`, `src/duplicates.rs` | Implemented: relationship evaluation, sync-mode semantics, conflict/duplicate model, transaction coordination (journal + checkpoint). |
| `storage/` | `src/library.rs`, `src/scan.rs`, endpoint handling in `src/sync.rs` | Implemented for local directories / portable library. Serialized-write/lease protocol for concurrent SSD access (plan §6.5) is **not** implemented yet — writes are serialized within one process only. |
| `manifests/` | `src/model.rs` (Manifest), checkpoint/journal/history in `src/sync.rs`, atomic writes in `src/util.rs` | Implemented: versioned JSON manifests/checkpoints, atomic portable-metadata writes. Crash-recovery *replay* of an `in_progress` journal is not implemented; the marker is written so recovery can be built on it. |
| `transfer/` | `src/transfer.rs`, `src/hash.rs` | Implemented: chunked resumable transfers, persisted sidecar checkpoints, BLAKE3 verification before atomic rename, cross-filesystem fallback. |
| `discovery/` | — | Not started: no Bonjour/mDNS, pairing or device identity code yet, so no module exists. |
| `protocol/` | — | Not started: no wire protocol for Wi-Fi/remote/USB adapters yet, so no module exists. Local directories are the only endpoint, exactly as in the Python prototype. |

## Behavior summary

- **Modes (plan §4), per relationship:** `backup` is send-only and source
  deletions never delete destination copies; `mirror` makes the
  destination reflect the source, with deletions moved to `trash/`;
  `two-way` flows both directions, propagates deletions to `trash/`, and
  treats both-changed-since-checkpoint and delete-vs-modify as conflicts
  that preserve both versions for manual resolution.
- **Manifest entries** are `{path, size, mtime, hash}` with relative
  POSIX paths. Scans ignore OS noise (`.DS_Store`, `._*`,
  `.Spotlight-V100`, `.Trashes`, `.fseventsd`), skip symlinks, and never
  index the metadata directories (`SyncFlow/`, `.syncflow/`) at a
  scanned root.
- **Transfers (plan §9)** stage into `.part` files with a JSON sidecar
  checkpoint, resume from the durable offset, verify the BLAKE3 hash,
  and only then atomically rename into place (copy-into-target-directory
  + rename across filesystems). A hash mismatch discards the partial
  file and leaves the destination untouched.
- **Nothing is silently discarded:** overwritten files are preserved
  under `versions/<stamp>/`, deletions under `trash/<stamp>/`, and
  conflict source versions are saved next to the destination file as
  `<stem>.syncflow-conflict-<stamp><suffix>`.
- **Checkpoint gating:** every run writes a journal (`in_progress` →
  `completed` / `completed_with_issues`) and a history record, including
  failed runs. The checkpoint manifest — keyed by a hash of
  `source|dest|mode` — advances only on a fully successful run (no
  failures, no unresolved conflicts), so a failed file is never marked
  synced and is simply re-planned next run.
- **Portable library (plan §6):** `init_library` creates/recognizes
  `SyncFlow/library.json` with a stable UUID, `data/{Photos,Videos,
  Documents,Music,Other}` and `manifests/ history/ versions/ trash/
  staging/ journal/`. Init is idempotent and never overwrites an
  existing identity. Sync state for a library destination lives in
  `SyncFlow/`; for a plain directory it lives in `.syncflow/`.

## Build and test

```sh
cd crates
cargo build
cargo test
cargo fmt --check
cargo clippy --all-targets -- -D warnings
```

Dependencies are deliberately limited to exactly three crates, pinned by
major version: `blake3 = "1"`, `serde = { version = "1", features =
["derive"] }`, `serde_json = "1"`. Everything else — timestamps,
UUIDv4 generation, temp directories in tests — is `std`-only.

## Verification status

This workspace was authored in an environment **without `cargo`/`rustc`**,
so it had not been compiled by its author at the time of writing.
Verification is by the parent agent installing cargo locally and by
GitHub Actions CI running `cargo fmt`, `cargo clippy` and `cargo test`
(plan §18 CI/CD). The code is written conservatively (owned data, no
clever generics/lifetimes, no `unwrap`/`expect` in library code paths)
to minimize first-compile surprises, but treat "tests pass" as
unconfirmed until CI says so. Formatting follows rustfmt conventions by
hand; the first `cargo fmt` run may still reflow a few long lines.

## UniFFI status

**Not wired into the build — contract only.** `sync-engine/uniffi/
syncflow.udl` defines the intended Kotlin (Android) / Swift (macOS)
surface: dictionaries and enums mirroring `src/model.rs`, a `SyncError`
error enum, and a stateless `SyncEngine` interface
(`plan_directories`, `sync_directories`, `scan_directory`,
`init_library`, `recognize_library`, `library_status`,
`find_exact_duplicates`, `find_name_collisions`, `hash_file`,
`parse_sync_mode`).

`uniffi` is intentionally **not** a dependency yet and there is no
`build.rs`, so the build stays green with the three-crate dependency
surface while the binding approach is validated with a prototype
(plan §5.2). To wire it up later:

1. Add `uniffi` (and `uniffi` build dependency) at a pinned version,
   add a `build.rs` calling `uniffi::generate_scaffolding("uniffi/syncflow.udl")`,
   and `uniffi::include_scaffolding!("syncflow")` in `lib.rs`.
2. Write the adapter layer the UDL implies: `string` paths ↔
   `Path`/`PathBuf`, `SyncError` ↔ `sync_engine::Error`, dictionary
   types ↔ model types (including deriving `SyncResult.success`).
3. Build the crate as a static/shared library per platform target and
   generate bindings with `uniffi-bindgen` (`--language kotlin` /
   `--language swift`) against the UDL (exact flags depend on the
   pinned UniFFI version — check its docs at wiring time rather than
   trusting this sketch).
4. Add generated-binding smoke tests on Android/macOS before treating
   the surface as stable.

Progress callbacks, pause/cancel and connection adapters are future
interface additions, deliberately absent from the current contract.

## Design decisions

- **BLAKE3** for content hashing, as named in plan §9/§18. Manifests
  record `hash_algorithm: "blake3"` and `schema_version: 1`.
- **Serde JSON manifests**, same shape as the Python prototype
  (`schema_version`, `hash_algorithm`, `root`, `scanned_at`, `entries`
  keyed by relative POSIX path; entries `{path, size, mtime, hash}`),
  written atomically (tmp file + fsync + rename, plan §6.4). Journal,
  history, checkpoint and sidecar JSON likewise mirror the Python
  field names, with one addition: checkpoints also record
  `hash_algorithm`.
- **Migration note (Python → Rust):** the Python prototype hashes with
  BLAKE2b-256 (`hash_algorithm: "blake2b-256"`) because BLAKE3 is not in
  the Python standard library, and its checkpoint/staging keys are
  BLAKE2b-derived. The Rust engine therefore does **not** recognize
  Python checkpoints or resume Python staging files. This fails safe:
  backup/mirror re-derive everything from a fresh scan and hash
  comparison; a stale `.part` whose sidecar hash does not match is
  truncated and restarted; two-way without a checkpoint treats
  differing same-path files as conflicts (preserving both) rather than
  overwriting, though a deletion made under Python may be re-added as a
  new file on the first Rust two-way run. Recommended migration is a
  fresh checkpoint: run backup/mirror once, or resolve first-run
  two-way conflicts manually. Hashes are never compared across
  algorithms silently — check `hash_algorithm` before trusting a
  manifest from another implementation.
- **UUIDv4 generation** is hand-rolled from std-only entropy
  (`SystemTime` nanoseconds + pid + atomic counter, BLAKE3-hashed,
  version/variant bits set) to avoid a `uuid` dependency. It mints
  identifiers (library IDs, transaction IDs) only; it is not a
  cryptographic random source and must never produce keys or tokens
  (device secrets belong in Android Keystore / macOS Keychain, plan §14).
- **Timestamps** are hand-rolled UTC ISO-8601 (`2026-12-22T04:30:00+00:00`)
  and filesystem slugs (`20261222T043000Z`), matching the Python
  reference shapes, to avoid a date/time dependency.
- **mtime preservation** after a verified transfer is best-effort
  (`File::set_modified`): content identity is the hash, so a filesystem
  that refuses timestamps (e.g. some exFAT setups) must not fail an
  otherwise verified sync.
- **Symlinks** are skipped by scans and never followed, same as the
  Python prototype; symlink sync semantics need an explicit decision
  before they can be supported safely. Non-UTF-8 file names are a
  visible scan error rather than a silently skipped file, since
  manifest paths are strings.
- **Chunk size** defaults to 1 MiB with an fsync + sidecar checkpoint
  per chunk, as in the prototype; benchmark against a realistic test
  library before finalizing (plan §16).

## Not yet implemented (honest list)

Discovery/pairing, USB/Wi-Fi/remote connection adapters and wire
protocol, encryption at rest, concurrent-access lease/locking for the
SSD (plan §6.5), journal recovery replay, transfer queue with
pause/cancel, version/trash retention quotas, rename/move detection,
and the native Android/macOS apps. Decisions still to validate are
listed in plan §19 (SSD filesystem, encryption model, concurrent
access, remote networking, Android permissions, background backup).
