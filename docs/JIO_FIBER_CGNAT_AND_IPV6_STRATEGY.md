# Jio Fiber Upstream NAT & IPv6 Strategy (`FSS2010`)

## Observed Network Facts
- **Router WAN IPv4**: `10.4.65.11` (private; upstream ISP NAT / CGNAT strongly indicated).
- **Outbound IPv6**: Verified (`4/4` packets, `0%` loss, avg RTT `23.014 ms`), dynamic global IPv6 (~3600s lifetime).
- **Inbound IPv6**: **Unverified** (outbound ping does not prove inbound reachability through router/UFW).

## Connectivity Strategy
- **Signaling & API**: Reuse `fss-cloudflared` -> host Nginx (`1.28.3`) -> `127.0.0.1:4200` (works behind Jio Fiber CGNAT).
- **Media (P2P-first, Relay-last)**:
  - Direct IPv4 P2P via ICE/STUN UDP hole punching.
  - Direct IPv6 P2P where both peers have global IPv6.
  - **Limitation**: An IPv6-only TURN endpoint on `FSS2010` cannot serve IPv4-only clients; dual-stack or external public IPv4 TURN (Profile C VPS) is required for universal fallback.
- **Dynamic IPv6**: Never hardcode the current global IPv6; use DDNS if inbound IPv6 is confirmed.
