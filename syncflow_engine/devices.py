"""Trusted-device registry and pairing tokens (plan §3.1, §8.3, §14).

Devices are registered with a trust status (``trusted`` / ``pending`` /
``revoked``), can be renamed and revoked. Pairing issues a random token to
the paired device; this registry stores only a salted SHA-256 hash of the
token, so reading the registry (or the SSD library, where tokens are never
stored) does not reveal credentials. In the native apps the token itself
belongs in Android Keystore / macOS Keychain; the headless prototype keeps
client-side peer credentials in the state directory with ``0600``
permissions (see :mod:`.network`).
"""

from __future__ import annotations

import hashlib
import hmac
import secrets
import uuid
from dataclasses import dataclass
from pathlib import Path
from typing import Any, Optional

from .state import default_state_dir
from .util import read_json, utc_now_iso, write_json_atomic

TRUSTED = "trusted"
PENDING = "pending"
REVOKED = "revoked"


def _hash_token(salt: str, token: str) -> str:
    return hashlib.sha256(f"{salt}:{token}".encode("utf-8")).hexdigest()


@dataclass
class Device:
    """A known peer device and its trust status."""

    id: str
    name: str
    platform: str = "unknown"
    trust: str = PENDING
    created_at: str = ""
    last_seen_at: Optional[str] = None
    token_salt: Optional[str] = None
    token_hash: Optional[str] = None

    def to_dict(self, include_secret_hash: bool = True) -> dict[str, Any]:
        data = {
            "id": self.id,
            "name": self.name,
            "platform": self.platform,
            "trust": self.trust,
            "created_at": self.created_at,
            "last_seen_at": self.last_seen_at,
        }
        if include_secret_hash:
            data["token_salt"] = self.token_salt
            data["token_hash"] = self.token_hash
        return data

    @classmethod
    def from_dict(cls, data: dict[str, Any]) -> "Device":
        return cls(
            id=str(data["id"]),
            name=str(data["name"]),
            platform=str(data.get("platform", "unknown")),
            trust=str(data.get("trust", PENDING)),
            created_at=str(data.get("created_at", "")),
            last_seen_at=data.get("last_seen_at"),
            token_salt=data.get("token_salt"),
            token_hash=data.get("token_hash"),
        )


class DeviceRegistry:
    """JSON-backed device registry in the state directory."""

    def __init__(self, state_dir: Optional[Path] = None) -> None:
        self.state_dir = default_state_dir(state_dir)
        self.path = self.state_dir / "devices.json"

    def _load(self) -> list[Device]:
        if not self.path.is_file():
            return []
        return [Device.from_dict(d) for d in read_json(self.path)]

    def _save(self, devices: list[Device]) -> None:
        write_json_atomic(self.path, [d.to_dict() for d in devices])

    def register(
        self, name: str, platform: str = "unknown", trust: str = PENDING
    ) -> Device:
        """Register a device (default trust: pending until paired)."""
        devices = self._load()
        device = Device(
            id=str(uuid.uuid4()), name=name, platform=platform,
            trust=trust, created_at=utc_now_iso(),
        )
        devices.append(device)
        self._save(devices)
        return device

    def list(self) -> list[Device]:
        return self._load()

    def get(self, id_or_name: str) -> Device:
        devices = self._load()
        for device in devices:
            if device.id == id_or_name or device.name == id_or_name:
                return device
        matches = [d for d in devices if d.id.startswith(id_or_name)]
        if len(matches) == 1:
            return matches[0]
        raise KeyError(f"no device matching {id_or_name!r}")

    def rename(self, id_or_name: str, new_name: str) -> Device:
        device = self.get(id_or_name)
        device.name = new_name
        self._replace(device)
        return device

    def revoke(self, id_or_name: str) -> Device:
        """Revoke trust and invalidate the device's pairing token."""
        device = self.get(id_or_name)
        device.trust = REVOKED
        device.token_salt = None
        device.token_hash = None
        self._replace(device)
        return device

    def _replace(self, device: Device) -> None:
        self._save(
            [device if d.id == device.id else d for d in self._load()]
        )

    def issue_token(self, device_id: str) -> str:
        """Issue a fresh pairing token; only its salted hash is stored.

        Returns the plaintext token exactly once, for delivery to the
        paired device over the pairing channel.
        """
        device = self.get(device_id)
        token = secrets.token_urlsafe(32)
        device.token_salt = secrets.token_hex(16)
        device.token_hash = _hash_token(device.token_salt, token)
        device.trust = TRUSTED
        device.last_seen_at = utc_now_iso()
        self._replace(device)
        return token

    def verify_token(self, device_id: str, token: str) -> bool:
        """Constant-time check of a presented token for a trusted device."""
        try:
            device = self.get(device_id)
        except KeyError:
            return False
        if device.trust != TRUSTED or not device.token_hash or not device.token_salt:
            return False
        candidate = _hash_token(device.token_salt, token)
        if not hmac.compare_digest(candidate, device.token_hash):
            return False
        device.last_seen_at = utc_now_iso()
        self._replace(device)
        return True


def generate_pairing_code() -> str:
    """A short human-typable pairing code, e.g. ``483-920``."""
    digits = f"{secrets.randbelow(1_000_000):06d}"
    return f"{digits[:3]}-{digits[3:]}"


def pairing_codes_match(expected: str, presented: str) -> bool:
    """Compare pairing codes ignoring formatting, in constant time."""
    normalize = lambda code: "".join(ch for ch in code if ch.isdigit())
    return hmac.compare_digest(normalize(expected), normalize(presented))
