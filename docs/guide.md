# Guide

Keep a separate backup of important files: the apps are still new.

## Set up

First add your devices, then add rules: each rule keeps two folders in sync.
Android asks for access to all files.

### Devices

**Phone and Mac**, on the same network:

1. Mac: **+** → **Computer or phone** → show the QR code.
2. Phone: **+** → **Computer or phone** → scan it.

You can also type the address and the code. A code works once, for 10 minutes,
and stops after five wrong tries; then show a new one.

**SSD or USB drive**: plug it in and press **+** → **SSD or USB drive**. Do this on
each device that uses it.

**USB cable**: connect the phone to the Mac with SyncFlow running, unlock it and
accept when Android offers to open SyncFlow. No developer options are needed.

### Rules

1. **Rules** → **+**, and choose the device and the folder on this one.
2. For a drive, choose its folder too. Folders that your other devices sync with the
   drive are suggested.
3. Choose the [mode](#sync-modes), and whether it syncs automatically.
4. With a phone or computer, open SyncFlow there: the rule is marked **Wants your
   answer**. Press **Review**, choose the folder on that device and accept. Nothing is
   copied before that, and the other device can use this folder only.

A device can have many rules, and one folder can be in several of them: phone → Mac and
Mac → SSD, for example. SyncFlow refuses, and says why:

- a folder inside the folder of another rule, or around it
- a mirror into a folder that also gets files from another rule
- your whole home folder, or all of the phone's storage

**…** on a rule changes or removes it, on both devices. Removing a rule deletes no files.
Changes apply at once, except one: a rule that becomes a mirror, or a mirror that changes
direction, waits until you accept it on the other device, because it can delete files
there. Until then it goes on as before.

**Browse** opens a rule's folder on this device: its files, its duplicates, and what was
deleted or replaced in it.

## Sync

Press **Sync** on a rule, or **Sync all**. With **Both ways**, the mode a new rule starts with:

| Since the last sync | Result |
|---|---|
| Added, edited or renamed on one side | The same change on the other |
| Deleted on one side | You choose: delete or keep |
| Edited on both sides | Both kept, until you choose one on the rule's card. The older one is called `name.syncflow-conflict-<time>.ext` |
| Deleted on one side, edited on the other | The edited file is kept |

### Sync modes

Each rule has a mode, and for Mirror and Backup a direction.

| Mode | Added or edited on the source | Deleted on the source | Changed on the target |
|---|---|---|---|
| **Both ways** | No source: both are equal, as above | | |
| **Mirror** | Copied | Deleted on the target, after you approve | Replaced; files only the target has are deleted, after you approve |
| **Backup** | Copied | Kept on the target | Edits to backed-up files are replaced; other files stay |

- **Backup** suits photos: free space on the phone and keep them on the SSD.
- In a mirror or backup, files that you delete or edit in the copy come back from the source.
  To delete on both sides from either device, use Both ways.
- **Mirror** asks before every deletion. **Delete in mirrors without asking** in Settings
  turns that off for syncs this device starts. It still asks the first time, and when more
  than 10 files and over a quarter of the target would go.
- Replaced and deleted files can be restored, see [below](#get-a-file-back).
- Going from Backup to Both ways copies what only the target has back to the source.
- Clean duplicates on the source: files removed only on the target are copied again.

### Good to know

With Both ways, the first sync only adds files. **Pause** stops a sync and **Resume** continues
where it stopped. So does **Sync** after an interruption. If the folder is reported as in use after a crash,
wait two minutes.

**Settings to know**

- **Sync automatically** (on each rule, off at first): with a phone or computer, soon
  after a file changes; with a drive, once a day if it is plugged in. Deletions still ask,
  and a paused rule waits. A device tells the other one when its files change, within
  about 15 seconds, and again when it is back after being away. A hidden phone does so only
  with **Reachable in the background**; otherwise it starts by itself after 15 minutes or
  more, or when you open SyncFlow.
- **Look for missed changes** (every hour at first): lists all folders and asks all devices
  now and then, in case a change went unnoticed.
- **Refresh** (the round arrow at the top; ⌘R on the Mac) looks for changes on all devices
  right away.
- **Reachable while open**: paired devices can start a sync with this one.
- **Reachable in the background** (phone): the same while the app is hidden, with
  a notification. Without it, only a sync already running is finished. If the phone's
  address changes while hidden, open SyncFlow on it once so the other device finds it again.
- **Phones over USB** (Mac, off at first): sync over the cable. The Mac then
  switches *any* Android phone you plug in, which stops file transfer and `adb`.
- **Reset settings to default**: files, rules and devices stay.
- **Ignored files**: patterns separated by commas, such as `*.tmp, cache/*`. Set
  the same on every device: the one that starts a sync decides.

Files are encrypted while they travel between the apps, not where they are stored.

## Get a file back

Open the rule with **Browse** → **Deleted**, on the device where the file was deleted or
replaced: that is where the copy is.

- **Deleted**: press **Restore**.
- **Earlier versions**: press **Restore**. The version it replaces is kept in turn.
- After you removed the rule: Settings → **From removed rules**.

On an SSD, copies are in the hidden `.syncflow` folder at the top of the drive, under
`folders/`, then `versions/` and `trash/`.

Copies of both kinds are deleted for good after 30 days. To use less space, set
Settings → **Space for old copies** on each device:

- The oldest copies go first, now and after each sync.
- A drive follows the limit of the device that syncs it, at its next sync.
- A deleted or replaced file larger than the limit cannot be restored.
- SyncFlow says how much a lower limit deletes before you accept it.

To delete copies yourself, on the device you are using:

- All of them: Settings → **Delete old copies now**. Copies on drives stay.
- One: open it in the list → **Delete for good**.

## Replace a device

- **Lost phone**: remove it on every device it was paired with. This stops it
  syncing, but erases nothing on it.
- **New phone or Mac**: install, pair, then add your rules.
- **New SSD**: copy everything from the old one, including `.syncflow` at its top,
  then add it like a new drive.
- **Uninstalling**: `.syncflow` in your home folder or at the top of the phone's storage
  stays, with your deleted files and earlier versions. Delete it if you do not need them.

If you are asked about deletions you did not make, choose **Keep**.

## Update from 1.0.0

Update SyncFlow on **all** your devices: a newer one refuses to sync with 1.0.0.

Your sync folder becomes a rule with each device and drive, with the same history, so
nothing is copied again. **Sync automatically** and **Daily SSD sync** are now set on each
rule. SyncFlow's own data moves out of your folder, to `.syncflow` in your home folder or at
the top of the phone's storage or drive.

## When something goes wrong

| You see | Do |
|---|---|
| A device stays offline | Open SyncFlow on it, use the same Wi-Fi, and check **Reachable while open**. Guest networks often block devices from each other |
| Wrong pairing code, or pairing not offered | Show a new code; each works once, for 10 minutes |
| Update SyncFlow on both devices | One still has an older version |
| It no longer accepts this device | Remove it on both devices, then pair again |
| The folder is in use | Another sync is running, or one crashed: wait two minutes |
| A name cannot be stored | Rename the file without `< > : " \| ? * \` |
