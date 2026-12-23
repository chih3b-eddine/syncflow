"""Relationships, device registry, transfer queue — via the CLI.

State lives under ``--state-dir`` (relationships.json / devices.json /
queue state written by the Rust engine).

Removed with no CLI equivalent: mid-run queue pause/cancel driven by
a progress callback, and device token issue/verify. The CLI queue
controls act on a queue running in the same process (library use);
from the CLI, ``cancel`` applies to queued jobs and ``pause`` /
``resume`` report state. Token issue/verify is covered through
pairing in test_network.py.
"""

import json
import os
import re
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import CliTestCase, ensure_native, write  # noqa: E402

ensure_native()


def queued_job_id(out: str) -> str:
    match = re.search(r"Queued job ([0-9a-f]+):", out)
    assert match, out
    return match.group(1)


class RelationshipTests(CliTestCase):
    def test_create_list_run_delete_with_exclusions_and_schedule(self):
        write(self.source, "photo.jpg", b"jpeg")
        write(self.source, "cache.tmp", b"junk")
        write(self.source, "sub/notes.txt", b"notes")

        code, out, err = self.state_cli(
            "relationship", "create", "camera",
            str(self.source), str(self.dest),
            "--mode", "backup", "--exclude", "*.tmp",
            "--schedule", "daily 23:00")
        self.assertEqual(code, 0, err)
        self.assertIn("Created relationship 'camera'", out)

        # Persisted on disk, visible to a fresh CLI invocation.
        stored = json.loads((self.state / "relationships.json").read_text())
        self.assertEqual(len(stored), 1)
        self.assertEqual(stored[0]["name"], "camera")
        self.assertEqual(stored[0]["exclusions"], ["*.tmp"])
        self.assertEqual(stored[0]["schedule"], "daily 23:00")
        self.assertEqual(stored[0]["mode"], "backup")

        code, out, _err = self.state_cli("relationship", "list")
        self.assertEqual(code, 0)
        self.assertIn("camera", out)
        self.assertIn("[backup]", out)
        self.assertIn("schedule: daily 23:00", out)
        self.assertIn("exclusions: *.tmp", out)

        code, out, err = self.state_cli("relationship", "run", "camera")
        self.assertEqual(code, 0, err)
        self.assertIn("applied=2", out)
        self.assertEqual((self.dest / "photo.jpg").read_bytes(), b"jpeg")
        self.assertEqual((self.dest / "sub/notes.txt").read_bytes(), b"notes")
        self.assertFalse((self.dest / "cache.tmp").exists())  # excluded

        code, out, _err = self.state_cli("relationship", "list")
        self.assertIn("last: success at", out)

        # Duplicate name is refused.
        code, _out, err = self.state_cli(
            "relationship", "create", "camera",
            str(self.source), str(self.dest))
        self.assertEqual(code, 2)
        self.assertIn("already exists", err)

        code, out, _err = self.state_cli("relationship", "delete", "camera")
        self.assertEqual(code, 0)
        self.assertIn("Deleted relationship 'camera'", out)
        code, out, _err = self.state_cli("relationship", "list")
        self.assertIn("No relationships defined.", out)
        self.assertTrue((self.dest / "photo.jpg").is_file())  # untouched

    def test_run_unknown_relationship_is_an_error(self):
        code, _out, err = self.state_cli("relationship", "run", "nope")
        self.assertEqual(code, 2)
        self.assertIn('no relationship matching "nope"', err)

    def test_mirror_relationship_run_requires_confirmation(self):
        write(self.source, "keep.txt", b"keep")
        write(self.dest, "extra.txt", b"extra")
        code, _out, err = self.state_cli(
            "relationship", "create", "mirror-rel",
            str(self.source), str(self.dest), "--mode", "mirror")
        self.assertEqual(code, 0, err)

        code, out, err = self.state_cli("relationship", "run", "mirror-rel")
        self.assertEqual(code, 2)
        self.assertIn("WARNING: mirror mode", out)
        self.assertTrue((self.dest / "extra.txt").exists())

        code, _out, err = self.state_cli(
            "relationship", "run", "mirror-rel", "--yes")
        self.assertEqual(code, 0, err)
        self.assertFalse((self.dest / "extra.txt").exists())
        trashed = list((self.dest / ".syncflow" / "trash").rglob("extra.txt"))
        self.assertEqual(len(trashed), 1)
        self.assertEqual(trashed[0].read_bytes(), b"extra")


