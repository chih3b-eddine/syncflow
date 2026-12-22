"""Library identity, scanning, manifests, duplicates, endpoint safety."""

import tempfile
import unittest
from pathlib import Path

from syncflow_engine import (
    LocalDirectoryEndpoint,
    find_exact_duplicates,
    find_name_collisions,
    init_library,
    recognize_library,
    scan_directory,
)
from syncflow_engine.library import DATA_CATEGORIES, METADATA_SUBDIRS
from syncflow_engine.models import Manifest


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


class LibraryTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name) / "ssd"

    def tearDown(self):
        self.tmp.cleanup()

    def test_init_creates_layout_and_identity(self):
        info = init_library(self.root, name="Test SSD")
        self.assertTrue(info.created)
        self.assertEqual(info.name, "Test SSD")
        self.assertEqual(info.schema_version, 1)
        self.assertTrue(info.library_id)
        self.assertTrue(info.created_at)
        metadata = self.root / "SyncFlow"
        self.assertTrue((metadata / "library.json").is_file())
        for category in DATA_CATEGORIES:
            self.assertTrue((metadata / "data" / category).is_dir(), category)
        for subdir in METADATA_SUBDIRS:
            self.assertTrue((metadata / subdir).is_dir(), subdir)

    def test_init_is_idempotent_and_preserves_identity(self):
        first = init_library(self.root, name="Original Name")
        library_json_before = (self.root / "SyncFlow" / "library.json").read_text()
        second = init_library(self.root, name="A Different Name")
        self.assertFalse(second.created)
        self.assertEqual(second.library_id, first.library_id)
        self.assertEqual(second.name, "Original Name")
        self.assertEqual(second.created_at, first.created_at)
        self.assertEqual(
            (self.root / "SyncFlow" / "library.json").read_text(),
            library_json_before,
        )
        recognized = recognize_library(self.root)
        self.assertIsNotNone(recognized)
        self.assertEqual(recognized.library_id, first.library_id)

    def test_recognize_plain_directory_returns_none(self):
        self.root.mkdir(parents=True)
        self.assertIsNone(recognize_library(self.root))


class ScanTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.root = Path(self.tmp.name) / "tree"
        self.root.mkdir(parents=True)

    def tearDown(self):
        self.tmp.cleanup()

    def test_scan_indexes_relative_paths_size_and_hash(self):
        write(self.root, "a.txt", b"alpha")
        write(self.root, "sub/b.txt", b"beta!")
        manifest = scan_directory(self.root)
        self.assertEqual(sorted(manifest.entries), ["a.txt", "sub/b.txt"])
        entry = manifest.entries["a.txt"]
        self.assertEqual(entry.size, 5)
        self.assertEqual(len(entry.hash), 64)  # blake2b-256 hex
        self.assertGreater(entry.mtime, 0)
        self.assertEqual(manifest.total_bytes, 10)

    def test_scan_ignores_os_noise(self):
        write(self.root, "real.txt", b"real")
        write(self.root, ".DS_Store", b"junk")
        write(self.root, "._real.txt", b"junk")
        write(self.root, "sub/.DS_Store", b"junk")
        write(self.root, ".Spotlight-V100/index.db", b"junk")
        write(self.root, ".Trashes/501/old.txt", b"junk")
        write(self.root, ".fseventsd/log", b"junk")
        manifest = scan_directory(self.root)
        self.assertEqual(sorted(manifest.entries), ["real.txt"])

    def test_scan_of_library_root_ignores_metadata_dir(self):
        init_library(self.root)
        write(self.root, "Photos/img.jpg", b"jpeg")
        write(self.root, "SyncFlow/data/Photos/categorized.jpg", b"jpeg2")
        manifest = scan_directory(self.root)
        self.assertEqual(sorted(manifest.entries), ["Photos/img.jpg"])

    def test_manifest_roundtrip_atomic_save(self):
        write(self.root, "a.txt", b"alpha")
        manifest = scan_directory(self.root)
        target = Path(self.tmp.name) / "manifest.json"
        manifest.save(target)
        loaded = Manifest.load(target)
        self.assertEqual(loaded.entries, manifest.entries)
        self.assertEqual(loaded.hash_algorithm, "blake2b-256")
        # Atomic write leaves no temp files behind.
        leftovers = [p.name for p in target.parent.iterdir() if ".tmp-" in p.name]
        self.assertEqual(leftovers, [])


class DuplicateTests(unittest.TestCase):
    def test_exact_duplicates_and_name_collisions_are_distinct(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            write(root, "one/photo.jpg", b"same-content")
            write(root, "two/photo.jpg", b"same-content")       # exact duplicate
            write(root, "three/report.txt", b"version one")
            write(root, "four/report.txt", b"version two!!")    # name collision
            write(root, "unique.txt", b"unique")
            manifest = scan_directory(root)

            groups = find_exact_duplicates(manifest)
            self.assertEqual(len(groups), 1)
            self.assertEqual(groups[0].paths, ("one/photo.jpg", "two/photo.jpg"))
            self.assertEqual(groups[0].size, len(b"same-content"))

            collisions = find_name_collisions(manifest)
            self.assertEqual(len(collisions), 1)
            self.assertEqual(collisions[0].name, "report.txt")
            self.assertEqual(
                collisions[0].paths, ("four/report.txt", "three/report.txt")
            )
            self.assertEqual(len(collisions[0].hashes), 2)


class EndpointTests(unittest.TestCase):
    def test_resolve_refuses_to_escape_root(self):
        with tempfile.TemporaryDirectory() as tmp:
            endpoint = LocalDirectoryEndpoint(Path(tmp) / "endpoint")
            with self.assertRaises(ValueError):
                endpoint.resolve("../outside.txt")
            self.assertEqual(
                endpoint.resolve("inside.txt"), endpoint.root / "inside.txt"
            )

    def test_metadata_root_for_library_and_plain_directory(self):
        with tempfile.TemporaryDirectory() as tmp:
            library_root = Path(tmp) / "ssd"
            init_library(library_root)
            self.assertEqual(
                LocalDirectoryEndpoint(library_root).metadata_root,
                library_root.resolve() / "SyncFlow",
            )
            plain = Path(tmp) / "plain"
            plain.mkdir()
            endpoint = LocalDirectoryEndpoint(plain)
            self.assertFalse(endpoint.is_library)
            self.assertEqual(endpoint.metadata_root, plain.resolve() / ".syncflow")


if __name__ == "__main__":
    unittest.main()
