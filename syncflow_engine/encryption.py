"""Encryption-at-rest integration point (plan §7, §14, §19 decision 2).

SyncFlow must not roll its own cryptography. The Python standard library
offers no authenticated-encryption primitive suitable for file storage
(``hashlib``/``hmac`` are not ciphers; there is no AES-GCM/ChaCha20-Poly1305
in stdlib), so this prototype deliberately does **not** fake encryption.
Instead it defines the provider interface the engine will call, ships a
``NoEncryption`` provider that is explicit about storing plaintext, and
records the evaluated options in ``docs/adr/0001-encryption-at-rest.md``.

The Rust engine is where a vetted AEAD (e.g. XChaCha20-Poly1305 via a
maintained crate) or a platform/container format (age, Cryptomator-style
vault, drive-level encryption) gets integrated once the §19 decision is
made with real-device tests. Transport encryption is separate: the peer
protocol supports TLS (see :mod:`.network`), which protects data in transit
but not a lost SSD.
"""

from __future__ import annotations

from pathlib import Path
from typing import Protocol, runtime_checkable


class EncryptionUnavailable(Exception):
    """Raised when encryption is requested but no provider is configured."""


@runtime_checkable
class EncryptionProvider(Protocol):
    """Interface an at-rest encryption backend must implement.

    Implementations must use a vetted AEAD construction with per-file
    nonces and authenticated metadata, keep keys in the platform key store
    (Android Keystore / macOS Keychain), and support a documented recovery
    key flow. See the ADR before implementing.
    """

    name: str

    def encrypt_file(self, plaintext_path: Path, ciphertext_path: Path) -> None:
        ...

    def decrypt_file(self, ciphertext_path: Path, plaintext_path: Path) -> None:
        ...

    def is_encrypted(self, path: Path) -> bool:
        ...


class NoEncryption:
    """Explicit plaintext provider — the current, documented state.

    ``encrypt_file`` refuses rather than silently copying plaintext under an
    "encrypted" name, so no caller can believe data is protected when it is
    not.
    """

    name = "none (plaintext)"

    def encrypt_file(self, plaintext_path: Path, ciphertext_path: Path) -> None:
        raise EncryptionUnavailable(
            "encryption at rest is not configured: the stdlib prototype has "
            "no vetted AEAD available and SyncFlow does not roll custom "
            "crypto. See docs/adr/0001-encryption-at-rest.md."
        )

    def decrypt_file(self, ciphertext_path: Path, plaintext_path: Path) -> None:
        raise EncryptionUnavailable(
            "no encryption provider configured; nothing to decrypt with. "
            "See docs/adr/0001-encryption-at-rest.md."
        )

    def is_encrypted(self, path: Path) -> bool:
        return False


def default_provider() -> EncryptionProvider:
    """The provider used until the §19 encryption decision is implemented."""
    return NoEncryption()


def encryption_status() -> dict:
    """Machine-readable status for CLI/README verification reporting."""
    return {
        "at_rest": "not implemented (decision pending, plan §19)",
        "provider": default_provider().name,
        "adr": "docs/adr/0001-encryption-at-rest.md",
        "in_transit": "TLS supported by peer protocol when cert/key supplied",
    }
