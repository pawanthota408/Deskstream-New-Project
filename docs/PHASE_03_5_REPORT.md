# Phase 3.5 Report — Deep Root-Cause Analysis & Internet Validation

## Round 1 & Round 2 Status
- **Confirmed Locally**: `webrtc-rs v0.12.0` Stage A prototype (`cargo test`: 2 passed in `0.49s`), `deskstream_diag` two-computer CLI compiled.
- **Confirmed on `FSS2010` (via Owner Diagnostics)**:
  - Outbound IPv6 working (`23.014 ms` avg RTT, dynamic ~3600s lifetime).
  - Router WAN IPv4 `10.4.65.11` (upstream NAT / CGNAT).
  - `deskstream-v2-coturn` missing `turnserver.conf`, unknown CLI arg, missing TLS certs, bound only to loopback/bridge.
- **Blocked / Not Tested**:
  - Inbound IPv6 reachability on `FSS2010`.
  - Stage B two-computer cross-ISP test (`deskstream_diag.exe` on Home Broadband <-> Mobile Hotspot).
  - External TURN UDP/TCP/TLS relay allocation.

## Next Step
Execute Stage B using [INTERNET_CONNECTIVITY_TEST_GUIDE.md](INTERNET_CONNECTIVITY_TEST_GUIDE.md) on two independent ISPs (no VPN) before proceeding to Phase 4.
