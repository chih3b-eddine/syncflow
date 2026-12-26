# Replacing a device

The first sync with a new device only adds files: an empty folder never causes
deletions elsewhere. A *new, empty sync folder on a device that was already
paired* is different: pair it again, or choose **Keep** if you are asked about
deletions you did not make.

## A lost or stolen phone

**First, remove it** on every computer it was paired with:

- **Mac app:** the phone's card → **⋯** → **Remove device**
- **Command line:** `python3 -m syncflow_engine device list`, then
  `device revoke <id>`. If `serve` was started with `--state-dir`, give the
  same `--state-dir` before `device`.

This takes effect at once. It does not erase anything from the phone, and
SyncFlow does not encrypt files on the phone or the SSD.

## A new phone or Mac

1. Install SyncFlow (on Android, grant file access).
2. Choose the sync folder.
3. Pair with your other devices again, or add the SSD. Pairing cannot be copied
   from the old device.
4. Press **Sync** to bring your files back.

If the old device still works, remove it from the others afterwards.

## The SSD

- **Old drive still readable:** copy everything, including the hidden
  `.syncflow` folder, to the new drive. Then remove the old drive in the app and
  add the sync folder on the new one.
- **Old drive lost:** remove it, add a folder on the new drive and sync from
  each device. Old versions and trash from the lost drive are gone.
