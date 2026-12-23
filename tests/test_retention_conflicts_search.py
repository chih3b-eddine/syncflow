"""Retention pruning, conflict resolution, search, storage, encryption.

All through the CLI. Preserved copies live in run directories named
``<UTC timestamp>-<id>`` under ``.syncflow/versions`` (and ``trash``);
pruning orders/ages them by that embedded timestamp, so tests rename
run dirs to simulate the passage of time between runs that would
otherwise land in the same second.
"""

import os
import re
import sys
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import CliTestCase, ensure_native, write  # noqa: E402

ensure_native()


def rename_run_dirs(preserved_root: Path, filename: str,
                    contents_oldest_first: list[bytes]) -> None:
    """Give preserved copies chronological run-dir names by content.

    Timestamps are a few days before now (oldest first), so age-based
    pruning with a 30-day policy leaves them alone.
    """
    by_content = {}
    for path in preserved_root.rglob(filename):
        by_content[path.read_bytes()] = path.parent
    assert sorted(by_content) == sorted(contents_oldest_first), by_content
    now = datetime.now(timezone.utc)
    count = len(contents_oldest_first)
    for index, content in enumerate(contents_oldest_first):
        stamp = (now - timedelta(days=count - index)).strftime(
            "%Y%m%dT%H%M%SZ")
        by_content[content].rename(
            preserved_root / f"{stamp}-0000000{index}")


class RetentionTests(CliTestCase):
    def make_versions(self) -> Path:
        for version in range(4):
            write(self.source, "doc.txt", f"version {version}".encode())
            self.assert_cli_ok("sync", str(self.source), str(self.dest))
        versions_root = self.dest / ".syncflow" / "versions"
        preserved = list(versions_root.rglob("doc.txt"))
        self.assertEqual(len(preserved), 3)  # v0, v1, v2 preserved
        rename_run_dirs(
            versions_root, "doc.txt",
            [b"version 0", b"version 1", b"version 2"])
        return versions_root

    def test_prune_max_versions_dry_run_then_real(self):
        versions_root = self.make_versions()

        out = self.assert_cli_ok(
            "prune", str(self.dest), "--max-versions", "1", "--dry-run")
        self.assertIn("Would remove 2 preserved copies", out)
        self.assertIn("kept 1", out)
        self.assertEqual(len(list(versions_root.rglob("doc.txt"))), 3)

        out = self.assert_cli_ok(
            "prune", str(self.dest), "--max-versions", "1")
        self.assertIn("Removed 2 preserved copies", out)
        remaining = list(versions_root.rglob("doc.txt"))
        self.assertEqual(len(remaining), 1)
        # The newest preserved copy survives.
        self.assertEqual(remaining[0].read_bytes(), b"version 2")
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(), b"version 3")

    def test_prune_by_age_and_no_trash(self):
        versions_root = self.make_versions()
        old = write(
            self.dest, ".syncflow/versions/20200101T000000Z-aaaaaaaa/doc.txt",
            b"ancient")
        trashed = write(
            self.dest, ".syncflow/trash/20200101T000000Z-bbbbbbbb/gone.txt",
            b"trashed long ago")

        # --no-trash: only versions/ is pruned.
        out = self.assert_cli_ok(
            "prune", str(self.dest), "--max-age-days", "30", "--no-trash")
        self.assertIn("Removed 1 preserved copies", out)
        self.assertFalse(old.exists())
        self.assertTrue(trashed.exists())
        self.assertEqual(len(list(versions_root.rglob("doc.txt"))), 3)

        # Without it, aged trash goes too.
        out = self.assert_cli_ok(
            "prune", str(self.dest), "--max-age-days", "30")
        self.assertIn("Removed 1 preserved copies", out)
        self.assertFalse(trashed.exists())

    def test_prune_without_policy_is_refused(self):
        code, _out, err = self.cli("prune", str(self.dest))
        self.assertEqual(code, 2)
        self.assertIn("refusing to prune without a retention policy", err)


