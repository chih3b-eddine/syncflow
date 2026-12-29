"""Update checker: semver, release parsing, checksums, staging, CLI.

No network: GitHub payloads are fixtures and downloads go through a
fake opener. The Python CLI asset is a per-platform tarball
(``syncflow-v<ver>-python-<platform>.tar.gz``, bundling the Rust
engine's native library); ``syncflow update`` stages the asset
matching the running platform, verified against SHA256SUMS, and never
replaces the running copy. See syncflow_engine/update.py.
"""

import hashlib
import io
import json
import os
import sys
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from cli_test_helpers import run_cli  # noqa: E402

from syncflow_engine import __version__  # noqa: E402
from syncflow_engine.update import (  # noqa: E402
    UpdateError,
    Version,
    current_platform,
    extracted_dir_name,
    fetch_latest_release,
    is_newer,
    parse_release,
    parse_sha256sums,
    python_asset_suffix,
    stage_update,
    verify_sha256,
)

PLATFORM = "macos-arm64"
ASSET_BYTES = b"fake-python-cli-tarball-bytes"
ASSET_NAME = f"syncflow-v9.9.9-python-{PLATFORM}.tar.gz"
ASSET_SHA = hashlib.sha256(ASSET_BYTES).hexdigest()
OTHER_ASSETS = [
    "syncflow-v9.9.9-python-linux-x86_64.tar.gz",   # other platform
    "syncflow-v9.9.9-macos-arm64-unsigned.tar.gz",  # macOS app
    "syncflow-v9.9.9-python.pyz",                   # legacy zipapp
]

