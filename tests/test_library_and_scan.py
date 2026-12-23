"""Library init/status, scanning, duplicates — via the CLI.

Replaces the old tests that imported the deleted pure-Python engine
(``init_library``, ``scan_directory``, ``Manifest``, endpoints). The
Rust engine is the source of truth now; these assert on CLI exit
codes/output and the on-disk layout it creates.

Removed with no CLI equivalent: ``LocalDirectoryEndpoint.resolve``
path-escape refusal and ``Manifest`` save/load round-trip (internal
APIs of the deleted engine; manifest JSON shape is covered through
``scan --json`` / ``scan --output`` instead).
"""

import json
import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import CliTestCase, ensure_native, write  # noqa: E402

ensure_native()

DATA_CATEGORIES = ("Photos", "Videos", "Documents", "Music", "Other")
METADATA_SUBDIRS = ("history", "journal", "manifests", "staging",
                    "trash", "versions")


class LibraryTests(CliTestCase):
    def test_init_creates_layout_and_identity(self):
        library = self.base / "ssd"
        out = self.assert_cli_ok(
            "init-library", str(library), "--name", "Test SSD")
        self.assertIn("Initialized SyncFlow library 'Test SSD'", out)

        metadata = library / "SyncFlow"
        identity = json.loads((metadata / "library.json").read_text())
        self.assertEqual(identity["format"], "syncflow-library")
        self.assertEqual(identity["name"], "Test SSD")
        self.assertEqual(identity["schema_version"], 1)
        self.assertTrue(identity["library_id"])
        self.assertTrue(identity["created_at"])
        self.assertIn(identity["library_id"], out)
        for category in DATA_CATEGORIES:
            self.assertTrue((metadata / "data" / category).is_dir(), category)
        for subdir in METADATA_SUBDIRS:
            self.assertTrue((metadata / subdir).is_dir(), subdir)

    def test_init_is_idempotent_and_preserves_identity(self):
        library = self.base / "ssd"
        self.assert_cli_ok("init-library", str(library), "--name", "Original")
        before = (library / "SyncFlow" / "library.json").read_text()

        out = self.assert_cli_ok(
            "init-library", str(library), "--name", "A Different Name")
        self.assertIn("Recognized existing SyncFlow library 'Original'", out)
        self.assertEqual(
            (library / "SyncFlow" / "library.json").read_text(), before)

    def test_status_reports_categories_and_user_files(self):
        library = self.base / "ssd"
        self.assert_cli_ok("init-library", str(library), "--name", "Test SSD")
        write(library, "SyncFlow/data/Photos/p.jpg", b"12345")
        write(library, "SyncFlow/data/Documents/d.pdf", b"123")
        write(library, "loose.txt", b"hi")

        out = self.assert_cli_ok("status", str(library))
        self.assertIn("Library 'Test SSD'", out)
        self.assertRegex(out, r"Photos\s+1")
        self.assertRegex(out, r"Documents\s+1")
        self.assertRegex(out, r"Videos\s+0")
        self.assertIn("categorized:    2 files, 8 bytes", out)
        self.assertIn("user files:     1 files, 2 bytes", out)
        self.assertIn("history runs:   0", out)
        self.assertIn("free of", out)  # volume line

    def test_status_on_non_library_is_an_error(self):
        code, _out, err = self.cli("status", str(self.source))
        self.assertEqual(code, 2)
        self.assertIn("not a SyncFlow library", err)
        self.assertIn("init-library", err)


