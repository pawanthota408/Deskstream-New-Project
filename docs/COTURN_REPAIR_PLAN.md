# Coturn V2 Root-Cause Analysis & Repair Plan

## Confirmed V2 Coturn Defects (`deskstream-v2-coturn`)
- **Critical**:
  - `turnserver.conf` not found (only `/var/lib/coturn` is mounted).
  - `CONFIG: Unknown argument` in container command/entrypoint.
  - Missing `turn_server_cert.pem` / `turn_server_pkey.pem` -> TLS/DTLS listeners failed to start.
  - No explicit `listening-ip` / `relay-ip` -> bound only to loopback and Docker bridge interfaces; physical `enp12s0` (`192.168.29.87`) and global IPv6 absent (likely network/IPv6 startup timing or missing interface binding).
- **Non-Critical / Optional Warnings**:
  - `Cannot create PID file` and `STUN CHANGE_REQUEST not supported` are secondary warnings, not the primary connectivity failure.

## Repair Plan (Requires Owner Approval)
1. Mount `infrastructure/coturn/turnserver.conf` explicitly into `/etc/coturn/turnserver.conf:ro`.
2. Remove invalid CLI argument(s) from the container command.
3. Set explicit `listening-ip`, `relay-ip`, valid TLS cert/key paths, `use-auth-secret`, `no-loopback-peers`, `no-multicast-peers`, and `49152-49252` relay range.
4. **Rollback**: Restore original container compose/command and restart `deskstream-v2-coturn`.
