#!/usr/bin/env python3
"""Build SyncFlow release artifacts into ``dist/`` (docs/releasing.md).

Runnable locally for the current platform and from
``.github/workflows/release.yml`` per job:

    python3 scripts/package-release.py                 # python CLI (host)
    python3 scripts/package-release.py --only python
    python3 scripts/package-release.py --only macos-app --macos-arch arm64
    python3 scripts/package-release.py --checksums-only  # (re)write SHA256SUMS

Artifacts (version from the repo-root VERSION file, the single source
of truth; the script refuses to package if checked-in version copies
have drifted — run scripts/sync-version.py):

- ``syncflow-v<ver>-python-<platform>.tar.gz``
    The Python CLI, which is a thin wrapper over the Rust engine
    (docs/adr/0003-rust-source-of-truth.md), bundled with the native
    library it wraps — so the artifact is per-platform (``macos-arm64``,
    ``linux-x86_64``, ...; naming shared with
    ``syncflow_engine/update.py``). Layout inside the tarball::

        syncflow-<ver>-python-<platform>/
          syncflow                       executable launcher
          syncflow_engine/               CLI package, including
            _bindings/syncflow.py        generated UniFFI bindings
            native/libsync_engine.*      compiled Rust cdylib
          VERSION
          README.md                      project README
          README.txt                     install/run instructions

    Extract anywhere and run ``./syncflow`` from the extracted
    directory (or symlink it onto PATH); it needs ``python3`` >= 3.11.
    The cdylib is built fresh here (``cargo build --release`` for the
    host) and staged into a temporary tree — packaging never relies on
    whatever ``scripts/build-python-cli.py`` last staged in the
    checkout, and never modifies the checkout's staged files.
- ``syncflow-v<ver>-macos-<arch>-unsigned.tar.gz``
    SwiftPM-built app binary, UNSIGNED (no signing/notarization yet —
    see docs/releasing.md); the name and an in-tarball README say so.
- ``SHA256SUMS`` over every artifact in the output directory.

``dist/`` is gitignored. Standard library only; ``cargo`` (or ``$CARGO``)
must be on PATH for the Python artifact.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import io
import os
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CHECKSUMS = "SHA256SUMS"
BINDINGS_SOURCE = (ROOT / "crates" / "sync-engine" / "bindings"
                   / "python" / "syncflow.py")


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


def _add_bytes(tar: tarfile.TarFile, data: bytes, arcname: str,
               mode: int = 0o644) -> None:
    info = tarfile.TarInfo(arcname)
    info.size = len(data)
    info.mtime = 0
    info.mode = mode
    tar.addfile(info, io.BytesIO(data))


# --------------------------------------------------------------------------
# Python CLI tarball (CLI package + UniFFI bindings + native cdylib)
# --------------------------------------------------------------------------

def host_platform() -> str:
    """Release platform label for this host, e.g. ``macos-arm64``.

    Must agree with ``syncflow_engine.update.current_platform`` — that
    is how ``syncflow update`` picks the asset for the running machine.
    """
    machine = platform.machine().lower()
    arch = {"x86_64": "x86_64", "amd64": "x86_64",
            "arm64": "arm64", "aarch64": "arm64"}.get(machine, machine)
    system = platform.system()
    if system == "Darwin":
        return f"macos-{arch}"
    if system == "Windows":
        return f"windows-{arch}"
    if system == "Linux":
        return f"linux-{arch}"
    return f"{system.lower()}-{arch}"


def lib_filename() -> str:
    if sys.platform == "darwin":
        return "libsync_engine.dylib"
    if sys.platform.startswith("win"):
        return "sync_engine.dll"
    return "libsync_engine.so"


def _cargo_target_dir() -> Path:
    """Cargo's target directory, honouring $CARGO_TARGET_DIR."""
    override = os.environ.get("CARGO_TARGET_DIR")
    if override:
        path = Path(override).expanduser()
        return path if path.is_absolute() else (ROOT / path)
    return ROOT / "crates" / "target"


def build_cdylib() -> Path:
    """Build the Rust engine cdylib in release mode for the host."""
    if not BINDINGS_SOURCE.is_file():
        raise SystemExit(
            f"generated Python bindings not found at {BINDINGS_SOURCE}; "
            "regenerate them with: crates/generate-bindings.sh")
    cargo = os.environ.get("CARGO", "cargo")
    command = [
        cargo, "build", "--release",
        "--manifest-path", str(ROOT / "crates" / "Cargo.toml"),
        "-p", "sync-engine",
    ]
    try:
        run(command)
    except FileNotFoundError:
        raise SystemExit(
            f"{cargo!r} not found on PATH; packaging the Python CLI "
            "builds the Rust engine it wraps. Install Rust "
            "(https://rustup.rs) or set $CARGO.") from None
    lib = _cargo_target_dir() / "release" / lib_filename()
    if not lib.is_file():
        raise SystemExit(f"cargo build succeeded but {lib} does not exist")
    return lib


_LAUNCHER = """\
#!/bin/sh
# SyncFlow CLI launcher: run the bundled Python package (a thin wrapper
# over the Rust engine in syncflow_engine/native/) from this directory,
# wherever it was extracted. Symlinking this file onto PATH works.
set -eu
self=$0
while [ -L "$self" ]; do
    dir=$(CDPATH= cd -- "$(dirname -- "$self")" && pwd)
    self=$(readlink "$self")
    case $self in
        /*) ;;
        *) self=$dir/$self ;;
    esac
done
dir=$(CDPATH= cd -- "$(dirname -- "$self")" && pwd)
PYTHONPATH=$dir${PYTHONPATH:+:$PYTHONPATH}
export PYTHONPATH
exec python3 -m syncflow_engine "$@"
"""


