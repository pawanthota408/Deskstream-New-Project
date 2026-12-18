# Low-Memory Deployment Profile (`FSS2010`)

`FSS2010` has `3.1 GiB` RAM and high swap usage with 16 existing containers.
- `infrastructure/docker/docker-compose.fss2010.yml` caps new services at **544 MiB total**:
  - `postgres`: `256M`
  - `redis`: `96M` (`--maxmemory 64mb`)
  - `signaling`: `192M`
- Reuses host Nginx and `fss-cloudflared` to avoid duplicate reverse proxies.
