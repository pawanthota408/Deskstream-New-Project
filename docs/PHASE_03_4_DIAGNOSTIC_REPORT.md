# Phase 3.4 Diagnostic Report

## Corrections Applied
1. `webrtc-rs v0.12.0` downgraded from `REUSE` to **PROVISIONAL REUSE** until Stage B cross-ISP and media pipeline tests pass.
2. Corrected `fss-cloudflared` routing: route through host Nginx (`1.28.3`) rather than `host-gateway` -> `127.0.0.1:4200`.
3. Marked `docker-compose.fss2010.yml` as **PREPARED, NOT RUNTIME VERIFIED**; PostgreSQL/Redis can be deferred for initial connectivity-only tests.
4. Documented Coturn startup/listener/TLS investigation items without assuming TLS is disabled prior to socket/handshake verification.
5. Created standalone two-computer diagnostic binary `deskstream_diag` (`apps/desktop/src-tauri/src/bin/deskstream_diag.rs`) with manual SDP exchange, configurable STUN/TURN, `auto`/`direct`/`relay` modes, SHA-256 verification, and `get_stats()` reporting.

## Remaining Blockers
- **BLOCKED**: `FSS2010` server access, `deskstream-v2-coturn` config/logs, and Stage B two-computer cross-ISP execution.