def _readme_txt(ver: str, plat: str) -> bytes:
    return (
        f"SyncFlow {ver} — Python CLI for {plat}\n"
        "\n"
        "The CLI is a thin Python wrapper over the Rust sync engine;\n"
        "the compiled engine (syncflow_engine/native/) and its UniFFI\n"
        "bindings (syncflow_engine/_bindings/) are bundled in this\n"
        "tarball. It needs python3 >= 3.11 and runs on this platform\n"
        "only — download the tarball matching your machine.\n"
        "\n"
        "Run it from the extracted directory:\n"
        "\n"
        "    ./syncflow --version\n"
        "    ./syncflow --help\n"
        "    ./syncflow sync <source> <destination>\n"
        "\n"
        "Or symlink the launcher onto your PATH:\n"
        "\n"
        "    ln -s \"$PWD/syncflow\" ~/bin/syncflow\n"
        "\n"
        "Keep the extracted directory together: the launcher finds the\n"
        "package (and native library) relative to itself. Verify the\n"
        "tarball against the release SHA256SUMS before extracting.\n"
        "See README.md in this tarball and docs/releasing.md in the\n"
        "repository for details.\n"
    ).encode()


def package_python(out: Path, ver: str) -> list[Path]:
    plat = host_platform()
    lib = build_cdylib()

    tarball = out / f"syncflow-v{ver}-python-{plat}.tar.gz"
    prefix = f"syncflow-{ver}-python-{plat}"

    # Stage into a temp tree: copy the package without any previously
    # staged native library/bindings (possibly stale or for another
    # platform), then place the freshly built cdylib and the checked-in
    # bindings. The checkout itself is not modified.
    with tempfile.TemporaryDirectory() as tmp:
        staging = Path(tmp)
        package = staging / "syncflow_engine"
        shutil.copytree(
            ROOT / "syncflow_engine", package,
            ignore=shutil.ignore_patterns(
                "__pycache__", "*.pyc", "*.pyo",
                "libsync_engine.so", "libsync_engine.dylib",
                "sync_engine.dll", "syncflow.py",
            ),
        )
        # The ignore above also drops _bindings/syncflow.py (replaced
        # below); the checked-in _bindings/__init__.py must survive.
        if not (package / "_bindings" / "__init__.py").is_file():
            raise SystemExit(
                "syncflow_engine/_bindings/__init__.py is missing from "
                "the checkout; cannot package")
        (package / "_bindings").mkdir(parents=True, exist_ok=True)
        shutil.copy2(BINDINGS_SOURCE, package / "_bindings" / "syncflow.py")
        (package / "native").mkdir(parents=True, exist_ok=True)
        shutil.copy2(lib, package / "native" / lib.name)

        tar = _open_tar(tarball)
        try:
            _add_bytes(tar, _LAUNCHER.encode(), f"{prefix}/syncflow",
                       mode=0o755)
            _add_tree(tar, package, f"{prefix}/syncflow_engine")
            _add_tree(tar, ROOT / "VERSION", f"{prefix}/VERSION")
            _add_tree(tar, ROOT / "README.md", f"{prefix}/README.md")
            _add_bytes(tar, _readme_txt(ver, plat), f"{prefix}/README.txt")
        finally:
            _close_tar(tar)
    return [tarball]


# --------------------------------------------------------------------------
# macOS app (unsigned)
# --------------------------------------------------------------------------

def package_macos_app(out: Path, ver: str, arch: str) -> list[Path]:
    if platform.system() != "Darwin":
        raise SystemExit("--only macos-app requires a macOS host")
    # The app links the Rust engine through a SwiftPM binaryTarget
    # XCFramework; assemble it first (static library, so the shipped
    # executable is self-contained — no separate engine file).
    run(["sh", str(ROOT / "scripts" / "build-macos-engine.sh")])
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
    tar = _open_tar(tarball)
    try:
        _add_file(tar, binary, f"{prefix}/SyncFlow")
        _add_tree(tar, ROOT / "VERSION", f"{prefix}/VERSION")
        _add_bytes(tar, (
            f"SyncFlow {ver} for macOS ({arch}) — UNSIGNED BUILD.\n\n"
            "This is a bare SwiftPM-built executable with the Rust sync\n"
            "engine statically linked. It is not code-signed\n"
            "or notarized, so Gatekeeper will refuse to open it by default\n"
            "(right-click > Open, or `xattr -d com.apple.quarantine`, at\n"
            "your own risk). Signing + notarization are TODO pending Apple\n"
            "Developer certificates; see docs/releasing.md.\n"
        ).encode(), f"{prefix}/UNSIGNED-README.txt")
    finally:
        _close_tar(tar)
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
    parser.add_argument("--only", choices=["python", "macos-app"],
                        help="build only this artifact group "
                             "(default: python CLI for the host platform)")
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
    if args.only == "macos-app":
        artifacts += package_macos_app(out, ver, args.macos_arch)

    checksums = write_checksums(out)
    for path in [*artifacts, checksums]:
        print(f"  {path.name}  {path.stat().st_size} bytes")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
