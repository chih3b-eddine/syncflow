"""Peer sync over localhost: pairing, auth, transfer, discovery."""

import json
import os
import stat
import sys
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import CliTestCase, ensure_native, write  # noqa: E402

ensure_native()

from syncflow_engine._native import load_bindings  # noqa: E402


def bindings_qr(bindings, text):
    return bindings.render_pairing_qr(text)


class PeerSyncTests(CliTestCase):
    def setUp(self):
        super().setUp()
        self.client_dir = self.base / "phone"
        self.server_dir = self.base / "mac"
        self.client_dir.mkdir()
        self.server_dir.mkdir()
        self.server_state = self.base / "server-state"
        self.client_state = self.base / "client-state"

        bindings = load_bindings()
        self.bindings = bindings
        self.pairing_code = bindings.generate_pairing_code()
        self.server = bindings.start_peer_server(
            str(self.server_dir), str(self.server_state),
            "127.0.0.1", 0, "Test Mac", self.pairing_code,
            bindings.device_tls_files(str(self.server_state)))
        self.addCleanup(self.server.stop)
        self.port = str(self.server.port())

    def test_pair_with_link(self):
        fingerprint = self.bindings.pairing_fingerprint(str(self.server_state))
        link = "syncflow://pair?host=127.0.0.1&port=%s&code=%s&fp=" % (
            self.port, self.pairing_code)
        # Another device's certificate is refused before the code is tried.
        code, _out, _err = self.cli(
            "--state-dir", str(self.client_state), "pair", link + "0" * 64)
        self.assertEqual(code, 2)
        link += fingerprint
        code, out, err = self.cli(
            "--state-dir", str(self.client_state), "pair", link)
        self.assertEqual(code, 0, err)
        self.assertIn("Paired with", out)
        self.assertIn("\u2588", bindings_qr(self.bindings, link))

    def pair(self, code=None, name="Galaxy S25"):
        return self.cli(
            "--state-dir", str(self.client_state),
            "pair", "127.0.0.1", self.port,
            code if code is not None else self.pairing_code,
            "--name", name)

    def peer_sync(self, *extra):
        return self.cli(
            "--state-dir", str(self.client_state),
            "peer-sync", str(self.client_dir), "127.0.0.1", self.port,
            *extra)

    def test_credentials_without_encryption_are_not_used_silently(self):
        self.pair_ok()
        peers_file = self.client_state / "peers.json"
        peers = json.loads(peers_file.read_text())
        for entry in peers.values():
            self.assertEqual(len(entry["fingerprint"]), 64)
            entry["fingerprint"] = None
        peers_file.write_text(json.dumps(peers))
        code, _out, err = self.peer_sync()
        self.assertEqual(code, 2)
        self.assertIn("pair again", err)

    def pair_ok(self):
        code, out, err = self.pair()
        self.assertEqual(code, 0, err)
        self.assertIn("Paired with 'Test Mac'", out)
        return out

    def test_pairing_wrong_code_rejected_right_code_saves_credentials(self):
        wrong = "000-000" if self.pairing_code != "000-000" else "111-111"
        code, _out, err = self.pair(code=wrong)
        self.assertEqual(code, 2)
        self.assertIn("pairing rejected: wrong pairing code", err)
        self.assertFalse((self.client_state / "peers.json").exists())

        self.pair_ok()
        peers_file = self.client_state / "peers.json"
        self.assertTrue(peers_file.is_file())
        if os.name == "posix":
            self.assertEqual(
                stat.S_IMODE(peers_file.stat().st_mode), 0o600)
        peers = json.loads(peers_file.read_text())
        self.assertEqual(len(peers), 1)
        entry = next(iter(peers.values())) \
            if isinstance(peers, dict) else peers[0]
        self.assertTrue(entry["device_id"])
        self.assertTrue(entry["token"])

        # Server side: device registered as trusted, token not in
        # plaintext in the registry.
        code, out, _err = self.cli(
            "--state-dir", str(self.server_state), "device", "list")
        self.assertEqual(code, 0)
        self.assertIn("Galaxy S25", out)
        self.assertIn("trust=trusted", out)
        stored = (self.server_state / "devices.json").read_text()
        self.assertNotIn(entry["token"], stored)

    def test_peer_sync_without_pairing_is_an_error(self):
        write(self.client_dir, "a.txt", b"alpha")
        code, _out, err = self.peer_sync()
        self.assertEqual(code, 2)
        self.assertIn("No saved pairing for this peer", err)
        self.assertFalse((self.server_dir / "a.txt").exists())

    def test_unauthenticated_and_revoked_rejected(self):
        write(self.client_dir, "a.txt", b"alpha")
        code, _out, err = self.peer_sync(
            "--device-id", "nonexistent", "--token", "wrong-token",
            "--insecure")
        self.assertEqual(code, 2)
        self.assertIn("authentication", err)
        self.assertFalse((self.server_dir / "a.txt").exists())

        self.pair_ok()
        code, _out, err = self.cli(
            "--state-dir", str(self.server_state),
            "device", "revoke", "Galaxy S25")
        self.assertEqual(code, 0, err)
        code, _out, err = self.peer_sync()
        self.assertEqual(code, 2)
        self.assertIn("authentication", err)
        self.assertFalse((self.server_dir / "a.txt").exists())

    def test_authenticated_backup_transfer_then_unchanged(self):
        self.pair_ok()
        write(self.client_dir, "notes.txt", b"hello peer")
        write(self.client_dir, "Photos/big.jpg", b"j" * 700_000)

        code, out, err = self.peer_sync()
        self.assertEqual(code, 0, err)
        self.assertIn("applied=2", out)
        self.assertEqual(
            (self.server_dir / "notes.txt").read_bytes(), b"hello peer")
        self.assertEqual(
            (self.server_dir / "Photos/big.jpg").read_bytes(),
            b"j" * 700_000)

        # Second run: everything unchanged via checkpoint/manifest diff.
        code, out, err = self.peer_sync()
        self.assertEqual(code, 0, err)
        self.assertIn("applied=0, unchanged=2", out)

    def test_two_way_both_directions_and_conflict(self):
        self.pair_ok()
        write(self.client_dir, "from-phone.txt", b"phone")
        write(self.server_dir, "from-mac.txt", b"mac")
        write(self.client_dir, "shared.txt", b"ancestor")

        code, out, err = self.peer_sync("--mode", "two-way")
        self.assertEqual(code, 0, err)
        self.assertEqual(
            (self.server_dir / "from-phone.txt").read_bytes(), b"phone")
        self.assertEqual(
            (self.client_dir / "from-mac.txt").read_bytes(), b"mac")
        self.assertEqual(
            (self.server_dir / "shared.txt").read_bytes(), b"ancestor")

        # Both sides edit shared.txt -> conflict, both versions kept.
        write(self.client_dir, "shared.txt", b"phone edit")
        write(self.server_dir, "shared.txt", b"mac edit")
        code, out, _err = self.peer_sync("--mode", "two-way")
        self.assertEqual(code, 1)
        self.assertIn("conflicts=1", out)
        self.assertEqual(
            (self.server_dir / "shared.txt").read_bytes(), b"mac edit")
        copies = list(self.server_dir.glob("shared.syncflow-conflict-*.txt"))
        self.assertEqual(len(copies), 1)
        self.assertEqual(copies[0].read_bytes(), b"phone edit")

    def test_discovery_loopback(self):
        responder = self.bindings.start_discovery_responder(
            "Test Mac", self.server.port(), "127.0.0.1", 0)
        self.addCleanup(responder.stop)
        code, out, err = self.cli(
            "discover", "--timeout", "2",
            "--port", str(responder.port()), "--target", "127.0.0.1")
        if code == 2 and "io error" in err:
            # UDP send blocked by the sandbox (e.g. Operation not
            # permitted); the round-trip runs where UDP is allowed.
            self.skipTest(
                f"UDP discovery blocked in this environment: {err.strip()}")
        self.assertEqual(code, 0, err)
        self.assertIn("Test Mac", out)
        self.assertIn(f"127.0.0.1:{self.server.port()}", out)


if __name__ == "__main__":
    unittest.main()
