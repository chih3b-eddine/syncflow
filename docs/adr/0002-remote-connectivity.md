# ADR 0002 — Remote connectivity (phone ↔ Mac over the internet)

**Status:** Decided 2026-12-22 — local Wi-Fi only in v1; remote
(Tailscale vs iroh) deferred. Local peer protocol implemented; remote
transport will reuse it unchanged.

## Context

SyncFlow peers must sync over local Wi-Fi (implemented: UDP discovery +
authenticated TCP protocol in `syncflow_engine/network.py`) and remotely
over the internet (plan Scenario D). Building custom NAT traversal and a
relay platform for v1 is explicitly out of scope unless existing options
fail (plan §8.2). A relay, if used, forwards encrypted traffic only and
must not store personal files or expose filenames/metadata.

## Options evaluated

1. **Tailscale / WireGuard private network.** Devices join a tailnet; the
   existing peer protocol runs over the WireGuard tunnel unchanged
   (discovery target = peer's tailnet IP, or skip discovery and connect
   directly). Mature NAT traversal, strong crypto, minimal code. Costs:
   third-party coordination service (or self-hosted Headscale), account
   dependency, Android VPN-slot conflicts (only one VPN at a time).
2. **iroh (Rust-native QUIC + relay).** Peer-to-peer by public key with
   relay fallback; fits the Rust engine and UniFFI story; no account
   system. Costs: younger ecosystem, relay operations/abuse controls if
   self-hosted, Android/macOS integration to validate.
3. **Custom relay + NAT traversal.** Maximum control, maximum liability:
   abuse prevention, quotas, uptime, security review. Rejected for v1
   unless 1 and 2 both fail prototyping.

## What is already built

- Authenticated, resumable, hash-verified peer protocol with optional TLS —
  transport-agnostic: it needs only a reachable TCP endpoint.
- Pairing with short codes and hashed token storage; discovery is separate
  from authentication, so a remote path can skip broadcast discovery and
  connect to a known address (tailnet IP / iroh node id) directly.
- `discover_peers(target=...)` already accepts a unicast target for
  non-broadcast networks.

## Decision criteria

- Android + macOS integration quality and background behavior on the S25.
- Connection recovery after network changes; relay fallback behavior.
- Operational cost and abuse surface; metadata exposure to coordinators.
- User experience of setup (account vs QR pairing only).

## Current state

- ✅ Local Wi-Fi path implemented and tested over loopback (discovery,
  pairing, auth, chunked resumable transfer, TLS).
- 🟡 Same protocol over Tailscale/WireGuard: expected to work by pointing
  `peer-sync` at the tailnet IP; needs a real two-device test.
- 🟡 Tailscale vs iroh deferred by decision (2026-12-22, local Wi-Fi only
  in v1); revisit with prototypes on the actual S25 and Mac if remote sync
  is wanted later.
