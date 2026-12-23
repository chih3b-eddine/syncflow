# SyncFlow prototype architecture

This document describes the headless Phase 1/2 prototype in
`syncflow_engine/` — what it implements, the invariants it enforces, and how
it maps onto the planned Rust engine. Product context:
[`product-plan.md`](product-plan.md).

## Components

| Module | Responsibility |
|---|---|
| `library.py` | Portable library identity and layout (plan §6): `SyncFlow/library.json` with stable UUID, schema version, name, creation time; idempotent init/recognition. |
| `scanning.py` | Reconciliation scans into manifests; OS-noise ignore rules (plan §9). |
| `models.py` | `FileEntry`, `Manifest`, `SyncMode`, `SyncPlan`, `SyncResult` — the prototype's shared schemas (plan §18 `shared/schemas/`). |
| `planning.py` | Pure classification of add/update/delete/unchanged/conflict per mode (plan §4). No I/O, fully unit-testable. |
| `transfer.py` | Chunked resumable copy via staging `.part` + checkpoint sidecar; hash verification; atomic move into place; preservation moves. |
| `sync.py` | Transaction execution: journal, per-file apply, checkpoint advancement, history records. |
| `duplicates.py` | Exact-duplicate groups vs name collisions (plan §10). |
| `endpoints.py` | Endpoint abstraction; `LocalDirectoryEndpoint` is the only adapter. Future USB/Wi-Fi/remote adapters implement the same surface. |
| `hashing.py` | BLAKE2b-256 content hashing (BLAKE3 is the Rust candidate, plan §9/§18). |
| `util.py` | Atomic JSON writes (tmp + fsync + `os.replace` + dir fsync). |
| `cli.py` | `python -m syncflow_engine` commands and exit-code contract. |

## Data model

### Library layout

```text
<library root>/
  <user files and folders>          # user-friendly structure (plan §6.2)
  SyncFlow/
    library.json                    # format, library_id (UUID), name,
                                    # schema_version, created_at
    data/{Photos,Videos,Documents,Music,Other}/
    manifests/checkpoints/<key>.json
    history/<timestamp>-<txid>.json
    journal/<timestamp>-<txid>.json
    versions/<timestamp>-<txid>/<relative path>
    trash/<timestamp>-<txid>/<relative path>
    staging/<hash>-<name>.part[.json]
```

A plain (non-library) destination keeps the same state under `.syncflow/`
instead of `SyncFlow/`, minus `library.json` and `data/`. Scanning a root
always ignores its metadata directory, so metadata is never treated as user
data. `data/` categories are created per the plan layout; files synced to the
library root live beside `SyncFlow/`, and category folders are available as
explicit sync targets.

### Manifest

Versioned JSON: `schema_version`, `hash_algorithm`, `root`, `scanned_at`, and
`entries` mapping POSIX relative paths to `{path, size, mtime, hash}`.
Recording the hash algorithm lets a future engine detect a BLAKE2b→BLAKE3
migration instead of comparing hashes across algorithms.

### Checkpoint

One checkpoint per relationship, keyed by a hash of
(source root, destination root, mode) under `manifests/checkpoints/`. It
stores the agreed entry set after the last **fully successful** run. Two-way
planning diffs both sides against it to distinguish one-sided changes from
conflicts and delete-vs-modify. The checkpoint advances only when a run has
no failures and no unresolved conflicts; already-verified files from a
partial run simply re-plan as `unchanged` next time. A failed file is
therefore never marked synced.

### Journal and history

Each run writes `journal/<stamp>.json` *before* touching files with
`status: "in_progress"` and the planned actions, then finalizes it to
`completed` / `completed_with_issues`. A crash or SSD unplug leaves an
`in_progress` journal as a recovery marker (plan §6.3, §9). A matching
`history/<stamp>.json` record (counts, per-action outcomes, checkpoint flag)
is written for every run, including failed ones — failures are visible,
never hidden (plan §3.4).

### Transfer checkpoint

Staging `.part` files carry a JSON sidecar: relative path, expected source
size and hash, durable byte count, update time. Resume is allowed only when
the sidecar matches the file being transferred and the partial size is
plausible; otherwise the transfer restarts. This is the prototype form of
plan §9's persisted transfer checkpoints.

## Safety rules

1. **Never silently discard data.** Overwrites preserve the old copy in
   `versions/`; deletions move to `trash/`; conflicts keep the destination
   version in place and save the incoming version as a
   `<name>.syncflow-conflict-<stamp><ext>` copy beside it. Delete-vs-modify
   conflicts leave the surviving file untouched.
2. **Verify before success.** Bytes land in staging, the completed `.part`
   is hash-checked against the source manifest entry, and only then renamed
   into place (atomic `os.replace`; cross-filesystem falls back to
   copy-into-target-dir + rename). The old destination copy is moved to
   `versions/` only after verification, so a failed transfer leaves the
   destination exactly as it was. A hash mismatch discards the partial.
3. **Backup mode never deletes.** Destination-only files are kept, full stop.
4. **Mirror deletions are explicit.** The CLI warns and requires `--yes` or
   an interactive confirmation before mirror mode moves anything to trash.