class DeviceRegistryTests(CliTestCase):
    def test_register_rename_revoke(self):
        code, out, _err = self.state_cli("device", "list")
        self.assertEqual(code, 0)
        self.assertIn("No devices registered.", out)

        code, out, err = self.state_cli(
            "device", "register", "Galaxy S25", "--platform", "android")
        self.assertEqual(code, 0, err)
        self.assertIn("trust=pending", out)

        # A pending device has no token material stored.
        stored = json.loads((self.state / "devices.json").read_text())
        self.assertEqual(len(stored), 1)
        self.assertEqual(stored[0]["name"], "Galaxy S25")
        self.assertEqual(stored[0]["platform"], "android")
        self.assertEqual(stored[0]["trust"], "pending")
        self.assertIsNone(stored[0]["token_hash"])

        code, out, _err = self.state_cli("device", "list")
        self.assertIn("Galaxy S25", out)
        self.assertIn("[android]", out)
        self.assertIn("trust=pending", out)

        code, out, err = self.state_cli(
            "device", "rename", "Galaxy S25", "Chiheb's S25")
        self.assertEqual(code, 0, err)
        self.assertIn("Renamed device", out)
        code, out, _err = self.state_cli("device", "list")
        self.assertIn("Chiheb's S25", out)
        self.assertNotIn("Galaxy S25", out)

        code, out, err = self.state_cli("device", "revoke", "Chiheb's S25")
        self.assertEqual(code, 0, err)
        self.assertIn("Revoked trust", out)
        code, out, _err = self.state_cli("device", "list")
        self.assertIn("trust=revoked", out)
        stored = json.loads((self.state / "devices.json").read_text())
        self.assertEqual(stored[0]["trust"], "revoked")


class QueueTests(CliTestCase):
    def setUp(self):
        super().setUp()
        for i in range(6):
            write(self.source, f"file{i}.txt", f"content {i}".encode())

    def enqueue(self, *extra: str) -> str:
        code, out, err = self.state_cli(
            "queue", "enqueue", str(self.source), str(self.dest), *extra)
        self.assertEqual(code, 0, err)
        return queued_job_id(out)

    def test_queue_runs_jobs_to_completion(self):
        code, out, _err = self.state_cli("queue", "list")
        self.assertEqual(code, 0)
        self.assertIn("Queue is empty.", out)

        job = self.enqueue()
        code, out, _err = self.state_cli("queue", "list")
        self.assertIn(job, out)
        self.assertIn("queued", out)

        code, out, err = self.state_cli("queue", "run")
        self.assertEqual(code, 0, err)
        self.assertIn(job, out)
        self.assertIn("completed", out)
        self.assertIn("success", out)
        for i in range(6):
            self.assertEqual(
                (self.dest / f"file{i}.txt").read_bytes(),
                f"content {i}".encode())

        # Completed state persists across CLI invocations.
        code, out, _err = self.state_cli("queue", "list")
        self.assertIn("completed", out)

    def test_enqueue_relationship_job(self):
        code, _out, err = self.state_cli(
            "relationship", "create", "nightly",
            str(self.source), str(self.dest))
        self.assertEqual(code, 0, err)
        code, out, err = self.state_cli(
            "queue", "enqueue-relationship", "nightly")
        self.assertEqual(code, 0, err)
        self.assertIn("nightly", out)

        code, out, err = self.state_cli("queue", "run")
        self.assertEqual(code, 0, err)
        self.assertIn("completed", out)
        self.assertTrue((self.dest / "file0.txt").is_file())

    def test_cancel_queued_job(self):
        job = self.enqueue()
        code, out, err = self.state_cli("queue", "cancel", job)
        self.assertEqual(code, 0, err)
        self.assertIn("cancelled", out)

        code, out, _err = self.state_cli("queue", "run")
        self.assertEqual(code, 0)
        self.assertIn("cancelled", out)
        self.assertFalse((self.dest / "file0.txt").exists())

    def test_pause_resume_report_state_for_queued_job(self):
        # CLI pause/resume act on a queue running in-process; for a
        # merely queued job they report its state and leave it queued,
        # so a later `queue run` still executes it.
        job = self.enqueue()
        code, out, err = self.state_cli("queue", "pause", job)
        self.assertEqual(code, 0, err)
        self.assertIn(f"Job {job}: queued", out)
        code, out, err = self.state_cli("queue", "resume", job)
        self.assertEqual(code, 0, err)
        self.assertIn(f"Job {job}: queued", out)

        code, out, _err = self.state_cli("queue", "run")
        self.assertEqual(code, 0)
        self.assertIn("completed", out)
        self.assertTrue((self.dest / "file5.txt").is_file())

    def test_failed_job_makes_queue_run_exit_1(self):
        code, out, err = self.state_cli(
            "queue", "enqueue", str(self.base / "missing"), str(self.dest))
        self.assertEqual(code, 0, err)
        job = queued_job_id(out)

        code, out, _err = self.state_cli("queue", "run")
        self.assertEqual(code, 1)
        self.assertIn(job, out)
        self.assertIn("failed", out)
        self.assertIn("source is not a directory", out)


if __name__ == "__main__":
    unittest.main()
