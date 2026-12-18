# Technology Decisions

| Layer | Choice | Rationale |
|---|---|---|
| Desktop Shell | Tauri v2 | Lightweight footprint, native WebView2 on Windows, Rust backend |
| Frontend | React + TypeScript (strict) | Component modularity, strong typing |
| Native Backend | Rust | Memory safety, low-level OS/media/input performance |
| Real-Time Media | WebRTC | Built-in ICE/STUN/TURN, DTLS-SRTP, adaptive bitrate |
| Signaling | Node.js + TypeScript + `ws` | Lightweight async WebSocket signaling |
| Persistence / State | PostgreSQL + Redis | Relational history + fast ephemeral session state |
| NAT Traversal | Coturn | Standard open-source STUN/TURN (UDP/TCP/TLS) |
