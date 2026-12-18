use serde::{Deserialize, Serialize};

pub const MAX_CHAT_MESSAGE_BYTES: usize = 8192;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatDeliveryStatus {
    Pending,
    Sent,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub message_id: String,
    pub session_id: String,
    pub sender_id: String,
    pub text: String,
    pub timestamp_ms: u64,
    pub status: ChatDeliveryStatus,
}

pub fn validate_chat_payload(text: &str) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("Chat message cannot be empty".to_string());
    }
    if text.len() > MAX_CHAT_MESSAGE_BYTES {
        return Err(format!(
            "Chat message exceeds {MAX_CHAT_MESSAGE_BYTES} byte limit"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_chat_message_bounds() {
        assert!(validate_chat_payload("hello").is_ok());
        assert!(validate_chat_payload("   ").is_err());
        let oversized = "a".repeat(MAX_CHAT_MESSAGE_BYTES + 1);
        assert!(validate_chat_payload(&oversized).is_err());
    }
}
