# SyncFlow — Product & Technical Plan

**Document type:** Product vision, requirements, architecture and v1 roadmap  
**Status:** Working plan — architecture decisions to validate through prototypes  
**Product name:** SyncFlow  
**Positioning:** Your files. Every device. One flow.

---

## 1. Abstract

SyncFlow is a cross-platform personal file synchronization and management ecosystem for Android, macOS and external storage.

Its purpose is to let the user browse, select, synchronize and manage files between a phone, a Mac and an external SSD using whichever connection is available: direct USB storage, USB device-to-device connection, local Wi-Fi or remote internet.

The external SSD is the portable central library and shared storage destination. It is not tied to one permanent host computer. When the SSD is connected to an Android phone or a Mac, SyncFlow should recognize the same library, its portable metadata, previous synchronization relationships and activity history.

Users can select files and folders on the current device and on connected destinations, choose how each folder should synchronize, run synchronization, inspect previous runs and resolve conflicts or duplicate-file issues.

SyncFlow should provide a cloud-like experience while keeping the user's files under their control. It should be local-first, privacy-focused, reliable, resumable and independent of mandatory third-party cloud file storage.

### Core principles

- The SSD is a portable shared library and can be used by more than one device.
- Android and macOS are both first-class SyncFlow endpoints.
- No single computer is a mandatory permanent hub.
- Each device runs a native client and uses a shared synchronization engine.
- The same library and portable sync history should be recognized when the SSD moves between devices.
- Direct phone-to-SSD backup is a core use case, not a later optional feature.
- Sync operations must be explicit, understandable and recoverable.
- Conflicts and duplicates must be visible; SyncFlow must not silently discard user data.
- Local connections should be preferred when available; remote connectivity should be supported from the beginning.
- No mandatory cloud storage for personal files.

---

## 2. Product Vision and Typical Use

SyncFlow should make it easy to connect any two supported endpoints and manage their files through one consistent interface.

### Scenario A — Android phone connected directly to the SSD

1. Connect the Samsung Galaxy S25 to the external SSD using USB-C.
2. Open SyncFlow.
3. SyncFlow detects the connected storage and asks for or uses the required Android storage permission.
4. The user browses accessible phone files and SSD files.
5. The user selects files or folders, chooses a sync relationship and starts the operation.
6. SyncFlow transfers data directly between the phone and SSD.
7. The user can inspect progress, errors, duplicates and previous sync runs.
8. Later, when the SSD is connected to the Mac, the Mac recognizes the same library and the phone's completed sync activity.

### Scenario B — Mac connected directly to the SSD

1. Connect the SSD to the Mac.
2. Open SyncFlow.
3. SyncFlow detects and identifies the SSD library.
4. The user browses Mac files and SSD files.
5. The user selects content and starts synchronization.
6. SyncFlow records the operation in portable SSD metadata and local Mac history.
7. The user can inspect previously synchronized items and folders.

### Scenario C — Android phone connected to the Mac by USB

1. Connect the phone to the Mac using a supported USB cable.
2. Open SyncFlow on the available devices.
3. The devices establish a trusted connection using a supported USB communication mechanism.
4. The user browses accessible content on both devices.
5. The user selects source and destination folders and starts synchronization.
6. SyncFlow transfers files directly between phone and Mac, without requiring the SSD to be connected.

### Scenario D — Android phone and Mac connected over a network

1. Both devices run SyncFlow and are paired.
2. They discover each other over local Wi-Fi or connect remotely over the internet.
3. The user sees the other device as an available endpoint.
4. The user browses accessible folders, selects content and starts synchronization.
5. SyncFlow prefers a direct local network path when possible.
6. Remote connectivity uses an established secure connectivity solution or a carefully scoped relay approach.
7. Transfers are encrypted, resumable and verified.

### Expected consistency

The interface and synchronization concepts should remain consistent across all four scenarios. The available folders and connection methods may differ because of operating-system permissions and hardware capabilities, but the user should not need to learn a different workflow for every connection type.

---

## 3. Product Requirements

### 3.1 Device and storage discovery

SyncFlow should:

- Detect the current device and identify its platform.
- Detect supported external storage when connected.
- Identify a SyncFlow SSD library using a stable library identifier rather than relying only on its volume name.
- Detect trusted SyncFlow devices over supported USB and network connections.
- Show device name, connection method, availability and trust status.
- Show SSD capacity, free space and availability where the platform exposes this information.
- Handle SSD disconnection and reconnection safely.
- Distinguish a known library from an unrecognized drive.
- Allow a user to rename devices and revoke trust.

