"""Two devices as the apps run them: separate processes, encrypted, paired by code."""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import ensure_native, write  # noqa: E402

ensure_native()

from syncflow_engine._native import load_bindings  # noqa: E402

ROOT = Path(__file__).resolve().parent.parent
CODE = "123-456"

SERVER = """
import sys
from syncflow_engine._native import load_bindings
engine = load_bindings()
root, state, code = sys.argv[1:]
server = engine.start_device_server(root, state, 0, "Mac", code)
print(server.port(), engine.pairing_fingerprint(state), flush=True)
sys.stdin.read()
"""


class TwoDevicesTests(unittest.TestCase):
    def setUp(self):
        self.engine = load_bindings()
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        base = Path(temp.name)
        self.mac, self.phone = base / "mac", base / "phone"
        self.mac.mkdir()
        self.phone.mkdir()
        self.state = str(base / "phone-state")
        self.server = subprocess.Popen(
            [sys.executable, "-c", SERVER, str(self.mac),
             str(base / "mac-state"), CODE],
            cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
        self.addCleanup(self.stop_server)
        port, self.fingerprint = self.server.stdout.readline().split()
        self.connection = self.engine.PeerConnectionConfig(
            host="127.0.0.1", port=int(port), device_name="Phone",
            platform="android", tls=None)

    def stop_server(self):
        if self.server.stdin.closed:
            return
        self.server.stdin.close()
        self.server.wait(timeout=10)
        self.server.stdout.close()

    def pair(self, code=CODE, fingerprint=None):
        return self.engine.pair_device(
            self.connection, code, 49320, self.state, fingerprint)

    def sync(self, device):
        options = self.engine.FolderOptions(
            decisions={}, exclusions=[], dry_run=False)
        return self.engine.sync_folder_with_device(
            str(self.phone), self.state, device, self.connection, options,
            None, None)

    def test_typed_code_pairs_and_syncs_both_ways(self):
        with self.assertRaises(self.engine.PeerSyncError):
            self.pair("000-000")
        device = self.pair()
        write(self.phone, "photos/one.jpg", b"p" * 3_000_000)
        write(self.mac, "notes.txt", b"from the mac")
        report = self.sync(device)
        self.assertEqual(report.sent, ["photos/one.jpg"])
        self.assertEqual(report.received, ["notes.txt"])
        self.assertEqual((self.mac / "photos/one.jpg").stat().st_size, 3_000_000)
        self.assertEqual((self.phone / "notes.txt").read_bytes(), b"from the mac")
        # The code worked once.
        with self.assertRaises(self.engine.PeerSyncError):
            self.pair()

    def look(self):
        return self.engine.folder_overview(str(self.phone), self.state, [])

    def test_conflict_is_settled_on_both_devices(self):
        device = self.pair()
        write(self.phone, "notes.txt", b"first")
        self.sync(device)
        self.assertFalse(self.look().devices[0].sync_due)
        write(self.phone, "notes.txt", b"from the phone")
        write(self.mac, "notes.txt", b"from the mac!")
        self.assertTrue(self.look().devices[0].sync_due)
        self.assertEqual(self.sync(device).conflicts, ["notes.txt"])

        versions, = self.look().conflicts
        wanted = (self.phone / versions.copy.path).read_bytes()
        self.engine.settle_versions(
            str(self.phone), self.state, versions.copy.path,
            self.engine.KeepVersion.COPY)
        report = self.sync(device)
        self.assertEqual(report.pending_deletions, [])
        for folder in (self.phone, self.mac):
            files = [p.name for p in folder.iterdir() if p.is_file()]
            self.assertEqual(files, ["notes.txt"])
            self.assertEqual((folder / "notes.txt").read_bytes(), wanted)
        self.assertFalse(self.look().devices[0].sync_due)

    def test_a_device_that_is_off_is_reported_as_such(self):
        device = self.pair()
        self.stop_server()
        with self.assertRaises(self.engine.PeerSyncError.Unreachable):
            self.sync(device)

    def test_scanned_code_refuses_another_certificate(self):
        with self.assertRaises(self.engine.PeerSyncError):
            self.pair(fingerprint="0" * 64)
        self.pair(fingerprint=self.fingerprint)


if __name__ == "__main__":
    unittest.main()
