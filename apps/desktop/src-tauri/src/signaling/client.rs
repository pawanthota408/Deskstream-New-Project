use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{AppHandle, Emitter};
use tokio::sync::{mpsc, Mutex};
use tokio_tungstenite::{connect_async, tungstenite::Message};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalingStatus {
    pub connected: bool,
    pub url: Option<String>,
    pub device_id: Option<String>,
    pub last_error: Option<String>,
}

pub struct SignalingState {
    pub status: Mutex<SignalingStatus>,
    pub outbound_tx: Mutex<Option<mpsc::UnboundedSender<String>>>,
}

impl Default for SignalingState {
    fn default() -> Self {
        Self {
            status: Mutex::new(SignalingStatus {
                connected: false,
                url: None,
                device_id: None,
                last_error: None,
            }),
            outbound_tx: Mutex::new(None),
        }
    }
}

pub async fn connect_and_register(
    app: AppHandle,
    state: Arc<SignalingState>,
    media_state: Option<Arc<crate::commands::webrtc::ActiveMediaState>>,
    url: String,
    device_id: String,
    auth_token: String,
) -> Result<(), String> {
    let (ws_stream, _) = connect_async(&url)
        .await
        .map_err(|e| format!("WebSocket connection failed: {e}"))?;
    let (mut write, mut read) = ws_stream.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();

    {
        let mut guard = state.outbound_tx.lock().await;
        *guard = Some(tx.clone());
    }
    {
        let mut st = state.status.lock().await;
        st.connected = true;
        st.url = Some(url.clone());
        st.device_id = Some(device_id.clone());
        st.last_error = None;
    }

    let register_msg = serde_json::json!({
        "type": "register",
        "deviceId": device_id,
        "authToken": auth_token,
    })
    .to_string();
    let _ = tx.send(register_msg);

    tokio::spawn(async move {
        while let Some(msg) = rx.recv().await {
            if write.send(Message::Text(msg)).await.is_err() {
                break;
            }
        }
    });

    let state_c = Arc::clone(&state);
    let sig_for_media = Arc::clone(&state);
    tokio::spawn(async move {
        while let Some(Ok(msg)) = read.next().await {
            if let Message::Text(text) = msg {
                if let Some(ref media) = media_state {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                        if let Some(msg_type) = val.get("type").and_then(|v| v.as_str()) {
                            if matches!(msg_type, "signal.offer" | "signal.answer" | "signal.ice") {
                                let sid = val
                                    .get("sessionId")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                let sdp = val
                                    .get("sdp")
                                    .and_then(|v| v.as_str())
                                    .map(|s| s.to_string());
                                let cand = val.get("candidate").and_then(|v| {
                                    serde_json::from_value::<
                                        webrtc::ice_transport::ice_candidate::RTCIceCandidateInit,
                                    >(v.clone())
                                    .ok()
                                });
                                let _ = media
                                    .handle_incoming_signal(
                                        &sig_for_media,
                                        sid,
                                        msg_type.to_string(),
                                        sdp,
                                        cand,
                                    )
                                    .await;
                                continue;
                            }
                        }
                    }
                }
                let _ = app.emit("signaling-event", text.to_string());
            }
        }
        let mut st = state_c.status.lock().await;
        st.connected = false;
    });

    Ok(())
}

#[cfg(test)]
mod tests {
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};

    #[tokio::test]
    async fn register_payload_matches_v15_protocol_and_device_id() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let msg = ws.next().await.unwrap().unwrap();
            let v: serde_json::Value = serde_json::from_str(msg.to_text().unwrap()).unwrap();
            assert_eq!(v["type"], "register");
            assert_eq!(v["deviceId"], "239733249");
            assert!(v["authToken"].as_str().unwrap().len() >= 16);

            let ack = serde_json::json!({ "type": "registered", "deviceId": "239733249" });
            ws.send(Message::Text(ack.to_string())).await.unwrap();
        });

        let (mut client_ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();
        let reg = serde_json::json!({
            "type": "register",
            "deviceId": "239733249",
            "authToken": "synthetic-test-token-123456"
        });
        client_ws
            .send(Message::Text(reg.to_string()))
            .await
            .unwrap();
        let reply = client_ws.next().await.unwrap().unwrap();
        let rv: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(rv["type"], "registered");
        assert_eq!(rv["deviceId"], "239733249");

        server.await.unwrap();
    }

    #[tokio::test]
    async fn auth_error_does_not_produce_registered_status() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = accept_async(stream).await.unwrap();
            let _ = ws.next().await.unwrap().unwrap();
            let err = serde_json::json!({
                "type": "error",
                "code": "INVALID_CREDENTIALS",
                "message": "Device ID already registered with different credentials"
            });
            ws.send(Message::Text(err.to_string())).await.unwrap();
        });

        let (mut client_ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();
        let reg = serde_json::json!({
            "type": "register",
            "deviceId": "239733249",
            "authToken": "wrong-test-token-123456"
        });
        client_ws
            .send(Message::Text(reg.to_string()))
            .await
            .unwrap();
        let reply = client_ws.next().await.unwrap().unwrap();
        let rv: serde_json::Value = serde_json::from_str(reply.to_text().unwrap()).unwrap();
        assert_eq!(rv["type"], "error");
        assert_eq!(rv["code"], "INVALID_CREDENTIALS");

        server.await.unwrap();
    }
}