### 3.2 File browsing and selection

Users should be able to:

- Browse files and folders on the current device.
- Browse files and folders on connected devices and storage where permissions allow.
- Select individual files, multiple files or entire folders.
- Select a source and destination for a sync relationship.
- Filter and search indexed content.
- See file size, type, modification date and relevant sync status.
- Preview common file types where practical.
- Review previously synchronized files and folders.

The app must clearly indicate when a folder is unavailable because a device is disconnected or permission has been revoked.

### 3.3 Synchronization

The engine should support:

- One-way and two-way synchronization.
- Selective folder and file synchronization.
- Incremental synchronization.
- File comparison and change detection.
- Chunked and resumable transfers.
- Integrity verification after transfer.
- Transfer queue, pause, resume and cancellation.
- Conflict detection and resolution.
- Duplicate identification.
- Safe deletion and version recovery.
- Portable sync manifests stored on the SSD.
- A history of completed and failed sync runs.

### 3.4 Status and issue visibility

The user should always be able to see:

- Currently connected devices.
- Available storage destinations.
- Active synchronization jobs.
- Per-job and per-file progress.
- Recently completed synchronization runs.
- Failed, paused or waiting transfers.
- Conflicts and duplicate candidates.
- Missing-device or permission issues.
- SSD capacity and storage warnings.
- Actions required from the user.

SyncFlow must not silently hide a failed transfer or mark a file as synchronized before its content has been verified.

---

## 4. Synchronization Modes

Synchronization behavior must be configured per folder relationship, not globally.

| Mode | Direction | Deletion behavior | Primary use |
|---|---|---|---|
| **Backup (Send-Only)** | Source to destination | Source deletions do not automatically delete destination copies | Phone camera backup |
| **Two-Way Sync** | Both directions | Deletions propagate according to conflict and recovery rules | Documents and working folders |
| **Mirror (Receive-Only)** | Destination/source of truth to receiving endpoint | Destination state is reflected on the receiving endpoint | Copying an SSD music folder to a phone |

The interface should describe the source and destination clearly so that users understand which side controls changes.

### Deletion and conflict rules

- Backup mode must protect destination copies from ordinary source deletions.
- Two-way mode must represent deletions as tracked changes and apply them according to the relationship's policy.
- Mirror mode must warn users that destination changes can remove files from the receiving endpoint.
- Conflicting edits must not be silently overwritten.
- When a conflict occurs, preserve both versions until the user or a clearly configured policy resolves it.
- Provide a recoverable trash/version history with configurable retention and storage limits.

---

## 5. System Architecture

### 5.1 Architecture overview

SyncFlow should use a peer-to-peer, multi-endpoint architecture.

Android, macOS and external storage are endpoints. Any supported device can initiate a synchronization operation with another reachable endpoint. The SSD is a portable shared library, not a drive permanently owned by the Mac.

A shared synchronization engine should implement common logic, while native applications handle platform-specific file access, permissions, device discovery and user interface.

### 5.2 Main components

#### Android client

- Native Kotlin application.
- Jetpack Compose interface.
- Android storage and media integrations.
- External USB storage access through supported Android APIs.
- Background work scheduling and user-visible transfer notifications.
- Network and USB device communication adapters.
- Local metadata database and cache.

#### macOS client

- Native Swift application using SwiftUI.
- File system access and security-scoped permissions.
- External volume detection and monitoring.
- Network and USB device communication adapters.
- Local metadata database and cache.
- Optional menu-bar status and transfer controls.

#### Shared synchronization engine

Preferred implementation: Rust.

Responsibilities:

- File comparison and change detection.
- Sync relationship evaluation.
- Transfer scheduling and chunking.
- Resume and retry logic.
- Hashing and integrity checks.
- Conflict detection.
- Duplicate candidate detection.
- Manifest generation and reconciliation.
- Portable metadata reading and writing.
- Recovery and transaction coordination.

Use UniFFI or another suitable binding mechanism to expose the engine to Swift and Kotlin. Validate the integration approach with early prototypes.

#### Connection adapters

Provide separate adapters for:

- Direct Android-to-SSD access.
- Direct Mac-to-SSD access.
- Android-to-Mac USB communication.
- Local Wi-Fi peer communication.
- Remote internet peer communication.

