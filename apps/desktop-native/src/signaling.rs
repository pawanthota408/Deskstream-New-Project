use futures_util::{SinkExt, StreamExt};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;
use tokio::sync::mpsc as tokio_mpsc;
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub const SIGNALING_URL: &str = "wss://signal.friendssoftwaresolutions.in/ws";

fn load_or_create_auth_token() -> String {
    let base = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("Deskstream");
    let path = dir.join("native_auth_token.txt");
    if let Ok(tok) = std::fs::read_to_string(&path) {
        let t = tok.trim();
        if t.len() >= 16 && t.len() <= 256 {
            return t.to_string();
        }
    }
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id() as u128;
    let tok = format!("ds-native-{nanos:032x}-{pid:08x}");
    let _ = std::fs::create_dir_all(&dir);
    let _ = std::fs::write(&path, &tok);
    tok
}

#[derive(Debug, Clone)]
pub enum SignalStatus {
    Connecting,
    Online,
    Offline(String),
}

#[derive(Debug, Clone)]
pub enum SignalEvent {
    Status(SignalStatus),
    IncomingSession {
        session_id: String,
        caller_id: String,
    },
    SessionAccepted {
        session_id: String,
    },
    SessionRejected,
    /// Server-side error. `code` is e.g. TARGET_OFFLINE, INVALID_CREDENTIALS, RATE_LIMITED.
    ServerError {
        code: String,
        message: String,
    },
    /// Server accepted our session.request and notified the target.
    SessionPending {
        target_id: String,
    },
    /// Reply to presence.lookup.
    PresenceStatus {
        target_id: String,
        online: bool,
    },
    WebRtcOffer {
        session_id: String,
        sdp: String,
    },
    WebRtcAnswer {
        session_id: String,
        sdp: String,
    },
    WebRtcIce {
        session_id: String,
        candidate: serde_json::Value,
    },
}

#[derive(Debug, Clone)]
pub enum SignalCmd {
    RequestSession { target_id: String },
    LookupPresence { target_id: String },
    AcceptSession { session_id: String },
    RejectSession { session_id: String },
    SendOffer { session_id: String, sdp: String },
    SendAnswer { session_id: String, sdp: String },
    SendIce {
        session_id: String,
        candidate: serde_json::Value,
    },
}

