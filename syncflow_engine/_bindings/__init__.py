"""Staged UniFFI Python bindings for the Rust sync engine.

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