All adapters should expose a common transfer and endpoint interface to the shared engine. A connection adapter should not define separate synchronization semantics.

---

## 6. Portable SSD Library

### 6.1 Role of the SSD

The SSD is the portable central library and shared storage destination. It should retain enough metadata for another SyncFlow installation to recognize the library and understand its synchronization history.

The SSD must not depend on a database that exists only on the Mac.

### 6.2 Portable library contents

A proposed directory structure:

```text
/SyncFlow/
  library.json
  /data/
    /Photos/
    /Videos/
    /Documents/
    /Music/
    /Other/
  /manifests/
    /devices/
    /relationships/
    /snapshots/
  /history/
  /versions/
  /trash/
  /staging/
  /journal/
```

The exact layout is subject to prototype validation. User files may be stored in a user-friendly folder structure, while internal metadata remains in a clearly separated SyncFlow directory.

### 6.3 Metadata model

The SSD should contain portable metadata such as:

- Stable library ID.
- Library format and schema version.
- Device IDs and human-readable names.
- Sync relationship IDs and folder mappings.
- Last successful sync checkpoints.
- File manifests and content hashes.
- Version and deletion records.
- Transaction journal and recovery markers.
- Metadata needed to detect stale or incomplete operations.

Sensitive credentials and private device keys should not be stored in plaintext on the SSD.

### 6.4 Local databases

Each device should maintain its own local database and cache. The SSD should hold portable manifests and journaled metadata, not a live shared SQLite database that multiple platforms open concurrently.

SQLite can be used locally on each device. Portable metadata updates on the SSD should use atomic replacement where supported, transaction journals and recovery procedures.

### 6.5 Simultaneous access

The design must account for the possibility that more than one device can access the SSD at the same time.

- Use a library-level ownership or lease mechanism.
- Use lock files or another validated coordination method.
- Use unique transaction IDs and journaled writes.
- Detect stale locks after crashes or unplugging.
- Never assume that a lock file alone provides perfect cross-platform mutual exclusion.
- Test behavior with two devices attempting to modify the same library.
- If safe coordination cannot be guaranteed on a given filesystem or connection, prevent concurrent writes and explain why.

A portable SSD does not automatically make concurrent multi-writer access safe. The first implementation should favor safe serialized writes over simultaneous write performance.

---

## 7. Filesystem and Encryption Strategy

The requirement to connect the same SSD directly to Android and macOS creates a filesystem trade-off.

- APFS provides strong macOS integration but is not natively writable by standard Android storage APIs.
- exFAT is broadly practical for removable storage shared between Android and macOS, but it lacks some of the durability and transactional properties expected from a database filesystem.
- A live SQLite WAL database should not be shared directly from an exFAT volume between devices.

### Proposed v1 direction

Evaluate exFAT as the shared SSD filesystem, with:

- Local SQLite databases on each device.
- Portable manifests and journaled metadata on the SSD.
- Atomic file replacement where supported.
- Hash verification and interrupted-write recovery.
- A serialized write protocol.
- Thorough abrupt-disconnect and crash testing.

### Encryption at rest

Encryption must be part of the design, not an afterthought.

Possible approaches to evaluate:

1. Platform- or drive-level encryption where it is compatible with both Android and macOS.
2. Client-side encrypted file storage or encrypted containers that can be accessed by both SyncFlow clients.
3. A documented v1 limitation if a fully cross-platform encrypted SSD format cannot be delivered safely.

The decision must consider direct Android access, performance, recovery-key handling, interoperability and what happens if a device is lost.

TLS or another secure transport protects data in transit; it does not protect a lost SSD. Device keys should be kept in Android Keystore and macOS Keychain. Recovery procedures must be documented.

---

## 8. Connectivity

### 8.1 Connection priorities

| Connection | Purpose | Priority |
|---|---|---|
| Direct USB-C phone to SSD | Direct backup and file synchronization | P0 |
| Direct USB-C Mac to SSD | Direct storage access and synchronization | P0 |
| Local Wi-Fi phone to Mac | Peer-to-peer synchronization | P0 |
| Remote internet phone to Mac | Synchronization away from the local network | P0 |
| Phone to Mac over USB | Direct device-to-device transfer | P1 |
| Bluetooth LE | Discovery or pairing assistance | P2 |

