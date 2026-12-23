"""Update checking against GitHub Releases (see ``docs/releasing.md``).

Privacy: a check sends only an unauthenticated GET to the GitHub API for
the latest release of ``chih3b-eddine/syncflow`` — no telemetry, no
identifiers beyond the HTTP User-Agent naming the app and its version.
Nothing is downloaded or installed without explicit user confirmation,
and an update is only ever *staged* to a directory the user chooses;
SyncFlow never silently replaces itself.

Standard library only. All network access goes through injectable
``opener`` callables so the parsing/comparison logic is unit-testable
offline (``tests/test_update.py``).
"""

from __future__ import annotations

import hashlib
import json
import platform as _platform
import re
import sys
import urllib.error
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path
from typing import Callable, Optional, Sequence

from ._version import __version__

GITHUB_REPO = "chih3b-eddine/syncflow"
LATEST_RELEASE_URL = (
    f"https://api.github.com/repos/{GITHUB_REPO}/releases/latest"
)
USER_AGENT = f"syncflow/{__version__} (+https://github.com/{GITHUB_REPO})"
DEFAULT_TIMEOUT = 10.0

# Release asset naming, shared with scripts/package-release.py and
# .github/workflows/release.yml. The Python CLI wraps the Rust engine's
# native library (docs/adr/0003-rust-source-of-truth.md), so its
# tarball is per-platform: `syncflow update` stages the asset matching
# the platform it is running on (e.g. `-python-macos-arm64.tar.gz`).
PYTHON_ASSET_SUFFIX_TEMPLATE = "-python-{platform}.tar.gz"
CHECKSUMS_ASSET = "SHA256SUMS"


def current_platform() -> Optional[str]:
    """Release platform label for this machine, e.g. ``macos-arm64``.

    Must agree with ``scripts/package-release.py``'s ``host_platform``.
    Returns None on a platform with no release-asset naming, so update
    staging can refuse plainly instead of guessing an asset.
    """
    machine = _platform.machine().lower()
    arch = {"x86_64": "x86_64", "amd64": "x86_64",
            "arm64": "arm64", "aarch64": "arm64"}.get(machine)
    if arch is None:
        return None
    if sys.platform == "darwin":
        return f"macos-{arch}"
    if sys.platform.startswith("linux"):
        return f"linux-{arch}"
    if sys.platform.startswith("win"):
        return f"windows-{arch}"
    return None


def python_asset_suffix(platform_label: Optional[str] = None) -> str:
    """Asset-name suffix for ``platform_label`` (default: this machine)."""
    label = platform_label if platform_label is not None \
        else current_platform()
    if label is None:
        raise UpdateError(
            "no SyncFlow Python CLI release asset is published for "
            f"this platform ({sys.platform}/{_platform.machine()}); "
            "download manually from GitHub or build from source "
            "(scripts/build-python-cli.py)")
    return PYTHON_ASSET_SUFFIX_TEMPLATE.format(platform=label)


def extracted_dir_name(asset_name: str) -> str:
    """Top-level directory inside a Python CLI tarball asset.

    ``syncflow-v0.3.0-python-macos-arm64.tar.gz`` extracts to
    ``syncflow-0.3.0-python-macos-arm64/`` (see package-release.py).
    """
    name = Path(asset_name).name
    if name.endswith(".tar.gz"):
        name = name[:-len(".tar.gz")]
    if name.startswith("syncflow-v"):
        name = "syncflow-" + name[len("syncflow-v"):]
    return name

Opener = Callable[..., object]  # urllib.request.urlopen-compatible


class UpdateError(Exception):
    """Update check/download failed (offline, bad payload, mismatch...)."""


# --------------------------------------------------------------------------
# Semver
# --------------------------------------------------------------------------

_SEMVER_RE = re.compile(
    r"^v?(?P<major>\d+)\.(?P<minor>\d+)\.(?P<patch>\d+)"
    r"(?:-(?P<prerelease>[0-9A-Za-z.-]+))?"
    r"(?:\+[0-9A-Za-z.-]+)?$"
)


