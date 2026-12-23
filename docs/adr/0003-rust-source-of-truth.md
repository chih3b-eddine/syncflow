# ADR 0003 — Rust engine is the single source of truth

**Status:** Decided 2026-12-23 — the Rust engine (`crates/sync-engine`)
is the single source of truth for sync behavior. The Python engine is
retired as an implementation; the Python CLI becomes a thin wrapper over
the Rust engine via UniFFI, and the duplicated Python engine code is
deleted. New behavior lands in Rust first (and only).

## Context

The Python engine (`syncflow_engine/`) was written first as the
reference implementation and behavioral specification: its 65 tests
defined the semantics (sync modes, checkpoint gating, journal/history,
versions/trash preservation, relationships, queue, retention, conflicts,
search, storage, devices, peer sync) that the Rust port then reproduced
module for module. The Rust engine has since reached parity and beyond —
progress/pause/cancel, crash recovery, and the destination lease exist
only in Rust — so maintaining two implementations now means every fix
and feature is written twice, tested twice, and can silently diverge.

Two divergences already exist and cannot be reconciled by keeping both:

- **Hashing.** Python hashes content with BLAKE2b-256
  (`syncflow_engine/hashing.py`, because BLAKE3 is not in the Python
  standard library); Rust uses BLAKE3 (`crates/sync-engine/src/hash.rs`),
  as the product plan names. Hashes are never compared across algorithms,
  so a Python peer and a Rust peer can pair and authenticate but cannot
  sync files (the Rust server rejects a foreign-`hash_algorithm`
  manifest with a clear protocol error before writing any state).
- **TLS peer transport.** Python has working TLS with a pinned
  certificate (`syncflow_engine/network.py`, stdlib `ssl`). Rust defers
  TLS: `std` has no TLS and the rustls + certificate
  generation/pinning design is still open (ADR 0002), so requesting TLS
  fails with a clear `TlsUnsupported` error rather than falling back to
  plaintext.

The native apps (macOS, planned Android) consume the Rust engine through
UniFFI (`crates/sync-engine/src/ffi.rs`) regardless, so the Python
engine's only remaining role was the CLI — and a second, diverging
definition of correct behavior.

## Decision

1. **Rust is the only engine.** All sync semantics live in
   `crates/sync-engine`. The Rust test suite is the behavioral
   specification from now on; the Python tests retire with the Python
   engine (porting any still-uncovered cases to Rust first).
2. **Python becomes a thin CLI wrapper.** Argument parsing, output
   formatting, and other presentation stay in Python; every engine
   operation delegates to Rust through UniFFI-generated Python bindings.
   No sync logic, hashing, planning, or state handling is reimplemented
   in Python.
3. **The duplicated Python engine is deleted**, including its TLS peer
   transport (see Consequences) and the BLAKE2b-256 hashing path.
4. **BLAKE3 everywhere.** Content hashes, checkpoint keys, staging keys,
   and the pairing-token KDF are BLAKE3 (or BLAKE3-derived) in the one
   remaining engine. `hash_algorithm: "blake3"` is recorded in manifests
   and checkpoints; a foreign algorithm is an error, never a silent
   comparison.
5. **New behavior lands in Rust first.** If the CLI needs something the
   engine lacks, the engine (and its UniFFI surface) grows first; the
   wrapper never grows a private implementation as a shortcut.

## Compatibility with Python-created state

Investigated against the code and verified empirically (Python-created
library/state, then Rust recognize/plan/sync/recover/prune against it).
The short version: **no data loss, no bulk re-copy, one re-pairing, and
a first two-way run that behaves like a first-ever sync.**

### Just works

- **Library identity.** `SyncFlow/library.json` is field-identical
  (`format`, `library_id`, `name`, `schema_version: 1`, `created_at`;
  `library.py` vs `library.rs`). Rust recognizes a Python-created
  library and `init_library` preserves its ID/name/`created_at`,
  repairing layout directories only. Metadata root selection is the
  same (`SyncFlow/` for a library, `.syncflow/` for a plain directory).
