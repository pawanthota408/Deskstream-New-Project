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

fn log_line(msg: &str) {
    use std::io::Write;
    let base = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("Deskstream").join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("native-signaling.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 512 * 1024 {
            let rotated = dir.join("native-signaling.1.log");
            let _ = std::fs::remove_file(&rotated);
            let _ = std::fs::rename(&path, &rotated);
        }
    }
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(f, "[{secs}] {msg}");
    }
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
    /// Peer ended the session or dropped off the server.
    SessionEnded {
        reason: String,
    },
    ServerError {
        code: String,
        message: String,
    },
    SessionPending {
        target_id: String,
    },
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
    EndSession { session_id: String },
    AcceptSession { session_id: String },
    RejectSession { session_id: String },
    SendOffer { session_id: String, sdp: String },
    SendAnswer { session_id: String, sdp: String },
    SendIce {
        session_id: String,
        candidate: serde_json::Value,
    },
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const REGISTER_TIMEOUT: Duration = Duration::from_secs(10);

pub fn spawn_signaling_worker(
    device_id: String,
    device_name: String,
) -> (tokio_mpsc::UnboundedSender<SignalCmd>, Receiver<SignalEvent>) {
    let (ev_tx, ev_rx): (Sender<SignalEvent>, Receiver<SignalEvent>) = std::sync::mpsc::channel();
    let (cmd_tx, mut cmd_rx) = tokio_mpsc::unbounded_channel::<SignalCmd>();
    let ev_tx_panic = ev_tx.clone();
    std::thread::Builder::new()
        .name("ds-native-signal".into())
        .spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _ = rustls::crypto::ring::default_provider().install_default();
                let rt = match tokio::runtime::Builder::new_multi_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        log_line(&format!("runtime error: {e}"));
                        let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Offline(format!(
                            "runtime error: {e}"
                        ))));
                        return;
                    }
                };
                log_line(&format!(
                    "worker start: device_id={device_id} url={SIGNALING_URL} version={}",
                    env!("CARGO_PKG_VERSION")
                ));
                rt.block_on(async move {
                    let mut backoff_secs: u64 = 3;
                    loop {
                        let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Connecting));
                        log_line("connecting...");
                        let end_reason: String =
                            match tokio::time::timeout(CONNECT_TIMEOUT, connect_async(SIGNALING_URL))
                                .await
                            {
                                Err(_) => format!(
                                    "Cannot reach signaling server (no response in {}s). Check internet/firewall.",
                                    CONNECT_TIMEOUT.as_secs()
                                ),
                                Ok(Err(e)) => format!("Cannot connect to signaling server: {e}"),
                                Ok(Ok((ws, _))) => {
                                    log_line("websocket connected; registering");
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
                                    let mut registered = false;
                                    let reg_deadline = tokio::time::sleep(REGISTER_TIMEOUT);
                                    tokio::pin!(reg_deadline);
                                    let mut reason = String::from("Disconnected from signaling server");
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
                                                    SignalCmd::EndSession { session_id } => {
                                                        serde_json::json!({
                                                            "type": "session.end",
                                                            "sessionId": session_id,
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
                                                            "type": "signal.offer",
                                                            "sessionId": session_id,
                                                            "sdp": sdp,
                                                        })
                                                    }
                                                    SignalCmd::SendAnswer { session_id, sdp } => {
                                                        serde_json::json!({
                                                            "type": "signal.answer",
                                                            "sessionId": session_id,
                                                            "sdp": sdp,
                                                        })
                                                    }
                                                    SignalCmd::SendIce { session_id, candidate } => {
                                                        serde_json::json!({
                                                            "type": "signal.ice",
                                                            "sessionId": session_id,
                                                            "candidate": candidate,
                                                        })
                                                    }
                                                };
                                                let _ = write.send(Message::Text(payload.to_string())).await;
                                            }
                                            _ = &mut reg_deadline, if !registered => {
                                                reason = format!(
                                                    "Server did not confirm registration within {}s",
                                                    REGISTER_TIMEOUT.as_secs()
                                                );
                                                break;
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
                                                                    registered = true;
                                                                    backoff_secs = 3;
                                                                    log_line("registered: Online");
                                                                    let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Online));
                                                                }
                                                                Some("error") => {
                                                                    let code = v.get("code").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                                    let message = v.get("message").or_else(|| v.get("code")).and_then(|x| x.as_str()).unwrap_or("Signaling error").to_string();
                                                                    log_line(&format!("server error: code={code} message={message} registered={registered}"));
                                                                    let _ = ev_tx.send(SignalEvent::ServerError { code, message: message.clone() });
                                                                    if !registered {
                                                                        reason = format!("Registration rejected: {message}");
                                                                        break;
                                                                    }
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
                                                                Some("session.ended") => {
                                                                    let reason = v.get("reason").and_then(|x| x.as_str()).unwrap_or("The remote device ended the session.").to_string();
                                                                    let _ = ev_tx.send(SignalEvent::SessionEnded { reason });
                                                                }
                                                                Some("session.rejected") => {
                                                                    let _ = ev_tx.send(SignalEvent::SessionRejected);
                                                                }
                                                                Some("signal.offer") => {
                                                                    let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                                    let sdp = v.get("sdp").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                                    let _ = ev_tx.send(SignalEvent::WebRtcOffer { session_id: sid, sdp });
                                                                }
                                                                Some("signal.answer") => {
                                                                    let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                                    let sdp = v.get("sdp").and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                                    let _ = ev_tx.send(SignalEvent::WebRtcAnswer { session_id: sid, sdp });
                                                                }
                                                                Some("signal.ice") => {
                                                                    let sid = v.get("sessionId").or_else(|| v.get("session_id")).and_then(|x| x.as_str()).unwrap_or("").to_string();
                                                                    let cand = v.get("candidate").cloned().unwrap_or(serde_json::Value::Null);
                                                                    let _ = ev_tx.send(SignalEvent::WebRtcIce { session_id: sid, candidate: cand });
                                                                }
                                                                _ => {}
                                                            }
                                                        }
                                                    }
                                                    Some(Ok(Message::Close(frame))) => {
                                                        reason = match frame {
                                                            Some(f) => format!("Closed by server ({}): {}", u16::from(f.code), f.reason),
                                                            None => "Closed by server".to_string(),
                                                        };
                                                        break;
                                                    }
                                                    Some(Err(e)) => {
                                                        reason = format!("Connection error: {e}");
                                                        break;
                                                    }
                                                    None => {
                                                        reason = "Connection closed".to_string();
                                                        break;
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                    }
                                    if !registered {
                                        backoff_secs = (backoff_secs * 2).min(30);
                                    }
                                    reason
                                }
                            };
                        log_line(&format!("offline: {end_reason}; retry in {backoff_secs}s"));
                        let _ = ev_tx.send(SignalEvent::Status(SignalStatus::Offline(end_reason)));
                        tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                    }
                });
            }));
            if result.is_err() {
                log_line("PANIC in signaling thread");
                let _ = ev_tx_panic.send(SignalEvent::Status(SignalStatus::Offline(
                    "Signaling thread crashed (see native-signaling.log)".into(),
                )));
            }
        })
        .ok();
    (cmd_tx, ev_rx)
}
