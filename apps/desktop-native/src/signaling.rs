use futures_util::{SinkExt, StreamExt};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;
use tokio_tungstenite::{connect_async, tungstenite::Message};

pub const SIGNALING_URL: &str = "wss://signal.friendssoftwaresolutions.in/ws";

#[derive(Debug, Clone)]
pub enum SignalStatus {
    Connecting,
    Online,
    Offline(String),
}

pub fn spawn_signaling_status_worker(device_id: String, device_name: String) -> Receiver<SignalStatus> {
    let (tx, rx): (Sender<SignalStatus>, Receiver<SignalStatus>) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("ds-native-signal".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    let _ = tx.send(SignalStatus::Offline(format!("runtime error: {e}")));
                    return;
                }
            };
            rt.block_on(async move {
                loop {
                    let _ = tx.send(SignalStatus::Connecting);
                    match connect_async(SIGNALING_URL).await {
                        Ok((ws, _)) => {
                            let (mut write, mut read) = ws.split();
                            let reg = serde_json::json!({
                                "type": "register",
                                "deviceId": device_id,
                                "deviceName": device_name,
                                "platform": "windows-native",
                            })
                            .to_string();
                            let _ = write.send(Message::Text(reg)).await;
                            let _ = tx.send(SignalStatus::Online);
                            while let Some(msg) = read.next().await {
                                match msg {
                                    Ok(Message::Ping(p)) => {
                                        let _ = write.send(Message::Pong(p)).await;
                                    }
                                    Ok(Message::Close(_)) | Err(_) => break,
                                    _ => {}
                                }
                            }
                            let _ = tx.send(SignalStatus::Offline("Disconnected".into()));
                        }
                        Err(e) => {
                            let _ = tx.send(SignalStatus::Offline(format!("{e}")));
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            });
        })
        .ok();
    rx
}
