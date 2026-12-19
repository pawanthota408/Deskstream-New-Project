use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_CHAT_HISTORY: usize = 500;
pub const MAX_CHAT_TEXT_BYTES: usize = 4096;

static NEXT_MSG_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryStatus {
    Sending,
    Sent,
    Delivered,
    Failed,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: String,
    pub sender_id: String,
    pub text: String,
    pub timestamp_ms: u64,
    pub status: DeliveryStatus,
    pub direction: MessageDirection,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChatWirePacket {
    Message {
        id: String,
        sender_id: String,
        text: String,
        timestamp_ms: u64,
    },
    Ack {
        message_id: String,
    },
}

pub struct ChatStore {
    messages: Arc<Mutex<VecDeque<ChatMessage>>>,
}

impl ChatStore {
    pub fn new() -> Self {
        Self {
            messages: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_CHAT_HISTORY))),
        }
    }

    pub fn create_outgoing(
        &self,
        sender_id: &str,
        text: &str,
        authorized: bool,
    ) -> Result<ChatMessage, String> {
        if !authorized {
            return Err("Session is not authorized for chat".to_string());
        }
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Err("Chat message cannot be empty".to_string());
        }
        if trimmed.len() > MAX_CHAT_TEXT_BYTES {
            return Err(format!(
                "Chat message exceeds {} bytes",
                MAX_CHAT_TEXT_BYTES
            ));
        }

        let seq = NEXT_MSG_SEQ.fetch_add(1, Ordering::Relaxed);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;

        let msg = ChatMessage {
            id: format!("msg-{}-{}", now_ms, seq),
            sender_id: sender_id.to_string(),
            text: trimmed.to_string(),
            timestamp_ms: now_ms,
            status: DeliveryStatus::Sending,
            direction: MessageDirection::Outgoing,
        };

        self.push_bounded(msg.clone());
        Ok(msg)
    }

    pub fn record_incoming(&self, id: String, sender_id: String, text: String, timestamp_ms: u64) {
        if text.is_empty() || text.len() > MAX_CHAT_TEXT_BYTES {
            return;
        }
        let msg = ChatMessage {
            id,
            sender_id,
            text,
            timestamp_ms,
            status: DeliveryStatus::Delivered,
            direction: MessageDirection::Incoming,
        };
        self.push_bounded(msg);
    }

    pub fn mark_status(&self, message_id: &str, status: DeliveryStatus) {
        if let Ok(mut q) = self.messages.lock() {
            if let Some(m) = q.iter_mut().find(|m| m.id == message_id) {
                m.status = status;
            }
        }
    }

    pub fn list(&self) -> Vec<ChatMessage> {
        self.messages
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut q) = self.messages.lock() {
            q.clear();
        }
    }

    fn push_bounded(&self, msg: ChatMessage) {
        if let Ok(mut q) = self.messages.lock() {
            if q.iter().any(|m| m.id == msg.id) {
                return;
            }
            if q.len() >= MAX_CHAT_HISTORY {
                q.pop_front();
            }
            q.push_back(msg);
        }
    }
}

impl Default for ChatStore {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_store_enforces_auth_bounds_and_delivery_status() {
        let store = ChatStore::new();
        assert!(store.create_outgoing("DEV-1", "hi", false).is_err());
        assert!(store.create_outgoing("DEV-1", "   ", true).is_err());

        let msg = store
            .create_outgoing("DEV-1", "hello peer", true)
            .expect("created");
        assert_eq!(msg.status, DeliveryStatus::Sending);

