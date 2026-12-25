# Replacing a device

> **Do not mirror or delete anything until the new device has its files.** A
> mirror from a new, empty folder would move the other side's files to the
> trash. Use Backup, in the direction of the device that needs the files.

## A lost or stolen phone

**First, revoke it** on every computer it was paired with:

- **Mac app:** Devices → Receive from Phone → Paired Devices → **Revoke**
- **Command line:** `python3 -m syncflow_engine device list`, then
  `device revoke <id>`. If `serve` was started with `--state-dir`, give the
  same `--state-dir` before `device`.

Revoking takes effect at once. It does not erase anything from the phone, and
SyncFlow does not encrypt files on the phone or the SSD.

## A new phone

1. Install SyncFlow and grant file access.
2. Connect the SSD and choose it on the Home tab. An existing library is
   recognised.
3. To bring files back, open **Files → SSD folder**, select them and copy them
   to the phone.
4. Pair with your computers again. Pairing tokens cannot be moved between
   phones.
5. Save your folder pairs and daily backup again.

If the old phone still works, revoke it after the new one is set up.

## A new Mac

1. Install SyncFlow and connect the SSD.
2. Recreate your folder pairs. To keep them and the app's history, copy
   `~/Library/Application Support/SyncFlow/appstate.json` from the old Mac
   before first opening the app, then re-add any folder it cannot open.
3. Pair the phone again, and pair again with other computers. Keychain tokens
   are not part of the file above.

## The SSD

- **Old drive still readable:** copy everything, including the `SyncFlow/`
  folder, to the new drive. The library keeps its identity and history.
- **Old drive lost:** create a library on the new drive and run a backup from
  each device. Old versions and trash from the lost drive are gone.

Then choose the new drive on the phone and update folder pairs on the Mac, as
the drive's path may differ. Check the preview before any two-way sync: with a
new path there is no record of the last sync, so differing files are reported
as conflicts.
