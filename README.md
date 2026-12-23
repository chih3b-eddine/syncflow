# SyncFlow

**Your files. Every device. One flow.**

SyncFlow is a cross-platform personal file synchronization ecosystem for
Android, macOS and a portable external SSD library — cloud-like convenience
with direct device-to-device control and no mandatory cloud storage. Full
product/technical plan: [`docs/product-plan.md`](docs/product-plan.md).

This repository contains the whole codebase as far as it can be built and
verified without the target hardware: a tested Python reference engine
(including network peer sync), a Rust shared-engine workspace, and native
app source trees. The verification matrix below is deliberately honest
about what is proven, what is source-complete but unverified, and what
still needs real-device testing (Samsung Galaxy S25, MacBook Air 13" M4, portable SSD). Hardware and v1 decisions were settled 2026-12-22 (see below).

## Verification matrix

Legend: ✅ implemented + tested here · 🟡 source-complete, CI/device
verification pending · ⏳ decision needed (plan §19)

| Area | Status | Notes |
|---|---|---|
| Portable SSD library (stable ID, layout, idempotent init) | ✅ | `syncflow_engine/library.py`, tested |
| Scanning/manifests, OS-noise ignore, atomic metadata | ✅ | BLAKE2b-256 in Python; BLAKE3 in Rust |
| Backup / mirror / two-way planning + execution | ✅ | Deletions to trash, versions preserved, conflicts keep both |
| Chunked resumable transfer, hash-verify before rename | ✅ | `.part` + sidecar checkpoint, resume tested |
| Journal + history, checkpoint only on verified success | ✅ | Failed files never marked synced |
| Duplicate + name-collision detection | ✅ | |
| Persistent relationships (mode, exclusions, schedule field) | ✅ | Schedule stored; execution via cron/native schedulers |
| Device registry (register/rename/revoke, trust, hashed tokens) | ✅ | Tokens never stored in plaintext or on the SSD |
| Transfer queue pause/resume/cancel | ✅ | Serialized worker, persisted state |
| Version/trash retention + prune | ✅ | Max versions / max age, dry-run |
| Conflict resolution (keep-both/source/destination) | ✅ | Recorded in history, nothing hard-deleted |
| Search/filter, storage capacity reporting | ✅ | |
| Peer discovery (UDP broadcast) | ✅/🟡 | Simulated test here (sandbox blocks UDP); loopback test runs in CI |
| Pairing (short code → token), authenticated TCP peer sync | ✅ | Tested over localhost incl. resume + two-way conflict |
| Peer TLS transport encryption | 🟡 | Python: tested with self-signed cert (openssl). Rust: deferred, requesting TLS fails with a clear error — never plaintext fallback |
| Remote sync over internet | 🟡 | Local Wi-Fi only in v1 (decided 2026-12-22); Tailscale vs iroh deferred — [ADR 0002](docs/adr/0002-remote-connectivity.md) |
| Encryption at rest | 🟡 | None in v1, documented limitation (decided 2026-12-22); interface + explicit plaintext provider — [ADR 0001](docs/adr/0001-encryption-at-rest.md) |
| Rust shared engine (`crates/sync-engine`) | ✅ | `cargo fmt --check`, clippy clean, 75 tests pass (verified 2026-12-23); relationships/queue/retention/conflicts/search/storage/peer-sync ported from Python |
| Progress, pause/cancel, crash recovery, destination lease | ✅ | Rust engine + UniFFI callback/cancel handle; cancelled runs never advance the checkpoint; lease heartbeat/expiry takeover tested |
| Performance benchmark | 🟡 | `scripts/benchmark.py` + `docs/performance.md`; scaled dev profile run on a shared VM — full 50k-file profile still to run on real SSD hardware |
| GitHub releases + auto-update | 🟡 | `VERSION` 0.2.0 single source of truth, `release.yml` (tag-triggered, dry-run dispatch), packaging script verified locally, Python `check-update`/`update` + macOS update banner; workflow not yet run, builds unsigned (signing needs certs) |
| UniFFI bindings for Kotlin/Swift | 🟡 | Wired up 2026-12-23: `crates/sync-engine/src/ffi.rs` + generated bindings in `crates/sync-engine/bindings/`; native apps do not consume them yet |
| Android app (`apps/android/`) | ⏳ | Not built yet — directory reserved with planned scope; see its README |
| macOS app (`apps/macos/`) | 🟡 | `swift build` + `swift test` green in CI 2026-12-22; not yet run on the MacBook Air M4 — see its README |
| Direct S25 ↔ SSD USB, SSD filesystem, background backup | ⏳ | Needs the actual S25, Mac and SSD (plan §19–§20) |
| Signed/notarized releases, app-store distribution | ⏳ | Unsigned GitHub releases automated; signing/notarization needs Developer ID certs (Phase 6) |

## Repository layout

```text
syncflow/
  syncflow_engine/   Python reference engine + CLI (stdlib only, tested)
  tests/             Python unit/integration tests (47 tests)
  crates/            Rust workspace: sync-engine crate + UniFFI bindings
  apps/android/      Android client (planned, see its README)
  apps/macos/        SwiftUI app source (SwiftPM)
  docs/
    product-plan.md  the full product & technical plan
    architecture.md  engine design, safety rules, Rust-port notes
    adr/             architecture decision records
  .github/workflows/ CI: Python, Rust, Android, macOS jobs
```

## Quick start — engine demo

Requires Python ≥ 3.11, no third-party dependencies.

```bash
python3 -m unittest discover -s tests -v        # 47 tests

mkdir -p /tmp/phone/Photos
echo "hello syncflow" > /tmp/phone/notes.txt
cp ~/Pictures/example.jpg /tmp/phone/Photos/    # or any file

python3 -m syncflow_engine init-library /tmp/ssd --name "My SSD"
python3 -m syncflow_engine plan  /tmp/phone /tmp/ssd --mode backup
python3 -m syncflow_engine sync  /tmp/phone /tmp/ssd --mode backup
python3 -m syncflow_engine plan  /tmp/phone /tmp/ssd --mode backup  # unchanged
python3 -m syncflow_engine status /tmp/ssd
python3 -m syncflow_engine duplicates /tmp/ssd
python3 -m syncflow_engine history /tmp/ssd
```

Relationships, queue, conflicts, retention:

```bash
python3 -m syncflow_engine relationship create camera /tmp/phone /tmp/ssd \
    --mode backup --exclude '*.tmp' --schedule 'daily 23:00'
python3 -m syncflow_engine relationship run camera
python3 -m syncflow_engine queue enqueue-relationship camera
python3 -m syncflow_engine queue run
python3 -m syncflow_engine conflicts list /tmp/ssd
python3 -m syncflow_engine prune /tmp/ssd --max-versions 5 --dry-run
python3 -m syncflow_engine search /tmp/ssd --ext jpg
python3 -m syncflow_engine storage /tmp/ssd
```

## Quick start — network peer sync (two folders/machines)

On the machine sharing a folder (the "Mac" side):

```bash
python3 -m syncflow_engine serve /tmp/mac-files --name "My Mac" --pair
# prints a pairing code, e.g. 483-920; leave it running
```

On the other machine (or another terminal/folder):

```bash
python3 -m syncflow_engine discover                 # find peers on the LAN
python3 -m syncflow_engine pair <mac-ip> 49320 483-920 --name "Galaxy S25"
python3 -m syncflow_engine peer-sync /tmp/phone <mac-ip> 49320 --mode two-way
```

Pairing credentials are saved in the state directory (`~/.syncflow`,
`0600`); the server stores only a salted hash of the token. Add
`--cert/--key` to `serve` and `--cafile` to `pair`/`peer-sync` for TLS.
For remote sync, point `peer-sync` at the peer's Tailscale/WireGuard IP —
see [ADR 0002](docs/adr/0002-remote-connectivity.md).

Exit codes: `0` success, `1` finished with failures/unresolved conflicts,
`2` usage error/aborted. Mirror-mode deletions require `--yes` or an
interactive confirmation. Device state (relationships/devices/queue/peers)
lives in `--state-dir` / `$SYNCFLOW_HOME` / `~/.syncflow`; sync state
(checkpoint/journal/history/versions/trash/staging) lives in the
destination's `SyncFlow/` (library) or `.syncflow/` (plain folder).

## Architecture mapping to the plan

| Plan section | Implementation |
|---|---|
| §4 Sync modes | `planning.py` (pure classification) + `sync.py` (execution); mirrored in Rust `plan.rs`/`sync.rs` |
| §5.2 Shared engine + adapters | Python reference engine; Rust `crates/sync-engine`; endpoint abstraction in `endpoints.py` |
| §6 Portable SSD library | `library.py`; `SyncFlow/` layout, stable `library_id` |
| §6.4/§6.5 Portable metadata, serialized writes | Atomic JSON manifests/checkpoints/journal; one transaction at a time |
| §8 Connectivity | `network.py`: UDP discovery, code pairing, authenticated TCP, optional TLS |
| §9 Transfer/integrity/recovery | `transfer.py` resumable `.part` + hash verify; OS-noise ignore list |
| §10 Duplicates/conflicts | `duplicates.py`, `conflicts.py` resolution actions |
| §11 Versioning/trash/retention | `versions/` + `trash/` preservation, `retention.py` prune |
| §13 UI direction | Dark-first, electric blue/cyan in native app sources |
| §18 Monorepo + CI | `apps/`, `crates/`, `docs/`, GitHub Actions (Python/Rust/Android/macOS) |

Details: [`docs/architecture.md`](docs/architecture.md).

## Decisions settled 2026-12-22

- Hardware: Samsung Galaxy S25 + MacBook Air 13" M4 + existing portable SSD
  (model/size still to note; it already reads/writes on both devices, so the
  shared filesystem is effectively exFAT).
- No encryption at rest in v1 ([ADR 0001](docs/adr/0001-encryption-at-rest.md)).
- Local Wi-Fi only in v1; remote sync deferred
  ([ADR 0002](docs/adr/0002-remote-connectivity.md)).
- CI green for Python, Rust, and macOS.

## Next steps (plan §19–§20)

1. Run the macOS app on the MacBook Air M4, first against throwaway folders,
   then against a test folder on the SSD. (Also first real compile/run of
   the auto-update checker.)
2. Push `.github/workflows/release.yml` (the GitHub App cannot write
   workflow files), dry-run it, then cut the first `v0.2.0` tag —
   see `docs/releasing.md`.
3. Android client (`apps/android/` is still only the planned-scope README);
   background-backup reliability under Samsung One UI.
4. Package the Rust engine per platform (XCFramework / Android `.so`) and swap the native apps onto the UniFFI bindings (not yet consumed).
5. Re-run the full performance profile (50k files, multi-GB video) on the
   real SSD/S25; abrupt-unplug test on hardware.

## License

TBD — no license chosen yet. All rights reserved by the author until one is added.
