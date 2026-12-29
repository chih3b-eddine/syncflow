"""Find and load the Rust engine and its Python bindings, on first use.

Order: ``$SYNCFLOW_BINDINGS`` / ``$SYNCFLOW_NATIVE_LIB``, then this package, then
``crates/target``. The two files are always picked as a pair.
"""

from __future__ import annotations

import os
import sys
import threading
import types
from pathlib import Path
from typing import Optional

__all__ = [
    "NativeEngineUnavailable",
    "find_native",
    "load_bindings",
    "load_engine",
]

#: The exact command that builds + stages the native artifacts.
FIX_COMMAND = "python3 scripts/build-python-cli.py"

_PACKAGE_DIR = Path(__file__).resolve().parent
_REPO_ROOT = _PACKAGE_DIR.parent

# Not the staged module's name: the file is executed directly, not imported.
_MODULE_NAME = "syncflow_engine._native_bindings"

_lock = threading.Lock()
_cached_module: Optional[types.ModuleType] = None


class NativeEngineUnavailable(RuntimeError):
    """The Rust engine bindings/cdylib could not be found or loaded."""


def _lib_names() -> list[str]:
    """Cdylib filenames to look for, most-preferred first."""
    if sys.platform == "darwin":
        return ["libsync_engine.dylib", "libsync_engine.so"]
    if sys.platform.startswith("win"):
        return ["sync_engine.dll"]
    return ["libsync_engine.so", "libsync_engine.dylib"]


def _env_override(name: str) -> Optional[Path]:
    value = os.environ.get(name)
    if value is None or not value.strip():
        return None
    return Path(value).expanduser()


def _resolve_bindings_override(path: Path) -> Path:
    """$SYNCFLOW_BINDINGS may name the file or its directory."""
    if path.is_dir():
        return path / "syncflow.py"
    return path


def _candidate_pairs():
    """List (bindings, library, label, uses_override) in search order.

    Also returns the places searched and whether an override is set.
    """
    searched: list[str] = []

    env_bindings = _env_override("SYNCFLOW_BINDINGS")
    env_lib = _env_override("SYNCFLOW_NATIVE_LIB")
    if env_bindings is not None:
        env_bindings = _resolve_bindings_override(env_bindings)
        if not env_bindings.is_file():
            raise NativeEngineUnavailable(
                f"SYNCFLOW_BINDINGS={env_bindings} does not exist. "
                f"Point it at the generated syncflow.py, unset it, or "
                f"build and stage the native engine with: {FIX_COMMAND}"
            )
    if env_lib is not None and not env_lib.is_file():
        raise NativeEngineUnavailable(
            f"SYNCFLOW_NATIVE_LIB={env_lib} does not exist. "
            f"Point it at the compiled libsync_engine cdylib, unset it, "
            f"or build and stage the native engine with: {FIX_COMMAND}"
        )
    override_set = env_bindings is not None or env_lib is not None

    bundled_bindings = _PACKAGE_DIR / "_bindings" / "syncflow.py"
    bundled_libs = [_PACKAGE_DIR / "native" / name for name in _lib_names()]
    dev_bindings = (
        _REPO_ROOT / "crates" / "sync-engine" / "bindings" / "python"
        / "syncflow.py"
    )
    dev_libs = [
        _REPO_ROOT / "crates" / "target" / profile / name
        for profile in ("release", "debug")
        for name in _lib_names()
    ]

    # Candidate pairs, in priority order. With one env override set,
    # the other half is tried bundled-first, then dev.
    specs: list[tuple[Path, list[Path], str, bool]] = []
    if override_set:
        specs.append((
            env_bindings if env_bindings is not None else bundled_bindings,
            [env_lib] if env_lib is not None else bundled_libs,
            "environment override + bundled",
            True,
        ))
        specs.append((
            env_bindings if env_bindings is not None else dev_bindings,
            [env_lib] if env_lib is not None else dev_libs,
            "environment override + dev checkout",
            True,
        ))
        # The generated module's own convention: cdylib beside the
        # bindings file named by the override.
        if env_bindings is not None and env_lib is None:
            specs.append((
                env_bindings,
                [env_bindings.parent / name for name in _lib_names()],
                "environment override (cdylib beside bindings)",
                True,
            ))
    specs.append((bundled_bindings, bundled_libs, "bundled in package", False))
    specs.append((dev_bindings, dev_libs, "dev checkout", False))

    pairs: list[tuple[Path, Path, str, bool]] = []
    seen: set[tuple[Path, Path]] = set()
    for bindings, lib_candidates, label, uses_override in specs:
        searched.append(
            f"  [{label}] bindings: {bindings}"
            + ("" if bindings.is_file() else " (missing)")
        )
        for candidate in lib_candidates:
            searched.append(
                f"  [{label}] library:  {candidate}"
                + ("" if candidate.is_file() else " (missing)")
            )
            if (
                bindings.is_file()
                and candidate.is_file()
                and (bindings, candidate) not in seen
            ):
                seen.add((bindings, candidate))
                pairs.append((bindings, candidate, label, uses_override))
    # De-duplicate searched lines (override specs repeat bundled/dev).
    searched = list(dict.fromkeys(searched))
    return pairs, searched, override_set


