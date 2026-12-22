"""Resumable transfer, checkpoint/history rules, and the CLI surface."""

import io
import json
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

from syncflow_engine import SyncMode, load_history, sync_directories
from syncflow_engine.cli import main
from syncflow_engine.hashing import hash_bytes
from syncflow_engine.transfer import staging_paths
from syncflow_engine.util import write_json_atomic


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


def seed_partial(dest: Path, rel: str, content: bytes, partial: bytes) -> None:
    """Pre-seed a staging .part + checkpoint sidecar, as an interrupted
    transfer would leave behind."""
    staging = dest / ".syncflow" / "staging"
    staging.mkdir(parents=True, exist_ok=True)
    part, sidecar = staging_paths(staging, rel)
    part.write_bytes(partial)
    write_json_atomic(
        sidecar,
        {
            "relative_path": rel,
            "source_size": len(content),
            "source_hash": hash_bytes(content),
            "bytes_written": len(partial),
            "updated_at": "2026-12-22T00:00:00+00:00",
        },
    )


class TransferTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.source = base / "phone"
        self.dest = base / "ssd"
        self.source.mkdir()
        self.dest.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_resumable_transfer_from_preseeded_partial(self):
        content = bytes(range(256)) * 64  # 16 KiB deterministic content
        write(self.source, "video.mp4", content)
        half = len(content) // 2
        seed_partial(self.dest, "video.mp4", content, content[:half])

        result = sync_directories(
            self.source, self.dest, SyncMode.BACKUP, chunk_size=1024
        )
        self.assertTrue(result.success)
        applied = result.applied
        self.assertEqual(len(applied), 1)
        self.assertEqual(applied[0].resumed_from_bytes, half)
        self.assertEqual((self.dest / "video.mp4").read_bytes(), content)
        # Staging is cleaned up after a verified transfer.
        staging = self.dest / ".syncflow" / "staging"
        self.assertEqual(list(staging.glob("*.part")), [])

    def test_checkpoint_and_history_written_after_verified_sync(self):
        write(self.source, "a.txt", b"alpha")
        result = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertTrue(result.success)
        self.assertIsNotNone(result.checkpoint_path)
        checkpoint = json.loads(Path(result.checkpoint_path).read_text())
        self.assertEqual(sorted(checkpoint["entries"]), ["a.txt"])
        self.assertEqual(checkpoint["mode"], "backup")

        self.assertIsNotNone(result.history_path)
        history = load_history(self.dest)
        self.assertEqual(len(history), 1)
        self.assertTrue(history[0]["success"])
        self.assertTrue(history[0]["checkpoint_updated"])

        journal = json.loads(Path(result.journal_path).read_text())
        self.assertEqual(journal["status"], "completed")

    def test_failed_file_is_never_marked_synced(self):
        good = b"good file"
        bad = b"x" * 4096
        write(self.source, "good.txt", good)
        write(self.source, "bad.bin", bad)
        # A full-size but corrupted partial: resume trusts the sidecar,
        # then hash verification must catch the corruption.
        seed_partial(self.dest, "bad.bin", bad, b"y" * len(bad))

        result = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertFalse(result.success)
        self.assertEqual([r.action.path for r in result.failures], ["bad.bin"])
        self.assertFalse((self.dest / "bad.bin").exists())
        self.assertEqual((self.dest / "good.txt").read_bytes(), good)
        # Checkpoint does not advance on a failed run, so bad.bin is not
        # marked synced; the failure is still recorded in history/journal.
        self.assertIsNone(result.checkpoint_path)
        checkpoints = list(
            (self.dest / ".syncflow" / "manifests" / "checkpoints").glob("*.json")
        )
        self.assertEqual(checkpoints, [])
        history = load_history(self.dest)
        self.assertEqual(len(history), 1)
        self.assertFalse(history[0]["success"])
        self.assertEqual(history[0]["counts"]["failed"], 1)
        journal = json.loads(Path(result.journal_path).read_text())
        self.assertEqual(journal["status"], "completed_with_issues")

        # A retry after the corrupt partial was discarded succeeds cleanly.
        retry = sync_directories(self.source, self.dest, SyncMode.BACKUP)
        self.assertTrue(retry.success)
        self.assertEqual((self.dest / "bad.bin").read_bytes(), bad)


class CliTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.source = base / "phone"
        self.dest = base / "ssd"
        self.source.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def run_cli(self, argv):
        out, err = io.StringIO(), io.StringIO()
        with redirect_stdout(out), redirect_stderr(err):
            code = main(argv)
        return code, out.getvalue(), err.getvalue()

    def test_cli_end_to_end(self):
        write(self.source, "notes.txt", b"hello")
        write(self.source, "copy-of-notes.txt", b"hello")

        code, out, _ = self.run_cli(
            ["init-library", str(self.dest), "--name", "Test SSD"]
        )
        self.assertEqual(code, 0)
        self.assertIn("library_id:", out)

        code, out, _ = self.run_cli(
            ["sync", str(self.source), str(self.dest), "--mode", "backup"]
        )
        self.assertEqual(code, 0, out)
        self.assertIn("applied=2", out)

        code, out, _ = self.run_cli(
            ["plan", str(self.source), str(self.dest), "--mode", "backup"]
        )
        self.assertEqual(code, 0)
        self.assertIn("unchanged=2", out)

        code, out, _ = self.run_cli(["duplicates", str(self.dest)])
        self.assertEqual(code, 0)
        self.assertIn("notes.txt", out)
        self.assertIn("copy-of-notes.txt", out)

        code, out, _ = self.run_cli(["status", str(self.dest)])
        self.assertEqual(code, 0)
        self.assertIn("Test SSD", out)

        code, out, _ = self.run_cli(["history", str(self.dest)])
        self.assertEqual(code, 0)
        self.assertIn("backup", out)
        self.assertIn("success", out)

    def test_cli_mirror_deletions_require_confirmation(self):
        write(self.source, "a.txt", b"a")
        code, _, _ = self.run_cli(
            ["sync", str(self.source), str(self.dest), "--mode", "mirror", "--yes"]
        )
        self.assertEqual(code, 0)
        (self.source / "a.txt").unlink()

        # Non-interactive without --yes: abort, delete nothing.
        with mock.patch.object(sys, "stdin", io.StringIO("")):
            code, out, err = self.run_cli(
                ["sync", str(self.source), str(self.dest), "--mode", "mirror"]
            )
        self.assertEqual(code, 2)
        self.assertIn("WARNING", out)
        self.assertTrue((self.dest / "a.txt").exists())

        code, out, _ = self.run_cli(
            ["sync", str(self.source), str(self.dest), "--mode", "mirror", "--yes"]
        )
        self.assertEqual(code, 0)
        self.assertFalse((self.dest / "a.txt").exists())

    def test_cli_conflict_exits_nonzero(self):
        write(self.source, "doc.txt", b"ancestor")
        code, _, _ = self.run_cli(
            ["sync", str(self.source), str(self.dest), "--mode", "two-way"]
        )
        self.assertEqual(code, 0)
        write(self.source, "doc.txt", b"source edit")
        write(self.dest, "doc.txt", b"destination edit")

        code, out, _ = self.run_cli(
            ["plan", str(self.source), str(self.dest), "--mode", "two-way"]
        )
        self.assertEqual(code, 1)
        self.assertIn("CONFLICT", out)

        code, out, err = self.run_cli(
            ["sync", str(self.source), str(self.dest), "--mode", "two-way"]
        )
        self.assertEqual(code, 1)
        self.assertIn("conflicts=1", out)

    def test_cli_status_on_non_library_is_an_error(self):
        code, _, err = self.run_cli(["status", str(self.source)])
        self.assertEqual(code, 2)
        self.assertIn("not a SyncFlow library", err)


if __name__ == "__main__":
    unittest.main()
