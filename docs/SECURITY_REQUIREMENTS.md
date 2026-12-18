# Security Requirements

- **Least Privilege**: Minimum required Tauri v2 capabilities (`core:default`); no unrestricted shell or filesystem access.
- **Explicit Consent**: Never capture screen/microphone or enable remote control/clipboard without explicit user approval.
- **No Hidden Access**: All remote sessions require visible consent and connection approval.
- **Transport & Identity**: Encrypted WebRTC (DTLS-SRTP) and authenticated device identities (Phase 2+).
- **Secrets & Logs**: No hardcoded secrets in source code; sensitive data excluded from logs; dev databases bound to `127.0.0.1`.