@dataclass(frozen=True, order=False)
class Version:
    major: int
    minor: int
    patch: int
    prerelease: tuple = ()  # tuple[str, ...]; empty == normal release

    @classmethod
    def parse(cls, text: str) -> "Version":
        match = _SEMVER_RE.match((text or "").strip())
        if not match:
            raise UpdateError(f"not a semantic version: {text!r}")
        prerelease = match.group("prerelease")
        return cls(
            int(match.group("major")),
            int(match.group("minor")),
            int(match.group("patch")),
            tuple(prerelease.split(".")) if prerelease else (),
        )

    def __str__(self) -> str:
        base = f"{self.major}.{self.minor}.{self.patch}"
        if self.prerelease:
            base += "-" + ".".join(self.prerelease)
        return base

    def _key(self):
        # Semver precedence: a prerelease sorts before its release;
        # numeric identifiers compare numerically and sort before
        # alphanumeric ones; a shorter identifier list sorts first when
        # it is a prefix of the longer one.
        if not self.prerelease:
            pre_key: tuple = (1,)
        else:
            pre_key = (0,) + tuple(
                (0, int(part), "") if part.isdigit() else (1, 0, part)
                for part in self.prerelease
            )
        return (self.major, self.minor, self.patch, pre_key)

    def __lt__(self, other: "Version") -> bool:
        return self._key() < other._key()

    def __le__(self, other: "Version") -> bool:
        return self._key() <= other._key()

    def __gt__(self, other: "Version") -> bool:
        return self._key() > other._key()

    def __ge__(self, other: "Version") -> bool:
        return self._key() >= other._key()


def is_newer(candidate: str, current: str = __version__) -> bool:
    """True when ``candidate`` is a strictly newer semver than ``current``."""
    return Version.parse(candidate) > Version.parse(current)


# --------------------------------------------------------------------------
# GitHub release payload
# --------------------------------------------------------------------------


@dataclass(frozen=True)
class ReleaseAsset:
    name: str
    download_url: str
    size: Optional[int] = None


@dataclass(frozen=True)
class Release:
    tag: str  # e.g. "v0.3.0"
    version: str  # e.g. "0.3.0"
    name: str = ""
    html_url: str = ""
    notes: str = ""
    prerelease: bool = False
    assets: Sequence[ReleaseAsset] = field(default_factory=tuple)

    def asset_named(self, name: str) -> Optional[ReleaseAsset]:
        for asset in self.assets:
            if asset.name == name:
                return asset
        return None

    def python_asset(
        self, platform_label: Optional[str] = None,
    ) -> Optional[ReleaseAsset]:
        """The Python CLI tarball for ``platform_label`` (default: here).

        Raises UpdateError when this machine has no known platform
        label and none was given.
        """
        suffix = python_asset_suffix(platform_label)
        for asset in self.assets:
            if asset.name.endswith(suffix):
                return asset
        return None


def parse_release(payload: object) -> Release:
    """Parse a GitHub ``/releases/latest`` JSON payload, defensively.

    Unknown/missing optional fields are tolerated; a payload without a
    usable ``tag_name`` raises :class:`UpdateError`.
    """
    if not isinstance(payload, dict):
        raise UpdateError("unexpected release payload (not a JSON object)")
    tag = payload.get("tag_name")
    if not isinstance(tag, str) or not tag.strip():
        raise UpdateError("release payload has no tag_name")
    version = str(Version.parse(tag))  # validates + strips the leading v

    assets = []
    raw_assets = payload.get("assets")
    if isinstance(raw_assets, list):
        for raw in raw_assets:
            if not isinstance(raw, dict):
                continue
            name = raw.get("name")
            url = raw.get("browser_download_url")
            if not isinstance(name, str) or not isinstance(url, str):
                continue
            size = raw.get("size")
            assets.append(ReleaseAsset(
                name=name,
                download_url=url,
                size=size if isinstance(size, int) else None,
            ))

    def _text(key: str) -> str:
        value = payload.get(key)
        return value if isinstance(value, str) else ""

    return Release(
        tag=tag.strip(),
        version=version,
        name=_text("name"),
        html_url=_text("html_url"),
        notes=_text("body"),
        prerelease=payload.get("prerelease") is True,
        assets=tuple(assets),
    )


