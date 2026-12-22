"""Content hashing for integrity verification and duplicate detection.

The product plan (§9, §18) names BLAKE3 as the candidate hash for the Rust
engine. BLAKE3 is not in the Python standard library, so this prototype uses
BLAKE2b with a 32-byte digest (``hashlib.blake2b(digest_size=32)``) — a
cryptographic hash with the same digest size, available everywhere Python
runs. The algorithm name is recorded in manifests so a future Rust port can
detect and migrate hashes instead of silently comparing across algorithms.
"""

from __future__ import annotations

import hashlib
from pathlib import Path

HASH_ALGORITHM = "blake2b-256"
_DIGEST_SIZE = 32
_READ_CHUNK = 1024 * 1024


def hash_bytes(data: bytes) -> str:
    """Return the hex content hash of ``data``."""
    return hashlib.blake2b(data, digest_size=_DIGEST_SIZE).hexdigest()


def hash_file(path: Path) -> str:
    """Return the hex content hash of the file at ``path``, read in chunks."""
    hasher = hashlib.blake2b(digest_size=_DIGEST_SIZE)
    with open(path, "rb") as fh:
        while True:
            chunk = fh.read(_READ_CHUNK)
            if not chunk:
                break
            hasher.update(chunk)
    return hasher.hexdigest()
