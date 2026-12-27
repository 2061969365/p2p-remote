# p2p-remote

Zero-relay direct P2P networking and remote management toolkit built in Rust.

## Overview

`p2p-remote` establishes end-to-end encrypted, direct UDP hole-punched tunnels between devices behind NAT without relaying user traffic through a third-party server. A lightweight self-hosted controller (`p2p-controller`) handles only control-plane signaling, peer inventory, and Web console management.

## Key Features

- **Zero-Relay Data Plane**: All TCP/UDP forwarding, RPC, and optional virtual-NIC traffic flows directly peer-to-peer over X25519 + HKDF + ChaCha20-Poly1305 encrypted UDP tunnels.
- **Default No-VPN / No-NIC Port Forwarding**: Works out of the box without installing virtual network drivers or changing OS routing tables. Map remote services (RDP, SSH, HTTP, custom TCP/UDP ports) to local loopback/LAN ports.
- **Optional TUN Mesh Mode**: Opt in to virtual-NIC mesh networking (`p2p-tun`) when Layer-3 connectivity across peers is desired.
- **Self-Hosted Controller & Web Console (`p2p-controller`)**: Single master-token authentication, device & tunnel management, file browser, power control, and live diagnostics.
- **Cross-Platform Agents**:
  - **Linux**: `p2p-agent` daemon with systemd service support.
  - **Windows**: `p2p-agent` service plus `p2p-tray` system tray companion.
  - **Android**: Kotlin Jetpack Compose app linked to `p2p-ffi` native bindings.
- **Remote File Manager & Power Control**: Built on `p2p-rpc` over the encrypted direct tunnel (directory listing, upload/download, and Windows power actions such as shutdown/reboot/sleep/lock).

## Workspace Crates

| Crate | Purpose |
| --- | --- |
| `crates/p2p-core` | Direct P2P hole-punching engine (STUN, NAT classification, signaling client, candidate learning) |
| `crates/p2p-tunnel` | Encrypted multiplexed UDP tunnel and TCP/UDP port forwarding |
| `crates/p2p-proto` | Shared wire protocol types between controller, agents, and clients |
| `crates/p2p-rpc` | Remote file management and power-control RPC over encrypted tunnels |
| `crates/p2p-tun` | Optional virtual-NIC (TUN) Layer-3 mesh transport |
| `crates/p2p-controller` | Self-hosted signaling/inventory controller and Web console |
| `crates/p2p-agent` | Headless cross-platform node agent (Linux systemd / Windows service) |
| `crates/p2p-tray` | Windows system tray UI companion |
| `crates/p2p-ffi` | C/JNI FFI library for Android integration |

## Quick Start

```bash
# Run the security check
python scripts/secret-scan.py

# Run core and tunnel tests
cargo test -p p2p-core -p p2p-tunnel
```

See [docs/superpowers/specs/2026-12-27-console-multiplatform-design.md](docs/superpowers/specs/2026-12-27-console-multiplatform-design.md) for the full architecture specification.

## License

Dual-licensed under [MIT OR Apache-2.0](LICENSE).
