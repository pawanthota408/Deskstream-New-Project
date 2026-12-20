use crate::commands::webrtc::ActiveMediaState;
use crate::platform::capture::{
    default_quality_profiles, enumerate_monitors, MonitorInfo, QualityProfile,
};
use crate::platform::frame_store::LatestFrameStore;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::ipc::Response;
use tauri::State;

#[tauri::command]
pub fn list_monitors_cmd() -> Vec<MonitorInfo> {
    enumerate_monitors()
}

#[tauri::command]
pub fn get_quality_profiles_cmd() -> Vec<QualityProfile> {
    default_quality_profiles()
}

#[tauri::command]
pub fn get_latest_remote_frame_cmd(
    last_seq: u64,
    state: State<'_, Arc<LatestFrameStore>>,
    media: State<'_, Arc<ActiveMediaState>>,
) -> Response {
    use crate::core::video_diag::{add_us, vd};
    let d = vd();
    d.ipc_polls.fetch_add(1, Ordering::Relaxed);
    let t = std::time::Instant::now();
    match state.take_if_newer(last_seq) {
        Some(bytes) => {
            add_us(&d.ipc_take_us, t);
            d.ipc_hits.fetch_add(1, Ordering::Relaxed);
            media.counters.rendered.fetch_add(1, Ordering::Relaxed);
            Response::new(bytes)
        }
        None => Response::new(Vec::new()),
    }
}

static FRAME_WS_PORT: tokio::sync::OnceCell<u16> = tokio::sync::OnceCell::const_new();

/// Starts a loopback-only binary WebSocket server that streams decoded frames directly
/// to WebView2, bypassing Tauri v2's ~1200ms per-frame IPC serialization bottleneck.
#[tauri::command]
pub async fn get_frame_ws_port_cmd(
    state: State<'_, Arc<LatestFrameStore>>,
    media: State<'_, Arc<ActiveMediaState>>,
) -> Result<u16, String> {
    let store = Arc::clone(&*state);
    let media_arc = Arc::clone(&*media);
    let port = FRAME_WS_PORT
        .get_or_try_init(|| async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("frame ws bind failed: {e}"))?;
            let port = listener
                .local_addr()
                .map_err(|e| format!("frame ws local_addr failed: {e}"))?
                .port();
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let _ = stream.set_nodelay(true);
                    let store_c = Arc::clone(&store);
                    let media_c = Arc::clone(&media_arc);
                    tokio::spawn(async move {
                        let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                            return;
                        };
                        use futures_util::SinkExt;
                        use tokio_tungstenite::tungstenite::Message;
                        let mut last_seq = 0u64;
                        let mut interval =
                            tokio::time::interval(std::time::Duration::from_millis(8));
                        interval.set_missed_tick_behavior(
                            tokio::time::MissedTickBehavior::Skip,
                        );
                        loop {
                            interval.tick().await;
                            let d = crate::core::video_diag::vd();
                            d.ipc_polls.fetch_add(1, Ordering::Relaxed);
                            let t = std::time::Instant::now();
                            if let Some(bytes) = store_c.take_if_newer(last_seq) {
                                crate::core::video_diag::add_us(&d.ipc_take_us, t);
                                d.ipc_hits.fetch_add(1, Ordering::Relaxed);
                                if bytes.len() >= 8 {
                                    last_seq =
                                        u64::from_le_bytes(bytes[0..8].try_into().unwrap());
                                }
                                media_c.counters.rendered.fetch_add(1, Ordering::Relaxed);
                                if ws.send(Message::Binary(bytes.into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                    });
                }
            });
            Ok::<u16, String>(port)
        })
        .await?;
    Ok(*port)
}
