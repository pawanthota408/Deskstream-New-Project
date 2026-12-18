# Server Security & Firewall Plan

## Minimum Required Ports (Profile A)
- `TCP 443`: HTTPS / WSS (Nginx)
- `TCP 80`: ACME HTTP-01 / HTTPS redirect
- `TCP/UDP 3478`: STUN / TURN
- `TCP 5349`: TURN TLS
- `UDP 49152-49252`: Coturn relay range
- `TCP 22`: SSH (key-only authentication)

## Hardening Rules
- Never expose PostgreSQL (`5432`) or Redis (`6379`) publicly.
- Keep UFW enabled; do not apply firewall changes without explicit owner approval.
- Use time-limited HMAC-SHA1 TURN credentials (`use-auth-secret`), never embed permanent TURN credentials in the desktop app.