- **Relationships and queue.** `relationships.json` and `queue.json` in
  the state directory are shape-identical (mode stored as the CLI name,
  e.g. `two-way`); Rust loads Python-written files, including
  exclusions/schedules, and applies the same running/paused → queued
  reset on load.
- **Journal and history.** Same directories, same record shapes (Rust
  adds `cancelled`/`recovered_journals` fields). Rust `load_history`
  reads Python records, and crash recovery marks a Python
  `in_progress` journal `recovered` exactly like a Rust one, without
  touching the checkpoint.
- **Preserved versions, trash, conflict copies.** Identical layout:
  `versions/<stamp>/<relative path>`, `trash/<stamp>/<relative path>`,
  `<stem>.syncflow-conflict-<stamp><suffix>` beside the destination
  file. Rust retention/prune and conflict listing/resolution operate on
  Python-created copies (Python stamps carry microseconds, Rust stamps
  seconds; both parse and sort correctly in Rust).
- **Peer credentials file.** `peers.json` is shape-identical and loads
  in Rust — but see re-pairing below; the stored token stops being
  accepted by a migrated server.
- **Manifests** are not persisted state (only written by `scan
  --output`); their JSON shape is identical except
  `hash_algorithm: "blake2b-256"` vs `"blake3"`, and entries are
  `{path, size, mtime, hash}` in both.

### Re-derived, not re-copied

- **Checkpoints are not found, by construction.** The checkpoint
  filename is a hash of `source|dest|mode` — BLAKE2b-128 in Python
  (`sync.py`), truncated BLAKE3 in Rust (`sync.rs`) — so Rust never
  opens a Python checkpoint file. This is the safety mechanism, and it
  is worth knowing it is the *only* one: Python checkpoints do not
  record `hash_algorithm` at all (Rust checkpoints do), and the Rust
  loader reads only `entries`. Do not "migrate" a checkpoint by
  renaming it to the Rust filename; its BLAKE2b entry hashes would then
  be compared against BLAKE3 scans. The orphaned Python checkpoint file
  is left in place, harmless, next to the new Rust one.
- **No re-copy of identical files, in any mode.** Planning compares
  fresh source and destination scans; both engines hash every file on
  every scan, so there is not even a one-time re-hash cost beyond a
  normal run. Identical content plans as `unchanged` with or without a
  checkpoint. The first successful Rust run writes a fresh BLAKE3
  checkpoint and the relationship is fully established from there.
- **Backup and mirror are unaffected.** Neither mode consults the
  checkpoint for classification, so the first Rust run plans exactly
  what Python would have: differing files update (overwritten copy
  preserved in `versions/`), mirror destination-only files move to
  `trash/`, backup never deletes.
- **Staging partials are orphaned.** The `.part` filename key is
  BLAKE2b-derived in Python, BLAKE3-derived in Rust
  (`transfer.py`/`transfer.rs`), and the sidecar records a BLAKE2b
  `source_hash`, so a Python partial transfer is never resumed; that
  file simply transfers from scratch. The orphan `.part` + sidecar are
  left in `staging/` (recovery validates their shape and reports them
  resumable, but no Rust transfer will ever claim them). Disk space
  only; safe to delete manually.

### First two-way run: no-checkpoint semantics

Because the Python checkpoint is invisible, the first Rust two-way run
classifies divergence the way a first-ever sync does. Verified
empirically:

- Files identical on both sides: `unchanged`. New files on either side:
  flow across. Both fine.
- **A pending deletion resurrects.** A file deleted on one side since
  the last Python sync, still present on the other, plans as "new in
  source/destination" and is copied back. It must be deleted again
  after the first Rust checkpoint exists; the next run then propagates
  the deletion to `trash/` normally.
- **A one-sided edit becomes a conflict.** A file changed on only one
  side since the last Python sync differs across sides with no base to
  arbitrate, so it plans as a conflict: destination version stays,
  source version is saved as a conflict copy, and the checkpoint does
  not advance until conflicts are resolved. Nothing is overwritten;
  resolution is the usual explicit keep-both/source/destination.

### Must be reset: peer pairing

