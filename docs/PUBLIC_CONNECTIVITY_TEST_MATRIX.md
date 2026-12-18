# Public Connectivity Test Matrix

| Stage | Scenario | Status |
| :--- | :--- | :--- |
| **Stage A** | Localhost two-peer WebRTC (`webrtc-rs`), ordered/unordered data channels, 256 KiB SHA-256, `get_stats()` | **PASSED** (`0.49s`) |
| **Stage B** | Cross-ISP: Home broadband <-> Mobile hotspot (no VPN) | **NOT TESTED (BLOCKED)** |
| **Stage B** | Forced TURN relay (UDP/TCP/TLS) across independent ISPs | **NOT TESTED (BLOCKED)** |
| **Stage B** | 30-minute continuous stability & 10x repeatability | **NOT TESTED (BLOCKED)** |