RELEASE_FIXTURE = {
    "tag_name": "v9.9.9",
    "name": "SyncFlow 9.9.9",
    "html_url": "https://github.com/chih3b-eddine/syncflow/releases/tag/v9.9.9",
    "body": "Release notes here.",
    "prerelease": False,
    "draft": False,
    "assets": [
        *(
            {
                "name": name,
                "browser_download_url": f"https://example.invalid/{name}",
                "size": 123,
            }
            for name in [ASSET_NAME, *OTHER_ASSETS]
        ),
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

SUMS_TEXT = f"{ASSET_SHA}  {ASSET_NAME}\n{'0' * 64}  other.tar.gz\n"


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
        self.assertFalse(is_newer("0.0.0-0"))  # below the 0.0.0 placeholder


class PlatformAssetTests(unittest.TestCase):
    def test_suffix_and_extracted_dir_name(self):
        self.assertEqual(
            python_asset_suffix(PLATFORM), f"-python-{PLATFORM}.tar.gz")
        self.assertEqual(
            extracted_dir_name(ASSET_NAME),
            f"syncflow-9.9.9-python-{PLATFORM}")

    def test_current_platform_label_shape(self):
        label = current_platform()
        if label is not None:  # None only on unlabelled platforms
            system, _, arch = label.rpartition("-")
            self.assertIn(system, ("macos", "linux", "windows"))
            self.assertIn(arch, ("arm64", "x86_64"))
            self.assertEqual(
                python_asset_suffix(), f"-python-{label}.tar.gz")

    def test_python_asset_picks_this_platforms_tarball(self):
        release = parse_release(RELEASE_FIXTURE)
        asset = release.python_asset(PLATFORM)
        self.assertIsNotNone(asset)
        self.assertEqual(asset.name, ASSET_NAME)
        # The other platform's tarball is selectable by label, and a
        # platform with no asset yields None (not the legacy .pyz).
        self.assertEqual(
            release.python_asset("linux-x86_64").name,
            "syncflow-v9.9.9-python-linux-x86_64.tar.gz")
        self.assertIsNone(release.python_asset("windows-arm64"))


class ReleaseParsingTests(unittest.TestCase):
    def test_fixture(self):
        release = parse_release(RELEASE_FIXTURE)
        self.assertEqual(release.tag, "v9.9.9")
        self.assertEqual(release.version, "9.9.9")
        self.assertFalse(release.prerelease)
        self.assertIsNotNone(release.asset_named("SHA256SUMS"))
        # Malformed assets are skipped, not fatal.
        self.assertEqual(len(release.assets), 2 + len(OTHER_ASSETS))

    def test_missing_optional_fields(self):
        release = parse_release({"tag_name": "v0.3.0"})
        self.assertEqual(release.version, "0.3.0")
        self.assertEqual(release.assets, ())
        self.assertIsNone(release.python_asset(PLATFORM))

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
        self.assertEqual(sums[ASSET_NAME], ASSET_SHA)
        self.assertEqual(sums["other.tar.gz"], "0" * 64)
        self.assertEqual(len(sums), 2)

    def test_parse_strips_binary_marker_and_dirs(self):
        sums = parse_sha256sums(f"{ASSET_SHA} *dist/{ASSET_NAME}\n")
        self.assertEqual(sums, {ASSET_NAME: ASSET_SHA})

    def test_verify(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / ASSET_NAME
            path.write_bytes(ASSET_BYTES)
            self.assertTrue(verify_sha256(path, ASSET_SHA))
            self.assertTrue(verify_sha256(path, ASSET_SHA.upper()))
            self.assertFalse(verify_sha256(path, "0" * 64))


class StageUpdateTests(unittest.TestCase):
    def setUp(self):
        self.release = parse_release(RELEASE_FIXTURE)

    def stage(self, dest, opener, platform_label=PLATFORM):
        return stage_update(self.release, dest, opener=opener,
                            platform_label=platform_label)

    def test_stage_downloads_and_verifies(self):
        opener = fake_opener({
            "SHA256SUMS": SUMS_TEXT.encode(),
            ASSET_NAME: ASSET_BYTES,
        })
        with tempfile.TemporaryDirectory() as tmp:
            staged = self.stage(Path(tmp) / "dest", opener)
            self.assertEqual(staged.name, ASSET_NAME)
            self.assertEqual(staged.read_bytes(), ASSET_BYTES)

    def test_stage_rejects_checksum_mismatch(self):
        opener = fake_opener({
            "SHA256SUMS": SUMS_TEXT.encode(),
            ASSET_NAME: b"tampered",
        })
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(UpdateError):
                self.stage(Path(tmp), opener)
            self.assertFalse((Path(tmp) / ASSET_NAME).exists())

    def test_stage_refuses_without_checksums_asset(self):
        release = parse_release({
            "tag_name": "v9.9.9",
            "assets": [{"name": ASSET_NAME,
                        "browser_download_url": "https://example.invalid/x"}],
        })
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(UpdateError):
                stage_update(release, Path(tmp), opener=fake_opener({}),
                             platform_label=PLATFORM)

    def test_stage_refuses_without_platform_asset(self):
        # Only a legacy .pyz and another platform's tarball: refuse
        # rather than stage something this machine cannot run.
        release = parse_release({
            "tag_name": "v9.9.9",
            "assets": [
                {"name": name,
                 "browser_download_url": f"https://example.invalid/{name}"}
                for name in OTHER_ASSETS
            ],
        })
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(UpdateError) as ctx:
                stage_update(release, Path(tmp), opener=fake_opener({}),
                             platform_label=PLATFORM)
            self.assertIn(f"-python-{PLATFORM}.tar.gz", str(ctx.exception))


class UpdateCliTests(unittest.TestCase):
    """check-update / update commands with the network mocked out."""

    def release(self, version="9.9.9"):
        return parse_release({**RELEASE_FIXTURE, "tag_name": f"v{version}"})

    def test_check_update_reports_newer_as_json(self):
        with mock.patch("syncflow_engine.cli.fetch_latest_release",
                        return_value=self.release()):
            code, out, _err = run_cli("check-update", "--json")
        self.assertEqual(code, 0)
        payload = json.loads(out)
        self.assertEqual(payload["current_version"], __version__)
        self.assertEqual(payload["latest_version"], "9.9.9")
        self.assertTrue(payload["update_available"])

    def test_check_update_up_to_date(self):
        with mock.patch("syncflow_engine.cli.fetch_latest_release",
                        return_value=self.release(__version__)):
            code, out, _err = run_cli("check-update")
        self.assertEqual(code, 0)
        self.assertIn("is up to date", out)

    def test_check_update_offline_is_error_2(self):
        with mock.patch("syncflow_engine.cli.fetch_latest_release",
                        side_effect=UpdateError("could not reach GitHub")):
            code, _out, err = run_cli("check-update")
        self.assertEqual(code, 2)
        self.assertIn("could not reach GitHub", err)

    def test_update_stages_with_yes_and_never_self_replaces(self):
        with tempfile.TemporaryDirectory() as tmp:
            dest = Path(tmp) / "staged"
            staged = dest / ASSET_NAME
            with mock.patch("syncflow_engine.cli.fetch_latest_release",
                            return_value=self.release()), \
                    mock.patch("syncflow_engine.cli.stage_update",
                               return_value=staged) as stage:
                code, out, err = run_cli(
                    "update", "--yes", "--dest", str(dest))
            self.assertEqual(code, 0, err)
            stage.assert_called_once()
            self.assertEqual(stage.call_args.args[1], dest)
            self.assertIn("does NOT replace the copy you are running", out)
            self.assertIn(f"Staged and verified: {staged}", out)
            self.assertIn("tar -xzf", out)
            self.assertIn(
                f"syncflow-9.9.9-python-{PLATFORM}/syncflow", out)

    def test_update_aborts_without_confirmation(self):
        with mock.patch("syncflow_engine.cli.fetch_latest_release",
                        return_value=self.release()), \
                mock.patch("syncflow_engine.cli.stage_update") as stage:
            code, out, _err = run_cli("update", stdin_text="n\n")
        self.assertEqual(code, 2)
        self.assertIn("Aborted; nothing downloaded.", out)
        stage.assert_not_called()

    def test_update_already_up_to_date(self):
        with mock.patch("syncflow_engine.cli.fetch_latest_release",
                        return_value=self.release(__version__)), \
                mock.patch("syncflow_engine.cli.stage_update") as stage:
            code, out, _err = run_cli("update", "--yes")
        self.assertEqual(code, 0)
        self.assertIn("already up to date", out)
        stage.assert_not_called()


if __name__ == "__main__":
    unittest.main()
