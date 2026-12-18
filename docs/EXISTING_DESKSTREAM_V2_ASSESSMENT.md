# Existing Deskstream V2 Assessment

- **Status**: **BLOCKED (No SSH/filesystem access to `FSS2010` from this coding environment)**
- **Known Artifacts on `FSS2010`**:
  - `/home/fss/deskstream-v2/` (`deskstream-v2-backend` on `127.0.0.1:4100`, `deskstream-v2-coturn`, `deskstream-v2-db` MySQL 8.4 on `127.0.0.1:3308`).
  - `/opt/deskstream/relay-server/relay-server` (listening on TCP `9001`).
- **Owner Diagnostic Commands**:
  ```bash
  ls -la /home/fss/deskstream-v2/
  docker compose -f /home/fss/deskstream-v2/infra/docker-compose.yml ps
  docker logs --tail 100 deskstream-v2-backend
  docker logs --tail 100 deskstream-v2-coturn
  ```
