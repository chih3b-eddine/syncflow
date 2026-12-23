# Shared Rust engine

The Rust workspace for SyncFlow's shared synchronization engine (product
plan `docs/product-plan.md` §5.2, §17 Phase 2, §18). This is the logic
every endpoint shares — Android, macOS and the portable SSD library —
while the native apps own platform file access, permissions and UI.

This engine is the single source of truth for sync semantics
(`docs/adr/0003-rust-source-of-truth.md`): it originally reproduced
the Python reference engine, which has since been deleted — the
Python package (`syncflow_engine/`) is now a thin CLI wrapper over
this crate's UniFFI Python bindings, and this crate's tests are the
behavioral specification. Python-era state compatibility (hash
algorithm, checkpoints, pairing) is analysed in ADR 0003.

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
      control.rs              SyncProgress snapshots + CancellationToken (progress/cancel)
      lease.rs                destination lease: lease.json + heartbeat, expiry takeover
      recovery.rs             crash-recovery replay of in_progress journals + staging
      duplicates.rs           exact duplicate groups + name collisions
      library.rs              portable library init/recognize/status (plan §6)
      network.rs              peer sync: UDP discovery, pairing/device registry,
                              authenticated TCP protocol (plan §8, Scenario D)
      ffi.rs                  UniFFI adapter: SyncEngine facade for Swift/Kotlin/Python (see below)
      util.rs                 (private) timestamps, atomic JSON writes, UUIDv4 generation
      bin/uniffi-bindgen.rs   binding generator (only with --features bindgen)
    tests/
      sync_engine.rs          integration tests mirroring the Python test suite
      network.rs              peer sync over localhost (mirrors tests/test_network.py)
      ffi.rs                  smoke tests for the UniFFI surface
      progress_recovery_lease.rs  progress/cancel, recovery and lease integration tests
    bindings/                 generated Swift + Kotlin + Python bindings (checked in)
    uniffi.toml               Kotlin package / Swift module names
  generate-bindings.sh        regenerate bindings/ from the compiled library
