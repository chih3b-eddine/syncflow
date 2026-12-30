#!/usr/bin/env python3
"""Build release files into ``dist/``: the macOS app and SHA256SUMS."""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import platform
import plistlib
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHECKSUMS = "SHA256SUMS"


def version() -> str:
    text = (ROOT / "VERSION").read_text(encoding="utf-8").strip()
    return text.lstrip("v")


def check_version_sync() -> None:
    result = subprocess.run(
        [sys.executable, str(ROOT / "scripts" / "sync-version.py"), "--check"],
    )
    if result.returncode != 0:
        raise SystemExit("version copies have drifted from VERSION; "
                         "run scripts/sync-version.py")


def run(cmd: list[str], cwd: Path | None = None) -> None:
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=cwd, check=True)


def _open_tar(path: Path) -> tarfile.TarFile:
    """gzip tar with a zeroed gzip mtime, so artifacts are reproducible."""
    raw = open(path, "wb")
    gz = gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0)
    tar = tarfile.open(fileobj=gz, mode="w")
    tar._syncflow_raw = raw  # closed by _close_tar
    tar._syncflow_gz = gz
    return tar


def _close_tar(tar: tarfile.TarFile) -> None:
    tar.close()
    tar._syncflow_gz.close()
    tar._syncflow_raw.close()


def _add_tree(tar: tarfile.TarFile, source: Path, arcname: str) -> None:
    """Add ``source`` deterministically (sorted, mtime 0)."""
    if source.is_dir():
        for child in sorted(source.rglob("*")):
            if child.is_file():
                _add_file(tar, child, f"{arcname}/{child.relative_to(source)}")
    else:
        _add_file(tar, source, arcname)


def _add_file(tar: tarfile.TarFile, source: Path, arcname: str) -> None:
    info = tar.gettarinfo(str(source), arcname)
    info.mtime = 0
    info.uid = info.gid = 0
    info.uname = info.gname = ""
    with open(source, "rb") as handle:
        tar.addfile(info, handle)


def _add_bytes(tar: tarfile.TarFile, data: bytes, arcname: str,
               mode: int = 0o644) -> None:
    info = tarfile.TarInfo(arcname)
    info.size = len(data)
    info.mtime = 0
    info.mode = mode
    tar.addfile(info, io.BytesIO(data))


# --- macOS app (unsigned) ---

def package_macos_app(out: Path, ver: str, icon_optional: bool) -> Path:
    arch = "arm64"
    if platform.system() != "Darwin":
        raise SystemExit("the macOS app can only be built on a Mac")
    # The engine is linked statically, so the app is a single file.
    run(["sh", str(ROOT / "scripts" / "build-macos-engine.sh")])
    package = ROOT / "apps" / "macos"
    build = ["swift", "build", "-c", "release", "--arch", arch]
    run(build, cwd=package)
    # The folder depends on the Swift version.
    folder = subprocess.run([*build, "--show-bin-path"], cwd=package, check=True,
                            stdout=subprocess.PIPE, text=True).stdout.strip()
    binary = Path(folder) / "SyncFlow"
    if not binary.is_file():
        raise SystemExit("SyncFlow binary not found after swift build")

    tarball = out / f"syncflow-v{ver}-macos-{arch}-unsigned.tar.gz"
    prefix = f"SyncFlow-{ver}-macos-{arch}-unsigned"
    with tempfile.TemporaryDirectory() as tmp:
        app = make_app_bundle(binary, ver, Path(tmp), icon_optional)
        tar = _open_tar(tarball)
        try:
            _add_tree(tar, app, f"{prefix}/SyncFlow.app")
            _add_bytes(tar, (
                f"SyncFlow {ver} for macOS ({arch})\n\n"
                "Move SyncFlow.app to Applications and open it. It is not signed\n"
                "with an Apple certificate, so macOS blocks it the first time:\n"
                "allow it in System Settings > Privacy & Security > Open Anyway.\n"
            ).encode(), f"{prefix}/README.txt")
        finally:
            _close_tar(tar)
    return tarball


def make_app_bundle(binary: Path, ver: str, folder: Path,
                    icon_optional: bool) -> Path:
    """Wrap the executable as SyncFlow.app, signed for this Mac only (ad hoc)."""
    app = folder / "SyncFlow.app"
    contents = app / "Contents"
    (contents / "MacOS").mkdir(parents=True)
    (contents / "Resources").mkdir()
    shutil.copyfile(binary, contents / "MacOS" / "SyncFlow")
    (contents / "MacOS" / "SyncFlow").chmod(0o755)

    with open(ROOT / "apps" / "macos" / "Info.plist", "rb") as handle:
        info = plistlib.load(handle)
    # Apple allows digits and dots only, so 1.2.0-rc.1 becomes 1.2.0.
    info["CFBundleShortVersionString"] = info["CFBundleVersion"] = ver.split("-")[0]

    logo = (ROOT / "apps" / "android" / "app" / "src" / "main" / "res"
            / "drawable-nodpi" / "logo.png")
    icons = folder / "SyncFlow.iconset"
    icons.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale, suffix in ((1, ""), (2, "@2x")):
            pixels = str(size * scale)
            run(["sips", "-z", pixels, pixels, str(logo), "--out",
                 str(icons / f"icon_{size}x{size}{suffix}.png")])
    run(["iconutil", "-c", "icns", str(icons), "-o",
         str(contents / "Resources" / "SyncFlow.icns")])
    # The CI job "macos-icon" builds it, because that needs macOS 26.
    assets = ROOT / "apps" / "macos" / ".build" / "icon" / "Assets.car"
    if not assets.is_file():
        try:
            run(["sh", str(ROOT / "scripts" / "build-macos-icon.sh")])
        except subprocess.CalledProcessError:
            if not icon_optional:
                raise
            print("warning: no macOS 26 icon, which needs Xcode 26; "
                  "using the plain one", file=sys.stderr)
            assets = None
    if assets:
        shutil.copyfile(assets, contents / "Resources" / "Assets.car")
    else:
        del info["CFBundleIconName"]
    with open(contents / "Info.plist", "wb") as handle:
        plistlib.dump(info, handle)
    run(["codesign", "--force", "--sign", "-", str(app)])
    return app


# --- Checksums ---

def write_checksums(out: Path) -> Path:
    lines = []
    for path in sorted(out.iterdir()):
        if path.is_file() and path.name != CHECKSUMS:
            digest = hashlib.sha256(path.read_bytes()).hexdigest()
            lines.append(f"{digest}  {path.name}")
    target = out / CHECKSUMS
    target.write_text("\n".join(lines) + "\n", encoding="utf-8")
    return target


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out", default=str(ROOT / "dist"),
                        help="output directory (default: dist/)")
    parser.add_argument("--checksums-only", action="store_true",
                        help="only (re)write SHA256SUMS over --out")
    parser.add_argument("--icon-optional", action="store_true",
                        help="without Xcode 26, leave out the macOS 26 icon")
    args = parser.parse_args(argv)

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    if args.checksums_only:
        print(f"wrote {write_checksums(out)}")
        return 0

    check_version_sync()
    ver = version()
    print(f"packaging SyncFlow {ver} into {out}")

    app = package_macos_app(out, ver, args.icon_optional)
    for path in (app, write_checksums(out)):
        print(f"  {path.name}  {path.stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