Bluetooth LE should not be used for bulk file transfers. It may help discover or pair devices, after which SyncFlow should use USB or Wi-Fi for data transfer.

### 8.2 Remote connectivity

Avoid building a custom NAT traversal and relay platform for the first release unless prototypes show that existing options cannot meet requirements.

Evaluate:

- Tailscale/WireGuard for a private network between trusted devices.
- iroh as a Rust-native peer connectivity option with QUIC-based transport and relay support.

The choice should be made after testing Android and macOS integration, device authentication, connection recovery, relay behavior, operational cost and user experience.

If a relay is used, it should forward encrypted traffic rather than store personal files. Relay abuse prevention, quotas and cost controls still need to be considered.

### 8.3 Discovery and pairing

- Use QR-code pairing or another secure out-of-band method.
- Use Bonjour/mDNS for local discovery where appropriate.
- Verify device identity before exposing files.
- Store credentials securely in platform key stores.
- Allow trusted devices to be renamed and revoked.
- Never treat discovery alone as authentication.

---

## 9. File Transfer, Integrity and Recovery

### Transfer requirements

- Chunk large files into resumable transfer units.
- Persist transfer checkpoints.
- Resume interrupted transfers after app restart, device reconnection or SSD reconnection.
- Verify completed content before recording a successful sync.
- Use BLAKE3 or another benchmarked cryptographic hash for integrity.
- Avoid unnecessary full-file rehashing when reliable cached metadata can be used, but revalidate when needed.
- Consider content-defined chunking such as FastCDC only if benchmarks demonstrate a meaningful benefit.

### SSD disconnection

When the SSD disconnects:

1. Stop new writes immediately.
2. Safely pause active transfers.
3. Mark incomplete transactions in the journal.
4. Do not redirect writes to internal storage silently.
5. Preserve the queue and transfer checkpoints.
6. On reconnection, identify the library and recover or roll back incomplete operations.
7. Verify affected files before continuing.

### External edits

Users may change files directly in Finder or another file manager. SyncFlow must reconcile those changes.

- Use FSEvents on macOS as a helpful signal, not the only source of truth.
- Perform reconciliation scans after reconnects and after missed-event conditions.
- Use file identity/inode hints where available, plus size, timestamps and hashes, to identify likely moves or renames.
- Detect additions, modifications and deletions.
- Define how externally modified files affect active sync relationships.
- Ignore known operating-system noise, including `.DS_Store`, AppleDouble `._*` files, `.Spotlight-V100`, `.Trashes` and `.fseventsd`, with configurable rules where necessary.

---

## 10. Duplicate and Conflict Management

SyncFlow should distinguish between:

- **Exact duplicate:** content hashes match.
- **Name collision:** filenames match but content differs.
- **Sync conflict:** both sides changed the same logical file since the last common checkpoint.
- **Potential duplicate:** content may be equivalent but cannot yet be safely confirmed.

### User experience

When an issue needs a decision:

- Show both file locations.
- Show file size, modified date and relevant preview information.
- Clearly indicate whether content is identical or different.
- Offer safe actions such as keep both, keep one, compare or postpone.
- Never delete the only copy without explicit user confirmation.
- Record the resolution in sync history.

The dashboard should show the number of unresolved issues and provide a direct route to review them.

---

## 11. Versioning, Trash and Backup Safety

- Maintain recoverable versions for configured folders.
- Use per-folder retention rules.
- Support maximum version count and/or storage quotas.
- Warn before version history consumes excessive SSD space.
- Provide a recoverable trash for protected deletions.
- Clearly distinguish synchronization from independent backup.
- Track the last successful backup to another destination if the user configures one.
- Provide storage health information when the drive or enclosure exposes reliable SMART data.
- Warn when the SSD is running low on space or a configured backup is overdue.

A second physical or encrypted remote backup is still recommended. Version history on the same SSD does not protect against SSD failure, theft or loss.

---

## 12. Platform Constraints

### 12.1 Android

Target device for initial development and testing: Samsung Galaxy S25.

Account for:

- Android storage permissions and scoped storage.
- Storage Access Framework for user-selected folders.
- MediaStore for supported media collections.
- The additional restrictions and review implications of `MANAGE_EXTERNAL_STORAGE`, especially if public distribution is considered later.
- WorkManager constraints and Android foreground-service rules.
- Android 14+ data-sync foreground service restrictions and execution limits.
- Samsung One UI battery management and background restrictions.
- USB host/OTG behavior and supported external filesystem access.
- Permission revocation and unavailable folders.

