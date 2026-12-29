# SyncFlow

Keeps one folder the same on your Android phone, your Mac and a portable SSD.
Files move directly between your devices. There is no cloud.

- [Guide](docs/guide.md): use the apps
- [Development](docs/development.md): how it works, build, test, release
- [Security](SECURITY.md): what is protected, and how to report a problem

## What works

- **Two-way sync** between phone, Mac and SSD, over the local network, a USB cable or the drive itself
- **Automatic sync** soon after files change, if you turn it on; a sync can be paused and resumed
- **Deletions are approved** by you; replaced and deleted files can be restored for 30 days, within a size limit you choose
- **Edited on both sides**: both versions are kept, and you choose one in the app
- **Safe copies**: resumable, and checked before they replace anything
- **Pairing** by QR code or typed code; connections are encrypted
- **In the apps**: file previews (pictures, music, videos, PDF), search and filters, duplicate cleaning, statistics, recently deleted files, daily SSD sync, update check

## To do

**Before daily use**
- [ ] Test on real devices: phone to Mac, phone to SSD, and unplugging mid-sync
- [ ] Measure speed with a large library on the real SSD
- [ ] Sign and notarize the Mac app (needs a paid Apple account)
- [ ] Choose a license

**Features**
- [ ] Sync outside the local network
- [ ] Encrypt files on the SSD

**Known issues**
- [ ] Links (symlinks) and empty folders are not synced
- [ ] A file whose name the other device cannot store (such as `a:b.txt` on a phone) is not synced until it is renamed; the app says so

## Layout

| Folder | Contents |
|---|---|
| `crates/sync-engine` | The sync engine and the logic both apps share, in Rust |
| `apps/android`, `apps/macos` | The apps |
| `scripts` | Build, release and version scripts |
