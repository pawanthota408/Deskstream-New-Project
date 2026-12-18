# Deskstream V2 Root-Cause Analysis

## Status: BLOCKED (Server & Client Source/Logs Unavailable Here)
- **Confirmed**: `deskstream-v2-coturn` is reported listening only on loopback and Docker bridge interfaces, which prevents external internet TURN relay unless bound to a reachable public interface/IP.
- **Unverified / Not Tested**: Signaling, SDP/ICE negotiation, CGNAT, custom relay (`TCP 9001`), and Windows client logs on `/home/fss/deskstream-v2/` could not be inspected from this Windows workspace.
