# SyncFlow for Android (planned)

No code here yet — this directory is reserved for the native Android client
described in the product plan (`docs/product-plan.md` §5.2, §12.1, §17
Phase 3+). The headless prototype in `syncflow_engine/` proves the sync
semantics this app will drive through the shared Rust engine.

Planned scope:

- Kotlin + Jetpack Compose, dark-first UI (plan §13): Home, Files, Sync,
  Activity, Devices.
- Target device for development/testing: Samsung Galaxy S25.
- Direct USB-C SSD access (core use case, plan Scenario A): detect and
  recognize the portable library, browse phone + SSD files, run
  backup/two-way/mirror relationships.
- Android storage integrations: Storage Access Framework for user-selected
  folders, MediaStore for media collections; avoid relying on
  `MANAGE_EXTERNAL_STORAGE`.
- Background work via WorkManager / foreground service within Android 14+
  data-sync limits; validate real behavior under Samsung One UI battery
  management on the actual S25 before promising background backup.
- Connection adapters: local Wi-Fi and remote peer sync to the Mac,
  QR-code pairing, device keys in Android Keystore.
- Local SQLite metadata/cache; portable state stays in the SSD library
  manifests/journal.

Open validations before building (plan §19–§20): S25 direct-SSD mount/write
test, shared SSD filesystem choice, encryption-at-rest model, background
backup reliability.