pub fn spawn_signaling_worker(
    device_id: String,
    device_name: String,
) -> (tokio_mpsc::UnboundedSender<SignalCmd>, Receiver<SignalEvent>) {
    let (ev_tx, ev_rx): (Sender<SignalEvent>, Receiver<SignalEvent>) = std::sync::mpsc::channel();
    let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<SignalCmd>();
    std::thread::Builder::new()
        .name("ds-native-signal".into())
        .spawn(move || {
            let _ = rustls::crypto::ring::default_provider().install_default();
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Offline(format!(
                        "runtime error: {e}"
                    ))));
                    return;
                }
            };
            rt.block_on(async move {
                loop {
                    let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Connecting));
                    match connect_async(SIGNALING_URL).await {
                        Ok((ws, _)) => {
                            let (mut write, mut read) = ws.split();
                            let auth_token = load_or_create_auth_token();
                            let reg = serde_json::json!({
                                "type": "register",
                                "deviceId": device_id,
                                "authToken": auth_token,
                                "deviceName": device_name,
                                "platform": "windows-native",
                            })
                            .to_string();
                            let _ = write.send(Message::Text(reg)).await;
                            loop {
                                tokio::select! {
                                    Some(cmd) = cmd_rx.recv() => {
                                        let payload = match cmd {
                                            SignalCmd::RequestSession { target_id } => {
                                                serde_json::json!({
                                                    "type": "session.request",
                                                    "targetId": target_id,
                                                })
                                            }
                                            SignalCmd::LookupPresence { target_id } => {
                                                serde_json::json!({
                                                    "type": "presence.lookup",
                                                    "targetId": target_id,
                                                })
                                            }
                                            SignalCmd::AcceptSession { session_id } => {
                                                serde_json::json!({
                                                    "type": "session.accept",
                                                    "sessionId": session_id,
                                                })
                                            }
                                            SignalCmd::RejectSession { session_id } => {
                                                serde_json::json!({
                                                    "type": "session.reject",
                                                    "sessionId": session_id,
                                                })
                                            }
                                            SignalCmd::SendOffer { session_id, sdp } => {
                                                serde_json::json!({
                                                    "type": "webrtc.offer",
                                                    "sessionId": session_id,
                                                    "sdp": sdp,
                                                })
                                            }
                                            SignalCmd::SendAnswer { session_id, sdp } => {
                                                serde_json::json!({
                                                    "type": "webrtc.answer",
                                                    "sessionId": session_id,
                                                    "sdp": sdp,
                                                })
                                            }
                                            SignalCmd::SendIce { session_id, candidate } => {
                                                serde_json::json!({
                                                    "type": "webrtc.ice",
                                                    "sessionId": session_id,
                                                    "candidate": candidate,
                                                })
                                            }
                                        };
                                        let _ = write.send(Message::Text(payload.to_string())).await;
                                    }
                                    msg = read.next() => {
                                        match msg {
                                            Some(Ok(Message::Ping(p))) => {
                                                let _ = write.send(Message::Pong(p)).await;
                                            }
                                            Some(Ok(Message::Text(txt))) => {
                                                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                                                    match v.get("type").and_then(|t| t.as_str()) {
                                                        Some("registered") => {
                                                            let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Online));
                                                        }
                                                        Some("error") => {
                                                            let code = v.get("code").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let message = v.get("message").or_else(|| v.get("code")).and_then(|x| x.as_str()).unwrap_or("Signaling error").to_string();
                                                            let _ = ev_tx.send(SignalEvent::ServerError { code, message });
                                                        }
                                                        Some("session.pending") => {
                                                            let target_id = v.get("targetId").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let _ = ev_tx.send(SignalEvent::SessionPending { target_id });
                                                        }
                                                        Some("presence.status") => {
                                                            let target_id = v.get("targetId").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let online = v.get("online").and_then(|x| x.as_bool()).unwrap_or(false);
                                                            let _ = ev_tx.send(SignalEvent::PresenceStatus { target_id, online });
                                                        }
                                                        Some("session.incoming") => {
                                                            let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let caller = v.get("callerId").or_else(|| v.get("from")).and_then(|x| x.as_str()).unwrap_or("Remote").to_string();
                                                            let _ = ev_tx.send(SignalEvent::IncomingSession { session_id: sid, caller_id: caller });
                                                        }
                                                        Some("session.accepted") => {
                                                            let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let _ = ev_tx.send(SignalEvent::SessionAccepted { session_id: sid });
                                                        }
                                                        Some("session.rejected") => {
                                                            let _ = ev_tx.send(SignalEvent::SessionRejected);
                                                        }
                                                        Some("webrtc.offer") => {
                                                            let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let sdp = v.get("sdp").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let _ = ev_tx.send(SignalEvent::WebRtcOffer { session_id: sid, sdp });
                                                        }
                                                        Some("webrtc.answer") => {
                                                            let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let sdp = v.get("sdp").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let _ = ev_tx.send(SignalEvent::WebRtcAnswer { session_id: sid, sdp });
                                                        }
                                                        Some("webrtc.ice") => {
                                                            let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                            let cand = v.get("candidate").cloned().unwrap_or(serde_json::Value::Null);
                                                            let _ = ev_tx.send(SignalEvent::WebRtcIce { session_id: sid, candidate: cand });
                                                        }
                                                        _ => {}
                                                    }
                                                }
                                            }
                                            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Offline(
                                "Disconnected".into(),
                            )));
                        }
                        Err(e) => {
                            let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Offline(format!(
                                "{e}"
                            ))));
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            });
        })
        .ok();
    (cmd_tx, ev_rx)
}
