# CGNAT Connectivity Strategy

- **Signaling & API**: Exposed via Cloudflare Tunnel (`cloudflared` profile `tunnel`) so clients across any ISP can reach `wss://signal.example.com` and `https://api.example.com`.
- **Media (P2P-first, Relay-last)**:
  - Direct P2P via ICE + STUN + UDP hole punching whenever possible.
  - When both peers are behind symmetric NAT / CGNAT, fall back to Coturn TURN (UDP/TCP/TLS) hosted either on a public IPv4/IPv6 endpoint or a hybrid VPS (Profile C).
