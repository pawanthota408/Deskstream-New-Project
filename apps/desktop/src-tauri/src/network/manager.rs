use serde::{Deserialize, Serialize};
use std::sync::Mutex;

use crate::webrtc::config::WebRtcNetworkConfig;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConnectionMode {
    Automatic,
    DirectOnly,
    RelayOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkConfig {
    pub mode: ConnectionMode,
    pub signaling_url: String,
    pub stun_urls: Vec<String>,
    pub turn_urls: Vec<String>,
    pub turn_username: Option<String>,
    pub turn_credential: Option<String>,
    pub ice_gathering_timeout_ms: u64,
    pub connection_timeout_ms: u64,
    pub max_retries: u32,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        Self {
            mode: ConnectionMode::Automatic,
            signaling_url: "wss://signal.example.com/ws".to_string(),
            stun_urls: vec!["stun:stun.l.google.com:19302".to_string()],
            turn_urls: vec![],
            turn_username: None,
            turn_credential: None,
            ice_gathering_timeout_ms: 5000,
            connection_timeout_ms: 15000,
            max_retries: 5,
        }
    }
}

impl NetworkConfig {
    pub fn validate(&self) -> Result<(), String> {
        if self.signaling_url.trim().is_empty() {
            return Err("Signaling URL cannot be empty".to_string());
        }
        for url in &self.stun_urls {
            if !url.starts_with("stun:") && !url.starts_with("stuns:") {
                return Err(format!("Invalid STUN URL: {url}"));
            }
        }
        for url in &self.turn_urls {
            if !url.starts_with("turn:") && !url.starts_with("turns:") {
                return Err(format!("Invalid TURN URL: {url}"));
            }
        }
        if self.mode == ConnectionMode::RelayOnly && self.turn_urls.is_empty() {
            return Err("RelayOnly mode requires at least one TURN URL".to_string());
        }
        Ok(())
    }

    pub fn to_webrtc_config(&self) -> WebRtcNetworkConfig {
        WebRtcNetworkConfig {
            environment: std::env::var("NODE_ENV").unwrap_or_else(|_| "development".to_string()),
            stun_urls: match self.mode {
                ConnectionMode::RelayOnly => vec![],
                _ => self.stun_urls.clone(),
            },
            turn_urls: match self.mode {
                ConnectionMode::DirectOnly => vec![],
                _ => self.turn_urls.clone(),
            },
            turn_username: self.turn_username.clone(),
            turn_credential: self.turn_credential.clone(),
            relay_only: self.mode == ConnectionMode::RelayOnly,
        }
    }
}

pub fn backoff_delay_ms(attempt: u32) -> u64 {
    let base = 500u64.saturating_mul(2u64.saturating_pow(attempt.min(6)));
    base.min(30_000)
}

pub struct NetworkManagerState {
    pub config: Mutex<NetworkConfig>,
}

impl Default for NetworkManagerState {
    fn default() -> Self {
        Self {
            config: Mutex::new(NetworkConfig::default()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ice_urls_and_relay_mode() {
        let mut cfg = NetworkConfig::default();
        assert!(cfg.validate().is_ok());

        cfg.mode = ConnectionMode::RelayOnly;
        assert!(cfg.validate().is_err());

        cfg.turn_urls
            .push("turns:turn.example.com:5349?transport=tcp".to_string());
        assert!(cfg.validate().is_ok());

        cfg.stun_urls.push("http://invalid".to_string());
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn direct_only_strips_turn_and_relay_only_strips_stun() {
        let mut cfg = NetworkConfig::default();
        cfg.turn_urls.push("turn:turn.example.com:3478".to_string());

        cfg.mode = ConnectionMode::DirectOnly;
        let direct = cfg.to_webrtc_config();
        assert!(direct.turn_urls.is_empty());
        assert!(!direct.stun_urls.is_empty());

        cfg.mode = ConnectionMode::RelayOnly;
        let relay = cfg.to_webrtc_config();
        assert!(relay.stun_urls.is_empty());
        assert!(relay.relay_only);
    }

    #[test]
    fn exponential_backoff_caps_at_30s() {
        assert_eq!(backoff_delay_ms(0), 500);
        assert_eq!(backoff_delay_ms(1), 1000);
        assert_eq!(backoff_delay_ms(6), 30_000);
        assert_eq!(backoff_delay_ms(10), 30_000);
    }
}