def _fetch_bytes(url: str, timeout: float, opener: Opener) -> bytes:
    request = urllib.request.Request(
        url,
        headers={
            "Accept": "application/vnd.github+json",
            "User-Agent": USER_AGENT,
        },
    )
    try:
        with opener(request, timeout=timeout) as response:
            return response.read()
    except (urllib.error.URLError, OSError, TimeoutError) as exc:
        raise UpdateError(
            f"could not reach GitHub ({exc}). "
            "Check your connection and try again."
        ) from exc


def fetch_latest_release(
    timeout: float = DEFAULT_TIMEOUT,
    opener: Opener = urllib.request.urlopen,
    url: str = LATEST_RELEASE_URL,
) -> Release:
    """Fetch and parse the latest published release. Raises UpdateError."""
    raw = _fetch_bytes(url, timeout, opener)
    try:
        payload = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as exc:
        raise UpdateError(f"GitHub returned invalid JSON: {exc}") from exc
    return parse_release(payload)


# --------------------------------------------------------------------------
# Checksums
# --------------------------------------------------------------------------


def parse_sha256sums(text: str) -> dict:
    """Parse a ``SHA256SUMS`` file (``<hex>  <name>`` lines) into a dict."""
    sums = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        parts = line.split(None, 1)
        if len(parts) != 2:
            continue
        digest, name = parts[0].lower(), parts[1].strip().lstrip("*")
        # Asset names are bare filenames; drop any directory prefix.
        name = Path(name).name
        if re.fullmatch(r"[0-9a-f]{64}", digest) and name:
            sums[name] = digest
    return sums


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def verify_sha256(path: Path, expected: str) -> bool:
    return sha256_of(path) == expected.strip().lower()


# --------------------------------------------------------------------------
# Download + stage (never self-replace)
# --------------------------------------------------------------------------


def stage_update(
    release: Release,
    dest_dir: Path,
    timeout: float = 60.0,
    opener: Opener = urllib.request.urlopen,
    platform_label: Optional[str] = None,
) -> Path:
    """Download this platform's Python CLI tarball and verify it.

    The asset matching ``platform_label`` (default: the running
    machine, e.g. ``macos-arm64``) is downloaded into ``dest_dir`` and
    verified against the release's ``SHA256SUMS`` asset; on any
    mismatch the staged file is removed and UpdateError raised.
    Returns the staged tarball path. Extracting/installing it is left
    to the user — see the instructions the CLI prints; SyncFlow never
    replaces the copy that is running.
    """
    suffix = python_asset_suffix(platform_label)
    asset = release.python_asset(platform_label)
    if asset is None:
        raise UpdateError(
            f"release {release.tag} has no *{suffix} asset for this "
            f"platform; download manually from "
            f"{release.html_url or 'GitHub'}"
        )
    sums_asset = release.asset_named(CHECKSUMS_ASSET)
    if sums_asset is None:
        raise UpdateError(
            f"release {release.tag} has no {CHECKSUMS_ASSET} asset; "
            "refusing to stage an unverified download"
        )

    dest_dir = Path(dest_dir)
    dest_dir.mkdir(parents=True, exist_ok=True)
    target = dest_dir / Path(asset.name).name

    sums = parse_sha256sums(
        _fetch_bytes(sums_asset.download_url, timeout, opener)
        .decode("utf-8", errors="replace")
    )
    expected = sums.get(target.name)
    if expected is None:
        raise UpdateError(
            f"{CHECKSUMS_ASSET} has no entry for {target.name}; "
            "refusing to stage an unverified download"
        )

    data = _fetch_bytes(asset.download_url, timeout, opener)
    target.write_bytes(data)
    if not verify_sha256(target, expected):
        target.unlink(missing_ok=True)
        raise UpdateError(
            f"SHA-256 mismatch for {target.name} "
            f"(expected {expected}); download discarded"
        )
    return target
