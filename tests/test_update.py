"""Update-check logic: semver, release parsing, checksums, staging.

No network: GitHub payloads are fixtures and downloads go through a
fake opener. See syncflow_engine/update.py and docs/releasing.md.
"""

import hashlib
import io
import json
import tempfile
import unittest
import urllib.error
from pathlib import Path

from syncflow_engine import __version__
from syncflow_engine.update import (
    UpdateError,
    Version,
    fetch_latest_release,
    is_newer,
    parse_release,
    parse_sha256sums,
    stage_update,
    verify_sha256,
)

PYZ_BYTES = b"fake-zipapp-bytes"
PYZ_NAME = "syncflow-v9.9.9-python.pyz"
PYZ_SHA = hashlib.sha256(PYZ_BYTES).hexdigest()

RELEASE_FIXTURE = {
    "tag_name": "v9.9.9",
    "name": "SyncFlow 9.9.9",
    "html_url": "https://github.com/chih3b-eddine/syncflow/releases/tag/v9.9.9",
    "body": "Release notes here.",
    "prerelease": False,
    "draft": False,
    "assets": [
        {
            "name": PYZ_NAME,
            "browser_download_url": f"https://example.invalid/{PYZ_NAME}",
            "size": len(PYZ_BYTES),
        },
        {
            "name": "SHA256SUMS",
            "browser_download_url": "https://example.invalid/SHA256SUMS",
            "size": 90,
        },
        {"name": "broken-asset-without-url"},
        "not-a-dict",
    ],
    "some_future_field": {"ignored": True},
}

SUMS_TEXT = f"{PYZ_SHA}  {PYZ_NAME}\n{'0' * 64}  other.tar.gz\n"


class FakeResponse(io.BytesIO):
    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
        return False


def fake_opener(payloads):
    """urlopen stand-in serving ``payloads`` keyed by URL suffix."""
    def opener(request, timeout=None):
        url = request.full_url
        for suffix, data in payloads.items():
            if url.endswith(suffix):
                return FakeResponse(data)
        raise urllib.error.URLError(f"no fixture for {url}")
    return opener


class SemverTests(unittest.TestCase):
    def test_parse_strips_v_and_build_metadata(self):
        self.assertEqual(str(Version.parse("v1.2.3")), "1.2.3")
        self.assertEqual(str(Version.parse("1.2.3+build.5")), "1.2.3")

    def test_ordering(self):
        ordered = ["0.1.0", "0.2.0", "0.2.1", "0.10.0", "1.0.0"]
        versions = [Version.parse(v) for v in ordered]
        self.assertEqual(versions, sorted(reversed(versions)))

    def test_prerelease_sorts_before_release(self):
        self.assertLess(Version.parse("1.0.0-alpha"), Version.parse("1.0.0"))
        self.assertLess(Version.parse("1.0.0-alpha"),
                        Version.parse("1.0.0-alpha.1"))
        self.assertLess(Version.parse("1.0.0-alpha.1"),
                        Version.parse("1.0.0-alpha.beta"))
        self.assertLess(Version.parse("1.0.0-rc.2"),
                        Version.parse("1.0.0-rc.10"))

    def test_invalid(self):
        for bad in ("", "1.2", "v1", "latest", "1.2.x"):
            with self.assertRaises(UpdateError):
                Version.parse(bad)

    def test_is_newer_against_current(self):
        self.assertFalse(is_newer(__version__))
        self.assertTrue(is_newer("999.0.0"))
        self.assertFalse(is_newer("0.0.1"))


class ReleaseParsingTests(unittest.TestCase):
    def test_fixture(self):
        release = parse_release(RELEASE_FIXTURE)
        self.assertEqual(release.tag, "v9.9.9")
        self.assertEqual(release.version, "9.9.9")
        self.assertFalse(release.prerelease)
        self.assertEqual(release.python_asset().name, PYZ_NAME)
        self.assertIsNotNone(release.asset_named("SHA256SUMS"))
        # Malformed assets are skipped, not fatal.
        self.assertEqual(len(release.assets), 2)

    def test_missing_optional_fields(self):
        release = parse_release({"tag_name": "v0.3.0"})
        self.assertEqual(release.version, "0.3.0")
        self.assertEqual(release.assets, ())
        self.assertIsNone(release.python_asset())

    def test_bad_payloads(self):
        for bad in (None, [], {}, {"tag_name": ""}, {"tag_name": "nope"}):
            with self.assertRaises(UpdateError):
                parse_release(bad)

    def test_fetch_latest_release(self):
        opener = fake_opener({
            "/releases/latest": json.dumps(RELEASE_FIXTURE).encode(),
        })
        release = fetch_latest_release(opener=opener)
        self.assertEqual(release.version, "9.9.9")

    def test_fetch_offline_is_graceful(self):
        def opener(request, timeout=None):
            raise urllib.error.URLError("no route to host")
        with self.assertRaises(UpdateError) as ctx:
            fetch_latest_release(opener=opener)
        self.assertIn("could not reach GitHub", str(ctx.exception))

    def test_fetch_invalid_json(self):
        opener = fake_opener({"/releases/latest": b"<html>nope</html>"})
        with self.assertRaises(UpdateError):
            fetch_latest_release(opener=opener)


class ChecksumTests(unittest.TestCase):
    def test_parse_sha256sums(self):
        sums = parse_sha256sums(SUMS_TEXT + "\n# comment\ngarbage line\n")
        self.assertEqual(sums[PYZ_NAME], PYZ_SHA)
        self.assertEqual(sums["other.tar.gz"], "0" * 64)
        self.assertEqual(len(sums), 2)

    def test_parse_strips_binary_marker_and_dirs(self):
        sums = parse_sha256sums(f"{PYZ_SHA} *dist/{PYZ_NAME}\n")
        self.assertEqual(sums, {PYZ_NAME: PYZ_SHA})

    def test_verify(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / PYZ_NAME
            path.write_bytes(PYZ_BYTES)
            self.assertTrue(verify_sha256(path, PYZ_SHA))
            self.assertTrue(verify_sha256(path, PYZ_SHA.upper()))
            self.assertFalse(verify_sha256(path, "0" * 64))


class StageUpdateTests(unittest.TestCase):
    def setUp(self):
        self.release = parse_release(RELEASE_FIXTURE)

    def test_stage_downloads_and_verifies(self):
        opener = fake_opener({
            "SHA256SUMS": SUMS_TEXT.encode(),
            PYZ_NAME: PYZ_BYTES,
        })
        with tempfile.TemporaryDirectory() as tmp:
            staged = stage_update(self.release, Path(tmp) / "dest",
                                  opener=opener)
            self.assertEqual(staged.read_bytes(), PYZ_BYTES)

    def test_stage_rejects_checksum_mismatch(self):
        opener = fake_opener({
            "SHA256SUMS": SUMS_TEXT.encode(),
            PYZ_NAME: b"tampered",
        })
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(UpdateError):
                stage_update(self.release, Path(tmp), opener=opener)
            self.assertFalse((Path(tmp) / PYZ_NAME).exists())

    def test_stage_refuses_without_checksums_asset(self):
        release = parse_release({
            "tag_name": "v9.9.9",
            "assets": [{"name": PYZ_NAME,
                        "browser_download_url": "https://example.invalid/x"}],
        })
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(UpdateError):
                stage_update(release, Path(tmp), opener=fake_opener({}))

    def test_stage_refuses_without_python_asset(self):
        release = parse_release({"tag_name": "v9.9.9", "assets": []})
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(UpdateError):
                stage_update(release, Path(tmp), opener=fake_opener({}))


if __name__ == "__main__":
    unittest.main()
