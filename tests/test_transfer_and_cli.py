"""Checkpoint/history/journal rules and the CLI surface itself.

Removed with no CLI equivalent: resumable transfer from a pre-seeded
staging partial (the staging format is a Rust-engine internal; resume
is covered by the Rust tests). The failed-file rule is covered here
through a real failure the CLI can produce: a destination path where
a directory is needed but a file sits.
"""

import json
import os
import sys
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import (  # noqa: E402
    CliTestCase, ensure_native, run_cli, write,
)

ensure_native()

from syncflow_engine import __version__  # noqa: E402


def read_json_files(root: Path) -> list[dict]:
    return [json.loads(p.read_text()) for p in sorted(root.glob("*.json"))]


class TransferRecordTests(CliTestCase):
    def test_checkpoint_history_journal_written_after_verified_sync(self):
        write(self.source, "a.txt", b"alpha")
        out = self.assert_cli_ok("sync", str(self.source), str(self.dest))
        self.assertIn("Checkpoint updated:", out)
        self.assertIn("History record:", out)

        metadata = self.dest / ".syncflow"
        checkpoints = read_json_files(
            metadata / "manifests" / "checkpoints")
        self.assertEqual(len(checkpoints), 1)
        checkpoint = checkpoints[0]
        self.assertEqual(sorted(checkpoint["entries"]), ["a.txt"])
        self.assertEqual(checkpoint["mode"], "backup")
        self.assertEqual(checkpoint["hash_algorithm"], "blake3")
        self.assertEqual(checkpoint["entries"]["a.txt"]["size"], 5)

        history = read_json_files(metadata / "history")
        self.assertEqual(len(history), 1)
        self.assertTrue(history[0]["success"])
        self.assertTrue(history[0]["checkpoint_updated"])
        self.assertEqual(history[0]["counts"]["applied"], 1)
        self.assertEqual(history[0]["mode"], "backup")

        journals = read_json_files(metadata / "journal")
        self.assertEqual(len(journals), 1)
        self.assertEqual(journals[0]["status"], "completed")

    def test_failed_file_is_never_marked_synced(self):
        write(self.source, "good.txt", b"good file")
        write(self.source, "sub/file.txt", b"nested")
        # A file where the destination needs a directory: transfer of
        # sub/file.txt must fail, good.txt still applies.
        write(self.dest, "sub", b"i am a file")

        code, out, _err = self.sync(self.source, self.dest)
        self.assertEqual(code, 1)
        self.assertIn("FAILED    sub/file.txt", out)
        self.assertIn("failed=1", out)
        self.assertIn("Checkpoint NOT updated", out)
        self.assertEqual((self.dest / "good.txt").read_bytes(), b"good file")

        metadata = self.dest / ".syncflow"
        # No checkpoint: nothing is marked synced past the failure.
        self.assertEqual(
            list((metadata / "manifests" / "checkpoints").glob("*.json")),
            [])
        history = read_json_files(metadata / "history")
        self.assertEqual(len(history), 1)
        self.assertFalse(history[0]["success"])
        self.assertEqual(history[0]["counts"]["failed"], 1)
        journals = read_json_files(metadata / "journal")
        self.assertEqual(journals[0]["status"], "completed_with_issues")

        # Remove the blocker; the retry completes and checkpoints.
        (self.dest / "sub").unlink()
        out = self.assert_cli_ok("sync", str(self.source), str(self.dest))
        self.assertIn("failed=0", out)
        self.assertEqual(
            (self.dest / "sub/file.txt").read_bytes(), b"nested")
        self.assertEqual(
            len(list((metadata / "manifests" / "checkpoints")
                     .glob("*.json"))), 1)

    def test_history_lists_runs_and_empty_history(self):
        code, out, _err = self.cli("history", str(self.dest))
        self.assertEqual(code, 0)
        self.assertIn("No sync history recorded", out)

        write(self.source, "a.txt", b"alpha")
        self.assert_cli_ok("sync", str(self.source), str(self.dest))
        write(self.source, "a.txt", b"alpha v2")
        self.assert_cli_ok("sync", str(self.source), str(self.dest))

        out = self.assert_cli_ok("history", str(self.dest))
        lines = [line for line in out.splitlines() if "backup" in line]
        self.assertEqual(len(lines), 2)
        for line in lines:
            self.assertIn("success", line)
            self.assertIn("applied=1", line)
            self.assertIn(f"{self.source} -> {self.dest}", line)


class CliSurfaceTests(CliTestCase):
    def test_cli_end_to_end(self):
        write(self.source, "notes.txt", b"hello")
        write(self.source, "copy-of-notes.txt", b"hello")

        out = self.assert_cli_ok(
            "init-library", str(self.dest), "--name", "Test SSD")
        self.assertIn("library_id:", out)

        out = self.assert_cli_ok(
            "sync", str(self.source), str(self.dest), "--mode", "backup")
        self.assertIn("applied=2", out)
        # Library destinations keep metadata in SyncFlow/, not .syncflow/.
        self.assertTrue((self.dest / "SyncFlow" / "history").is_dir())
        self.assertFalse((self.dest / ".syncflow").exists())

        out = self.assert_cli_ok(
            "plan", str(self.source), str(self.dest), "--mode", "backup")
        self.assertIn("unchanged=2", out)

        out = self.assert_cli_ok("duplicates", str(self.dest))
        self.assertIn("notes.txt", out)
        self.assertIn("copy-of-notes.txt", out)

        out = self.assert_cli_ok("status", str(self.dest))
        self.assertIn("Test SSD", out)
        self.assertIn("history runs:   1", out)

        out = self.assert_cli_ok("history", str(self.dest))
        self.assertIn("backup", out)
        self.assertIn("success", out)

    def test_version_and_help(self):
        # argparse prints --version/--help, then exits 0.
        import io
        from contextlib import redirect_stdout

        from syncflow_engine.cli import main

        out = io.StringIO()
        with redirect_stdout(out), self.assertRaises(SystemExit) as ctx:
            main(["--version"])
        self.assertEqual(ctx.exception.code, 0)
        self.assertEqual(out.getvalue().strip(), f"syncflow {__version__}")

        out = io.StringIO()
        with redirect_stdout(out), self.assertRaises(SystemExit) as ctx:
            main(["--help"])
        self.assertEqual(ctx.exception.code, 0)
        self.assertIn("init-library", out.getvalue())
        self.assertIn("peer-sync", out.getvalue())

    def test_usage_errors_exit_2(self):
        for argv in ([], ["bogus-command"], ["sync"],
                     ["sync", "a", "b", "--mode", "bogus"],
                     ["conflicts", "resolve", "x", "y"]):
            with self.subTest(argv=argv):
                with self.assertRaises(SystemExit) as ctx:
                    run_cli(*argv)
                self.assertEqual(ctx.exception.code, 2)

    def test_tls_flags_error_instead_of_silent_plaintext(self):
        # TLS peer transport is not in the Rust engine yet; the flags
        # are accepted for compatibility but must fail loudly.
        cases = [
            ("serve", str(self.source), "--cert", "c.pem", "--key", "k.pem"),
            ("pair", "127.0.0.1", "49320", "123-456", "--cafile", "ca.pem"),
            ("peer-sync", str(self.source), "127.0.0.1", "49320",
             "--insecure"),
        ]
        for argv in cases:
            with self.subTest(argv=argv):
                code, _out, err = self.cli(*argv)
                self.assertEqual(code, 2)
                self.assertIn(
                    "TLS peer transport not yet available in Rust engine",
                    err)


if __name__ == "__main__":
    unittest.main()
