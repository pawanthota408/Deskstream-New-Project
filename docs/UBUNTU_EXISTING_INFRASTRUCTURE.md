# FSS2010 Existing Infrastructure Integration Plan

- **Server**: `FSS2010` (Intel Core i5-3320M, 4 logical cores, 3.1 GiB RAM, 233 GB free, high swap usage).
- **Existing Services**: Docker `29.9.3`, Docker Compose `5.7.0`, Nginx `1.28.3`, Cloudflare Tunnel (`fss-cloudflared`), NetBird, Coturn `4.6`, MySQL `8.4`, PowerDNS, custom relay on TCP `9001`.
- **Integration Strategy**:
  - Reuse host **Nginx** (`1.28.3`) and **`fss-cloudflared`** for public HTTPS/WSS signaling.
  - Isolate new Deskstream under Docker Compose project `deskstream-v3` (`infrastructure/docker/docker-compose.fss2010.yml`) with localhost signaling port `127.0.0.1:4200` (avoiding `4100` used by `deskstream-v2-backend`).
  - Keep PostgreSQL and Redis on private `deskstream_v3_internal` network with strict memory limits (`256M` + `96M` + `192M`).
  - Do not modify `deskstream-v2` (`/home/fss/deskstream-v2/`), UFW, or `fss-cloudflared` routes without explicit owner approval.