class ConflictResolutionTests(CliTestCase):
    def make_conflict(self) -> str:
        """Two-way conflict on doc.txt; returns the conflict-copy name."""
        write(self.source, "doc.txt", b"ancestor")
        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "two-way")
        write(self.source, "doc.txt", b"source edit")
        write(self.dest, "doc.txt", b"destination edit")
        code, _out, _err = self.sync(
            self.source, self.dest, "--mode", "two-way")
        self.assertEqual(code, 1)

        code, out, _err = self.cli("conflicts", "list", str(self.dest))
        self.assertEqual(code, 1)  # unresolved conflicts exist
        self.assertIn("doc.txt", out)
        match = re.search(r"conflict copy: (\S+)", out)
        self.assertIsNotNone(match, out)
        return match.group(1)

    def assert_no_conflicts(self):
        code, out, _err = self.cli("conflicts", "list", str(self.dest))
        self.assertEqual(code, 0)
        self.assertIn("No unresolved conflicts.", out)

    def test_keep_source_preserves_destination_in_versions(self):
        copy = self.make_conflict()
        out = self.assert_cli_ok(
            "conflicts", "resolve", str(self.dest), copy,
            "--resolution", "keep-source")
        self.assertIn("Resolved doc.txt via keep-source", out)
        self.assertEqual((self.dest / "doc.txt").read_bytes(), b"source edit")
        preserved = list((self.dest / ".syncflow" / "versions").rglob("doc.txt"))
        self.assertEqual(len(preserved), 1)
        self.assertEqual(preserved[0].read_bytes(), b"destination edit")
        self.assert_no_conflicts()

        out = self.assert_cli_ok("history", str(self.dest))
        self.assertIn("conflict-resolution", out)
        self.assertIn("success", out)

    def test_keep_destination_moves_copy_to_trash(self):
        copy = self.make_conflict()
        self.assert_cli_ok(
            "conflicts", "resolve", str(self.dest), copy,
            "--resolution", "keep-destination")
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(), b"destination edit")
        trashed = list((self.dest / ".syncflow" / "trash").rglob("*.txt"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"source edit")
        self.assert_no_conflicts()

    def test_keep_both_renames_copy(self):
        copy = self.make_conflict()
        out = self.assert_cli_ok(
            "conflicts", "resolve", str(self.dest), copy,
            "--resolution", "keep-both")
        self.assertIn("kept copy", out)
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(), b"destination edit")
        kept = self.dest / "doc (kept copy).txt"
        self.assertEqual(kept.read_bytes(), b"source edit")
        self.assert_no_conflicts()


class SearchStorageEncryptionTests(CliTestCase):
    def search_paths(self, *extra: str) -> list[str]:
        out = self.assert_cli_ok("search", str(self.source), *extra)
        lines = out.strip().splitlines()
        self.assertRegex(lines[-1], r"^\d+ match\(es\) under ")
        return [line.rsplit("  (", 1)[0] for line in lines[:-1]]

    def test_search_filters(self):
        write(self.source, "Photos/IMG_1.jpg", b"x" * 100)
        write(self.source, "Photos/IMG_2.jpg", b"x" * 10)
        write(self.source, "Documents/report.pdf", b"x" * 50)

        self.assertEqual(
            self.search_paths("img"),
            ["Photos/IMG_1.jpg", "Photos/IMG_2.jpg"])
        self.assertEqual(
            self.search_paths("--ext", "pdf"), ["Documents/report.pdf"])
        self.assertEqual(
            self.search_paths("--min-size", "50"),
            ["Documents/report.pdf", "Photos/IMG_1.jpg"])
        self.assertEqual(
            self.search_paths("--max-size", "10"), ["Photos/IMG_2.jpg"])
        self.assertEqual(self.search_paths("no-such-thing"), [])
        self.assertEqual(len(self.search_paths()), 3)

    def test_storage_info(self):
        code, out, err = self.cli("storage", str(self.source))
        match = re.search(
            r"([\d.]+) (?:B|KiB|MiB|GiB|TiB) free of "
            r"([\d.]+) (?:B|KiB|MiB|GiB|TiB) \(([\d.]+)% free", out)
        self.assertIsNotNone(match, out)
        self.assertGreater(float(match.group(2)), 0)
        self.assertLessEqual(float(match.group(3)), 100.0)
        # Exit 1 exactly when the volume is flagged low-space (small
        # tmpfs volumes in sandboxes trip this legitimately).
        if code == 1:
            self.assertIn("WARNING: low space", err)
        else:
            self.assertEqual(code, 0, err)

    def test_encryption_is_explicitly_unavailable_not_faked(self):
        out = self.assert_cli_ok("encryption-status")
        self.assertIn("at_rest: not implemented", out)
        self.assertIn("provider: none (plaintext)", out)
        self.assertIn("docs/adr/0001-encryption-at-rest.md", out)
        self.assertIn("TLS peer transport not yet available", out)


if __name__ == "__main__":
    unittest.main()
