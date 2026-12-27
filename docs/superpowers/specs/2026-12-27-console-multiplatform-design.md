# p2p-remote Console & Multi-Platform Design Specification

**Date:** 2026-12-27  
**Status:** Bootstrap / Active Design

## 1. Intent & Goals

`p2p-remote` provides a zero-relay, end-to-end encrypted direct P2P networking and remote management suite across Linux, Windows, and Android. It combines reliable NAT traversal (STUN, candidate learning, simultaneous UDP hole punching) with a self-hosted control plane (`p2p-controller`) and a unified Web console.

## 2. Core Principles

- **Zero-Relay Data Plane**: No user payload bytes transit the controller or any third-party relay. The controller handles only signaling, peer inventory, rule synchronization, and control-plane authentication.
- **Public-Repo Hygiene**: No real public IPs, personal domains, credentials, private keys, or unredacted device fingerprints may exist in the repository. Enforced by `scripts/secret-scan.py` on every commit/CI run.
- **Default No-VPN / No-NIC Port Forwarding**: Out-of-the-box connectivity uses local TCP/UDP port forwarding over `p2p-tunnel` without installing virtual network adapters or modifying system routing tables.
- **Optional TUN Mesh Mode**: Layer-3 virtual-NIC mesh networking (`p2p-tun`) is opt-in per peer/node for users who require transparent subnet routing.

## 3. Control Plane: `p2p-controller`

- **Authentication**: Single Master Token (configured via environment variable or local config file) protects both the Web console session and node registration/API calls.
- **Persistence**: Local SQLite database (gitignored) stores enrolled devices, forwarding rules, and controller metadata.
- **Signaling**: Minimal HTTP/HTTPS candidate exchange (`/health`, `/join`) compatible with `p2p-core::signaling::SignalingClient`. Default bind/client fallback is `http://127.0.0.1:18080`.
- **Web Console (5 Pages)**:
  1. **Overview**: Cluster health, online/offline device summary, active P2P tunnels, and quick diagnostics.
  2. **Devices**: Enrolled Linux/Windows/Android nodes, NAT type, last seen, capabilities, and mesh toggle.
  3. **Tunnels / Port Forwards**: Create, enable/disable, and monitor Many-to-One and Mesh forwarding rules.
  4. **Files**: Remote file browser backed by `p2p-rpc` over direct encrypted tunnels (list, upload, download).
  5. **Power & Settings**: Windows power control actions (lock, sleep, reboot, shutdown), controller token rotation hints, and signaling/STUN settings.

## 4. Session Topology: Many-to-One & Mesh `SessionManager`

- **Many-to-One**: A single managed host (e.g., home workstation) accepts concurrent direct P2P tunnels from multiple client devices (laptop, phone, remote Linux box), each with isolated multiplexed stream IDs and encryption keys.
- **Mesh**: Peers listed in the same mesh group exchange candidates via `p2p-controller` and maintain direct peer-to-peer UDP tunnels as needed.
- **Encryption**: X25519 key agreement, HKDF-SHA256 key derivation, and ChaCha20-Poly1305 AEAD framing implemented in `p2p-tunnel`.

## 5. Remote RPC: `p2p-rpc`

`p2p-rpc` runs as a multiplexed channel inside `p2p-tunnel` and provides:
- **File Manager**: Directory listing, metadata inspection, chunked upload, and chunked download with path traversal safeguards.
- **Windows Power Control**: Structured power action commands (lock, sleep, hibernate, restart, shutdown) guarded by explicit confirmation and permission flags.

## 6. Multi-Platform Targets

- **Windows**:
  - `p2p-agent`: Headless background agent / Windows service hosting tunnels, `p2p-rpc`, and optional `p2p-tun`.
  - `p2p-tray`: Lightweight system tray companion showing connection state, quick port-forward toggles, and console link.
- **Linux**:
  - `p2p-agent`: Daemon packaged with a `systemd` unit file for automatic startup, journald logging, and optional TUN interface management.
- **Android**:
  - Kotlin + Jetpack Compose application consuming native Rust logic via `p2p-ffi` (C ABI / JNI bindings) for direct P2P port forwarding and optional Android `VpnService` TUN mode.

## 7. CI Matrix (3 Environments)

GitHub Actions matrix verifies across three environments:
1. **Linux (`ubuntu-latest`)**: `scripts/secret-scan.py`, `cargo test --workspace` (excluding platform-only crates as needed), and Linux `p2p-agent` / `p2p-controller` build.
2. **Windows (`windows-latest`)**: Core, tunnel, `p2p-agent`, and `p2p-tray` build and unit tests.
3. **Android (`ubuntu-latest` + Android NDK/SDK)**: Cross-compile `p2p-ffi` targets and build the Kotlin Compose client.
