"""Backup / mirror / two-way semantics, versions, trash, conflicts."""

import tempfile
import unittest
from pathlib import Path

from syncflow_engine import SyncMode, init_library, plan_directories, sync_directories
from syncflow_engine.models import DELETE


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


class SyncModeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.source = base / "phone"
        self.dest = base / "ssd"
        self.source.mkdir()
        self.dest.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_backup_syncs_then_plan_shows_unchanged(self):
        write(self.source, "notes.txt", b"hello")
        write(self.source, "Photos/img.jpg", b"jpeg-data")
        result = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertTrue(result.success)
        self.assertEqual((self.dest / "notes.txt").read_bytes(), b"hello")
        self.assertEqual((self.dest / "Photos/img.jpg").read_bytes(), b"jpeg-data")
        plan = plan_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertEqual(plan.counts()["unchanged"], 2)
        self.assertEqual(plan.changes, [])

    def test_backup_never_propagates_deletions(self):
        write(self.source, "keep.txt", b"keep me")
        sync_directories(self.source, self.dest, SyncMode.BACKUP)
        (self.source / "keep.txt").unlink()

        plan = plan_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertEqual(plan.by_kind(DELETE), [])

        result = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertTrue(result.success)
        self.assertEqual((self.dest / "keep.txt").read_bytes(), b"keep me")

    def test_mirror_deletion_moves_to_trash_not_hard_delete(self):
        init_library(self.dest)
        write(self.source, "song.mp3", b"music")
        write(self.source, "stay.txt", b"stay")
        sync_directories(self.source, self.dest, SyncMode.MIRROR)
        (self.source / "song.mp3").unlink()

        plan = plan_directories(self.source, self.dest, SyncMode.MIRROR)
        self.assertEqual([a.path for a in plan.deletions], ["song.mp3"])

        result = sync_directories(self.source, self.dest, SyncMode.MIRROR)
        self.assertTrue(result.success)
        self.assertFalse((self.dest / "song.mp3").exists())
        trashed = list((self.dest / "SyncFlow" / "trash").rglob("song.mp3"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"music")

    def test_overwritten_file_is_preserved_in_versions(self):
        write(self.source, "doc.txt", b"version one")
        sync_directories(self.source, self.dest, SyncMode.BACKUP)
        write(self.source, "doc.txt", b"version two, longer")

        result = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertTrue(result.success)
        self.assertEqual((self.dest / "doc.txt").read_bytes(), b"version two, longer")
        preserved = list((self.dest / ".syncflow" / "versions").rglob("doc.txt"))
        self.assertEqual(len(preserved), 1)
        self.assertEqual(preserved[0].read_bytes(), b"version one")

    def test_two_way_propagates_both_directions_and_deletions(self):
        write(self.source, "a.txt", b"a1")
        write(self.source, "b.txt", b"b1")
        first = sync_directories(self.source, self.dest, SyncMode.TWO_WAY)
        self.assertTrue(first.success)

        write(self.source, "a.txt", b"a2 changed on source")
        write(self.dest, "c.txt", b"new on destination")
        (self.dest / "b.txt").unlink()  # deletion should propagate to source

        result = sync_directories(self.source, self.dest, SyncMode.TWO_WAY)
        self.assertTrue(result.success, result.counts())
        self.assertEqual((self.dest / "a.txt").read_bytes(), b"a2 changed on source")
        self.assertEqual((self.source / "c.txt").read_bytes(), b"new on destination")
        self.assertFalse((self.source / "b.txt").exists())
        trashed = list((self.dest / ".syncflow" / "trash").rglob("b.txt"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"b1")

    def test_two_way_conflict_preserves_both_versions(self):
        write(self.source, "doc.txt", b"common ancestor")
        sync_directories(self.source, self.dest, SyncMode.TWO_WAY)
        write(self.source, "doc.txt", b"source edit")
        write(self.dest, "doc.txt", b"destination edit")

        plan = plan_directories(self.source, self.dest, SyncMode.TWO_WAY)
        self.assertEqual([a.path for a in plan.conflicts], ["doc.txt"])

        result = sync_directories(self.source, self.dest, SyncMode.TWO_WAY)
        self.assertFalse(result.success)
        self.assertEqual(len(result.conflicts), 1)
        # Destination version kept in place; source version saved beside it.
        self.assertEqual((self.dest / "doc.txt").read_bytes(), b"destination edit")
        conflict_copies = list(self.dest.glob("doc.syncflow-conflict-*.txt"))
        self.assertEqual(len(conflict_copies), 1)
        self.assertEqual(conflict_copies[0].read_bytes(), b"source edit")
        # Checkpoint must not advance past an unresolved conflict.
        self.assertIsNone(result.checkpoint_path)

    def test_two_way_delete_vs_modify_is_a_conflict(self):
        write(self.source, "doc.txt", b"common ancestor")
        sync_directories(self.source, self.dest, SyncMode.TWO_WAY)
        (self.source / "doc.txt").unlink()
        write(self.dest, "doc.txt", b"modified after source deletion")

        result = sync_directories(self.source, self.dest, SyncMode.TWO_WAY)
        self.assertFalse(result.success)
        self.assertEqual(len(result.conflicts), 1)
        # The only surviving copy is left untouched.
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(),
            b"modified after source deletion",
        )

    def test_empty_and_nested_files_sync(self):
        write(self.source, "empty.bin", b"")
        write(self.source, "deep/nested/dir/file.txt", b"nested")
        result = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertTrue(result.success)
        self.assertEqual((self.dest / "empty.bin").read_bytes(), b"")
        self.assertEqual(
            (self.dest / "deep/nested/dir/file.txt").read_bytes(), b"nested"
        )

    def test_nested_source_and_destination_rejected(self):
        with self.assertRaises(ValueError):
            sync_directories(self.source, self.source / "inside", SyncMode.BACKUP)
        with self.assertRaises(ValueError):
            sync_directories(self.source, self.source, SyncMode.BACKUP)


if __name__ == "__main__":
    unittest.main()
