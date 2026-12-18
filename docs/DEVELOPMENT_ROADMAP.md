# Development Roadmap

- **Phase 1: Project Initialization and Architecture** (Current)
  - Environment verification, monorepo setup, Tauri v2 + Rust IPC health check, Node.js signaling scaffold, shared protocol types, Docker Compose, and documentation.
- **Phase 2: Signaling & WebRTC Prototype**
  - Device registration, WebSocket signaling, STUN/TURN integration, and P2P connection establishment.
- **Phase 3: Screen Capture, Encoding & Media Streaming**
  - Windows DXGI/Desktop Duplication capture, hardware encoding, adaptive bitrate/FPS.
- **Phase 4: Audio, Input Control, Clipboard & File Transfer**
  - Two-way microphone, permission-gated remote input, clipboard sync, chunked file transfer.
- **Phase 5: UI Design and Integration**
  - Integrate the project owner's existing UI design with typed service boundaries.
- **Phase 6: Hardening, Diagnostics & Cross-Platform Expansion**
  - Security audit, network diagnostics, automated E2E tests, Linux/macOS support.


## Internet Connectivity & Infrastructure Milestones
- **Signaling & ICE Config**: Support environment-separated (`development`, `staging`, `production`) public signaling and STUN/TURN endpoints.
- **Self-Hosted Ubuntu Prep**: Document and prepare Coturn (UDP/TCP/TLS), Cloudflare Tunnel (for signaling/API behind CGNAT), and optional WireGuard setup without premature public deployment.
- **Validation Gate**: Require cross-ISP internet-to-internet connection testing and ICE candidate pair telemetry verification before claiming public internet readiness.
