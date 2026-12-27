# User guide

SyncFlow keeps one folder the same on your Android phone, your Mac and a
portable SSD. There is no cloud: files move directly between your own devices.

> The Android and macOS apps have not been tested on real devices. Try them on
> copies of your files first, and keep a second backup of anything important.

See also [recovering files](recovery.md) and
[replacing a device](device-replacement.md).

## The sync folder

Each device has one sync folder. It is `SyncFlow` in your home folder (Mac) or
in internal storage (phone) until you choose another: tap **Change** on the
card of the device you are holding. Everything inside is synced, subfolders
included. Empty folders are not.

On Android, grant *All files access* when asked.

## Add a device

Press **+**.

**Phone and Mac.** Both must be on the same network with SyncFlow open.

1. On the Mac: **+ → Computer or phone → Show my QR code**.
2. On the phone: **+ → Computer or phone**, then scan the code.

You can also type the address and code shown under the QR code. Scanning is
safer, because the code also proves which device you reached. Pairing works
both ways, so either device can then start a sync.

**SSD or USB drive.** Plug it in, press **+** at the top of Devices → **SSD or USB drive**, and choose or
create a folder on it. Add it once on the phone and once on the Mac, choosing
the same folder, to carry files between them on the drive.

## Sync

Press **Sync** on a device's card. A phone or computer must be open and on the
same network; a drive must be plugged in.

A sync goes both ways:

| What changed since the last sync | What happens |
|---|---|
| Added or edited on one side | Copied to the other |
| Renamed or moved | Renamed on the other side |
| Deleted on one side | **You are asked** |
| Edited on both sides | Both versions are kept |
| Deleted on one side, edited on the other | The edited file is kept |

For each deleted file choose **Delete** or **Keep**. Keep puts it back where it
was deleted. Closing the question keeps everything for now; you are asked again
at the next sync.

The first sync between two folders only adds files. A file with the same name
but different content on each side is kept in both versions.

## The screens

The tabs at the bottom are:

| Tab | Shows |
|---|---|
| Devices | A card per device: connection, sync state, last sync, sync folder. **+** at the top adds one |
| Files | Your sync folder, and which devices have each item |
| Duplicates | Identical files, and how much space removing the extras frees |
| Stats | A card per device: files, folders, total size, and a bar of file types |
| Settings | Theme, background, animations, device name, syncing options, ignored files, recently deleted, updates |

The labels on Files and the cards on Stats describe each device's last sync. A
device may have changed since.

**Files.** Tap a folder to open it, and any step of the path at the top to go
back. Search by name, **Filter** by file type or by which devices have a file,
and **Sort** by name, type or date modified. Tap a file to preview it: pictures,
songs and PDFs open inside the app; other files show their type.

**Duplicates.** **Scan again** looks for duplicates anew. **Choose for all groups**
keeps one copy of each by shortest path, newest, oldest, or outside a folder,
or keeps everything. Tap a file to preview it, its **Keep** / **Remove** button
to change it, or **Keep all** for a whole group. One copy of each file always stays. Turn on *Also remove on my
other devices* to apply the same removal at their next sync.

**Stats.** Tap a colour in a device's bar to see the file type, the number of
files and their size.

You can drag the highlight along the tabs, and along **Light / Dark / System**,
as well as tapping.

## Settings worth knowing

- **Background** is **Simple** (one plain colour), **Static** (shapes that stay
  still) or **Dynamic** (shapes that drift). Choose the colour, separately for
  light and dark, and the shapes: circles, liquid or waves. Simple or Static use
  the least battery.
- **Animation** turns animations on or off, and sets their speed, how much
  buttons shrink when pressed, and the easing. **Card flow**, **Pop-up** and
  **Bounce** show the result. Turning animations off also stops the background.
  The loading sign keeps moving, since it shows that work is going on.
- **Recently deleted**: tap a file to preview it, then restore it from there or
  from the list.

- **Reachable while open** lets paired devices start a sync with this one. On
  Android this stops when you leave the app. On the Mac it continues from the
  menu bar after you close the window.
- **Vibrate on tap** gives a short buzz when you press something (on the Mac,
  a tap on a Force Touch trackpad).
- **Daily SSD sync** syncs a plugged-in drive once a day. Android does it while
  charging; the Mac while SyncFlow is running.
- **Ignored files** are patterns such as `*.tmp` or `cache/*`, separated by
  commas.

## Privacy

Connections between your devices are always encrypted. Files are not encrypted
where they are stored, including on the SSD.

The apps do not connect to `syncflow serve` from the command line tool, and do
not need certificate files.

## Old versions use space

Replaced and deleted files are kept for 30 days. They are removed when you next
open **Recently deleted**. See [recovering files](recovery.md).
