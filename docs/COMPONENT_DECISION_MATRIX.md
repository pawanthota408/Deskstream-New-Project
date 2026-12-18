# Component Decision Matrix

| Component | Recommendation | Rationale & Status |
| :--- | :--- | :--- |
| **`webrtc-rs` (`webrtc v0.12`)** | **REUSE** | Verified on Windows MSVC (`cargo test` 2 passed in 0.49s: SDP, Trickle ICE, ordered/unordered SCTP, SHA-256, `get_stats()`). |
| **Host Nginx (`1.28.3`)** | **REUSE** | Avoids duplicate reverse proxy on `3.1 GiB` RAM `FSS2010`. |
| **`fss-cloudflared`** | **REUSE (Signaling/API only)** | Suitable for HTTPS/WSS behind CGNAT; **cannot** carry public TURN UDP. |
| **`deskstream-v2-coturn`** | **REPAIR / BLOCKED** | Currently listening on loopback/bridge; requires public IP/interface & auth audit before reuse. |
| **Custom Relay (`TCP 9001`)** | **BLOCKED / DEFER** | Source/protocol/encryption unverified; cannot replace Coturn without audit. |
| **NetBird** | **REUSE (Admin only)** | For private server administration; never require end users to install a VPN. |
