# ADR 0001 — Encryption at rest for the portable SSD library

**Status:** Decided 2026-12-22 — no encryption at rest in v1 (option 4,
documented limitation). Interface implemented for a later provider. SyncFlow does not roll custom crypto.

## Context

The SSD is a portable library that moves between a Samsung Galaxy S25 and a
Mac. If it is lost or stolen, plaintext files are exposed. TLS on the peer
protocol protects data in transit only. The encryption model must work with
direct phone-to-SSD access (a core use case), survive the shared-filesystem
choice (exFAT candidate), and have a recovery story a non-expert can follow.

The Python reference engine cannot implement this honestly: the standard
library has no authenticated-encryption primitive (no AES-GCM or
ChaCha20-Poly1305), and hand-rolling a cipher construction would be
irresponsible. `syncflow_engine/encryption.py` therefore defines the
`EncryptionProvider` interface and a `NoEncryption` provider that *refuses*
to encrypt rather than silently copying plaintext, so no caller can believe
data is protected when it is not.

## Options evaluated

1. **Platform/drive-level encryption** (APFS encrypted volume, hardware-
   encrypted SSD enclosure, Android adoptable storage).
   - APFS is not writable by standard Android storage APIs; adoptable
     storage ties the drive to one phone. Hardware-encrypted enclosures
     (PIN pad) are platform-agnostic and transparent, but trust shifts to
     enclosure firmware and PIN entry on every mount.
2. **Client-side encrypted file format** in the Rust engine, using a vetted
   AEAD from a maintained crate (e.g. XChaCha20-Poly1305 or AES-256-GCM),
   per-file random nonces, authenticated metadata, keys wrapped by a
   passphrase-derived KEK (Argon2id) and/or device keys in Android Keystore
   / macOS Keychain.
   - Works on any filesystem, both clients share the format, sync engine
     already hashes/verifies content. Costs: files are opaque to Finder /
     file managers (breaks the "user-friendly folder structure" goal unless
     an unlocked view is provided), filename/metadata leakage must be
     designed for, and key recovery is entirely on us.
3. **Existing encrypted-container/vault format** (age for files, a
   Cryptomator-style vault layout).
   - Battle-tested designs and recovery tooling; age is file-oriented and
     simple, Cryptomator proves the vault UX. Adopting a format means
     accepting its metadata/performance trade-offs and interop surface.
4. **Documented v1 limitation**: ship without at-rest encryption, warn
   clearly, recommend a hardware-encrypted enclosure.
   - Honest and shippable, but a lost SSD exposes everything; only
     acceptable as an explicit, time-boxed choice.

## Decision criteria

- Direct S25-to-SSD read/write works in practice (test on hardware).
- Recovery after phone loss / Mac replacement is documented and tested.
- Performance on multi-GB video and 50k-file libraries is acceptable.
- Metadata (filenames, sizes, history) leakage is understood and minimized.
- No custom cryptographic constructions; vetted primitives and formats only.

## Current state

- ✅ `EncryptionProvider` interface + explicit plaintext provider + CLI
  `encryption-status`.
- ✅ Transport encryption: peer protocol supports TLS with pinned cert.
- ⏳ Provider selection and implementation in the Rust engine, pending
  hardware tests (SSD model/filesystem, S25 direct access) per plan §20.
