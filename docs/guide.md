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

This is how **Both ways** works, the mode every device starts with.

### Sync modes

Choose the mode on a device's card, on either device. The other one follows at the
next sync, and if both were changed the latest choice wins.

| Mode | Added or edited on the source | Deleted on the source | Changed on the target |
|---|---|---|---|
| **Both ways** | No source: both are equal, as above | | |
| **Mirror** | Copied | Deleted on the target, after you approve | Replaced; files only the target has are deleted, after you approve |
| **Backup** | Copied | Kept on the target | Edits to backed-up files are replaced; other files stay |

- **Backup** suits photos: free space on the phone and keep them on the SSD.
- **Mirror** asks before every deletion. **Delete in mirrors without asking** in Settings
  turns that off for syncs this device starts. It still asks the first time, and when more
  than 10 files and over a quarter of the target would go.
- Replaced and deleted files can be restored, see [below](#get-a-file-back).
- Going from Backup to Both ways copies what only the target has back to the source.
- Clean duplicates on the source: files removed only on the target are copied again.
- A mirror cannot also get files from another device, because each sync would undo the
  other. Passing them on works: phone → Mac → SSD.
- Both devices need a SyncFlow with modes. An older one is refused, except both ways.

### Good to know

With Both ways, the first sync only adds files. **Pause** stops a sync and **Resume** continues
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
- **Reset settings to default**: files, the sync folder and devices stay.
- **Ignored files**: patterns separated by commas, such as `*.tmp, cache/*`. Set
  the same on every device: the one that starts a sync decides.

Files are encrypted while they travel between the apps, not where they are stored.

## Get a file back

**Deleted**: Settings → **Recently deleted** → **Restore**.

**Replaced**: Settings → **Earlier versions** → **Restore**. The version it
replaces is kept in turn. Look on the device where the file was replaced: that is
where the copy is. On an SSD, copies are in the hidden `.syncflow` folder at the top
of the drive, under `folders/`, then `versions/` and `trash/`.

Copies of both kinds are deleted for good after 30 days. To use less space, set
Settings → **Space for old copies** on each device:

- The oldest copies go first, now and after each sync.
- A drive follows the limit of the device that syncs it, at its next sync.
- A deleted or replaced file larger than the limit cannot be restored.
- SyncFlow says how much a lower limit deletes before you accept it.

To delete copies yourself, on the device you are using:

- All of them: Settings → **Delete old copies now**. Copies on drives stay.
- One: open it under **Recently deleted** or **Earlier versions** → **Delete for good**.

## Replace a device

- **Lost phone**: remove it on every device it was paired with. This stops it
  syncing, but erases nothing on it.
- **New phone or Mac**: install, choose a folder, pair, then sync.
- **New SSD**: copy everything from the old one, including `.syncflow` at its top,
  then add the new folder.
- **Uninstalling**: `.syncflow` in your home folder or at the top of the phone's storage
  stays, with your deleted files and earlier versions. Delete it if you do not need them.

If you are asked about deletions you did not make, choose **Keep**.

## When something goes wrong

| You see | Do |
|---|---|
| A device stays offline | Open SyncFlow on it, use the same Wi-Fi, and check **Reachable while open**. Guest networks often block devices from each other |
| Wrong pairing code, or pairing not offered | Show a new code; each works once, for 10 minutes |
| It no longer accepts this device | Remove it on both devices, then pair again |
| The folder is in use | Another sync is running, or one crashed: wait two minutes |
| A name cannot be stored | Rename the file without `< > : " \| ? * \` |
