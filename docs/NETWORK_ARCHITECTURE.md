# Network Architecture

## P2P-First, Relay-Last
1. **WebRTC ICE**: Gather host, server-reflexive (STUN), and relay (TURN) candidates.
2. **NAT Traversal**: UDP hole punching via STUN, supporting IPv4 and IPv6, Trickle ICE, and ICE Restart.
3. **Relay Fallback**: Coturn TURN UDP -> TURN TCP -> TURN TLS when direct P2P fails.
4. **Media & Data**:
   - Screen and microphone: WebRTC Media Tracks (never HTTP/Base64/WebSocket frames).
   - Chat, file transfer, remote control: WebRTC Data Channels.
5. **Resilience**: Network change detection, automatic reconnection, and adaptive bandwidth management.


## Internet-to-Internet Connectivity Architecture
- **Connection Strategy**: P2P-first, relay-last.
- **ICE Capabilities**: Evaluate and support Trickle ICE, ICE Restart, IPv4/IPv6 dual-stack, UDP hole punching, and ICE-TCP fallback.
- **NAT Traversal**: Evaluate optional, user-authorized PCP, NAT-PMP, and UPnP port mapping; never assume port forwarding is available.
- **TURN Relay Fallback**: Prepare for Coturn TURN UDP, TCP, and TLS (`turns:`) fallback on self-hosted Ubuntu infrastructure.
- **Self-Hosted Ubuntu Infrastructure**:
  - Evaluate Cloudflare Tunnel for public signaling and REST API accessibility behind CGNAT (note: Cloudflare Tunnel does **not** carry standard public TURN UDP traffic).
  - Evaluate WireGuard for secure infrastructure-to-infrastructure connectivity where required.
- **Connection Telemetry**: Collect the actual selected ICE candidate pair (`host`, `srflx`, `prflx`, `relay`) to distinguish direct P2P vs. relayed connections.
