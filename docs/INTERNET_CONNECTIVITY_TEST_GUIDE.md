# Internet Connectivity Test Guide (Two-Computer Stage B)

Use two independent Windows computers on **different ISPs** (e.g., Home Broadband + Mobile Hotspot) with **no client-side VPN** (no NetBird/Tailscale/WireGuard).

## Build the Isolated Diagnostic Harness
```powershell
cd apps\desktop\src-tauri
cargo build --bin deskstream_diag
```

## Computer A (Offerer)
```powershell
.\target\debug\deskstream_diag.exe --role offerer --mode auto --stun stun:stun.l.google.com:19302
```
Copy the printed base64 SDP offer to Computer B, then paste Computer B's base64 SDP answer into Computer A.

## Computer B (Answerer)
```powershell
.\target\debug\deskstream_diag.exe --role answerer --mode auto --stun stun:stun.l.google.com:19302
```
Paste Computer A's base64 SDP offer, then copy the printed base64 SDP answer back to Computer A.

## Forced Relay Test (when TURN is available)
Add `--mode relay --turn turn:<host>:3478 --turn-user <user> --turn-pass <pass>`.
