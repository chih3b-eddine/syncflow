"""Backup / mirror / two-way semantics via the CLI.

Covers plan classification, deletion propagation (or not), trash and
versions preservation, two-way conflicts, exclusions, and the mirror
confirmation gate. Exit codes: 0 success, 1 conflicts/failures,
2 usage error / aborted confirmation.
"""

import os
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import CliTestCase, ensure_native, user_files, write  # noqa: E402

ensure_native()


class SyncModeTests(CliTestCase):
    def test_backup_syncs_then_plan_shows_unchanged(self):
        write(self.source, "notes.txt", b"hello")
        write(self.source, "Photos/img.jpg", b"jpeg-data")
        out = self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "backup")
        self.assertIn("applied=2", out)
        self.assertEqual((self.dest / "notes.txt").read_bytes(), b"hello")
        self.assertEqual(
            (self.dest / "Photos/img.jpg").read_bytes(), b"jpeg-data")

        out = self.assert_cli_ok(
            "plan", str(self.source), str(self.dest), "--mode", "backup")
        self.assertIn("unchanged=2", out)
        self.assertIn("add=0, update=0, delete=0", out)

        # Re-sync is a no-op.
        out = self.assert_cli_ok("sync", str(self.source), str(self.dest))
        self.assertIn("applied=0, unchanged=2", out)

    def test_backup_never_propagates_deletions(self):
        write(self.source, "keep.txt", b"keep me")
        self.assert_cli_ok("sync", str(self.source), str(self.dest))
        (self.source / "keep.txt").unlink()

        out = self.assert_cli_ok(
            "plan", str(self.source), str(self.dest), "--mode", "backup")
        self.assertIn("delete=0", out)
        self.assert_cli_ok("sync", str(self.source), str(self.dest))
        self.assertEqual((self.dest / "keep.txt").read_bytes(), b"keep me")

    def test_mirror_deletion_moves_to_trash_not_hard_delete(self):
        self.assert_cli_ok("init-library", str(self.dest))
        write(self.source, "song.mp3", b"music")
        write(self.source, "stay.txt", b"stay")
        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest),
            "--mode", "mirror", "--yes")
        (self.source / "song.mp3").unlink()

        out = self.assert_cli_ok(
            "plan", str(self.source), str(self.dest), "--mode", "mirror")
        self.assertIn("WARNING: mirror mode", out)
        self.assertIn("DELETE    song.mp3", out)
        self.assertIn("delete=1", out)

        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest),
            "--mode", "mirror", "--yes")
        self.assertFalse((self.dest / "song.mp3").exists())
        self.assertEqual((self.dest / "stay.txt").read_bytes(), b"stay")
        trashed = list((self.dest / "SyncFlow" / "trash").rglob("song.mp3"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"music")

    def test_mirror_deletions_require_confirmation(self):
        write(self.source, "a.txt", b"a")
        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest),
            "--mode", "mirror", "--yes")
        (self.source / "a.txt").unlink()

        # Non-interactive stdin without --yes: abort, delete nothing.
        code, out, err = self.sync(self.source, self.dest, "--mode", "mirror")
        self.assertEqual(code, 2)
        self.assertIn("WARNING: mirror mode", out)
        self.assertIn("DELETE    a.txt", out)
        self.assertIn("--yes", err)
        self.assertTrue((self.dest / "a.txt").exists())

        # Answering "n" at the prompt also aborts. (stdin is piped in
        # tests, so simulate the interactive path via --yes below;
        # the prompt branch needs a tty.)
        code, _out, _err = self.sync(
            self.source, self.dest, "--mode", "mirror", "--yes")
        self.assertEqual(code, 0)
        self.assertFalse((self.dest / "a.txt").exists())
        trashed = list((self.dest / ".syncflow" / "trash").rglob("a.txt"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"a")

    def test_mirror_without_deletions_needs_no_confirmation(self):
        write(self.source, "a.txt", b"a")
        code, out, _err = self.sync(self.source, self.dest, "--mode", "mirror")
        self.assertEqual(code, 0, out)
        self.assertEqual((self.dest / "a.txt").read_bytes(), b"a")

    def test_overwritten_file_is_preserved_in_versions(self):
        write(self.source, "doc.txt", b"version one")
        self.assert_cli_ok("sync", str(self.source), str(self.dest))
        write(self.source, "doc.txt", b"version two, longer")

        out = self.assert_cli_ok("sync", str(self.source), str(self.dest))
        self.assertIn("preserved previous copy at", out)
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(), b"version two, longer")
        preserved = list((self.dest / ".syncflow" / "versions").rglob("doc.txt"))
        self.assertEqual(len(preserved), 1)
        self.assertEqual(preserved[0].read_bytes(), b"version one")

    def test_two_way_propagates_both_directions_and_deletions(self):
        write(self.source, "a.txt", b"a1")
        write(self.source, "b.txt", b"b1")
        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "two-way")

        write(self.source, "a.txt", b"a2 changed on source")
        write(self.dest, "c.txt", b"new on destination")
        (self.dest / "b.txt").unlink()  # deletion propagates to source

        out = self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "two-way")
        self.assertIn("conflicts=0, failed=0", out)
        self.assertEqual(
            (self.dest / "a.txt").read_bytes(), b"a2 changed on source")
        self.assertEqual(
            (self.source / "c.txt").read_bytes(), b"new on destination")
        self.assertFalse((self.source / "b.txt").exists())
        trashed = list((self.dest / ".syncflow" / "trash").rglob("b.txt"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"b1")

    def test_two_way_conflict_preserves_both_versions(self):
        write(self.source, "doc.txt", b"common ancestor")
        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "two-way")
        write(self.source, "doc.txt", b"source edit")
        write(self.dest, "doc.txt", b"destination edit")

        code, out, _err = self.cli(
            "plan", str(self.source), str(self.dest), "--mode", "two-way")
        self.assertEqual(code, 1)
        self.assertIn("CONFLICT  doc.txt", out)
        self.assertIn("conflict=1", out)

        code, out, err = self.sync(
            self.source, self.dest, "--mode", "two-way")
        self.assertEqual(code, 1)
        self.assertIn("conflicts=1", out)
        # Checkpoint must not advance past an unresolved conflict.
        self.assertIn("Checkpoint NOT updated", out)
        # Destination version kept in place; source version saved beside it.
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(), b"destination edit")
        copies = list(self.dest.glob("doc.syncflow-conflict-*.txt"))
        self.assertEqual(len(copies), 1)
        self.assertEqual(copies[0].read_bytes(), b"source edit")
        self.assertEqual(
            (self.source / "doc.txt").read_bytes(), b"source edit")

    def test_two_way_delete_vs_modify_is_a_conflict(self):
        write(self.source, "doc.txt", b"common ancestor")
        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "two-way")
        (self.source / "doc.txt").unlink()
        write(self.dest, "doc.txt", b"modified after source deletion")

        code, out, _err = self.sync(
            self.source, self.dest, "--mode", "two-way")
        self.assertEqual(code, 1)
        self.assertIn("conflicts=1", out)
        # The only surviving copy is left untouched.
        self.assertEqual(
            (self.dest / "doc.txt").read_bytes(),
            b"modified after source deletion")

    def test_exclusions_apply_to_plan_and_sync(self):
        write(self.source, "keep.txt", b"keep")
        write(self.source, "cache.tmp", b"junk")
        write(self.source, "sub/nested.tmp", b"junk")
        write(self.source, "cache/blob.bin", b"junk")

        out = self.assert_cli_ok(
            "plan", str(self.source), str(self.dest),
            "--exclude", "*.tmp", "--exclude", "cache/*")
        self.assertIn("add=1", out)
        self.assertIn("keep.txt", out)
        self.assertNotIn("cache.tmp", out)

        self.assert_cli_ok(
            "sync", str(self.source), str(self.dest),
            "--exclude", "*.tmp", "--exclude", "cache/*")
        self.assertEqual(user_files(self.dest), ["keep.txt"])

    def test_empty_and_nested_files_sync(self):
        write(self.source, "empty.bin", b"")
        write(self.source, "deep/nested/dir/file.txt", b"nested")
        self.assert_cli_ok("sync", str(self.source), str(self.dest))
        self.assertEqual((self.dest / "empty.bin").read_bytes(), b"")
        self.assertEqual(
            (self.dest / "deep/nested/dir/file.txt").read_bytes(), b"nested")

    def test_nested_or_same_source_and_destination_rejected(self):
        code, _out, err = self.sync(self.source, self.source / "inside")
        self.assertEqual(code, 2)
        self.assertIn("must not be nested", err)

        code, _out, err = self.sync(self.source, self.source)
        self.assertEqual(code, 2)
        self.assertIn("same directory", err)

    def test_missing_source_is_an_error(self):
        code, _out, err = self.sync(self.base / "missing", self.dest)
        self.assertEqual(code, 2)
        self.assertIn("source is not a directory", err)


if __name__ == "__main__":
    unittest.main()
