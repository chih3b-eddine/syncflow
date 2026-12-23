#!/usr/bin/env python3
"""Build SyncFlow release artifacts into ``dist/`` (docs/releasing.md).

Runnable locally for the current platform and from
``.github/workflows/release.yml`` per matrix leg:

    python3 scripts/package-release.py                 # python + rust (host)
    python3 scripts/package-release.py --only python
    python3 scripts/package-release.py --only rust --rust-target aarch64-apple-darwin
    python3 scripts/package-release.py --only macos-app --macos-arch arm64
    python3 scripts/package-release.py --checksums-only  # (re)write SHA256SUMS

Artifacts (version from the repo-root VERSION file, the single source
of truth; the script refuses to package if checked-in version copies
have drifted — run scripts/sync-version.py):

- ``syncflow-v<ver>-python.pyz``        zipapp, stdlib-only, any platform
- ``syncflow-v<ver>-python.tar.gz``     Python source tarball
- ``syncflow-v<ver>-rust-<target>.tar.gz``
    staticlib + cdylib + checked-in Swift/Kotlin UniFFI bindings
- ``syncflow-v<ver>-macos-<arch>-unsigned.tar.gz``
    SwiftPM-built app binary, UNSIGNED (no signing/notarization yet —
    see docs/releasing.md); the name and an in-tarball README say so.
- ``SHA256SUMS`` over every artifact in the output directory.

``dist/`` is gitignored. Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import zipapp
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


def _add_tree(tar: tarfile.TarFile, source: Path, arcname: str) -> None:
    """Add ``source`` deterministically (sorted, no pycache, mtime 0)."""
    if source.is_dir():
        for child in sorted(source.rglob("*")):
            if "__pycache__" in child.parts or child.suffix in (".pyc", ".pyo"):
                continue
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


def _add_bytes(tar: tarfile.TarFile, data: bytes, arcname: str) -> None:
    import io
    info = tarfile.TarInfo(arcname)
    info.size = len(data)
    info.mtime = 0
    tar.addfile(info, io.BytesIO(data))


# --------------------------------------------------------------------------
# Python zipapp + source tarball
# --------------------------------------------------------------------------


def package_python(out: Path, ver: str) -> list[Path]:
    artifacts = []

    # Zipapp: package + a root __main__.py. The VERSION file rides along
    # for transparency; _version.py's generated fallback is authoritative
    # inside the archive (there is no repo root to read).
    with tempfile.TemporaryDirectory() as tmp:
        staging = Path(tmp)
        shutil.copytree(
            ROOT / "syncflow_engine", staging / "syncflow_engine",
            ignore=shutil.ignore_patterns("__pycache__", "*.pyc"),
        )
        (staging / "__main__.py").write_text(
            '"""SyncFlow zipapp entry point."""\n'
            "from syncflow_engine.cli import main\n\n"
            'if __name__ == "__main__":\n'
            "    raise SystemExit(main())\n",
            encoding="utf-8",
        )
        shutil.copy2(ROOT / "VERSION", staging / "VERSION")
        pyz = out / f"syncflow-v{ver}-python.pyz"
        zipapp.create_archive(
            staging, pyz, interpreter="/usr/bin/env python3", compressed=True,
        )
        pyz.chmod(0o755)
        artifacts.append(pyz)

    tarball = out / f"syncflow-v{ver}-python.tar.gz"
    prefix = f"syncflow-{ver}"
    with tarfile.open(tarball, "w:gz") as tar:
        _add_tree(tar, ROOT / "syncflow_engine", f"{prefix}/syncflow_engine")
        for name in ("VERSION", "pyproject.toml", "README.md"):
            _add_tree(tar, ROOT / name, f"{prefix}/{name}")
    artifacts.append(tarball)
    return artifacts


# --------------------------------------------------------------------------
# Rust library + bindings
# --------------------------------------------------------------------------


def host_target() -> str:
    machine = platform.machine().lower()
    arch = {"x86_64": "x86_64", "amd64": "x86_64",
            "arm64": "aarch64", "aarch64": "aarch64"}.get(machine, machine)
    system = platform.system()
    if system == "Darwin":
        return f"{arch}-apple-darwin"
    if system == "Windows":
        return f"{arch}-pc-windows-msvc"
    return f"{arch}-unknown-linux-gnu"


def package_rust(out: Path, ver: str, target: str | None) -> list[Path]:
    target = target or host_target()
    cmd = ["cargo", "build", "--release", "-p", "sync-engine"]
    if target != host_target():
        cmd += ["--target", target]
    run(cmd, cwd=ROOT / "crates")

    release_dir = ROOT / "crates" / "target"
    if target != host_target():
        release_dir = release_dir / target
    release_dir = release_dir / "release"

    # staticlib + cdylib (+ Windows import library), by platform naming.
    names = [
        "libsync_engine.a", "libsync_engine.so", "libsync_engine.dylib",
        "sync_engine.dll", "sync_engine.lib", "sync_engine.dll.lib",
    ]
    libs = [release_dir / name for name in names
            if (release_dir / name).is_file()]
    if not libs:
        raise SystemExit(f"no sync_engine library found in {release_dir}")

    tarball = out / f"syncflow-v{ver}-rust-{target}.tar.gz"
    prefix = f"syncflow-{ver}-rust-{target}"
    with tarfile.open(tarball, "w:gz") as tar:
        for lib in libs:
            _add_file(tar, lib, f"{prefix}/lib/{lib.name}")
        bindings = ROOT / "crates" / "sync-engine" / "bindings"
        _add_tree(tar, bindings, f"{prefix}/bindings")
        _add_tree(tar, ROOT / "VERSION", f"{prefix}/VERSION")
        _add_bytes(tar, (
            f"SyncFlow {ver} Rust engine for {target}.\n"
            "lib/      staticlib + cdylib built from crates/sync-engine\n"
            "bindings/ UniFFI-generated Swift and Kotlin bindings\n"
            "Link the library matching your platform; see docs/releasing.md\n"
            "in the repository for how these artifacts are produced.\n"
        ).encode(), f"{prefix}/README.txt")
    return [tarball]


# --------------------------------------------------------------------------
# macOS app (unsigned)
# --------------------------------------------------------------------------


def package_macos_app(out: Path, ver: str, arch: str) -> list[Path]:
    if platform.system() != "Darwin":
        raise SystemExit("--only macos-app requires a macOS host")
    # SwiftPM release build for the requested architecture. This is an
    # UNSIGNED bare executable: no .app bundle, code signing, or
    # notarization yet (needs Apple Developer certs — docs/releasing.md).
    run(["swift", "build", "-c", "release", "--arch", arch],
        cwd=ROOT / "apps" / "macos")
    binary = (ROOT / "apps" / "macos" / ".build" / f"{arch}-apple-macosx"
              / "release" / "SyncFlow")
    if not binary.is_file():
        # SwiftPM layout fallback (host-arch builds).
        candidates = sorted((ROOT / "apps" / "macos" / ".build")
                            .glob("*/release/SyncFlow"))
        if not candidates:
            raise SystemExit("SyncFlow binary not found after swift build")
        binary = candidates[0]

    tarball = out / f"syncflow-v{ver}-macos-{arch}-unsigned.tar.gz"
    prefix = f"SyncFlow-{ver}-macos-{arch}-unsigned"
    with tarfile.open(tarball, "w:gz") as tar:
        _add_file(tar, binary, f"{prefix}/SyncFlow")
        _add_tree(tar, ROOT / "VERSION", f"{prefix}/VERSION")
        _add_bytes(tar, (
            f"SyncFlow {ver} for macOS ({arch}) — UNSIGNED BUILD.\n\n"
            "This is a bare SwiftPM-built executable. It is not code-signed\n"
            "or notarized, so Gatekeeper will refuse to open it by default\n"
            "(right-click > Open, or `xattr -d com.apple.quarantine`, at\n"
            "your own risk). Signing + notarization are TODO pending Apple\n"
            "Developer certificates; see docs/releasing.md.\n"
        ).encode(), f"{prefix}/UNSIGNED-README.txt")
    return [tarball]


# --------------------------------------------------------------------------
# Checksums
# --------------------------------------------------------------------------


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
    parser.add_argument("--only", choices=["python", "rust", "macos-app"],
                        help="build only this artifact group "
                             "(default: python + rust for the host)")
    parser.add_argument("--rust-target",
                        help="Rust target triple (default: host)")
    parser.add_argument("--macos-arch", choices=["arm64", "x86_64"],
                        default="arm64" if platform.machine() == "arm64"
                        else "x86_64")
    parser.add_argument("--checksums-only", action="store_true",
                        help="only (re)write SHA256SUMS over --out")
    args = parser.parse_args(argv)

    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)

    if args.checksums_only:
        print(f"wrote {write_checksums(out)}")
        return 0

    check_version_sync()
    ver = version()
    print(f"packaging SyncFlow {ver} into {out}")

    artifacts: list[Path] = []
    if args.only in (None, "python"):
        artifacts += package_python(out, ver)
    if args.only in (None, "rust"):
        artifacts += package_rust(out, ver, args.rust_target)
    if args.only == "macos-app":
        artifacts += package_macos_app(out, ver, args.macos_arch)

    checksums = write_checksums(out)
    for path in [*artifacts, checksums]:
        print(f"  {path.name}  {path.stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