- `devices.json` is shape-identical and Rust loads the registry
  (names, platforms, trust status all carry over), **but token
  verification silently fails for every Python-paired device**: Python
  stores `SHA-256("{salt}:{token}")` (`devices.py`), Rust stores a
  BLAKE3 key-derivation hash with a domain-separation context
  (`network.rs`). The registry gives no hint of this; auth just fails.
- Migration is to **re-pair each peer** (pairing registers a fresh
  device record and token, overwriting `peers.json` on the client) and
  revoke the stale Python-era device records. The same applies to the
  server-held peer checkpoint: it is keyed by device ID and checkpoint
  filename hash, both of which change, so peer two-way sync also starts
  from no-checkpoint semantics on its first Rust run.
- Mixed Python↔Rust peer sync does not work at all (hash algorithm
  rejection above), so both ends must migrate before peer sync resumes.

### Migration path for existing state

1. If possible, run one final Python sync per relationship and resolve
   any conflicts, so both sides are identical. The first Rust run then
   plans everything `unchanged` and establishes its checkpoint with no
   user-visible change — including for two-way.
2. Otherwise, just run Rust: backup/mirror need no preparation; for
   two-way, expect resurrected deletions (re-delete after the first
   checkpoint) and conflicts on diverged files (resolve manually).
   Nothing is hard-deleted in any path — deletions go to `trash/`,
   overwrites to `versions/`, conflicts keep both versions — so there
   is no data-loss risk, only re-organization.
3. Re-pair peers and revoke stale device records.
4. Optionally delete orphaned Python checkpoint files and staging
   partials; leaving them costs only disk space.

## Consequences

- **One definition of behavior.** Fixes and features are implemented
  and tested once, in the engine every client (CLI, macOS, Android)
  actually runs. The Python test suite's role as specification ends;
  Rust tests must carry that weight, and behavior changes are reviewed
  against Rust tests only.
- **TLS gap becomes real.** Deleting the Python engine deletes the only
  working TLS peer transport. Until Rust TLS lands (rustls +
  certificate generation/pinning, ADR 0002), peer sync is
  **unencrypted** — pairing code, token, and file contents in
  plaintext — and must be treated as trusted-LAN or
  private-network-only (Tailscale/WireGuard). Requesting TLS errors
  clearly (`TlsUnsupported`); there is no silent plaintext fallback,
  but there is also no encrypted option. This is the largest
  capability regression in the decision and the strongest reason to
  prioritize Rust TLS.
- **Python CLI is no longer platform-independent.** The stdlib-only
  zipapp (`.pyz`) release asset cannot survive wrapping a native
  library: the Python CLI now bundles the compiled Rust library (and
  generated bindings) per platform, so releases ship per-platform CLI
  artifacts and `docs/releasing.md`'s asset table changes accordingly.
  Running the CLI from a source checkout likewise requires building the
  Rust library first.
- **UniFFI surface is now load-bearing for the CLI too.** Anything the
  CLI exposes must exist in `ffi.rs`; gaps are filled in Rust, not
  worked around in Python. Binding regeneration becomes part of
  changing the engine's public surface.
- **Hash algorithm is settled.** BLAKE3 is the only content hash;
  `blake2b-256` survives only in orphaned Python-era checkpoint/staging
  files, which the engine ignores. Future algorithm changes follow the
  same pattern: record `hash_algorithm`, reject foreign manifests, and
  let checkpoints be re-derived rather than compared across algorithms.

## Current state

- ✅ Rust parity: core sync, progress/pause/cancel, recovery, lease,
  relationships, queue, retention, conflicts, search, storage, devices,
  peer sync (TLS deferred). UniFFI facade in `ffi.rs`.
- ✅ Compatibility verified empirically as described above
  (2026-12-23): Python-created library/state recognized by Rust;
  identical files unchanged on first Rust run; two-way
  resurrection/conflict behavior, journal recovery, prune/conflict
  handling over Python layout, and device-token verification failure
  all reproduced.
- 🟡 Python CLI rewrite as a thin UniFFI wrapper and deletion of the
  Python engine: decided here, implementation follows on this branch.
- 🟡 Rust TLS for peer sync: still deferred (ADR 0002); peer sync is
  trusted-LAN/Tailscale-only until it lands.
