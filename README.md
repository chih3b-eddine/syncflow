# SyncFlow

**Your files. Every device. One flow.**

SyncFlow is a cross-platform personal file synchronization ecosystem for
Android, macOS and a portable external SSD library — cloud-like convenience
with direct device-to-device control and no mandatory cloud storage. Full
product/technical plan: [`docs/product-plan.md`](docs/product-plan.md).

**Guides:** [using SyncFlow](docs/user-guide.md) ·
[recovering files](docs/recovery.md) ·
[replacing a device](docs/device-replacement.md)

This repository contains the whole codebase as far as it can be built and
verified without the target hardware: the Rust shared engine
(`crates/sync-engine`, the single source of truth for sync semantics —
[ADR 0003](docs/adr/0003-rust-source-of-truth.md)), a thin Python CLI
wrapping it via UniFFI bindings, and native app source trees. The former
pure-Python engine is deleted; Python keeps only argument parsing,
presentation, confirmations, and the update checker. The verification matrix below is deliberately honest
about what is proven, what is source-complete but unverified, and what
still needs real-device testing (Samsung Galaxy S25, MacBook Air 13" M4, portable SSD). Hardware and v1 decisions were settled 2026-12-22 (see below).

## Verification matrix

Legend: ✅ implemented + tested here · 🟡 source-complete, CI/device
verification pending · ⏳ decision needed (plan §19)

| Area | Status | Notes |
|---|---|---|
| Portable SSD library (stable ID, layout, idempotent init) | ✅ | Rust engine (`crates/sync-engine`), tested; driven via the Python CLI wrapper |
| Scanning/manifests, OS-noise ignore, atomic metadata | ✅ | BLAKE3 hashing (the one engine's algorithm; see breaking notes below) |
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
| Peer TLS transport encryption | ✅ | Optional (rustls); server certificate pinned or CA-verified; no plaintext fallback when requested; tested over localhost |
| Remote sync over internet | 🟡 | Local Wi-Fi only in v1 (decided 2026-12-22); Tailscale vs iroh deferred — [ADR 0002](docs/adr/0002-remote-connectivity.md) |
| Encryption at rest | 🟡 | None in v1, documented limitation (decided 2026-12-22); interface + explicit plaintext provider — [ADR 0001](docs/adr/0001-encryption-at-rest.md) |
| Rust shared engine (`crates/sync-engine`) | ✅ | Single source of truth ([ADR 0003](docs/adr/0003-rust-source-of-truth.md)); `cargo fmt --check`, clippy clean, tests pass (verified 2026-12-23); relationships/queue/retention/conflicts/search/storage/peer-sync all live here |
| Python CLI (`syncflow_engine/`) | ✅ | Thin UniFFI wrapper, no sync logic of its own; build/stage the native library with `python3 scripts/build-python-cli.py` (`--version`/`check-update`/`update` work without it) |
| Progress, pause/cancel, crash recovery, destination lease | ✅ | Rust engine + UniFFI callback/cancel handle; cancelled runs never advance the checkpoint; lease heartbeat/expiry takeover tested |
| Performance benchmark | 🟡 | `scripts/benchmark.py` measures the Rust engine via the bindings; `docs/performance.md` Python-vs-Rust numbers are pre-migration history — full 50k-file profile still to run on real SSD hardware |
| GitHub releases + auto-update | 🟡 | `VERSION` 0.2.0 single source of truth, `release.yml` (tag-triggered, dry-run dispatch) publishing the macOS arm64 app (unsigned) + `python-macos-arm64` CLI tarball (bundles the native library) + `SHA256SUMS`; packaging verified locally, Python `check-update`/`update` stages the platform-matching tarball + macOS update banner; workflow not yet run, builds unsigned (signing needs certs) |
| UniFFI bindings for Kotlin/Swift/Python | 🟡 | `crates/sync-engine/src/ffi.rs` + generated bindings checked in under `crates/sync-engine/bindings/`; Python CLI, macOS and Android apps consume theirs |
| Android app (`apps/android/`) | 🟡 | Library setup, foreground sync queue with pause/cancel, saved pairs, exclusions, file browsing, search, duplicate review, Keystore tokens; Kotlin type-checked with stand-in Android libraries, not built with the SDK or device-tested |
| macOS app (`apps/macos/`) | 🟡 | Rust engine statically linked via XCFramework + UniFFI (Swift engine deleted 2026-12-24); first compile is macOS CI, not yet run on the MacBook Air M4 — see its README |
| Direct S25 ↔ SSD USB, SSD filesystem, background backup | ⏳ | Needs the actual S25, Mac and SSD (plan §19–§20) |
| Signed/notarized releases, app-store distribution | ⏳ | Unsigned GitHub releases automated; signing/notarization needs Developer ID certs (Phase 6) |

## Repository layout

```text
syncflow/
  syncflow_engine/   Python CLI: thin UniFFI wrapper over the Rust engine
  tests/             Python CLI unit/integration tests (need the staged cdylib)
  crates/            Rust workspace: sync-engine crate (source of truth) + UniFFI bindings
  apps/android/      Android client (see its README)
  apps/macos/        SwiftUI app source (SwiftPM)
  docs/
    user-guide.md    how to use it; also recovery.md, device-replacement.md
    product-plan.md  the full product & technical plan
    architecture.md  engine design, safety rules, Rust-port notes
    adr/             architecture decision records
  .github/workflows/ CI: Python CLI, Rust, macOS jobs; release packaging
```

## Quick start — engine demo

Requires Python ≥ 3.11 (no third-party dependencies) and a Rust
toolchain to build the engine the CLI wraps:

```bash
python3 scripts/build-python-cli.py             # build + stage the Rust cdylib/bindings
python3 -m unittest discover -s tests -v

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
`0600`); the server stores only a salted hash of the token. Peer sync is plaintext
unless you ask for TLS, so use TLS or a trusted network:

```bash
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes \
  -keyout key.pem -out cert.pem -days 825 -subj /CN=syncflow \
  -addext "subjectAltName=IP:<mac-ip>"
python3 -m syncflow_engine serve /tmp/mac-files --pair --cert cert.pem --key key.pem
# copy cert.pem (never key.pem) to the other device, then add to pair and peer-sync:
#   --cafile cert.pem
```

For remote sync, point
`peer-sync` at the peer's Tailscale/WireGuard IP —
see [ADR 0002](docs/adr/0002-remote-connectivity.md).

Exit codes: `0` success, `1` finished with failures/unresolved conflicts,
`2` usage error/aborted. Mirror-mode deletions require `--yes` or an
interactive confirmation. Device state (relationships/devices/queue/peers)
lives in `--state-dir` / `$SYNCFLOW_HOME` / `~/.syncflow`; sync state
(checkpoint/journal/history/versions/trash/staging) lives in the
destination's `SyncFlow/` (library) or `.syncflow/` (plain folder). A sync
checks for free space before it writes.

## Architecture mapping to the plan

| Plan section | Implementation |
|---|---|
| §4 Sync modes | Rust `plan.rs` (pure classification) + `sync.rs` (execution) |
| §5.2 Shared engine + adapters | Rust `crates/sync-engine` is the one engine ([ADR 0003](docs/adr/0003-rust-source-of-truth.md)); Python CLI + native apps are adapters over its UniFFI bindings |
| §6 Portable SSD library | Rust `library.rs`; `SyncFlow/` layout, stable `library_id` |
| §6.4/§6.5 Portable metadata, serialized writes | Atomic JSON manifests/checkpoints/journal; destination lease, one transaction at a time |
| §8 Connectivity | Rust `network.rs`: UDP discovery, code pairing, authenticated TCP; optional TLS |
| §9 Transfer/integrity/recovery | Rust `transfer.rs` resumable `.part` + BLAKE3 hash verify; OS-noise ignore list |
| §10 Duplicates/conflicts | Rust `duplicates.rs`, `conflicts.rs` resolution actions |
| §11 Versioning/trash/retention | `versions/` + `trash/` preservation, Rust `retention.rs` prune |
| §13 UI direction | Dark-first, electric blue/cyan in native app sources |
| §18 Monorepo + CI | `apps/`, `crates/`, `docs/`, GitHub Actions (Python CLI/Rust/macOS) |

Details: [`docs/architecture.md`](docs/architecture.md).

## Decisions settled 2026-12-22

- Hardware: Samsung Galaxy S25 + MacBook Air 13" M4 + existing portable SSD
  (model/size still to note; it already reads/writes on both devices, so the
  shared filesystem is effectively exFAT).
- No encryption at rest in v1 ([ADR 0001](docs/adr/0001-encryption-at-rest.md)).
- Local Wi-Fi only in v1; remote sync deferred
  ([ADR 0002](docs/adr/0002-remote-connectivity.md)).
- Target: CI green for Python, Rust, and macOS.
- Rust engine is the single source of truth; Python CLI is a thin
  UniFFI wrapper and the duplicated Python engine is deleted
  ([ADR 0003](docs/adr/0003-rust-source-of-truth.md), 2026-12-23).
  Breaking: hashing is BLAKE3 (was BLAKE2b-256 in Python, so old
  checkpoints re-plan), and release artifacts are trimmed to macOS arm64 (app +
  Python CLI tarball bundling the native library + `SHA256SUMS`).

## Next steps (plan §19–§20)

1. Run the macOS app on the MacBook Air M4, first against throwaway folders,
   then against a test folder on the SSD. (Also first real compile/run of
   the auto-update checker.)
2. Dry-run the release workflow, then cut the first `v0.2.0` tag — see
   `docs/releasing.md`.
3. Build the Android app and test it on the S25, including background
   backup under Samsung One UI.
4. Re-run the full performance profile (50k files, multi-GB video) on the
   real SSD/S25; abrupt-unplug test on hardware.

## License

TBD — no license chosen yet. All rights reserved by the author until one is added.
