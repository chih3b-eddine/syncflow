# SyncFlow

Keeps one folder the same on your Android phone, your Mac and a portable SSD.
Files move directly between your devices. There is no cloud.

- [Guide](docs/guide.md): use the apps and the command line
- [Development](docs/development.md): how it works, build, test, release
- [Security](SECURITY.md): what is protected, and how to report a problem

## What works

- **Two-way sync** between phone, Mac and SSD, over the local network, a USB cable or the drive itself
- **Deletions are approved** by you; replaced and deleted files are kept
- **Edited on both sides**: both versions are kept
- **Safe copies**: resumable, and checked before they replace anything
- **Pairing** by QR code or typed code; connections are encrypted
- **In the apps**: file previews, search and filters, duplicate cleaning, statistics, recently deleted files, daily SSD sync, update check
- **Command line**: backup, mirror and two-way sync, a job queue, search and pruning

## To do

**Before daily use**
- [ ] Test on real devices: phone to Mac, phone to SSD, and unplugging mid-sync
- [ ] Measure speed with a large library on the real SSD
- [ ] Sign and notarize the Mac app (needs a paid Apple account)
- [ ] Choose a license

**Features**
- [ ] Sync automatically when files change (today: by hand, or daily for the SSD)
- [ ] Restore replaced versions in the apps (today: only deleted files)
- [ ] Resolve conflicts in the apps (today: delete the copy you do not want)
- [ ] Pause a sync in the apps (today: only stop)
- [ ] Sync outside the local network
- [ ] Encrypt files on the SSD

**Known issues**
- [ ] Links (symlinks) and empty folders are not synced
- [ ] A file whose name the other device cannot store (such as `a:b.txt` on a phone) is not synced until it is renamed; the app says so

## Layout

| Folder | Contents |
|---|---|
| `crates/sync-engine` | The sync engine, in Rust; everything else calls it |
| `apps/android`, `apps/macos` | The apps |
| `syncflow_engine` | The command line, in Python |
| `scripts` | Build, packaging and version scripts |