def _not_found(searched: list[str]) -> NativeEngineUnavailable:
    return NativeEngineUnavailable(
        "the Rust sync engine (UniFFI bindings + libsync_engine cdylib) "
        "was not found. Build and stage it with:\n"
        f"    {FIX_COMMAND}\n"
        "(run from the repository root; or set SYNCFLOW_BINDINGS and "
        "SYNCFLOW_NATIVE_LIB to existing artifacts).\n"
        "Searched:\n" + "\n".join(searched)
    )


def find_native() -> tuple[Path, Path]:
    """Return the first (bindings, library) pair that exists."""
    pairs, searched, override_set = _candidate_pairs()
    if override_set:
        pairs = [pair for pair in pairs if pair[3]]
    if not pairs:
        raise _not_found(searched)
    bindings, lib, _label, _uses_override = pairs[0]
    return bindings, lib


# The one expression in the generated bindings that decides where the
# cdylib is loaded from (see module docstring).
_GENERATED_LIB_PATH_EXPR = (
    "path = os.path.join(os.path.dirname(__file__), libname)"
)


def _exec_bindings(bindings_path: Path, lib_path: Path) -> types.ModuleType:
    try:
        source = bindings_path.read_text(encoding="utf-8")
    except OSError as exc:
        raise NativeEngineUnavailable(
            f"could not read the UniFFI bindings at {bindings_path}: {exc}. "
            f"Rebuild and stage the native engine with: {FIX_COMMAND}"
        ) from exc

    module = types.ModuleType(_MODULE_NAME)
    module.__dict__["__file__"] = str(bindings_path)
    module.__dict__["__package__"] = "syncflow_engine"

    if _GENERATED_LIB_PATH_EXPR in source:
        # Point the generated loader at the cdylib we found, wherever
        # it lives and whatever it is named. In memory only.
        source = source.replace(
            _GENERATED_LIB_PATH_EXPR,
            f"path = {str(lib_path)!r}",
            1,
        )
    elif lib_path.name in _lib_names():
        # Future UniFFI shape: fall back to its beside-__file__
        # convention by presenting __file__ as beside the cdylib.
        module.__dict__["__file__"] = str(lib_path.parent / "syncflow.py")
    else:
        raise NativeEngineUnavailable(
            f"the UniFFI bindings at {bindings_path} do not contain the "
            "expected library-loading expression, and "
            f"SYNCFLOW_NATIVE_LIB={lib_path} does not have the canonical "
            f"cdylib name ({' or '.join(_lib_names())}), so the loader "
            "cannot steer the bindings to it. Rename the library or "
            f"rebuild and stage with: {FIX_COMMAND}"
        )

    # Register before exec so the module can find itself (and so a
    # failed load does not leave a half-initialized module behind).
    sys.modules[_MODULE_NAME] = module
    try:
        exec(compile(source, str(bindings_path), "exec"), module.__dict__)
    except Exception as exc:
        sys.modules.pop(_MODULE_NAME, None)
        raise NativeEngineUnavailable(
            f"failed to load the Rust sync engine from {lib_path} "
            f"(bindings: {bindings_path}): {exc}. The bindings and "
            "library may be from different builds; rebuild and stage "
            f"both with: {FIX_COMMAND}"
        ) from exc
    return module


def load_bindings() -> types.ModuleType:
    """Load the bindings once, trying each pair in order."""
    global _cached_module
    with _lock:
        if _cached_module is not None:
            return _cached_module
        pairs, searched, override_set = _candidate_pairs()
        if override_set:
            pairs = [pair for pair in pairs if pair[3]]
        if not pairs:
            raise _not_found(searched)
        errors: list[str] = []
        for bindings_path, lib_path, label, _uses_override in pairs:
            try:
                _cached_module = _exec_bindings(bindings_path, lib_path)
                return _cached_module
            except NativeEngineUnavailable as exc:
                errors.append(f"  [{label}] {exc}")
        raise NativeEngineUnavailable(
            "the Rust sync engine was found but could not be loaded. "
            "Rebuild and stage both artifacts with:\n"
            f"    {FIX_COMMAND}\n"
            "Attempts:\n" + "\n".join(errors)
        )


def load_engine() -> tuple[types.ModuleType, object]:
    """Return ``(bindings_module, SyncEngine instance)``."""
    module = load_bindings()
    return module, module.SyncEngine()
