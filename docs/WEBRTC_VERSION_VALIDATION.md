# WebRTC Version Validation (`webrtc-rs`)

- **Installed Crate**: `webrtc = "0.12.0"` (with `webrtc-ice 0.12.0`, `webrtc-dtls 0.11.0`, `webrtc-sctp 0.11.0`, `turn 0.9.0`, `stun 0.7.0`).
- **Windows Compatibility**: Compiles cleanly on `x86_64-pc-windows-msvc` (`cargo test` passed).
- **Verified Locally**: SDP offer/answer, Trickle ICE, ordered & unordered SCTP data channels, SHA-256 binary integrity, `get_stats()`.
- **Unverified / Pending**: Cross-ISP NAT traversal, TURN UDP/TCP/TLS relay, ICE Restart under network change, and real DXGI/WGC video encoding/decoding.
- **Status**: **PROVISIONAL REUSE** until Stage B cross-ISP tests pass.