class ScanTests(CliTestCase):
    def scan_json(self, root: Path) -> dict:
        out = self.assert_cli_ok("scan", str(root), "--json")
        return json.loads(out)

    def test_scan_indexes_relative_paths_size_and_hash(self):
        write(self.source, "a.txt", b"alpha")
        write(self.source, "sub/b.txt", b"beta!")
        manifest = self.scan_json(self.source)
        self.assertEqual(manifest["hash_algorithm"], "blake3")
        self.assertEqual(manifest["schema_version"], 1)
        self.assertEqual(sorted(manifest["entries"]), ["a.txt", "sub/b.txt"])
        entry = manifest["entries"]["a.txt"]
        self.assertEqual(entry["size"], 5)
        self.assertEqual(len(entry["hash"]), 64)  # BLAKE3 hex
        self.assertGreater(entry["mtime"], 0)

        out = self.assert_cli_ok("scan", str(self.source))
        self.assertIn("2 files, 10 bytes", out)

    def test_scan_output_writes_manifest_file(self):
        write(self.source, "a.txt", b"alpha")
        target = self.base / "out" / "manifest.json"
        out = self.assert_cli_ok(
            "scan", str(self.source), "--output", str(target))
        self.assertIn("Wrote manifest for 1 files", out)
        manifest = json.loads(target.read_text())
        self.assertEqual(sorted(manifest["entries"]), ["a.txt"])
        self.assertEqual(manifest["hash_algorithm"], "blake3")
        # No temp files left beside the manifest.
        leftovers = [p.name for p in target.parent.iterdir()
                     if ".tmp" in p.name]
        self.assertEqual(leftovers, [])

    def test_scan_ignores_os_noise(self):
        write(self.source, "real.txt", b"real")
        write(self.source, ".DS_Store", b"junk")
        write(self.source, "._real.txt", b"junk")
        write(self.source, "sub/.DS_Store", b"junk")
        write(self.source, ".Spotlight-V100/index.db", b"junk")
        write(self.source, ".Trashes/501/old.txt", b"junk")
        write(self.source, ".fseventsd/log", b"junk")
        manifest = self.scan_json(self.source)
        self.assertEqual(sorted(manifest["entries"]), ["real.txt"])

    def test_scan_ignores_syncflow_metadata(self):
        library = self.base / "ssd"
        self.assert_cli_ok("init-library", str(library))
        write(library, "Photos/img.jpg", b"jpeg")
        write(library, "SyncFlow/data/Photos/categorized.jpg", b"jpeg2")
        manifest = self.scan_json(library)
        self.assertEqual(sorted(manifest["entries"]), ["Photos/img.jpg"])

        # Plain (non-library) destinations keep metadata in .syncflow/.
        write(self.source, ".syncflow/history/run.json", b"{}")
        write(self.source, "real.txt", b"real")
        manifest = self.scan_json(self.source)
        self.assertEqual(sorted(manifest["entries"]), ["real.txt"])

    def test_scan_missing_directory_is_an_error(self):
        code, _out, err = self.cli("scan", str(self.base / "missing"))
        self.assertEqual(code, 2)
        self.assertIn("not a directory", err)


class DuplicateTests(CliTestCase):
    def test_exact_duplicates_and_name_collisions_are_distinct(self):
        write(self.source, "one/photo.jpg", b"same-content")
        write(self.source, "two/photo.jpg", b"same-content")   # exact dup
        write(self.source, "three/report.txt", b"version one")
        write(self.source, "four/report.txt", b"version two!!")  # collision
        write(self.source, "unique.txt", b"unique")

        out = self.assert_cli_ok("duplicates", str(self.source))
        exact, _, collisions = out.partition("Name collisions")
        self.assertIn(f"{len(b'same-content')} bytes x2", exact)
        self.assertIn("one/photo.jpg", exact)
        self.assertIn("two/photo.jpg", exact)
        self.assertNotIn("report.txt", exact)
        self.assertIn("report.txt", collisions)
        self.assertIn("three/report.txt", collisions)
        self.assertIn("four/report.txt", collisions)
        self.assertNotIn("unique.txt", out)

    def test_no_duplicates(self):
        write(self.source, "a.txt", b"alpha")
        write(self.source, "b.txt", b"beta")
        out = self.assert_cli_ok("duplicates", str(self.source))
        self.assertEqual(out.count("none"), 2)


if __name__ == "__main__":
    unittest.main()