Test background camera backup on the actual S25 early. Do not promise uninterrupted background operation without real-device evidence. Explain any battery optimization settings the user may need to change.

### 12.2 macOS

Account for:

- App Sandbox and file access entitlements where applicable.
- TCC privacy prompts and security-scoped bookmarks.
- Removable volume access.
- Code signing and notarization.
- Helper or menu-bar service lifecycle if needed.
- Sleep behavior during active transfers.
- FSEvents limitations and reconciliation.
- Ignoring macOS metadata and system folders.
- Safe handling of SSD removal and remounting.

Use a sleep-prevention assertion only while a transfer requires it, and release it promptly afterward.

### 12.3 USB phone-to-Mac

Do not assume that a normal USB cable automatically exposes a general-purpose file channel between Android and macOS.

Prototype the supported Android USB mode and macOS-side communication mechanism. Keep this adapter separate from the common synchronization engine. If the implementation is unreliable or too restrictive, retain Wi-Fi as the primary phone-to-Mac path and introduce USB later.

---

## 13. UI and UX Direction

The visual direction is inspired by the clarity and polish of Revolut, without copying its interface.

### Design principles

- Dark-first interface with optional light theme.
- Deep charcoal or navy surfaces.
- Electric blue and soft cyan accents.
- Rounded cards and restrained translucent/glass surfaces.
- Clear typography and minimal line icons.
- Smooth, responsive transitions.
- Subtle connected-device and synchronization animations.
- Haptics where appropriate.
- Reduced-motion support.
- Maintain readability and performance; visual effects must not obscure file information or block operations.

### Main navigation

1. **Home**
   - Current device.
   - Connected devices and storage.
   - Connection status.
   - Active sync jobs.
   - Recent activity.
   - Issues requiring attention.

2. **Files**
   - Browse current device, connected devices and SSD.
   - Search and filter.
   - Select files and folders.
   - Show sync status and available actions.

3. **Sync**
   - Create or edit folder relationships.
   - Choose source and destination.
   - Select Backup, Two-Way or Mirror.
   - Configure exclusions and schedules.
   - Start, pause, resume or cancel sync.

4. **Activity**
   - Previous sync runs.
   - File-level history.
   - Transfer progress.
   - Errors and recovery.
   - Conflict and duplicate review.

5. **Devices**
   - Trusted devices.
   - Connection type and status.
   - Pairing and revocation.
   - Device details and permissions.

### UI priority

The first UI should prioritize scannability and operational clarity:

- Which devices are connected?
- Which storage is available?
- What is being synchronized?
- How far has it progressed?
- What failed?
- What needs a user decision?

Advanced glass effects and animated bubbles should follow engine reliability, not delay it.

---

## 14. Security and Privacy

- Pair devices explicitly.
- Authenticate every trusted endpoint.
- Encrypt network traffic.
- Store device secrets in Keychain and Android Keystore.
- Protect SSD data at rest through a validated cross-platform approach.
- Sign application releases and update packages.
- Support device revocation.
- Design key rotation and recovery.
- Do not store personal files in a mandatory cloud service.
- Keep telemetry disabled by default or strictly opt-in.
- Avoid exposing file names or personal metadata through remote coordination services.
- Protect any relay from unauthorized use with authentication, quotas and abuse controls.

### Recovery scenarios to design

- Phone lost or factory-reset.
- Mac replaced or reinstalled.
- Device key lost.
- SSD moved to a new device.
- SSD library metadata damaged.
- SSD disconnected during a write.
- User forgets an encryption recovery key.

A new host should be able to recognize and recover the library through a documented ownership-transfer process. Device identity and library identity must be separate so a Mac replacement does not require re-uploading or duplicating all files.

---

## 15. Feature Priorities

### P0 — Core v1

- Android and macOS native clients.
- Portable SSD library detection and recognition.
- Direct Android-to-SSD synchronization.
- Direct Mac-to-SSD synchronization.
- Local Wi-Fi phone-to-Mac synchronization.
- Remote phone-to-Mac synchronization.
- Device pairing and trusted-device management.
- File and folder browsing/selection.
- Backup, Two-Way and Mirror modes.
- Transfer queue with pause, resume and cancellation.
- Chunked transfers and integrity verification.
- Portable manifests and sync history.
- SSD disconnect and recovery handling.
- Conflict and duplicate detection.
- Recoverable deletion/versioning with retention limits.
- Clear dashboard status and issue handling.
- Secure transport and an encryption-at-rest strategy.

