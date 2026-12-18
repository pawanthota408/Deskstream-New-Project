# Corrected Component Decision Matrix (Phase 3.4)

| Component | Decision | Rationale & Evidence |
| :--- | :--- | :--- |
| **`webrtc-rs` (`webrtc v0.12.0`)** | **PROVISIONAL REUSE** | Localhost two-peer test passed (`0.49s`), but public cross-ISP connectivity and full media encoding/decoding pipeline are **unverified**. |
| **Host Nginx (`1.28.3`)** | **REUSE** | Required as the host-side reverse proxy for `fss-cloudflared` (which cannot reach `127.0.0.1:4200` via `host-gateway` when bound to loopback). |
| **`fss-cloudflared`** | **REUSE (Signaling/API only)** | Must route to host Nginx or a bridge-accessible listener, not `127.0.0.1`. Cannot carry public TURN UDP. |
| **Low-Memory Compose (`deskstream-v3`)** | **PREPARED (Not Runtime Verified)** | Memory limits (`544 MiB`) configured; PostgreSQL/Redis can be deferred for initial connectivity-only tests to save RAM on `FSS2010`. |
| **`deskstream-v2-coturn`** | **REPAIR / BLOCKED** | Startup errors (unknown config arg, cert/key warnings, missing explicit `listening-ip`/`relay-ip`, loopback/bridge auto-discovery). Do not conclude TLS is disabled until socket listeners & TLS handshake are verified. |
| **Custom Relay (`TCP 9001`)** | **BLOCKED / DEFER** | Source/protocol/encryption unverified. |
