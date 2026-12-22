"""Relationships, device registry, transfer queue pause/resume/cancel."""

import tempfile
import time
import unittest
from pathlib import Path

from syncflow_engine import (
    DeviceRegistry,
    RelationshipStore,
    SyncMode,
    TransferQueue,
)


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


class RelationshipTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.state = base / "state"
        self.source = base / "phone"
        self.dest = base / "ssd"
        self.source.mkdir()

    def tearDown(self):
        self.tmp.cleanup()

    def test_create_list_run_delete_with_exclusions_and_schedule(self):
        write(self.source, "photo.jpg", b"jpeg")
        write(self.source, "cache.tmp", b"junk")
        write(self.source, "sub/notes.txt", b"notes")
        store = RelationshipStore(self.state)
        rel = store.create(
            "camera", self.source, self.dest, SyncMode.BACKUP,
            exclusions=["*.tmp"], schedule="daily 23:00",
        )
        self.assertEqual(rel.schedule, "daily 23:00")

        # Persisted across store instances.
        reopened = RelationshipStore(self.state)
        self.assertEqual([r.name for r in reopened.list()], ["camera"])
        self.assertEqual(reopened.get("camera").exclusions, ["*.tmp"])

        result = reopened.run("camera")
        self.assertTrue(result.success)
        self.assertTrue((self.dest / "photo.jpg").is_file())
        self.assertTrue((self.dest / "sub/notes.txt").is_file())
        self.assertFalse((self.dest / "cache.tmp").exists())  # excluded
        self.assertEqual(reopened.get("camera").last_status, "success")
        self.assertIsNotNone(reopened.get("camera").last_run_at)

        with self.assertRaises(ValueError):
            store.create("camera", self.source, self.dest, SyncMode.BACKUP)

        deleted = reopened.delete("camera")
        self.assertEqual(deleted.name, "camera")
        self.assertEqual(reopened.list(), [])
        self.assertTrue((self.dest / "photo.jpg").is_file())  # files untouched


class DeviceRegistryTests(unittest.TestCase):
    def test_register_rename_revoke_and_token_hashing(self):
        with tempfile.TemporaryDirectory() as tmp:
            registry = DeviceRegistry(Path(tmp) / "state")
            device = registry.register("Galaxy S25", platform="android")
            self.assertEqual(device.trust, "pending")

            token = registry.issue_token(device.id)
            self.assertEqual(registry.get(device.id).trust, "trusted")
            self.assertTrue(registry.verify_token(device.id, token))
            self.assertFalse(registry.verify_token(device.id, "wrong-token"))
            # Plaintext token is never stored.
            stored = (Path(tmp) / "state" / "devices.json").read_text()
            self.assertNotIn(token, stored)

            renamed = registry.rename(device.id, "Chiheb's S25")
            self.assertEqual(renamed.name, "Chiheb's S25")
            self.assertEqual(registry.get("Chiheb's S25").id, device.id)

            registry.revoke(device.id)
            self.assertEqual(registry.get(device.id).trust, "revoked")
            self.assertFalse(registry.verify_token(device.id, token))


class QueueTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        base = Path(self.tmp.name)
        self.state = base / "state"
        self.source = base / "phone"
        self.dest = base / "ssd"
        self.source.mkdir()
        for i in range(6):
            write(self.source, f"file{i}.txt", f"content {i}".encode())

    def tearDown(self):
        self.tmp.cleanup()

    def test_queue_runs_jobs_to_completion(self):
        queue = TransferQueue(self.state)
        job = queue.enqueue_sync(self.source, self.dest, SyncMode.BACKUP)
        self.assertEqual(job.state, "queued")
        queue.run_all()
        finished = queue.get(job.id)
        self.assertEqual(finished.state, "completed")
        self.assertEqual(finished.counts["applied"], 6)
        self.assertTrue((self.dest / "file5.txt").is_file())
        # State persisted.
        self.assertEqual(TransferQueue(self.state).get(job.id).state, "completed")

    def test_queue_pause_and_resume(self):
        queue = TransferQueue(self.state)
        job = queue.enqueue_sync(self.source, self.dest, SyncMode.BACKUP)
        paused_once = []

        def progress(current_job, item):
            if item.status == "applied" and not paused_once:
                paused_once.append(True)
                queue.pause(current_job.id)

        queue.start(progress=progress)
        deadline = time.time() + 10
        while queue.get(job.id).state != "paused" and time.time() < deadline:
            time.sleep(0.02)
        self.assertEqual(queue.get(job.id).state, "paused")
        applied_while_paused = len(list(self.dest.glob("file*.txt")))
        self.assertLess(applied_while_paused, 6)

        queue.resume(job.id)
        self.assertTrue(queue.wait(timeout=10))
        self.assertEqual(queue.get(job.id).state, "completed")
        self.assertEqual(len(list(self.dest.glob("file*.txt"))), 6)

    def test_queue_cancel_marks_remaining_cancelled(self):
        queue = TransferQueue(self.state)
        job = queue.enqueue_sync(self.source, self.dest, SyncMode.BACKUP)

        def progress(current_job, item):
            if item.status == "applied":
                queue.cancel(current_job.id)

        queue.run_all(progress=progress)
        finished = queue.get(job.id)
        self.assertEqual(finished.state, "cancelled")
        result = queue.result(job.id)
        self.assertIsNotNone(result)
        self.assertFalse(result.success)
        self.assertGreater(len(result.cancelled), 0)
        # Checkpoint never advances on a cancelled run.
        self.assertIsNone(result.checkpoint_path)

    def test_cancel_queued_job(self):
        queue = TransferQueue(self.state)
        job = queue.enqueue_sync(self.source, self.dest, SyncMode.BACKUP)
        queue.cancel(job.id)
        self.assertEqual(queue.get(job.id).state, "cancelled")
        queue.run_all()
        self.assertFalse((self.dest / "file0.txt").exists())


if __name__ == "__main__":
    unittest.main()
