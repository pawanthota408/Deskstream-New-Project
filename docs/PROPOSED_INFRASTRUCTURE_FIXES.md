# Proposed Infrastructure Fixes (Requires Owner Approval)

## 1. Cloudflare Tunnel -> Host Nginx Routing
- **Evidence**: `signaling` bound to `127.0.0.1:4200` is not reachable from `fss-cloudflared` via Docker `host-gateway`.
- **Fix**: Proxy `fss-cloudflared` -> host Nginx (`1.28.3`) -> `http://127.0.0.1:4200`.
- **Benefit**: Keeps `4200` bound to loopback while enabling public HTTPS/WSS.
- **Drawback**: Requires an Nginx server block reload.
- **Test**: `curl -fsS https://<domain>/health` from an external network.
- **Rollback**: Remove the Nginx server block and `nginx -s reload`.

## 2. Defer PostgreSQL & Redis for Initial Connectivity Validation
- **Evidence**: `FSS2010` has `3.1 GiB` RAM and high swap usage.
- **Fix**: Run only `signaling` (or `deskstream_diag` manual SDP) for Stage B connectivity tests.
- **Rollback**: Start full `docker-compose.fss2010.yml` when persistence is needed.

## 3. Coturn Configuration Repair (Pending Log Inspection)
- **Evidence**: Reported unknown config arg, cert/key warnings, and loopback/bridge auto-discovery.
- **Fix**: Set explicit `listening-ip`, `relay-ip`, `external-ip`, and valid TLS cert/key paths; verify socket listeners and TLS handshake before concluding TLS state.
- **Rollback**: Restore original `turnserver.conf` and restart `deskstream-v2-coturn`.
