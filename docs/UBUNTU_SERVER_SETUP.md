# Ubuntu Server Setup Guide

## 1. Run Read-Only Assessment
On the Ubuntu server, run:
```bash
bash scripts/ubuntu/check-server.sh
```
Review the output for Ubuntu version, CPU/RAM/disk, Docker Engine, Docker Compose, listening ports, and UFW status.

## 2. Install Base Dependencies (Requires Approval)
```bash
bash scripts/ubuntu/install-dependencies.sh
```

## 3. Configure Environment
Copy `.env.example` to `.env.production` and set strong secrets for `POSTGRES_PASSWORD`, `REDIS_PASSWORD`, `COTURN_SECRET`, and (if using Profile B) `CLOUDFLARE_TUNNEL_TOKEN`.
