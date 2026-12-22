"""Retention pruning, conflict resolution, search, storage, encryption."""

import tempfile
import unittest
from pathlib import Path

from syncflow_engine import (
    SyncMode,
    encryption_status,
    list_conflicts,
    load_history,
    prune_preserved,
    resolve_conflict,
    search_directory,
    storage_info,
    sync_directories,
)
from syncflow_engine.encryption import EncryptionUnavailable, NoEncryption


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


class RetentionTests(unittest.TestCase):
    def test_prune_max_versions_and_age(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            source, dest = base / "src", base / "dst"
            source.mkdir()
            for version in range(4):
                write(source, "doc.txt", f"version {version}".encode())
                sync_directories(source, dest, SyncMode.BACKUP)
            versions = list((dest / ".syncflow" / "versions").rglob("doc.txt"))
            self.assertEqual(len(versions), 3)  # v0, v1, v2 preserved

            dry = prune_preserved(dest, max_versions_per_file=1, dry_run=True)
            self.assertEqual(len(dry.removed), 2)
            self.assertEqual(
                len(list((dest / ".syncflow" / "versions").rglob("doc.txt"))), 3
            )

            report = prune_preserved(dest, max_versions_per_file=1)
            self.assertEqual(len(report.removed), 2)
            remaining = list((dest / ".syncflow" / "versions").rglob("doc.txt"))
            self.assertEqual(len(remaining), 1)
            self.assertEqual(remaining[0].read_bytes(), b"version 2")

            # Age-based prune of a manually aged preserved copy.
            old = write(
                dest, ".syncflow/versions/20200101T000000Z-old/doc.txt", b"ancient"
            )
            report = prune_preserved(dest, max_age_days=30)
            self.assertIn(str(old), report.removed)
            self.assertFalse(old.exists())

            with self.assertRaises(ValueError):
                prune_preserved(dest)  # no policy -> refuse


class ConflictResolutionTests(unittest.TestCase):
    def make_conflict(self, base: Path):
        source, dest = base / "src", base / "dst"
        source.mkdir(parents=True)
        write(source, "doc.txt", b"ancestor")
        sync_directories(source, dest, SyncMode.TWO_WAY)
        write(source, "doc.txt", b"source edit")
        write(dest, "doc.txt", b"destination edit")
        result = sync_directories(source, dest, SyncMode.TWO_WAY)
        self.assertEqual(len(result.conflicts), 1)
        conflicts = list_conflicts(dest)
        self.assertEqual(len(conflicts), 1)
        self.assertEqual(conflicts[0].original_path, "doc.txt")
        return source, dest, conflicts[0]

    def test_keep_source_preserves_destination_in_versions(self):
        with tempfile.TemporaryDirectory() as tmp:
            _source, dest, conflict = self.make_conflict(Path(tmp))
            record = resolve_conflict(dest, conflict.conflict_copy, "keep-source")
            self.assertEqual((dest / "doc.txt").read_bytes(), b"source edit")
            preserved = list((dest / ".syncflow" / "versions").rglob("doc.txt"))
            self.assertEqual(len(preserved), 1)
            self.assertEqual(preserved[0].read_bytes(), b"destination edit")
            self.assertEqual(list_conflicts(dest), [])
            history = load_history(dest)
            self.assertEqual(history[0]["mode"], "conflict-resolution")
            self.assertEqual(history[0]["resolution"], "keep-source")
            self.assertEqual(record["resulting_path"], "doc.txt")

    def test_keep_destination_moves_copy_to_trash(self):
        with tempfile.TemporaryDirectory() as tmp:
            _source, dest, conflict = self.make_conflict(Path(tmp))
            resolve_conflict(dest, conflict.conflict_copy, "keep-destination")
            self.assertEqual((dest / "doc.txt").read_bytes(), b"destination edit")
            trashed = list((dest / ".syncflow" / "trash").rglob("*.txt"))
            self.assertEqual(len(trashed), 1)
            self.assertEqual(trashed[0].read_bytes(), b"source edit")
            self.assertEqual(list_conflicts(dest), [])

    def test_keep_both_renames_copy(self):
        with tempfile.TemporaryDirectory() as tmp:
            _source, dest, conflict = self.make_conflict(Path(tmp))
            record = resolve_conflict(dest, conflict.conflict_copy, "keep-both")
            self.assertEqual((dest / "doc.txt").read_bytes(), b"destination edit")
            kept = dest / record["resulting_path"]
            self.assertEqual(kept.read_bytes(), b"source edit")
            self.assertIn("kept copy", kept.name)
            self.assertEqual(list_conflicts(dest), [])


class SearchStorageEncryptionTests(unittest.TestCase):
    def test_search_filters(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "Photos/IMG_1.jpg", b"x" * 100)
            write(root, "Photos/IMG_2.jpg", b"x" * 10)
            write(root, "Documents/report.pdf", b"x" * 50)
            self.assertEqual(
                [e.path for e in search_directory(root, query="img")],
                ["Photos/IMG_1.jpg", "Photos/IMG_2.jpg"],
            )
            self.assertEqual(
                [e.path for e in search_directory(root, extension=".pdf")],
                ["Documents/report.pdf"],
            )
            self.assertEqual(
                [e.path for e in search_directory(root, min_size=50)],
                ["Documents/report.pdf", "Photos/IMG_1.jpg"],
            )
            self.assertEqual(
                [e.path for e in search_directory(root, max_size=10)],
                ["Photos/IMG_2.jpg"],
            )

    def test_storage_info(self):
        with tempfile.TemporaryDirectory() as tmp:
            info = storage_info(Path(tmp))
            self.assertGreater(info.total_bytes, 0)
            self.assertGreaterEqual(info.free_bytes, 0)
            self.assertLessEqual(info.free_percent, 100.0)

    def test_encryption_is_explicitly_unavailable_not_faked(self):
        status = encryption_status()
        self.assertIn("not implemented", status["at_rest"])
        provider = NoEncryption()
        self.assertFalse(provider.is_encrypted(Path("anything")))
        with tempfile.TemporaryDirectory() as tmp:
            plain = write(Path(tmp), "a.txt", b"secret")
            with self.assertRaises(EncryptionUnavailable):
                provider.encrypt_file(plain, Path(tmp) / "a.txt.enc")


if __name__ == "__main__":
    unittest.main()