        store.mark_status(&msg.id, DeliveryStatus::Delivered);
        let list = store.list();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, DeliveryStatus::Delivered);
    }

    #[test]
    fn two_peer_bidirectional_chat_and_dedup() {
        let host_chat = ChatStore::new();
        let viewer_chat = ChatStore::new();

        // Unauthorized send is rejected
        assert!(host_chat
            .create_outgoing("HOST-1", "blocked", false)
            .is_err());

        // Host -> Viewer
        let out_msg = host_chat
            .create_outgoing("HOST-1", "hello viewer", true)
            .expect("host outgoing");
        assert_eq!(out_msg.status, DeliveryStatus::Sending);
        viewer_chat.record_incoming(
            out_msg.id.clone(),
            out_msg.sender_id.clone(),
            out_msg.text.clone(),
            out_msg.timestamp_ms,
        );
        host_chat.mark_status(&out_msg.id, DeliveryStatus::Delivered);
        assert_eq!(viewer_chat.list().len(), 1);
        assert_eq!(host_chat.list()[0].status, DeliveryStatus::Delivered);

        // Session end clears both stores
        host_chat.clear();
        viewer_chat.clear();
        assert!(host_chat.list().is_empty());
        assert!(viewer_chat.list().is_empty());
    }

    #[tokio::test]
    async fn two_peer_real_datachannel_chat_and_ack() {
        use std::sync::Arc;
        use tokio::sync::{Mutex, Notify};
        use webrtc::api::APIBuilder;
        use webrtc::data_channel::data_channel_message::DataChannelMessage;
        use webrtc::ice_transport::ice_server::RTCIceServer;
        use webrtc::peer_connection::configuration::RTCConfiguration;
        use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

        let api = APIBuilder::new().build();
        let cfg = RTCConfiguration {
            ice_servers: vec![RTCIceServer {
                urls: vec!["stun:stun.l.google.com:19302".to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let host_pc = Arc::new(api.new_peer_connection(cfg.clone()).await.unwrap());
        let viewer_pc = Arc::new(api.new_peer_connection(cfg).await.unwrap());

        let host_chat = Arc::new(ChatStore::new());
        let viewer_chat = Arc::new(ChatStore::new());
        let dc_open = Arc::new(Notify::new());
        let ack_received = Arc::new(Notify::new());

        let host_dc = host_pc.create_data_channel("chat", None).await.unwrap();
        let dc_open_c = Arc::clone(&dc_open);
        host_dc.on_open(Box::new(move || {
            dc_open_c.notify_one();
            Box::pin(async {})
        }));

        let host_rx_done = Arc::new(tokio::sync::Notify::new());
        let host_rx_done_c = Arc::clone(&host_rx_done);
        let host_dc_ack = Arc::clone(&host_dc);
        let host_chat_c = Arc::clone(&host_chat);
        let ack_received_c = Arc::clone(&ack_received);
        host_dc.on_message(Box::new(move |msg: DataChannelMessage| {
            let hc = Arc::clone(&host_chat_c);
            let notify = Arc::clone(&ack_received_c);
            let host_rx_done_c = Arc::clone(&host_rx_done_c);
            let host_dc_ack = Arc::clone(&host_dc_ack);
            Box::pin(async move {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&msg.data) {
                    if val.get("type").and_then(|v| v.as_str()) == Some("chat.ack") {
                        if let Some(id) = val.get("id").and_then(|v| v.as_str()) {
                            hc.mark_status(id, DeliveryStatus::Delivered);
                            notify.notify_one();
                        }
                    } else if val.get("type").and_then(|v| v.as_str()) == Some("chat.msg") {
                        if let (Some(id), Some(sender), Some(text)) = (
                            val.get("id").and_then(|v| v.as_str()),
                            val.get("sender").and_then(|v| v.as_str()),
                            val.get("text").and_then(|v| v.as_str()),
                        ) {
                            hc.record_incoming(
                                id.to_string(),
                                sender.to_string(),
                                text.to_string(),
                                1000,
                            );
                            let ack = serde_json::json!({"type": "chat.ack", "id": id});
                            let _ = host_dc_ack.send_text(ack.to_string()).await;
                            let incoming_count = hc
                                .list()
                                .iter()
                                .filter(|m| m.direction == MessageDirection::Incoming)
                                .count();
                            if incoming_count >= 100 {
                                host_rx_done_c.notify_one();
                            }
                        }
                    }
                }
            })
        }));

        let viewer_acks_done = Arc::new(tokio::sync::Notify::new());
        let viewer_acks_done_c = Arc::clone(&viewer_acks_done);
        let viewer_dc_slot: Arc<Mutex<Option<Arc<webrtc::data_channel::RTCDataChannel>>>> =
            Arc::new(Mutex::new(None));
        let viewer_dc_slot_c = Arc::clone(&viewer_dc_slot);
        let viewer_chat_c = Arc::clone(&viewer_chat);
        viewer_pc.on_data_channel(Box::new(move |dc| {
            let slot = Arc::clone(&viewer_dc_slot_c);
            let vc = Arc::clone(&viewer_chat_c);
            let v_acks_done = Arc::clone(&viewer_acks_done_c);
            Box::pin(async move {
                let dc_ack = Arc::clone(&dc);
                dc.on_message(Box::new(move |msg: DataChannelMessage| {
                    let vc2 = Arc::clone(&vc);
                    let dc_ack2 = Arc::clone(&dc_ack);
                    let v_acks_done2 = Arc::clone(&v_acks_done);
                    Box::pin(async move {
                        if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&msg.data) {
                            if val.get("type").and_then(|v| v.as_str()) == Some("chat.msg") {
                                let id = val["id"].as_str().unwrap().to_string();
                                let sender = val["sender"].as_str().unwrap().to_string();
                                let text = val["text"].as_str().unwrap().to_string();
                                vc2.record_incoming(id.clone(), sender, text, 1000);
                                let ack = serde_json::json!({"type": "chat.ack", "id": id});
                                let _ = dc_ack2.send_text(ack.to_string()).await;
                            } else if val.get("type").and_then(|v| v.as_str()) == Some("chat.ack") {
                                if let Some(id) = val.get("id").and_then(|v| v.as_str()) {
                                    vc2.mark_status(id, DeliveryStatus::Delivered);
                                    let acked_count = vc2
                                        .list()
                                        .iter()
                                        .filter(|m| {
                                            m.direction == MessageDirection::Outgoing
                                                && m.status == DeliveryStatus::Delivered
                                        })
                                        .count();
                                    if acked_count >= 100 {
                                        v_acks_done2.notify_one();
                                    }
                                }
                            }
                        }
                    })
                }));
                *slot.lock().await = Some(dc);
            })
        }));

        let host_pc_c = Arc::clone(&host_pc);
        let viewer_pc_c = Arc::clone(&viewer_pc);
        host_pc.on_ice_candidate(Box::new(move |c| {
            let vpc = Arc::clone(&viewer_pc_c);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = vpc.add_ice_candidate(init).await;
                    }
                }
            })
        }));
        viewer_pc.on_ice_candidate(Box::new(move |c| {
            let hpc = Arc::clone(&host_pc_c);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = hpc.add_ice_candidate(init).await;
                    }
                }
            })
        }));

        let offer = host_pc.create_offer(None).await.unwrap();
        host_pc.set_local_description(offer.clone()).await.unwrap();
        viewer_pc.set_remote_description(offer).await.unwrap();
        let answer = viewer_pc.create_answer(None).await.unwrap();
        viewer_pc
            .set_local_description(answer.clone())
            .await
            .unwrap();
        host_pc.set_remote_description(answer).await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), dc_open.notified())
            .await
            .expect("DataChannel did not open");

        let out = host_chat
            .create_outgoing("Host-PC".into(), "Hello viewer!".into(), true)
            .unwrap();
        let payload = serde_json::json!({
            "type": "chat.msg",
            "id": out.id,
            "sender": out.sender_id,
            "text": out.text,
        });
        host_dc.send_text(payload.to_string()).await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), ack_received.notified())
            .await
            .expect("chat.ack not received");

        assert_eq!(viewer_chat.list().len(), 1);
        assert_eq!(viewer_chat.list()[0].sender_id, "Host-PC");
        assert_eq!(viewer_chat.list()[0].text, "Hello viewer!");
        assert_eq!(viewer_chat.list()[0].direction, MessageDirection::Incoming);
        assert_eq!(host_chat.list()[0].status, DeliveryStatus::Delivered);
        assert_eq!(host_chat.list()[0].direction, MessageDirection::Outgoing);

        // Send 100 consecutive viewer-to-host messages (including repeated identical content)
        let mut sent_ids = std::collections::HashSet::new();
        for _ in 0..100u32 {
            let v_out = viewer_chat
                .create_outgoing("Viewer-PC", "ping", true)
                .unwrap();
            sent_ids.insert(v_out.id.clone());
            let v_payload = serde_json::json!({
                "type": "chat.msg",
                "id": v_out.id,
                "sender": v_out.sender_id,
                "text": v_out.text,
            });
            let slot_guard = viewer_dc_slot.lock().await;
            slot_guard
                .as_ref()
                .unwrap()
                .send_text(v_payload.to_string())
                .await
                .unwrap();
        }
        tokio::time::timeout(std::time::Duration::from_secs(5), host_rx_done.notified())
            .await
            .expect("Host did not receive all 100 viewer-to-host messages");

        let host_incoming: Vec<_> = host_chat
            .list()
            .into_iter()
            .filter(|m| m.direction == MessageDirection::Incoming)
            .collect();
        assert_eq!(
            host_incoming.len(),
            100,
            "Host must receive exactly 100 viewer messages"
        );
        let received_ids: std::collections::HashSet<_> =
            host_incoming.iter().map(|m| m.id.clone()).collect();
        assert_eq!(
            received_ids, sent_ids,
            "All 100 message IDs must match with no duplicates"
        );
        assert!(host_incoming.iter().all(|m| m.text == "ping"));

        tokio::time::timeout(
            std::time::Duration::from_secs(5),
            viewer_acks_done.notified(),
        )
        .await
        .expect("Viewer did not receive all 100 chat.ack responses");
        let viewer_delivered = viewer_chat
            .list()
            .into_iter()
            .filter(|m| {
                m.direction == MessageDirection::Outgoing && m.status == DeliveryStatus::Delivered
            })
            .count();
        assert_eq!(
            viewer_delivered, 100,
            "All 100 viewer messages must be ACKed"
        );

        let _ = host_pc.close().await;
        let _ = viewer_pc.close().await;
    }

    #[test]
    fn bidirectional_100_messages_identical_text_and_dedup() {
        let store = ChatStore::new();
        for i in 0..100 {
            let msg = store
                .create_outgoing("111222333", &format!("v2h-{i}"), true)
                .unwrap();
            assert!(!msg.id.is_empty());
        }
        for i in 0..100 {
            store.record_incoming(
                format!("remote-msg-{i}"),
                "444555666".to_string(),
                format!("h2v-{i}"),
                1000 + i as u64,
            );
        }
        let all = store.list();
        assert_eq!(all.len(), 200);

        // 10 identical-text messages with distinct IDs remain separate
        let ident_store = ChatStore::new();
        for i in 0..10 {
            ident_store.record_incoming(
                format!("ident-{i}"),
                "444555666".to_string(),
                "hi".to_string(),
                2000 + i as u64,
            );
        }
        assert_eq!(ident_store.list().len(), 10);

        // Duplicate message ID replay is deduplicated
        ident_store.record_incoming(
            "ident-0".to_string(),
            "444555666".to_string(),
            "hi".to_string(),
            2000,
        );
        assert_eq!(ident_store.list().len(), 10);

        // Session isolation: clear resets history
        ident_store.clear();
        assert_eq!(ident_store.list().len(), 0);
    }

    #[test]
    fn two_windows_non_destructive_chat_snapshot() {
        let store = ChatStore::new();
        for i in 0..5 {
            store.record_incoming(
                format!("snap-{i}"),
                "444555666".to_string(),
                format!("msg-{i}"),
                3000 + i as u64,
            );
        }
        let remote_session_snap = store.list();
        let remote_chat_snap = store.list();
        assert_eq!(remote_session_snap.len(), 5);
        assert_eq!(remote_chat_snap.len(), 5);
        assert_eq!(remote_session_snap[4].id, remote_chat_snap[4].id);
    }
}