```

## Module map to the plan §18 crate list

Plan §18 sketches six crates. They are folded into modules of the single
`sync-engine` crate for now, so there are no empty placeholder crates;
a module can be promoted to a crate when it gains a second consumer or
a platform dependency.

| Plan §18 crate | Where it lives now | Status |
|---|---|---|
| `sync-engine/` | `src/plan.rs`, `src/sync.rs`, `src/model.rs`, `src/duplicates.rs` | Implemented: relationship evaluation, sync-mode semantics, conflict/duplicate model, transaction coordination (journal + checkpoint). |
| `storage/` | `src/library.rs`, `src/scan.rs`, endpoint handling in `src/sync.rs` | Implemented for local directories / portable library. Destination lease for concurrent SSD access (plan §6.5) implemented in `src/lease.rs` (exclusive-create `lease.json` + heartbeat/expiry takeover; cooperative, wall-clock based — see `docs/architecture.md`). |
| `manifests/` | `src/model.rs` (Manifest), checkpoint/journal/history in `src/sync.rs`, atomic writes in `src/util.rs` | Implemented: versioned JSON manifests/checkpoints, atomic portable-metadata writes. Crash-recovery replay of an `in_progress` journal implemented in `src/recovery.rs`: at sync start (under the lease) and via `recover_destination`; checkpoint untouched, staging validated/truncated to the durable offset. |
| `transfer/` | `src/transfer.rs`, `src/hash.rs` | Implemented: chunked resumable transfers, persisted sidecar checkpoints, BLAKE3 verification before atomic rename, cross-filesystem fallback. |
| `discovery/` | `src/network.rs` (discovery + pairing sections) | Implemented: UDP broadcast discovery (never authentication), short-code pairing, device registry with salted-hash tokens. No Bonjour/mDNS yet. |
| `protocol/` | `src/network.rs` (framing/server/client sections) | Implemented for Wi-Fi/LAN TCP: manifest exchange, shared planning, chunked resumable hash-verified transfer both directions, server-held checkpoint/journal/history. TLS deferred (see below); remote/USB adapters not started. |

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
- **Lease, recovery, progress/cancel:** one writer per destination via
  a lease file + heartbeat in the metadata root (refused with
  `LeaseHeld` while live, taken over after expiry, released on
  completion/cancel/error). An `in_progress` journal from a crashed
  run is recovered at sync start or via `recover_destination`.
  `sync_directories_with_control` reports progress (files/bytes/current
  path) and cancels cooperatively between files and transfer chunks; a
  cancelled run is journaled as cancelled, does not advance the
  checkpoint, and leaves partial transfers resumable.
- **Peer sync (plan §8, Scenario D):** UDP broadcast discovery (a hint,
  never authentication), short-code pairing that registers the device
  and returns a token exactly once (server stores only a salted hash),
  then authenticated TCP sync running the same planning and
  checkpoint/journal/history rules as local sync, with the server
  holding the checkpoint. Transfers are chunked (256 KiB), resumable
  from staging offsets in both directions, and hash-verified before
  rename; conflicts preserve both versions on the server. The wire
  framing/message shapes are unchanged from the Python reference, but
  there is no Python peer any more: a server rejects a foreign-
  `hash_algorithm` manifest (e.g. Python-era `blake2b-256`; this engine
  hashes with BLAKE3) with a clear protocol error before writing any
  state, and Python-era pairing tokens are not accepted — peers
  re-pair (ADR 0003). **TLS is
  deferred:** `std` has no TLS and the rustls + certificate
  generation/pinning design is still open (ADR 0002), so requesting
  TLS fails with a clear `TlsUnsupported` error instead of silently
  falling back to plaintext. Until it lands, peer sync is unencrypted
  (pairing code, token, file contents) and belongs on a trusted LAN or
  inside a private network (Tailscale/WireGuard).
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

Dependencies are deliberately small: `blake3 = "1"`, `serde = { version =
"1", features = ["derive"] }`, `serde_json = "1"`, and `uniffi = "0.33"`
for the Swift/Kotlin/Python bindings (pinned by minor version: generated
bindings and the compiled-in runtime must match). The bindgen CLI sits
behind the opt-in `bindgen` feature so app builds do not pull in its
dependency tree. Everything else — timestamps, UUIDv4 generation, temp
directories in tests — is `std`-only.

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

**Wired up (2026-12-23), proc-macro mode.** `src/ffi.rs` is the adapter
layer exposing a stateless `SyncEngine` facade to Swift (macOS),
Kotlin (Android) and Python (the CLI): `plan_directories`, `sync_directories`,
`sync_directories_with_progress` (a `SyncProgressListener` callback
interface plus a `SyncCancelHandle` object), `recover_destination`,
`scan_directory`, `init_library`, `recognize_library`, `library_status`,
`find_exact_duplicates`, `find_name_collisions`, `hash_file`,
`parse_sync_mode`, with records/enums mirroring `src/model.rs` and a
`SyncError` error enum preserving the engine's error kinds. Peer sync
is exposed in a delimited appended section of `ffi.rs`:
`generate_pairing_code`, `discover_peers`, `pair_with_peer`,
`sync_with_peer`, plus `start_peer_server` / `start_discovery_responder`
returning handle objects with an idempotent `stop()`, and a separate
`PeerSyncError` enum (authentication/pairing/protocol/TLS kinds).
`use_tls: true` currently returns `TlsUnsupported` (see above);
progress callbacks are not exposed yet.
This replaces the earlier UDL contract (`uniffi/syncflow.udl`, retired):
proc-macros keep the interface definition in the Rust source so it
cannot drift from the implementation. The exposed names and shapes are
the ones the UDL defined; `SyncResult.success` is derived in Rust so
callers do not reimplement the checkpoint gate.

The crate builds as `lib` + `cdylib` + `staticlib`. Generated bindings
are checked in under `sync-engine/bindings/` (Swift:
`SyncFlowEngine.swift` + FFI header/modulemap; Kotlin:
`com/syncflow/engine/syncflow.kt`; Python: `python/syncflow.py`,
consumed by the Python CLI — staged into the package by
`scripts/build-python-cli.py`, bundled by
`scripts/package-release.py`). Regenerate after changing
`src/ffi.rs` or the `uniffi` version:

```sh
sh crates/generate-bindings.sh
```

Verification: `tests/ffi.rs` smoke-tests the adapter in-process, CI
regenerates all three binding sets, and the FFI boundary itself was exercised
end-to-end through generated Python bindings against the compiled
cdylib (plan/sync/manifest/library/error mapping). What is **not** done:
neither native app consumes the bindings yet (the Python CLI does) —
the macOS app still uses
its Swift `LocalSyncEngine` behind the `SyncEngine` protocol, and
packaging the Rust library per platform target (XCFramework for macOS,
`.so` + JNA for Android) is still to do. Paths cross as strings, so
Android Storage Access Framework URIs need an endpoint adapter before
the Android client can drive this engine over SAF folders.

Progress callbacks, pause/resume and cooperative cancel are part of
the contract (see above); connection adapters beyond the peer-sync
surface are future interface additions.

## Design decisions

- **BLAKE3** for content hashing, as named in plan §9/§18. Manifests
  record `hash_algorithm: "blake3"` and `schema_version: 1`.
- **Serde JSON manifests**, same shape as the former Python prototype
  (`schema_version`, `hash_algorithm`, `root`, `scanned_at`, `entries`
  keyed by relative POSIX path; entries `{path, size, mtime, hash}`),
  written atomically (tmp file + fsync + rename, plan §6.4). Journal,
  history, checkpoint and sidecar JSON likewise mirror the Python
  field names, with one addition: checkpoints also record
  `hash_algorithm`.
- **Migration note (Python → Rust, historical):** the Python prototype hashed with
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
- **Pairing tokens** are 32 bytes from the OS CSPRNG (`/dev/urandom`
  on Unix; no `getrandom` dependency), stored server-side only as a
  salted BLAKE3 key-derivation hash (domain-separated context string).
  Python used salted SHA-256, so Python-era `devices.json` registries
  load but their tokens no longer verify — peers re-pair (ADR 0003).
  Pairing codes are 6 digits from the same CSPRNG, compared
  formatting-insensitively in constant time.
- **UUIDv4 generation** is hand-rolled from std-only entropy
  (`SystemTime` nanoseconds + pid + atomic counter, BLAKE3-hashed,
  version/variant bits set) to avoid a `uuid` dependency. It mints
  identifiers (library IDs, transaction IDs) only; it is not a
  cryptographic random source and must never produce keys or tokens
  (device secrets belong in Android Keystore / macOS Keychain, plan §14).
- **Timestamps** are hand-rolled UTC ISO-8601 (`2026-12-22T04:30:00+00:00`)
  and filesystem slugs (`20261222T043000Z`), matching the former
  Python reference shapes, to avoid a date/time dependency.
- **mtime preservation** after a verified transfer is best-effort
  (`File::set_modified`): content identity is the hash, so a filesystem
  that refuses timestamps (e.g. some exFAT setups) must not fail an
  otherwise verified sync.
- **Symlinks** are skipped by scans and never followed, same as the
  former Python prototype; symlink sync semantics need an explicit decision
  before they can be supported safely. Non-UTF-8 file names are a
  visible scan error rather than a silently skipped file, since
  manifest paths are strings.
- **Chunk size** defaults to 1 MiB with an fsync + sidecar checkpoint
  per chunk, as in the former prototype; benchmark against a realistic test
  library before finalizing (plan §16).

## Not yet implemented (honest list)

Discovery/pairing, USB/Wi-Fi/remote connection adapters and wire
protocol, encryption at rest, transfer queue with pause (cancel is
implemented; pause/resume of a live run is not), version/trash
retention quotas, rename/move detection, and the native Android/macOS
apps. Decisions still to validate are
TLS for peer sync (deferred, clear error — see above), Bonjour/mDNS,
USB/remote connection adapters, encryption at rest, concurrent-access
lease/locking for the SSD (plan §6.5), journal recovery replay, transfer queue with
pause/cancel, version/trash retention quotas, rename/move detection,
and the native Android/macOS apps. Decisions still to validate are
listed in plan §19 (SSD filesystem, encryption model, concurrent
access, remote networking, Android permissions, background backup).
