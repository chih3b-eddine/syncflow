"""SyncFlow Python CLI: a thin wrapper over the Rust sync engine.

The Rust engine in ``crates/sync-engine`` is the single source of truth
for sync semantics (see ``docs/adr/0003-rust-source-of-truth.md``); the
former pure-Python engine modules were deleted in the port. This
package keeps only:

- :mod:`syncflow_engine.cli` -- argument parsing and presentation over
  the generated UniFFI bindings,
- :mod:`syncflow_engine._native` -- locating/loading those bindings
  and the ``libsync_engine`` cdylib (lazily, so ``--version`` works
  without the native library),
- :mod:`syncflow_engine.update` -- GitHub Releases update checking.

Breaking change: the engine types/functions this package used to
re-export (``SyncMode``, ``sync_directories``, ``scan_directory``, ...)
are gone. Use the CLI, or load the bindings directly via
``syncflow_engine._native.load_bindings()`` / ``load_engine()``.
"""

from ._version import __version__

__all__ = ["__version__"]
