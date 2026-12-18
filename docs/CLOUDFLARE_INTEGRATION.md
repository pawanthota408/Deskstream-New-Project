# Cloudflare Tunnel Integration (`fss-cloudflared`)

- **Container-to-Host Networking**: Inside `fss-cloudflared`, `localhost` refers to the container itself, not the Ubuntu host. Route to `http://host.docker.internal:4200` (with `extra_hosts: host-gateway`) or host Nginx on the bridge/host IP.
- **Limitation**: Standard Cloudflare HTTP Tunnel supports HTTPS and WebSocket (`wss://`) signaling/API, **not** public TURN UDP traffic.
- **Status**: **BLOCKED (Awaiting verification of whether `fss-cloudflared` is locally or remotely managed)**.