### P1 — Reliability and usability expansion

- Phone-to-Mac USB transfer, if prototype validates it.
- Better search and file previews.
- Advanced reconciliation of external Finder changes.
- More detailed activity and history views.
- Storage health and backup reminders.
- Improved scheduling and background backup controls.

### P2 — Media and advanced features

- Rich photo and video gallery.
- Album and media organization.
- Advanced music organization and playlists.
- BLE-assisted discovery.
- Advanced duplicate review and cleanup tools.
- Additional endpoint types and storage targets.

A full music player and a complete media gallery should not be required for the first release. Basic file synchronization and camera-roll backup take priority.

---

## 16. Performance and Acceptance Targets

The plan must establish measurable targets before implementation is considered complete. Initial values below are proposed targets to validate and refine through prototypes.

| Area | Initial target or test |
|---|---|
| Test library | 50,000 files, mixed sizes and folder depths |
| Small-file test | Large batches of small files and nested folders |
| Large-file test | Multi-gigabyte video files |
| Transfer integrity | Every completed transfer passes hash verification |
| Interrupted transfer | Resume without restarting the entire file |
| SSD unplug | No silent redirection or falsely successful sync |
| Recovery | Journal can recover or roll back incomplete operations |
| Duplicate handling | Exact duplicates are identified without data loss |
| External edits | Reconciliation detects additions, changes, moves and deletions |
| Battery | Measure S25 idle and active-sync drain on real hardware |
| Throughput | Benchmark USB and local Wi-Fi separately |
| Indexing | Measure initial scan and incremental scan times |
| Reliability | Repeated disconnect, crash, low-space and permission-loss tests |

Do not choose chunk size, hashing strategy, scan strategy or database schema solely by assumption. Benchmark them against representative libraries.

---

## 17. Development Roadmap

The earlier 12–16 week estimate is not a reliable estimate for the expanded multi-endpoint scope. Use milestone-based planning, with a rough 6–10+ month range for one experienced full-time developer depending on networking, filesystem and background-sync findings. This is a planning range, not a delivery commitment.

### Phase 1 — Architecture decisions and technical prototypes (approximately 3–5 weeks)

- Confirm endpoint and connection model.
- Prototype Android direct SSD access.
- Validate the shared SSD filesystem.
- Prototype portable manifests and journal recovery.
- Test phone-to-Mac local network transfer.
- Compare Tailscale/WireGuard and iroh for remote connectivity.
- Validate USB phone-to-Mac feasibility.
- Establish performance test library and baseline metrics.

**Exit criteria:** Prove direct phone-to-SSD and Mac-to-SSD access, safe metadata portability and at least one viable phone-to-Mac network path.

### Phase 2 — Shared engine and storage reliability (approximately 5–8 weeks)

- Implement Rust engine foundations.
- Implement file indexing and manifests.
- Implement folder relationships and sync modes.
- Implement chunked/resumable transfers.
- Implement hashing and integrity verification.
- Implement portable journal and recovery.
- Implement SSD disconnect handling.
- Implement duplicate and conflict model.

**Exit criteria:** Headless engine can complete and recover representative sync operations across the SSD and endpoint test harnesses.

### Phase 3 — Native application foundations (approximately 5–8 weeks)

- Android application shell and permissions.
- macOS application shell and file permissions.
- Shared engine bindings.
- Device identity and pairing.
- Storage and endpoint discovery.
- File browsing and selection.
- Dashboard, device list and transfer queue.

**Exit criteria:** Both apps can browse supported locations and initiate basic sync jobs through the shared engine.

### Phase 4 — Connectivity and core user workflows (approximately 5–8 weeks)

- Direct Android-to-SSD workflow.
- Direct Mac-to-SSD workflow.
- Local Wi-Fi phone-to-Mac workflow.
- Remote connectivity.
- Camera-roll backup.
- Backup, Two-Way and Mirror rules.
- Activity history and issue review.
- Duplicate and conflict resolution.

**Exit criteria:** Core user scenarios work reliably on the actual S25, Mac and SSD.

### Phase 5 — Reliability, security and recovery (approximately 4–6 weeks)

