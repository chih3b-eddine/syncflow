"""Shared helpers for the CLI-level test suite.

The Python package is a thin CLI wrapper over the Rust engine (see
docs/adr/0003-rust-source-of-truth.md), so tests drive
``syncflow_engine.cli.main`` in-process and assert on exit codes,
stdout/stderr, and the real files the engine leaves behind.

Native library: engine commands need the UniFFI bindings + cdylib
staged (``scripts/build-python-cli.py``) or findable in a dev checkout.
``ensure_native()`` is a no-op when the loader can already load the
engine (the normal case, and how CI runs: it pre-builds), and only
then falls back to building/staging a debug build itself, so a bare
``python3 -m unittest discover -s tests`` works from a fresh checkout
with cargo on PATH.
"""

from __future__ import annotations

import io
import subprocess
import sys
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parent.parent
if str(REPO_ROOT) not in sys.path:
    sys.path.insert(0, str(REPO_ROOT))

from syncflow_engine._native import NativeEngineUnavailable, load_bindings  # noqa: E402
from syncflow_engine.cli import main  # noqa: E402

_native_ready = False


def ensure_native() -> None:
    """Load the Rust engine, building/staging it (debug) only if needed."""
    global _native_ready
    if _native_ready:
        return
    try:
        load_bindings()
    except NativeEngineUnavailable:
        # Not staged/findable (or stale): build + stage once, then retry.
        # The loader caches only on success, so the retry re-searches.
        script = REPO_ROOT / "scripts" / "build-python-cli.py"
        result = subprocess.run(
            [sys.executable, str(script), "--debug"],
            cwd=REPO_ROOT,
        )
        if result.returncode != 0:
            raise RuntimeError(
                "native engine not staged and "
                f"`{sys.executable} scripts/build-python-cli.py --debug` "
                f"failed (exit {result.returncode}); build it manually "
                "(cargo must be on PATH) and re-run the tests"
            )
        load_bindings()  # raises NativeEngineUnavailable if still broken
    _native_ready = True


def run_cli(*argv: str, stdin_text: str = "") -> tuple[int, str, str]:
    """Run the CLI in-process; return (exit code, stdout, stderr).

    stdin is replaced with a non-tty StringIO so confirmation prompts
    (mirror deletions, `update`) behave deterministically whether or
    not the test runner itself has a terminal. argparse --help /
    --version / usage errors raise SystemExit, as they do in a shell;
    tests for those assert on it directly.
    """
    out, err = io.StringIO(), io.StringIO()
    with mock.patch.object(sys, "stdin", io.StringIO(stdin_text)), \
            redirect_stdout(out), redirect_stderr(err):
        code = main(list(argv))
    return code, out.getvalue(), err.getvalue()


def write(root: Path, rel: str, content: bytes) -> Path:
    path = root / rel
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content)
    return path


def user_files(root: Path) -> list[str]:
    """Sorted relative paths of non-metadata files under ``root``."""
    return sorted(
        str(p.relative_to(root))
        for p in root.rglob("*")
        if p.is_file()
        and ".syncflow" not in p.relative_to(root).parts
        and "SyncFlow" not in p.relative_to(root).parts
    )


class CliTestCase(unittest.TestCase):
    """Temp-dir fixture: source/, dest/, state/ under one root."""

    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.base = Path(self._tmp.name)
        self.source = self.base / "source"
        self.dest = self.base / "dest"
        self.state = self.base / "state"
        self.source.mkdir()
        self.dest.mkdir()

    def cli(self, *argv: str, stdin_text: str = "") -> tuple[int, str, str]:
        return run_cli(*argv, stdin_text=stdin_text)

    def state_cli(self, *argv: str) -> tuple[int, str, str]:
        """CLI with this test's --state-dir (relationships/devices/queue)."""
        return run_cli("--state-dir", str(self.state), *argv)

    def assert_cli_ok(self, *argv: str) -> str:
        code, out, err = self.cli(*argv)
        self.assertEqual(code, 0, f"{argv}\nstdout:\n{out}\nstderr:\n{err}")
        return out

    def sync(self, source: Path, dest: Path, *extra: str) -> tuple[int, str, str]:
        return self.cli("sync", str(source), str(dest), *extra)
