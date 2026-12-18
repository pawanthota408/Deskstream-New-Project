# WebRTC Engine Architecture

## Module Layout (`apps/desktop/src-tauri/src/webrtc/`)
- `config.rs`: `WebRtcNetworkConfig` — configurable STUN/TURN endpoints (`DESKSTREAM_STUN_URLS`, `DESKSTREAM_TURN_URLS`, credentials), P2P-first (`RTCIceTransportPolicy::All`) vs. relay-only (`RTCIceTransportPolicy::Relay`), and environment separation.
- `prototype.rs`: `run_webrtc_prototype` — establishes two independent `RTCPeerConnection` instances (`offerer`, `answerer`) with real SDP offer/answer negotiation and Trickle ICE exchange, `reliable-ordered` and `partial-unordered` data channels, SHA-256 binary integrity verification, backpressure handling, synthetic VP8 video track transmission, and `get_stats()` candidate-pair telemetry.
- `commands/webrtc.rs`: Exposes `run_webrtc_prototype_cmd` to the React dev harness via Tauri IPC.

## Native Windows Capture & Hardware Encoding Feasibility
- **Screen Capture**: Windows Graphics Capture (`Windows.Graphics.Capture`) and DXGI Desktop Duplication (`IDXGIOutputDuplication`) are both feasible on Windows 10/11 (`Windows SDK 10.0.26100.0` is installed) and will integrate into `platform/` in Phase 3.
- **Hardware Encoding/Decoding**: Media Foundation / NVENC / AMF / QuickSync integration is deferred to Phase 3; Phase 2 validates the RTP video track pipeline using synthetic VP8 frames via `TrackLocalStaticSample`.
