# Guide

Keep a separate backup of important files: the apps are still new.

## Set up

Each device has one sync folder, `SyncFlow` by default: in your home folder on
the Mac, in internal storage on the phone. Change it on the device's card.
Android asks for access to all files.

**Phone and Mac**, on the same network:

1. Mac: **+** → **Computer or phone** → show the QR code.
2. Phone: **+** → **Computer or phone** → scan it.

You can also type the address and the code. A code works once, for 10 minutes,
and stops after five wrong tries; then show a new one.

**SSD or USB drive**: plug it in, press **+** → **SSD or USB drive** and choose a
folder. Do this on each device, with the same folder.

**USB cable**: connect the phone to the Mac with SyncFlow running, unlock it and
accept when Android offers to open SyncFlow. No developer options are needed.

## Sync

Press **Sync** on a device's card.

| Since the last sync | Result |
|---|---|
| Added, edited or renamed on one side | The same change on the other |
| Deleted on one side | You choose: delete or keep |
| Edited on both sides | Both kept, until you choose one under **Devices**. The older one is called `name.syncflow-conflict-<time>.ext` |
| Deleted on one side, edited on the other | The edited file is kept |

The first sync only adds files. **Pause** stops a sync and **Resume** continues
where it stopped. So does **Sync** after an interruption. If the folder is reported as in use after a crash,
wait two minutes.

**Settings to know**

- **Sync automatically** (off at first): sync soon after a file changes, once you
  have synced a device by hand. Deletions still ask, and a paused device waits.
  Turn it on on both devices: each one sends its own changes. On the phone this
  takes about a minute while SyncFlow is open, and 15 minutes or more while hidden.
- **Reachable while open**: paired devices can start a sync with this one.
- **Reachable in the background** (phone): the same while the app is hidden, with
  a notification. Without it, only a sync already running is finished.
- **Phones over USB** (Mac, off at first): sync over the cable. The Mac then
  switches *any* Android phone you plug in, which stops file transfer and `adb`.
- **Daily SSD sync**: on the phone while charging, on the Mac while SyncFlow runs.
- **Ignored files**: patterns separated by commas, such as `*.tmp, cache/*`. Set
  the same on every device: the one that starts a sync decides.

Files are encrypted while they travel between the apps, not where they are stored.

## Get a file back

**Deleted**: Settings → **Recently deleted** → **Restore**.

**Replaced**: Settings → **Earlier versions** → **Restore**. The version it
replaces is kept in turn. Look on the device where the file was replaced: that is
where the copy is. On an SSD, copies are in the hidden `.syncflow` folder, under
`versions/` and `trash/`.

Copies older than 30 days, of both kinds, are removed after a sync.

## Replace a device

- **Lost phone**: remove it on every device it was paired with. This stops it
  syncing, but erases nothing on it.
- **New phone or Mac**: install, choose a folder, pair, then sync.
- **New SSD**: copy everything from the old one, including `.syncflow`, then add
  the new folder.

If you are asked about deletions you did not make, choose **Keep**.

## When something goes wrong

| You see | Do |
|---|---|
| A device stays offline | Open SyncFlow on it, use the same Wi-Fi, and check **Reachable while open**. Guest networks often block devices from each other |
| Wrong pairing code, or pairing not offered | Show a new code; each works once, for 10 minutes |
| It no longer accepts this device | Remove it on both devices, then pair again |
| The folder is in use | Another sync is running, or one crashed: wait two minutes |
| A name cannot be stored | Rename the file without `< > : " \| ? * \` |

## Command line

Needs Python 3.11+. Download it from the releases page and run `./syncflow`, or
[build it](development.md#build). `--help` lists every command.

```sh
syncflow plan ~/Photos /Volumes/SSD/Photos      # preview
syncflow sync ~/Photos /Volumes/SSD/Photos      # backup
syncflow sync A B --mode two-way
syncflow conflicts list B
syncflow prune B --max-versions 5 --dry-run     # free space
```

| Mode | Does |
|---|---|
| `backup` (default) | Copies to the destination; never deletes there |
| `mirror` | Makes the destination identical; asks before deleting |
| `two-way` | Changes and deletions go both ways |

Between two computers:

```sh
syncflow serve ~/Files --pair                              # shows a code
syncflow pair <address> 49320 <code>                       # on the other one
syncflow peer-sync ~/Files <address> 49320 --mode two-way
```

The connection is encrypted. To use your own certificate, give `--cert` and
`--key` to `serve` and `--cafile` to `pair` and `peer-sync`; `--plaintext` on
both sides turns encryption off. A computer paired with an older version must
be paired again.

Exit codes: `0` success, `1` failures or conflicts, `2` wrong usage or cancelled.
