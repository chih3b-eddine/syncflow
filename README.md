# SyncFlow

Keeps folders in sync between your Android phone, your Mac and a portable SSD.
Files move directly between your devices. There is no cloud.

- [Guide](docs/guide.md): use the apps
- [Development](docs/development.md): how it works, build, test, release
- [Security](SECURITY.md): what is protected, and how to report a problem

## Build both apps

You need a Mac with Apple silicon. Nothing has to be installed first. From this
folder, with the version and the folder to put the apps in:

```sh
sh scripts/build-local.sh 1.2.3 ~/Desktop/SyncFlow
```

**Signing the Android app.** Android only updates an app with one signed with the
same key. The script asks whether to create a key and where to keep it: a folder
(`~/syncflow-signing` by default) with `release.keystore` and a random password in
`password.txt`. Keep that folder safe and private, back it up, and pass it from
then on:

```sh
sh scripts/build-local.sh 1.2.4 ~/Desktop/SyncFlow ~/syncflow-signing
```

If you answer no, the APK gets this Mac's debug key and does not install over one
signed with your own. To use a keystore you already have, name it
`release.keystore` and put its password in `password.txt` beside it.

This gives `SyncFlow.app` and `syncflow-v1.2.3-android-arm64.apk`, or
`...-arm64-debug.apk` with the debug key.

The script downloads the tools (a few GB, every time) and deletes them when it
ends. If Apple's Command Line Tools are missing, macOS asks to install them, and
they stay. The script accepts the Android SDK licences for you. Without Xcode 26,
the Mac app has the plain icon instead of the macOS 26 one.

## What works

- **Rules**: each keeps two folders in sync, between phone, Mac and SSD, over the local network, a USB cable or the drive itself
- **Three modes**: both ways, mirror, or a backup that keeps what you delete
- **Automatic sync** for the rules you choose; a sync can be paused and resumed
- **Deletions are approved** by you; replaced and deleted files can be restored for 30 days, within a size limit you choose
- **Edited on both sides**: both versions are kept, and you choose one in the app
- **Safe copies**: resumable, and checked before they replace anything
- **Pairing** by QR code or typed code; connections are encrypted
- **In the apps**: file previews (pictures, music, videos, PDF), search and filters, duplicate cleaning, statistics, recently deleted files, update check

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
