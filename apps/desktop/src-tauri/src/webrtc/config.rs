use serde::{Deserialize, Serialize};
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::peer_connection::policy::ice_transport_policy::RTCIceTransportPolicy;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WebRtcNetworkConfig {
    pub environment: String,
    pub stun_urls: Vec<String>,
    pub turn_urls: Vec<String>,
    pub turn_username: Option<String>,
    pub turn_credential: Option<String>,
    /// P2P-first (All) vs relay-only (Relay)
    pub relay_only: bool,
}

impl Default for WebRtcNetworkConfig {
    fn default() -> Self {
        Self {
            environment: std::env::var("NODE_ENV").unwrap_or_else(|_| "development".to_string()),
            stun_urls: std::env::var("DESKSTREAM_STUN_URLS")
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_else(|_| vec!["stun:stun.l.google.com:19302".to_string()]),
            turn_urls: std::env::var("DESKSTREAM_TURN_URLS")
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default(),
            turn_username: std::env::var("DESKSTREAM_TURN_USERNAME").ok(),
            turn_credential: std::env::var("DESKSTREAM_TURN_CREDENTIAL").ok(),
            relay_only: false,
        }
    }
}

impl WebRtcNetworkConfig {
    pub fn to_ice_servers(&self) -> Vec<RTCIceServer> {
        let mut servers = Vec::new();
        if !self.stun_urls.is_empty() {
            servers.push(RTCIceServer {
                urls: self.stun_urls.clone(),
                ..Default::default()
            });
        }
        if !self.turn_urls.is_empty() {
            servers.push(RTCIceServer {
                urls: self.turn_urls.clone(),
                username: self.turn_username.clone().unwrap_or_default(),
                credential: self.turn_credential.clone().unwrap_or_default(),
            });
        }
        servers
    }

    pub fn ice_transport_policy(&self) -> RTCIceTransportPolicy {
        if self.relay_only {
            RTCIceTransportPolicy::Relay
        } else {
            RTCIceTransportPolicy::All
        }
    }
}