- Real-device background testing.
- Crash and abrupt-disconnect testing.
- Low-storage and permission-loss handling.
- Finder external-edit reconciliation.
- Encryption and key-recovery validation.
- Device replacement and revocation.
- Performance and battery benchmarks.
- Security review.

**Exit criteria:** No known data-loss path in tested scenarios; recovery behavior is documented and repeatable.

### Phase 6 — Polish and private release (approximately 3–5 weeks)

- UI refinement and animation polish.
- Accessibility and reduced-motion support.
- Signed macOS distribution and notarization.
- Signed Android APK distribution.
- Update and release process.
- User documentation and recovery guide.
- Private beta testing.

**Exit criteria:** A signed private release with documented limitations, installation instructions and recovery procedures.

---

## 18. Repository and Technology Direction

### Proposed stack

| Area | Technology direction |
|---|---|
| Android | Kotlin, Jetpack Compose |
| macOS | Swift, SwiftUI |
| Shared engine | Rust |
| Native bindings | UniFFI or validated alternative |
| Local database | SQLite per device |
| Portable SSD metadata | Versioned manifests, journal and atomic snapshots |
| Local discovery | Bonjour/mDNS where appropriate |
| Network transport | QUIC/TLS or another benchmarked secure transport |
| Integrity | BLAKE3 candidate |
| Remote connectivity | Evaluate Tailscale/WireGuard and iroh |
| Source control | GitHub monorepo |
| CI/CD | GitHub Actions |
| Design | Figma |

### Repository structure

```text
syncflow/
  apps/
    android/
    macos/
  crates/
    sync-engine/
    storage/
    manifests/
    transfer/
    discovery/
    protocol/
  shared/
    schemas/
    test-fixtures/
  docs/
    architecture/
    decisions/
    security/
    user-guides/
  scripts/
  .github/
    workflows/
```

### CI/CD

- Rust formatting, linting and tests.
- Android lint, unit tests and builds.
- macOS lint, unit tests and builds.
- Cross-platform engine integration tests.
- Protocol and manifest compatibility tests.
- Transfer and recovery tests.
- Signed release artifacts.
- Release notes and versioning.

Keep the core engine bundled with each app. Use explicit protocol and manifest schema versions so clients can detect compatibility issues.

---

## 19. Key Architecture Decisions to Validate

These are not minor implementation details; they can reshape the system.

1. **Shared SSD filesystem:** Is exFAT acceptable for direct Android and macOS use, given its durability and metadata limitations?
2. **Encryption at rest:** What cross-platform encrypted storage model can safely support direct phone and Mac access?
3. **Concurrent SSD access:** Can the chosen locking and journal protocol safely coordinate two connected devices, or should v1 serialize writes?
4. **Remote networking:** Tailscale/WireGuard or iroh?
5. **USB phone-to-Mac:** Which supported transport works reliably across the target devices?
6. **Android permissions:** Which user-selected folders can be supported without relying on broad storage permissions?
7. **Background backup:** What reliability can actually be achieved on Samsung One UI?
8. **Recovery and ownership:** How does a new device take over a library when the previous device is lost?
9. **Version retention:** What default quotas and retention policies prevent the SSD from filling unexpectedly?

Do not finalize the storage and metadata implementation until the first three decisions have been tested.

---

## 20. Immediate Next Steps

Before building the full application:

1. Confirm the exact Mac model and macOS version.
2. Confirm the SSD model, capacity and current filesystem.
3. Test whether the S25 can mount and write to the SSD directly.
4. Prototype a portable library manifest that both Android and macOS can read and safely update.
5. Test simultaneous access and abrupt unplug recovery.
6. Prototype phone-to-Mac transfer over local Wi-Fi.
7. Compare remote connectivity options.
8. Establish a realistic test library and performance baseline.

The first engineering deliverable should be a small headless storage-and-transfer prototype, not a polished dashboard.

---

## 21. Product Definition

**SyncFlow is a personal, cross-platform file synchronization ecosystem.**

It connects Android phones, Macs and external storage through direct USB, local Wi-Fi and remote internet connections. Users can browse files across connected endpoints, choose what to synchronize, define per-folder synchronization behavior, monitor transfers and resolve issues.

The external SSD acts as a portable shared library whose files and synchronization metadata remain recognizable across supported devices. No single computer is required to be the permanent hub.

**The goal:** cloud-like convenience, direct device-to-device control, and ownership of personal files.
