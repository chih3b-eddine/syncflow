# SyncFlow architecture

The Rust engine in `crates/sync-engine` is the single source of truth
for sync semantics ([ADR 0003](adr/0003-rust-source-of-truth.md),
decided 2026-12-23). The former pure-Python engine — the original
reference implementation the Rust port reproduced — is deleted. What
remains in Python (`syncflow_engine/`) is a thin CLI wrapper: argument
parsing, output formatting, confirmations, and the update checker,
delegating every engine operation to Rust through the generated UniFFI
Python bindings. The native apps (macOS, planned Android) are adapters
over the same engine and bindings; no client reimplements sync logic.
Product context: [`product-plan.md`](product-plan.md).

## Components

Rust engine (`crates/sync-engine/src/`, see also
[`../crates/README.md`](../crates/README.md)):

| Module | Responsibility |
|---|---|
| `library.rs` | Portable library identity and layout (plan §6): `SyncFlow/library.json` with stable UUID, schema version, name, creation time; idempotent init/recognition. |
| `scan.rs` | Reconciliation scans into manifests; OS-noise ignore rules (plan §9). |
| `model.rs` | `FileEntry`, `Manifest`, `SyncMode`, `SyncPlan`, `SyncResult` — the shared schemas (plan §18 `shared/schemas/`). |
| `plan.rs` | Pure classification of add/update/delete/unchanged/conflict per mode (plan §4). No I/O, fully unit-testable. |
| `transfer.rs` | Chunked resumable copy via staging `.part` + checkpoint sidecar; hash verification; atomic move into place; preservation moves. |
| `sync.rs` | Transaction execution: journal, per-file apply, checkpoint advancement, history records. |
| `duplicates.rs` | Exact-duplicate groups vs name collisions (plan §10). |
| `hash.rs` | BLAKE3 content hashing (the one engine's algorithm). |
| `relationships.rs` / `devices.rs` / `queue.rs` | Persistent relationships, device registry, transfer queue (see "Engine expansion" below). |
| `retention.rs` / `conflicts.rs` / `search.rs` / `storage.rs` | Version/trash pruning, conflict resolution, manifest search, capacity reporting. |
| `network.rs` | Peer sync: UDP discovery, short-code pairing, authenticated TCP. Optional TLS, no fallback when requested. |
| `lease.rs` / `recovery.rs` / `control.rs` | Destination lease, crash recovery, progress/pause/cancel (see below). |
| `ffi.rs` | UniFFI adapter: the `SyncEngine` facade exposed to Swift/Kotlin/Python. |
| `util.rs` | Atomic JSON writes (tmp + fsync + rename + dir fsync). |

Python CLI (`syncflow_engine/`):

| Module | Responsibility |
|---|---|
| `cli.py` | `python -m syncflow_engine` commands and exit-code contract; presentation only. |
| `_native.py` | Locates/loads the generated UniFFI bindings + `libsync_engine` cdylib (bundled layout, dev-checkout fallback, env overrides), lazily so `--version`/`update` work without the native library. |
| `update.py` | GitHub Releases update checking; stages the platform-matching CLI tarball after SHA-256 verification, never self-replaces. |
| `_bindings/syncflow.py`, `native/libsync_engine.*` | Staged build artifacts (gitignored), placed by `scripts/build-python-cli.py` or bundled by `scripts/package-release.py`. |

## One sync folder per device

What the apps use; the command line keeps the library and mode based sync.

| File | Holds |
|---|---|
| `folder.rs` | Two-way planning and execution between two folders, deletion approval, per-link history |
| `folder_net.rs` | Two-way pairing and the same operations over the network |
| `usb.rs` | Tunnel carrying those connections over a USB cable |
| `usb_host.rs` | The computer's end: Android accessory mode (macOS, Linux) |
| `home.rs` | Drives, the overview the screens show, duplicate removal, recently deleted |
| `ffi_folder.rs` | The UniFFI functions the apps call |

Each pair of folders remembers the files they agreed on at their last sync.
Both sides store it, and the newer copy wins, so an interrupted sync does not
invent deletions. Without that history nothing is deleted. A deletion is only
carried out with an explicit decision; duplicate cleaning records that decision
in advance, for exactly the content shown.

Each device makes its own TLS certificate. The pairing QR code carries its
fingerprint, which the other device pins; with a typed code the certificate
seen at pairing is pinned. Partner tokens are in `partners.json` (mode 0600)
in the app's private state directory.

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
Recording the hash algorithm lets the engine reject a foreign
algorithm instead of comparing hashes across algorithms — this is
exactly how Python-era (`blake2b-256`) manifests are refused now that
BLAKE3 is the only algorithm (ADR 0003).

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
plausible; otherwise the transfer restarts. This is plan §9's persisted transfer checkpoint.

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
   (plan §6.5 favors safe serialization over concurrent-write performance),
   plus a destination lease (heartbeat/expiry takeover) serializing
   writers per destination — see 'Lease and crash recovery' below.
6. **Atomic metadata.** Manifests, checkpoints, journal and history are
   written via temp-file + fsync + rename, so an interruption leaves the old
   or the new version, never a torn file (important on exFAT, plan §7).
7. **Path containment.** Endpoint resolution refuses relative paths that
   escape the endpoint root; nested source/destination pairs are rejected.
8. **Per-file failure isolation.** One file failing does not abort the run;
   it is reported, recorded in history, and excluded from checkpoint
   advancement.

## Known limitations

- Symlinks are skipped (not followed, not indexed); empty directories are
  not tracked; renames are seen as delete + add (no move detection yet).
- Every scan hashes every file; no mtime/size cache shortcut yet.
- Conflict copies are ordinary files, so a later two-way sync will offer to
  sync them back — matching Syncthing-style behavior; resolution actions
  exist in the engine/CLI, a native resolution UI is future work.
- Preserved copies (versions/trash) always live in the destination's
  metadata root, including files deleted from the source side in two-way
  mode. Retention pruning by count/age is explicit, dry-run capable,
  never automatic.
- One checkpoint per (source, destination, mode) triple; named
  relationships with per-folder configuration (plan §4) sit on top.
- Two processes syncing the same destination are serialized by the
  destination lease (cooperative, wall-clock based — see below), not
  by an OS lock.

## One engine, thin adapters

The plan (§5.2, §18) puts the shared engine in Rust behind UniFFI
bindings for Kotlin/Swift/Python. That port is done and the Python
reference implementation it reproduced is deleted
([ADR 0003](adr/0003-rust-source-of-truth.md)): the Rust test suite is
the behavioral specification, new behavior lands in Rust first (and
only), and anything a client exposes must exist in `ffi.rs` — gaps are
filled in Rust, never worked around in an adapter.

Consequences worth knowing:

- **BLAKE3 everywhere.** Content hashes, checkpoint keys, staging keys
  and the pairing-token KDF are BLAKE3 (or BLAKE3-derived).
  `hash_algorithm: "blake3"` is recorded in manifests/checkpoints; a
  foreign algorithm is an error. Python-era state fails safe: old
  checkpoints/staging partials are simply never found (different key
  derivation), identical files still plan `unchanged`, and peers must
  re-pair — the full compatibility analysis is in ADR 0003.
- **TLS is optional.** Peer sync is plaintext unless the certificate
  options are given (`src/tls.rs`); there is no fallback when they are.
- **The Python CLI is per-platform.** Wrapping a native library means
  the release CLI tarball bundles the cdylib for one platform
  (`python-macos-arm64` is what is published; see
  [`releasing.md`](releasing.md)), and running from a checkout requires
  building/staging the library first
  (`python3 scripts/build-python-cli.py`).
- Manifest/checkpoint/journal JSON schemas carry explicit
  `schema_version`/`hash_algorithm` fields for compatibility checks
  between client versions (plan §18).
- Chunk size (currently 1 MiB) still needs real-library benchmarks
  before it is treated as final (`docs/performance.md`).
- Local per-device SQLite (plan §6.4) replaces nothing here: portable
  state stays in journaled JSON on the SSD; SQLite would be a
  cache/index on each device.

## Engine expansion (relationships, devices, queue, peer sync)

Beyond the core sync semantics above, the Rust engine implements:

- **Relationships** (`relationships.rs`): persistent source/destination/
  mode/exclusions/schedule definitions in the device state directory
  (`--state-dir` / `$SYNCFLOW_HOME` / `~/.syncflow`). Exclusion globs make
  paths invisible to planning on both sides, so mirror mode never deletes
  an excluded destination file. The schedule is stored data; execution is
  driven by cron or the native background schedulers.
- **Device registry** (`devices.rs`): trust status (trusted/pending/
  revoked), rename/revoke, pairing tokens stored only as salted SHA-256
  hashes. Secrets never enter library metadata on the SSD.
- **Transfer queue** (`queue.rs`): serialized worker, persisted job states
  (queued/running/paused/cancelled/completed/failed), cooperative
  pause/resume/cancel between files via `SyncControl`. A job interrupted by
  process death is re-queued on load; verified files re-plan as unchanged.
- **Retention** (`retention.rs`): explicit prune of `versions/`/`trash/` by
  max copies per file and/or max age, with dry-run. Never automatic.
- **Conflict resolution** (`conflicts.rs`): keep-both / keep-source /
  keep-destination actions, each preserving the losing copy in
  `versions/` or `trash/` and recording the decision in history.
- **Search/storage** (`search.rs`, `storage.rs`): manifest filtering and
  volume capacity/free-space with a low-space warning threshold.
- **Peer sync** (`network.rs`): UDP broadcast discovery (never
  authentication), short-code pairing issuing a token once, authenticated
  TCP protocol exchanging manifests and streaming chunked, resumable,
  hash-verified files in either direction. TLS is optional. The server holds
  the per-device checkpoint and journal/history; semantics are identical to
  local sync because planning is shared. Remote transport reuses the
  protocol over Tailscale/WireGuard or a relay — see
  `adr/0002-remote-connectivity.md`.
- **Encryption at rest**: none in v1; the CLI's `encryption-status`
  reports the explicit plaintext state rather than faking encryption,
  and SyncFlow does not roll custom crypto — see
  `adr/0001-encryption-at-rest.md`.

The engine is exposed to clients through UniFFI
(`crates/sync-engine/src/ffi.rs`, proc-macro mode; generated
Swift/Kotlin/Python bindings checked in under
`crates/sync-engine/bindings/`). The Python CLI consumes the Python
bindings, the macOS app consumes the Swift bindings (Rust static library in
an XCFramework built by `scripts/build-macos-engine.sh`, arm64 only) and the
Android app consumes the Kotlin bindings (shared library loaded through JNA).

A sync may be limited to a selection of relative paths (`sync_selection`);
the checkpoint keeps the previous entries for everything outside it. Local and
peer syncs check the receiving drive's free space before writing.

## Lease and crash recovery

Implemented in the Rust engine (`crates/sync-engine/src/lease.rs`,
`recovery.rs`, `control.rs`). This section describes the protocol as
built.

### Destination lease (plan §6.5)

One sync at a time per destination, enforced cooperatively with two
JSON files in the destination metadata root (`SyncFlow/` for a library,
`.syncflow/` for a plain directory):

- `lease.json` — created with exclusive-create (O_EXCL) by the holder:
  `{owner_id, pid, hostname, acquired_at, ttl_secs, expires_at_epoch}`.
  Atomic creation is the mutual-exclusion primitive; the holder never
  overwrites it. A contender that finds an unexpired lease is refused
  with a `LeaseHeld` error naming the owner, before writing anything.
- `lease.heartbeat.json` — `{owner_id, heartbeat_at, expires_at_epoch}`,
  rewritten atomically (tmp + fsync + rename) by a heartbeat thread
  every TTL/4 (default TTL 120 s, heartbeat 30 s), so long scans and
  transfers never expire under a live holder. A heartbeat only extends
  the lease when its `owner_id` matches `lease.json`.

Release (completion, cancellation, or error — the lease is an RAII
guard) removes both files, but only while they still name the releasing
owner. The lease is held for the whole run, including scanning, and is
checked for loss between files and between transfer chunks; a holder
that discovers it was taken over aborts before further writes and
returns `LeaseHeld`, after recording the aborted run in journal/history.

**Stale takeover.** If the lease (and matching heartbeat) has expired —
holder crashed, was killed, or the SSD was unplugged — a contender
claims it by atomically renaming `lease.json` aside (exactly one
contender's rename can succeed), removes the stale heartbeat, and
creates its own lease. An unparseable `lease.json` younger than 10 s is
treated as a holder still writing it and refuses contenders; older
than that it is debris and is taken over the same way.

**Limits.** This is a cooperative lease, not a lock:

- Expiry is wall-clock based, so clock skew between devices can make a
  live lease look expired or a dead one look alive. The 120 s TTL is
  the trade-off knob: longer tolerates more skew/suspension, shorter
  recovers faster after a crash. A crashed holder blocks the
  destination for at most one TTL.
- A holder paused longer than the TTL (suspended laptop, stalled
  filesystem) can lose the lease and, in the window before its next
  heartbeat/between-chunk check, write concurrently with the new
  holder. The window is kept small by the checks above, and the
  staging/checkpoint design bounds the damage: worst case a file is
  re-planned next run, never silently lost.
- The primitive needs atomic rename and exclusive create. exFAT (the
  likely SSD filesystem, plan §7) supports both but not hard links,
  which is why the protocol avoids them; some network mounts weaken
  rename/O_EXCL atomicity and therefore the lease. Nothing here stops
  a non-SyncFlow process from writing to the SSD.

### Crash recovery

Every run writes `journal/<stamp>.json` as `in_progress` before
touching files. Recovery replays a leftover `in_progress` journal:
automatically at sync start (under the lease, so a live run's journal
is never mistaken for a crashed one) and on demand via
`recover_destination` (engine and UniFFI), which takes the lease itself
and is refused while a sync is live.

Recovery marks each interrupted journal `recovered` (with
`recovered_at` and a staging summary) and validates staging pairs:
a `.part` longer than its sidecar's durable `bytes_written` has a torn
tail and is truncated back to the checkpointed offset; a sidecar
claiming more bytes than survived is corrected down; corrupt sidecars
and orphan `.part` files are reported as not resumable and left in
place. It returns a recovery report (recovered journals/transaction
IDs, per-staging-file outcome, `checkpoint_untouched: true`).

Recovery never moves user files and never advances or rewrites the
checkpoint: the interrupted run's checkpoint state is exactly the last
verified one, files verified before the crash re-plan as unchanged,
and the partial transfer resumes from its durable offset.

### Progress and cancellation

`sync_directories_with_control` (UniFFI:
`sync_directories_with_progress` with a `SyncProgressListener`
callback interface and a `SyncCancelHandle` object) reports
files done/total, bytes done/total and the current path after
planning, before each actionable file, after each transfer chunk, and
at the end. Cancellation is cooperative — checked between files and
between chunks, and once more before the verified rename — so a
cancelled run leaves the destination copy untouched, the partial
`.part` + sidecar resumable in staging, the checkpoint un-advanced,
and journal/history recording `cancelled`. Scanning/planning reports
no progress and is not cancellable; conflict copies are single
`fs::copy` operations and likewise only stop between files.
