# Deskstream Signaling V15 — Consolidated FSS2010 Deployment & Rollback

## 1. Prerequisites
- Archive: `deskstream-v3-signaling-fss2010-v15.tar.gz` (SHA256: `c48187ff039214b8e81bdfe62cdef8ef90c6081050db4ca266238a47dcd1dd3a`)
- Do not modify existing V2/V3 production containers until isolated V15 verification passes.

## 2. Isolated Verification & Cutover Commands (Ubuntu FSS2010)
```bash
set -euo pipefail
mkdir -p ~/deskstream-v15 && tar -xzf deskstream-v3-signaling-fss2010-v15.tar.gz -C ~/deskstream-v15
cd ~/deskstream-v15
sha256sum -c SHA256SUMS.txt

docker build -t deskstream-signaling:v15 .
docker run -d --name deskstream-v15-prod \
  --restart unless-stopped \
  --memory=192m --cpus=0.5 --pids-limit=64 \
  -p 127.0.0.1:14203:8080 \
  -e NODE_ENV=production \
  -e HOST=0.0.0.0 -e PORT=8080 \
  -e DESKSTREAM_AUTH_DB=/app/data/device-auth.sqlite \
  -v deskstream_v15_data:/app/data \
  deskstream-signaling:v15

curl -fsS http://127.0.0.1:14203/health
```

## 3. Public WSS & TURN Notes
- **Public WSS**: Route `wss://signal.friendssoftwaresolutions.in/ws` via Nginx (`proxy_http_version 1.1`, `Upgrade`/`Connection` headers) and Cloudflare Tunnel to `127.0.0.1:14203`.
- **TURN Relay**: Cloudflare HTTP tunnels do **not** proxy UDP TURN media. Keep `TURN` disabled until a public non-CGNAT relay IP is provisioned.

## 4. Rollback
```bash
docker stop deskstream-v15-prod && docker rm deskstream-v15-prod
# Re-start previous verified container/volume without touching device-auth.sqlite
```
