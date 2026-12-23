#!/usr/bin/env python3
"""Build the Rust sync engine and stage it for the Python CLI.

The Python CLI (``syncflow_engine``) is a thin wrapper over the Rust
engine's UniFFI bindings; it needs two native artifacts staged inside
the package before engine commands will run:

- ``syncflow_engine/native/libsync_engine.{so,dylib}`` -- the cdylib
- ``syncflow_engine/_bindings/syncflow.py`` -- the generated bindings,
  copied from the checked-in ``crates/sync-engine/bindings/python/``

Both staged files are gitignored build artifacts. Usage, from the
repository root:

    python3 scripts/build-python-cli.py            # release build
    python3 scripts/build-python-cli.py --debug    # faster to compile

Then run the CLI from the repository root, e.g.:

    python3 -m syncflow_engine --version
    python3 -m syncflow_engine sync <source> <destination>

``cargo`` must be on ``PATH`` (or named by ``$CARGO``). A dev checkout
also works without staging -- the loader falls back to
``crates/target/{release,debug}/`` -- but staging is what a packaged
install ships, and it pins the bindings/library pair together.
"""

from __future__ import annotations

import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = ROOT / "crates"
PACKAGE = ROOT / "syncflow_engine"
BINDINGS_SOURCE = CRATES / "sync-engine" / "bindings" / "python" / "syncflow.py"
BINDINGS_DEST_DIR = PACKAGE / "_bindings"
NATIVE_DEST_DIR = PACKAGE / "native"

_BINDINGS_INIT = '''"""Staged UniFFI Python bindings for the Rust sync engine.

``syncflow.py`` in this directory is a staged copy of
``crates/sync-engine/bindings/python/syncflow.py``, placed here by
``scripts/build-python-cli.py`` (and gitignored: it is a build
artifact, regenerated from the Rust FFI surface). This ``__init__.py``
is checked in so the package exists before staging; the CLI does not
import this package directly -- ``syncflow_engine._native`` locates
and executes ``syncflow.py`` itself, because the generated module
expects the cdylib beside it while the bundled layout keeps the
library in ``syncflow_engine/native/``.
"""
'''


def lib_filename() -> str:
    if sys.platform == "darwin":
        return "libsync_engine.dylib"
    if sys.platform.startswith("win"):
        return "sync_engine.dll"
    return "libsync_engine.so"


def target_dir() -> Path:
    """Cargo's target directory, honouring $CARGO_TARGET_DIR."""
    override = os.environ.get("CARGO_TARGET_DIR")
    if override:
        path = Path(override).expanduser()
        return path if path.is_absolute() else (ROOT / path)
    return CRATES / "target"


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(
        description="Build the Rust sync engine and stage the cdylib + "
                    "UniFFI Python bindings into syncflow_engine/ for "
                    "the Python CLI.",
    )
    parser.add_argument(
        "--debug", action="store_true",
        help="build the debug profile instead of release "
             "(faster to compile; slower to run)",
    )
    parser.add_argument(
        "--release", action="store_true",
        help="build the release profile (the default)",
    )
    args = parser.parse_args(argv)
    if args.debug and args.release:
        parser.error("--debug and --release are mutually exclusive")
    profile = "debug" if args.debug else "release"

    if not BINDINGS_SOURCE.is_file():
        print(
            f"error: generated bindings not found at {BINDINGS_SOURCE}.\n"
            "Regenerate them with: crates/generate-bindings.sh",
            file=sys.stderr,
        )
        return 2

    cargo = os.environ.get("CARGO", "cargo")
    command = [
        cargo, "build",
        "--manifest-path", str(CRATES / "Cargo.toml"),
        "-p", "sync-engine",
    ]
    if profile == "release":
        command.append("--release")
    print(f"Building sync-engine ({profile}): {' '.join(command)}")
    try:
        subprocess.run(command, check=True)
    except FileNotFoundError:
        print(
            f"error: {cargo!r} not found on PATH. Install Rust "
            "(https://rustup.rs) or set $CARGO to the cargo binary.",
            file=sys.stderr,
        )
        return 2
    except subprocess.CalledProcessError as exc:
        print(f"error: cargo build failed (exit {exc.returncode}).",
              file=sys.stderr)
        return exc.returncode or 2

    lib_source = target_dir() / profile / lib_filename()
    if not lib_source.is_file():
        print(
            f"error: cargo build succeeded but {lib_source} does not "
            "exist; cannot stage the native library.",
            file=sys.stderr,
        )
        return 2

    NATIVE_DEST_DIR.mkdir(parents=True, exist_ok=True)
    BINDINGS_DEST_DIR.mkdir(parents=True, exist_ok=True)

    # Remove any previously staged library (possibly for another
    # platform/profile) so the loader can never pick a stale one.
    for stale in (
        "libsync_engine.so", "libsync_engine.dylib", "sync_engine.dll",
    ):
        (NATIVE_DEST_DIR / stale).unlink(missing_ok=True)

    lib_dest = NATIVE_DEST_DIR / lib_filename()
    shutil.copy2(lib_source, lib_dest)
    bindings_dest = BINDINGS_DEST_DIR / "syncflow.py"
    shutil.copy2(BINDINGS_SOURCE, bindings_dest)
    init_dest = BINDINGS_DEST_DIR / "__init__.py"
    if not init_dest.is_file():
        init_dest.write_text(_BINDINGS_INIT, encoding="utf-8")

    print(f"Staged native library: {lib_dest}")
    print(f"Staged UniFFI bindings: {bindings_dest}")
    print()
    print("Run the CLI from the repository root, e.g.:")
    print("  python3 -m syncflow_engine --version")
    print("  python3 -m syncflow_engine sync <source> <destination>")
    print("  python3 -m syncflow_engine --help")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
