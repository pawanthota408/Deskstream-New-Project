# Public Network Assessment Procedure

## Determining Public IPv4 / CGNAT / Double NAT
1. Log into your home router's status/WAN page and note the **WAN IPv4 address**.
2. On the Ubuntu server, run:
   ```bash
   curl -4 -sS https://api.ipify.org
   ```
3. **Compare**:
   - **Match (Public IPv4)**: Direct port forwarding is possible (Profile A).
   - **WAN is `100.64.0.0/10` or differs from `api.ipify.org`**: Likely **CGNAT** or **Double NAT** (Profile B or Profile C).
4. Check IPv6 availability:
   ```bash
   curl -6 -sS https://api64.ipify.org
   ```
5. Validate from an **independent network** (e.g., mobile hotspot), never only from home Wi-Fi.
