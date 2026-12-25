# User guide

SyncFlow copies files between an Android phone, a Mac and a portable SSD.
There is no cloud: files move directly between your own devices.

> The Android and macOS apps have not been tested on real devices. Try them on
> copies of your files first, and keep a second backup of anything important.

See also [recovering files](recovery.md) and
[replacing a device](device-replacement.md).

## Modes

| Mode | What it does | Removes files? |
|---|---|---|
| Backup | Copies new and changed files to the destination | Never |
| Two-way | Updates both sides, including deletions | Yes, to the trash |
| Mirror | Makes the destination match the source | Yes, destination only, to the trash |

Start with Backup. Before a two-way or mirror run, check the preview.

A replaced or removed file is kept in SyncFlow's metadata folder, so it can be
[recovered](recovery.md). If a file changed on both sides since the last
two-way sync, both versions are kept as a *conflict* for you to settle.

A sync stops before writing if the destination drive is too full.

## The SSD library

A *library* is a drive or folder with a `SyncFlow/` folder inside. It gives the
drive an identity that survives renaming, and holds the sync history. Creating
one does not move or change your files.

- **Phone:** Home tab, choose the SSD folder, then *Create a SyncFlow library
  here*.
- **Command line:** `python3 -m syncflow_engine init-library <folder>`

A plain folder also works; its history goes in a hidden `.syncflow/` folder.

## Android

Grant *All files access* when asked. Allow notifications to see progress.

| Tab | Use it to |
|---|---|
| Home | Choose the phone and SSD folders, see drives, create a library |
| Files | Browse either side, search, review duplicates, copy selected items |
| Sync | Pick a mode, exclude patterns, sync, save folder pairs, schedule a daily backup |
| Activity | Read the history and settle SSD conflicts |
| Devices | Pair a computer, import its TLS certificate, forget it |

- **Queue:** syncs run one at a time. While one runs you can add more, pause
  or cancel an SSD sync, or clear the queue. A network sync cannot be paused
  or cancelled once it has started.
- **Long backups** show a notification and continue with the app closed.
  Android 15 limits this kind of background work to about six hours a day; an
  interrupted copy continues on the next run.
- **Daily backup** runs while charging, at a time Android chooses, and does
  nothing when the SSD is not connected.
- **Exclusions** are patterns such as `*.tmp` or `cache/*`, separated by commas.
- **Duplicates** are listed for review only. Delete them yourself if you wish.

## macOS

| Tab | Use it to |
|---|---|
| Home | See connected libraries and recent runs |
| Files | Browse, search, check duplicates, copy selected items to a folder |
| Sync | Save folder pairs, preview and run them |
| Activity | Read the history and settle conflicts |
| Devices | Sync with another computer, receive from the phone, revoke paired devices |

## Connect the phone to the Mac

1. On the Mac, open **Devices → Receive from Phone**, choose a folder and press
   **Start**.
2. On the phone, open **Devices**, scan the QR code and tap **Pair**.
3. On the phone, open **Sync** and tap **Sync with computer**.

**Encryption is off unless you set up a certificate.** Without one, use only a
network or cable you trust. See the [README](../README.md) for how to create a
certificate; give the certificate and key to the Mac, and only the certificate
to the phone.

**Over USB:** turn on USB debugging, run `adb reverse tcp:49320 tcp:49320` on
the computer, then tap **Use USB cable** on the phone.

## Old versions use space

Replaced and deleted files are kept until you prune them:

```sh
python3 -m syncflow_engine prune <folder> --max-versions 5 --dry-run
```

Remove `--dry-run` to delete. See `prune --help` for age and size limits.
