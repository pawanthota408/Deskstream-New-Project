# Deployment Architecture

## Profiles
- **Profile A (Fully Self-Hosted)**: `--profile self-hosted`. Direct public IPv4 + router port forwarding (`80`, `443`, `3478/udp+tcp`, `5349/tcp`, `49152-49252/udp`).
- **Profile B (Cloudflare Tunnel)**: `--profile tunnel`. Exposes HTTPS/WSS signaling & API behind CGNAT without port forwarding. **Note**: Cloudflare Tunnel does not carry standard public TURN UDP traffic; a separate reachable STUN/TURN endpoint is required.
- **Profile C (Hybrid)**: Signaling, API, PostgreSQL, and Redis on the Ubuntu server; Coturn STUN/TURN on a small public VPS, optionally linked via WireGuard. Clients do not install a VPN.
