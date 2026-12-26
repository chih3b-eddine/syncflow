# Recovering files

SyncFlow keeps a copy of every file it replaces or removes.

## In the apps

Open **Settings → Recently deleted** on the device where the file was removed,
and press **Restore**. If something else now has that name, the file comes back
beside it with `restored` in its name. Copies older than 30 days are removed
when you open this list.

Replaced versions are not listed there; find them as described below. The
command line keeps its copies until you prune them.

## Where the copies are

Inside the folder that was changed:

| Folder type | Metadata folder |
|---|---|
| SyncFlow library | `SyncFlow/` |
| Any other folder | `.syncflow/` (hidden; press ⌘⇧. in Finder) |

| Inside it | Holds |
|---|---|
| `versions/<time>/<path>` | Files as they were before being replaced |
| `trash/<time>/<path>` | Files removed by a sync or duplicate cleaning |
| `history/` | A record of each run |
| `journal/` | What each run intended to do |
| `staging/` | Partly copied files |

`<path>` is the file's original location inside the synced folder.

In a two-way sync, the copy is normally in the destination's metadata folder.
After a sync with another computer, look on whichever side was changed.

## Get a file back

1. Open the metadata folder, then `versions/` (replaced) or `trash/` (removed).
2. Open the folder for the time of the run. History tells you which one.
3. **Copy** the file back to where it belongs. Copy rather than move, so the
   preserved file stays until you are sure.

In backup mode the next sync may overwrite the restored file again with the
source version. To keep the old one, also copy it to the source.

## Restore a whole folder

Copy the library or backup folder's files to the new location, or run a backup
in the opposite direction:

```sh
python3 -m syncflow_engine sync <ssd-folder> <new-folder> --mode backup
```

The metadata folder is not copied. Do not use mirror to restore: it removes
files at the destination that the source lacks.

## Conflicts

The destination keeps its version under the original name. The other version is
next to it, named `name.syncflow-conflict-<time>.ext`.

In the apps, open both files, delete the one you do not want and sync. From the
command line:

```sh
python3 -m syncflow_engine conflicts list <folder>
python3 -m syncflow_engine conflicts resolve --help
```

The version you do not keep is still preserved.

## A sync was interrupted

Reconnect the drive and run the same sync again. SyncFlow notes the unfinished
run and continues partly copied files after checking them. Files are renamed
into place only after their contents are verified.

If SyncFlow reports that the destination is in use, another sync is running.
After a crash, wait two minutes for its lock to expire.

## A drive is full

SyncFlow checks free space before writing and stops if there is not enough. A
download from another computer is checked one file at a time, so earlier files
may already have arrived. Free some space, or
prune old versions:

```sh
python3 -m syncflow_engine prune <folder> --max-versions 5 --dry-run
```

Remove `--dry-run` to delete. See `prune --help` for age and size limits.

## The drive is damaged

SyncFlow cannot repair a file system. Stop writing to the drive, repair or
image it with Disk Utility, then copy what you can to a new drive. See
[replacing a device](device-replacement.md#the-ssd).