5. **Serialized writes.** One transaction at a time, one file at a time
   (plan §6.5 favors safe serialization over concurrent-write performance).
   A library lease/lock protocol for multi-device access is future work.
6. **Atomic metadata.** Manifests, checkpoints, journal and history are
   written via temp-file + fsync + rename, so an interruption leaves the old
   or the new version, never a torn file (important on exFAT, plan §7).
7. **Path containment.** Endpoint resolution refuses relative paths that
   escape the endpoint root; nested source/destination pairs are rejected.
8. **Per-file failure isolation.** One file failing does not abort the run;
   it is reported, recorded in history, and excluded from checkpoint
   advancement.

## Known prototype limitations

- Symlinks are skipped (not followed, not indexed); empty directories are
  not tracked; renames are seen as delete + add (no move detection yet).
- Every scan hashes every file; no mtime/size cache shortcut yet.
- Conflict copies are ordinary files, so a later two-way sync will offer to
  sync them back — matching Syncthing-style behavior; a resolution UI is
  future work.
- Preserved copies (versions/trash) always live in the destination's
  metadata root, including files deleted from the source side in two-way
  mode. Retention quotas (plan §11) are not implemented.
- One checkpoint per (source, destination, mode) triple; named relationships
  with per-folder configuration (plan §4) come with the real engine.
- No locking against two processes syncing the same destination at once.

## Porting to the Rust engine

The plan (§5.2, §18) puts the shared engine in Rust behind UniFFI bindings
for Kotlin/Swift, split into crates (`sync-engine`, `storage`, `manifests`,
`transfer`, `discovery`, `protocol` — see [`../crates/README.md`](../crates/README.md)).
This prototype is the behavioral reference for that port:

- `planning.py`'s classification table and its tests port directly; keep
  planning pure and I/O-free in Rust too.
- Manifest/checkpoint/journal JSON schemas carry explicit
  `schema_version`/`hash_algorithm` fields for compatibility checks between
  client versions (plan §18).
- Swap BLAKE2b-256 for BLAKE3 after benchmarking (plan §16); chunk size
  (currently 1 MiB) likewise needs real-library benchmarks before it is
  treated as final.
- The endpoint surface (`scan`, `resolve`, `metadata_root`) is the seam
  where USB/Wi-Fi/remote adapters attach; adapters must not define separate
  sync semantics (plan §5.2).
- Local per-device SQLite (plan §6.4) replaces nothing here: portable state
  stays in journaled JSON on the SSD; SQLite is a cache/index on each device.

## Engine expansion (relationships, devices, queue, peer sync)

Beyond the core sync semantics above, the reference engine implements:

- **Relationships** (`relationships.py`): persistent source/destination/
  mode/exclusions/schedule definitions in the device state directory
  (`--state-dir` / `$SYNCFLOW_HOME` / `~/.syncflow`). Exclusion globs make
  paths invisible to planning on both sides, so mirror mode never deletes
  an excluded destination file. The schedule is stored data; execution is
  driven by cron or the native background schedulers.
- **Device registry** (`devices.py`): trust status (trusted/pending/
  revoked), rename/revoke, pairing tokens stored only as salted SHA-256
  hashes. Secrets never enter library metadata on the SSD.
- **Transfer queue** (`queue.py`): serialized worker, persisted job states
  (queued/running/paused/cancelled/completed/failed), cooperative
  pause/resume/cancel between files via `SyncControl`. A job interrupted by
  process death is re-queued on load; verified files re-plan as unchanged.
- **Retention** (`retention.py`): explicit prune of `versions/`/`trash/` by
  max copies per file and/or max age, with dry-run. Never automatic.
- **Conflict resolution** (`conflicts.py`): keep-both / keep-source /
  keep-destination actions, each preserving the losing copy in
  `versions/` or `trash/` and recording the decision in history.
- **Search/storage** (`search.py`, `storage.py`): manifest filtering and
  volume capacity/free-space with a low-space warning threshold.
- **Peer sync** (`network.py`): UDP broadcast discovery (never
  authentication), short-code pairing issuing a token once, authenticated
  TCP protocol exchanging manifests and streaming chunked, resumable,
  hash-verified files in either direction, optional TLS. The server holds
  the per-device checkpoint and journal/history; semantics are identical to
  local sync because planning is shared. Remote transport reuses the
  protocol over Tailscale/WireGuard or a relay — see
  `adr/0002-remote-connectivity.md`.
- **Encryption at rest** (`encryption.py`): provider interface plus an
  explicit plaintext provider that refuses to fake encryption; the stdlib
  has no vetted AEAD and SyncFlow does not roll custom crypto — see
  `adr/0001-encryption-at-rest.md`.

The Rust workspace in `crates/` mirrors the core semantics (scan/plan/
transfer/sync/library/duplicates) with BLAKE3 hashing and exposes it to
the native apps through UniFFI (`crates/sync-engine/src/ffi.rs`,
proc-macro mode; generated Swift/Kotlin bindings checked in under
`crates/sync-engine/bindings/`, not yet consumed by either app);
relationships/devices/queue/peer transport are the next Rust modules to
port from this reference.
