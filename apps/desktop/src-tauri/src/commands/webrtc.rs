use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::State;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;

use crate::platform::frame_store::LatestFrameStore;
use crate::signaling::client::SignalingState;
use crate::webrtc::config::WebRtcNetworkConfig;
use crate::webrtc::prototype::{run_webrtc_prototype, WebRtcPrototypeReport};
use crate::webrtc::session_manager::PeerSession;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaDiagnostics {
    pub session_id: Option<String>,
    pub role: String,
    pub ice_state: String,
    pub dtls_state: String,
    pub negotiated_codec: String,
    pub selected_candidate_pair: String,
    pub captured_frames: u64,
    pub encoded_frames: u64,
    pub decoded_frames: u64,
    pub rendered_frames: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PendingSignals {
    pub offer: Option<String>,
    pub answer: Option<String>,
    pub ice: VecDeque<RTCIceCandidateInit>,
    pub created_at: Instant,
}

impl Default for PendingSignals {
    fn default() -> Self {
        Self {
            offer: None,
            answer: None,
            ice: VecDeque::new(),
            created_at: Instant::now(),
        }
    }
}

pub struct ActiveMediaState {
    pub diagnostics: Arc<Mutex<MediaDiagnostics>>,
    pub session: Arc<tokio::sync::Mutex<Option<Arc<PeerSession>>>>,
    pub stop_flag: Arc<Mutex<Option<Arc<AtomicBool>>>>,
    pub pending_signals: Arc<Mutex<HashMap<String, PendingSignals>>>,
    pub chat_dc: Arc<tokio::sync::Mutex<Option<Arc<RTCDataChannel>>>>,
    pub file_dc: Arc<tokio::sync::Mutex<Option<Arc<RTCDataChannel>>>>,
    pub counters: Arc<crate::webrtc::session_manager::MediaCounters>,
    pub mic_enabled: Arc<AtomicBool>,
}

impl Default for ActiveMediaState {
    fn default() -> Self {
        Self {
            diagnostics: Arc::new(Mutex::new(MediaDiagnostics {
                role: "idle".to_string(),
                ice_state: "new".to_string(),
                dtls_state: "new".to_string(),
                negotiated_codec: "pending".to_string(),
                selected_candidate_pair: "none".to_string(),
                ..Default::default()
            })),
            session: Arc::new(tokio::sync::Mutex::new(None)),
            stop_flag: Arc::new(Mutex::new(None)),
            pending_signals: Arc::new(Mutex::new(HashMap::new())),
            chat_dc: Arc::new(tokio::sync::Mutex::new(None)),
            file_dc: Arc::new(tokio::sync::Mutex::new(None)),
            counters: Arc::new(crate::webrtc::session_manager::MediaCounters::default()),
            mic_enabled: Arc::new(AtomicBool::new(false)),
        }
    }
}

pub fn attach_file_dc_handler(dc: Arc<RTCDataChannel>, app: tauri::AppHandle) {
    use crate::webrtc::file_transfer::{FileWirePacket, TransferStatus, FILE_CHUNK_SIZE};
    use std::io::Read;
    use tauri::{Emitter, Manager};

    let dc_for_msg = Arc::clone(&dc);
    dc.on_message(Box::new(move |msg| {
        let app_c = app.clone();
        let dc_send = Arc::clone(&dc_for_msg);
        Box::pin(async move {
            let Ok(pkt) = serde_json::from_slice::<FileWirePacket>(&msg.data) else {
                return;
            };
            let features = app_c.state::<crate::commands::features::FeatureState>();
            match pkt {
                FileWirePacket::Offer {
                    transfer_id,
                    file_name,
                    relative_path,
                    total_bytes,
                    sha256_hex,
                } => {
                    if features
                        .file_transfer
                        .register_incoming_offer(
                            transfer_id.clone(),
                            file_name.clone(),
                            relative_path,
                            total_bytes,
                            sha256_hex.clone(),
                        )
                        .is_ok()
                    {
                        let info_opt = features.file_transfer.get(&transfer_id);
                        let app_em = app_c.clone();
                        let tid_em = transfer_id.clone();
                        let name_em = file_name.clone();
                        let sha_em = sha256_hex.clone();
                        tokio::spawn(async move {
                            let _ = app_em.emit(
                                "file-offer",
                                serde_json::json!({
                                    "id": tid_em,
                                    "name": name_em,
                                    "size": total_bytes,
                                    "sha256": sha_em,
                                }),
                            );
                            if let Some(info) = info_opt {
                                let _ = app_em.emit("file-transfer-updated", info);
                            }
                        });
                    }
                }
                FileWirePacket::Accept { transfer_id } => {
                    let Some(src_path) = features.file_transfer.get_outgoing_path(&transfer_id)
                    else {
                        features
                            .file_transfer
                            .mark_failed(&transfer_id, "Source file path not found".to_string());
                        if let Some(info) = features.file_transfer.get(&transfer_id) {
                            let _ = app_c.emit("file-transfer-updated", info);
                        }
                        return;
                    };
                    features.file_transfer.update_outgoing_progress(
                        &transfer_id,
                        0,
                        TransferStatus::Transferring,
                    );
                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                        let app_em = app_c.clone();
                        tokio::spawn(async move {
                            let _ = app_em.emit("file-transfer-updated", info);
                        });
                    }
                    let app_tx = app_c.clone();
                    let dc_tx = Arc::clone(&dc_send);
                    tokio::spawn(async move {
                        let features = app_tx.state::<crate::commands::features::FeatureState>();
                        let Ok(mut file) = std::fs::File::open(&src_path) else {
                            features.file_transfer.mark_failed(
                                &transfer_id,
                                "Failed to open source file".to_string(),
                            );
                            if let Some(info) = features.file_transfer.get(&transfer_id) {
                                let _ = app_tx.emit("file-transfer-updated", info);
                            }
                            return;
                        };
                        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
                        let mut seq: u64 = 0;
                        let mut sent_bytes: u64 = 0;
                        loop {
                            if let Some(info) = features.file_transfer.get(&transfer_id) {
                                if info.status == TransferStatus::Cancelled
                                    || info.status == TransferStatus::Failed
                                {
                                    return;
                                }
                            }
                            let n = match file.read(&mut buf) {
                                Ok(0) => break,
                                Ok(n) => n,
                                Err(e) => {
                                    features
                                        .file_transfer
                                        .mark_failed(&transfer_id, format!("Read error: {e}"));
                                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                                        let _ = app_tx.emit("file-transfer-updated", info);
                                    }
                                    return;
                                }
                            };
                            while dc_tx.buffered_amount().await > 512 * 1024 {
                                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
                            }
                            let chunk_pkt = FileWirePacket::Chunk {
                                transfer_id: transfer_id.clone(),
                                seq,
                                data: buf[..n].to_vec(),
                            };
                            if let Ok(bytes) = serde_json::to_vec(&chunk_pkt) {
                                if dc_tx.send(&bytes.into()).await.is_err() {
                                    features.file_transfer.mark_failed(
                                        &transfer_id,
                                        "DataChannel send failed".to_string(),
                                    );
                                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                                        let _ = app_tx.emit("file-transfer-updated", info);
                                    }
                                    return;
                                }
                            }
                            sent_bytes += n as u64;
                            seq += 1;
                            features.file_transfer.update_outgoing_progress(
                                &transfer_id,
                                sent_bytes,
                                TransferStatus::Transferring,
                            );
                            if seq % 8 == 1 {
                                if let Some(info) = features.file_transfer.get(&transfer_id) {
                                    let _ = app_tx.emit("file-transfer-updated", info);
                                }
                            }
                        }
                        features.file_transfer.update_outgoing_progress(
                            &transfer_id,
                            sent_bytes,
                            TransferStatus::Verifying,
                        );
                        if let Some(info) = features.file_transfer.get(&transfer_id) {
                            let _ = app_tx.emit("file-transfer-updated", info);
                        }
                        let complete_pkt = FileWirePacket::Complete {
                            transfer_id: transfer_id.clone(),
                        };
                        if let Ok(bytes) = serde_json::to_vec(&complete_pkt) {
                            let _ = dc_tx.send(&bytes.into()).await;
                        }
                    });
                }
                FileWirePacket::Reject { transfer_id } => {
                    features
                        .file_transfer
                        .set_status(&transfer_id, TransferStatus::Rejected, None);
                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                        let app_em = app_c.clone();
                        tokio::spawn(async move {
                            let _ = app_em.emit("file-transfer-updated", info);
                        });
                    }
                }
                FileWirePacket::Cancel { transfer_id } => {
                    features.file_transfer.cancel_transfer(&transfer_id);
                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                        let app_em = app_c.clone();
                        tokio::spawn(async move {
                            let _ = app_em.emit("file-transfer-updated", info);
                        });
                    }
                }
                FileWirePacket::Chunk {
                    transfer_id,
                    seq,
                    data,
                } => {
                    if let Err(e) = features
                        .file_transfer
                        .write_incoming_chunk(&transfer_id, &data)
                    {
                        features.file_transfer.mark_failed(&transfer_id, e.clone());
                        let ack = FileWirePacket::Ack {
                            transfer_id: transfer_id.clone(),
                            ok: false,
                            error: Some(e),
                        };
                        if let Ok(bytes) = serde_json::to_vec(&ack) {
                            let _ = dc_send.send(&bytes.into()).await;
                        }
                        if let Some(info) = features.file_transfer.get(&transfer_id) {
                            let _ = app_c.emit("file-transfer-updated", info);
                        }
                    } else if seq % 8 == 0 {
                        if let Some(info) = features.file_transfer.get(&transfer_id) {
                            let _ = app_c.emit("file-transfer-updated", info);
                        }
                    }
                }
                FileWirePacket::Complete { transfer_id } => {
                    let res = features.file_transfer.finalize_incoming(&transfer_id);
                    let ack = FileWirePacket::Ack {
                        transfer_id: transfer_id.clone(),
                        ok: res.is_ok(),
                        error: res.err(),
                    };
                    if let Ok(bytes) = serde_json::to_vec(&ack) {
                        let _ = dc_send.send(&bytes.into()).await;
                    }
                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                        let app_em = app_c.clone();
                        tokio::spawn(async move {
                            let _ = app_em.emit("file-transfer-updated", info);
                        });
                    }
                }
                FileWirePacket::Ack {
                    transfer_id,
                    ok,
                    error,
                } => {
                    if ok {
                        features.file_transfer.mark_delivered(&transfer_id);
                    } else {
                        features.file_transfer.mark_failed(
                            &transfer_id,
                            error.unwrap_or_else(|| "Receiver verification failed".to_string()),
                        );
                    }
                    if let Some(info) = features.file_transfer.get(&transfer_id) {
                        let app_em = app_c.clone();
                        tokio::spawn(async move {
                            let _ = app_em.emit("file-transfer-updated", info);
                        });
                    }
                }
            }
        })
    }));
}

impl ActiveMediaState {
    pub async fn handle_incoming_signal(
        &self,
        signaling: &SignalingState,
        session_id: Option<String>,
        signal_type: String,
        sdp: Option<String>,
        candidate: Option<RTCIceCandidateInit>,
    ) -> Result<(), String> {
        let active_sid = self.diagnostics.lock().unwrap().session_id.clone();
        let peer = {
            let guard = self.session.lock().await;
            guard.clone()
        };

        let matches_active = match (&session_id, &active_sid) {
            (Some(incoming), Some(active)) => incoming == active,
            (None, Some(_)) => true,
            _ => false,
        };

        if peer.is_none() || !matches_active {
            if let Some(sid) = session_id {
                let mut map = self.pending_signals.lock().unwrap();
                let now = Instant::now();
                map.retain(|_, v| now.duration_since(v.created_at) < Duration::from_secs(60));
                if map.len() >= 16 && !map.contains_key(&sid) {
                    return Err("Pending signaling queue full".to_string());
                }
                let entry = map.entry(sid).or_default();
                match signal_type.as_str() {
                    "signal.offer" => entry.offer = sdp,
                    "signal.answer" => entry.answer = sdp,
                    "signal.ice" => {
                        if let Some(cand) = candidate {
                            if entry.ice.len() < 64 {
                                entry.ice.push_back(cand);
                            }
                        }
                    }
                    _ => {}
                }
                return Ok(());
            }
            return Err("No active PeerSession".to_string());
        }

        let peer = peer.unwrap();
        match signal_type.as_str() {
            "signal.offer" => {
                let sdp_str = sdp.ok_or_else(|| "Missing SDP offer".to_string())?;
                let desc = RTCSessionDescription::offer(sdp_str)
                    .map_err(|e| format!("Invalid SDP offer: {e}"))?;
                peer.set_remote_sdp_and_flush(desc).await?;
                let answer = peer
                    .peer
                    .create_answer(None)
                    .await
                    .map_err(|e| format!("create_answer failed: {e}"))?;
                peer.peer
                    .set_local_description(answer.clone())
                    .await
                    .map_err(|e| format!("set_local_description failed: {e}"))?;
                if let Some(sid) = active_sid {
                    let msg = serde_json::json!({
                        "type": "signal.answer",
                        "sessionId": sid,
                        "sdp": answer.sdp,
                    });
                    let guard = signaling.outbound_tx.lock().await;
                    if let Some(tx) = guard.as_ref() {
                        let _ = tx.send(msg.to_string());
                    }
                }
            }
            "signal.answer" => {
                let sdp_str = sdp.ok_or_else(|| "Missing SDP answer".to_string())?;
                let desc = RTCSessionDescription::answer(sdp_str)
                    .map_err(|e| format!("Invalid SDP answer: {e}"))?;
                peer.set_remote_sdp_and_flush(desc).await?;
            }
            "signal.ice" => {
                if let Some(cand) = candidate {
                    peer.add_or_buffer_ice(cand).await?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn run_webrtc_prototype_cmd(
    binary_size_bytes: Option<usize>,
    video_frames: Option<u32>,
) -> Result<WebRtcPrototypeReport, String> {
    let config = WebRtcNetworkConfig::default();
    run_webrtc_prototype(
        config,
        binary_size_bytes.unwrap_or(256 * 1024),
        video_frames.unwrap_or(15),
    )
    .await
}

#[tauri::command]
pub async fn start_webrtc_session_cmd(
    app: tauri::AppHandle,
    state: State<'_, Arc<ActiveMediaState>>,
    frame_store: State<'_, Arc<LatestFrameStore>>,
    signaling: State<'_, Arc<SignalingState>>,
    session_id: String,
    role: String,
) -> Result<MediaDiagnostics, String> {
    {
        use tauri::Manager;
        let features = app.state::<crate::commands::features::FeatureState>();
        features.chat.clear();
    }
    crate::core::diag_log::log_diag(
        &session_id,
        &role,
        "webrtc",
        "start_webrtc_session_cmd_entry",
        "initializing PeerSession",
    );
    let config = WebRtcNetworkConfig::default();
    crate::core::video_diag::start_reporter(&session_id);
    let peer = Arc::new(PeerSession::new(session_id.clone(), &config).await?);
    let stop = Arc::new(AtomicBool::new(false));
    state.counters.captured.store(0, Ordering::Relaxed);
    state.counters.encoded.store(0, Ordering::Relaxed);
    state.counters.decoded.store(0, Ordering::Relaxed);
    state.counters.rendered.store(0, Ordering::Relaxed);
    peer.attach_remote_h264_receiver(
        Arc::clone(&frame_store),
        stop.clone(),
        1280,
        720,
        Some(Arc::clone(&state.counters)),
    );

    let sig_for_ice = Arc::clone(&signaling);
    let sid_for_ice = session_id.clone();
    peer.peer.on_ice_candidate(Box::new(move |cand| {
        let sig = Arc::clone(&sig_for_ice);
        let sid = sid_for_ice.clone();
        Box::pin(async move {
            if let Some(c) = cand {
                if let Ok(init) = c.to_json() {
                    let msg = serde_json::json!({
                        "type": "signal.ice",
                        "sessionId": sid,
                        "candidate": init,
                    });
                    let guard = sig.outbound_tx.lock().await;
                    if let Some(tx) = guard.as_ref() {
                        let _ = tx.send(msg.to_string());
                    }
                }
            }
        })
    }));

    let diag_ice = Arc::clone(&state.diagnostics);
    peer.peer.on_ice_connection_state_change(Box::new(move |s| {
        if let Ok(mut d) = diag_ice.lock() {
            d.ice_state = format!("{s:?}").to_lowercase();
        }
        Box::pin(async {})
    }));

    let diag_pc = Arc::clone(&state.diagnostics);
    peer.peer
        .on_peer_connection_state_change(Box::new(move |s| {
            if let Ok(mut d) = diag_pc.lock() {
                d.dtls_state = format!("{s:?}").to_lowercase();
            }
            Box::pin(async {})
        }));

    if role == "host" {
        let audio_track = peer.attach_opus_audio_track().await?;
        state.mic_enabled.store(false, Ordering::SeqCst);
        crate::webrtc::audio::start_audio_capture_loop(
            audio_track,
            stop.clone(),
            Arc::clone(&state.mic_enabled),
        );
        let file_dc_slot = Arc::clone(&state.file_dc);
        if let Ok(fdc) = peer.peer.create_data_channel("file", None).await {
            attach_file_dc_handler(Arc::clone(&fdc), app.clone());
            *file_dc_slot.lock().await = Some(fdc);
        }
        if let Ok(dc) = peer.peer.create_data_channel("chat", None).await {
            let app_h = app.clone();
            dc.on_message(Box::new(move |msg| {
                let app_c = app_h.clone();
                Box::pin(async move {
                    crate::core::diag_log::log_diag(
                        "",
                        "host",
                        "chat_dc",
                        "dc_callback_enter",
                        &format!("len={}", msg.data.len()),
                    );
                    let text = match std::str::from_utf8(&msg.data) {
                        Ok(t) => t,
                        Err(_) => {
                            crate::core::diag_log::log_diag(
                                "",
                                "host",
                                "chat_dc",
                                "dc_utf8_failed",
                                &format!("len={}", msg.data.len()),
                            );
                            return;
                        }
                    };
                    let val = match serde_json::from_str::<serde_json::Value>(text) {
                        Ok(v) => v,
                        Err(_) => {
                            crate::core::diag_log::log_diag(
                                "",
                                "host",
                                "chat_dc",
                                "dc_json_failed",
                                &format!("len={}", text.len()),
                            );
                            return;
                        }
                    };
                    let msg_type = val.get("type").and_then(|v| v.as_str()).unwrap_or("");
                    crate::core::diag_log::log_diag(
                        "",
                        "host",
                        "chat_dc",
                        "dc_message_type",
                        &format!("type={msg_type}"),
                    );
                    {
                        {
                            if val.get("type").and_then(|v| v.as_str()) == Some("input.event") {
                                if let Some(ev_val) = val.get("event") {
                                    if let Ok(ev) =
                                        serde_json::from_value::<
                                            crate::platform::input::RemoteInputEvent,
                                        >(ev_val.clone())
                                    {
                                        use tauri::Manager;
                                        let features = app_c
                                            .state::<crate::commands::features::FeatureState>();
                                        features.remote_input.set_enabled(true);
                                        let _ = features.remote_input.inject(&ev);
                                    }
                                }
                            } else if val.get("type").and_then(|v| v.as_str()) == Some("chat.msg") {
                                let app_chat = app_c.clone();
                                let val_chat = val.clone();
                                tokio::spawn(async move {
                                    use tauri::{Emitter, Manager};
                                    crate::core::diag_log::log_diag(
                                        "",
                                        "host",
                                        "chat",
                                        "chat_receive_raw",
                                        &format!(
                                            "id={}",
                                            val_chat.get("id").and_then(|v| v.as_str()).unwrap_or("")
                                        ),
                                    );
                                    if let (Some(mid), Some(text)) = (
                                        val_chat.get("id").and_then(|v| v.as_str()),
                                        val_chat.get("text").and_then(|v| v.as_str()),
                                    ) {
                                        let sender = val_chat
                                            .get("sender")
                                            .or_else(|| val_chat.get("sender_id"))
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("Remote")
                                            .to_string();
                                        let features =
                                            app_chat.state::<crate::commands::features::FeatureState>();
                                        let ts = std::time::SystemTime::now()
                                            .duration_since(std::time::UNIX_EPOCH)
                                            .map(|d| d.as_millis() as u64)
                                            .unwrap_or(0);
                                        features.chat.record_incoming(
                                            mid.to_string(),
                                            sender.clone(),
                                            text.to_string(),
                                            ts,
                                        );
                                        crate::core::diag_log::log_diag(
                                            "",
                                            "host",
                                            "chat",
                                            "chat_store_inserted",
                                            &format!(
                                                "id={} sender={} count={}",
                                                mid,
                                                sender,
                                                features.chat.list().len()
                                            ),
                                        );
                                        let ack = serde_json::json!({
                                            "type": "chat.ack",
                                            "id": mid,
                                        })
                                        .to_string();
                                        let dc_opt = app_chat
                                            .state::<ActiveMediaState>()
                                            .chat_dc
                                            .lock()
                                            .await
                                            .clone();
                                        if let Some(dc_ack) = dc_opt {
                                            let mid_log = mid.to_string();
                                            crate::core::diag_log::log_diag(
                                                "",
                                                "host",
                                                "chat_dc",
                                                "chat_ack_send_begin",
                                                &format!("id={mid_log}"),
                                            );
                                            match dc_ack.send_text(ack).await {
                                                Ok(_) => crate::core::diag_log::log_diag(
                                                    "",
                                                    "host",
                                                    "chat_dc",
                                                    "chat_ack_send_complete",
                                                    &format!("id={mid_log}"),
                                                ),
                                                Err(e) => crate::core::diag_log::log_diag(
                                                    "",
                                                    "host",
                                                    "chat_dc",
                                                    "chat_ack_send_failed",
                                                    &format!("id={mid_log} err={e}"),
                                                ),
                                            }
                                        }
                                    }
                                    let _ = app_chat.emit("chat-message", val_chat);
                                });
                            } else if val.get("type").and_then(|v| v.as_str()) == Some("chat.ack") {
                                use tauri::{Emitter, Manager};
                                if let Some(mid) = val.get("id").and_then(|v| v.as_str()) {
                                    let features =
                                        app_c.state::<crate::commands::features::FeatureState>();
                                    features.chat.mark_status(
                                        mid,
                                        crate::webrtc::datachannel::DeliveryStatus::Delivered,
                                    );
                                }
                                let app_ack = app_c.clone();
                                let val_ack = val.clone();
                                tokio::spawn(async move {
                                    let _ = app_ack.emit("chat-ack", val_ack);
                                });
                            } else if val.get("type").and_then(|v| v.as_str())
                                == Some("reverse.request")
                            {
                                use tauri::Emitter;
                                let _ = app_c.emit("reverse-share-request", serde_json::json!({}));
                            } else if val.get("type").and_then(|v| v.as_str())
                                == Some("reverse.respond")
                            {
                                use tauri::Emitter;
                                let _ = app_c.emit("reverse-share-response", val.clone());
                            } else if val.get("type").and_then(|v| v.as_str())
                                == Some("quality.set")
                            {
                                if let Some(mode) = val.get("mode").and_then(|v| v.as_str()) {
                                    if let Some(profile) =
                                        crate::platform::capture::profile_for_mode(mode)
                                    {
                                        use tauri::{Emitter, Manager};
                                        let media = app_c.state::<ActiveMediaState>();
                                        if let Ok(mut guard) = media.session.try_lock() {
                                            if let Some(sess) = guard.as_mut() {
                                                if let Ok(mut q) = sess.video_quality.lock() {
                                                    *q = profile.clone();
                                                }
                                                sess.force_idr.store(true, Ordering::SeqCst);
                                            }
                                        }
                                        let ack = serde_json::json!({
                                            "type": "quality.ack",
                                            "mode": profile.id,
                                            "width": profile.target_width,
                                            "height": profile.target_height,
                                            "fps": profile.target_fps,
                                            "bitrate_kbps": profile.target_bitrate_kbps,
                                        })
                                        .to_string();
                                        if let Ok(dc_guard) = media.chat_dc.try_lock() {
                                            if let Some(dc) = dc_guard.as_ref() {
                                                let dc_ack = Arc::clone(dc);
                                                tokio::spawn(async move {
                                                    let _ = dc_ack.send_text(ack).await;
                                                });
                                            }
                                        }
                                        let _ = app_c.emit("quality-ack", profile);
                                    }
                                }
                            } else if val.get("type").and_then(|v| v.as_str())
                                == Some("cursor.viewer")
                            {
                                let xn = val.get("x_norm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                let yn = val.get("y_norm").and_then(|v| v.as_f64()).unwrap_or(0.0);
                                let vis = val
                                    .get("visible")
                                    .and_then(|v| v.as_bool())
                                    .unwrap_or(false);
                                crate::platform::cursor_overlay::update_viewer_cursor(xn, yn, vis);
                                use tauri::{Emitter, Manager};
                                let _ = app_c.emit("viewer-cursor", val);
                            }
                        }
                    }
                })
            }));
            let app_open = app.clone();
            let dc_open = Arc::clone(&dc);
            let stop_cursor = Arc::clone(&stop);
            dc.on_open(Box::new(move || {
                let app_o = app_open.clone();
                let dc_o = Arc::clone(&dc_open);
                let stop_c = Arc::clone(&stop_cursor);
                Box::pin(async move {
                    use tauri::Manager;
                    let features = app_o.state::<crate::commands::features::FeatureState>();
                    let enabled = features.remote_input.is_enabled();
                    if enabled {
                        let msg = serde_json::json!({
                            "type": "control.perm",
                            "enabled": true,
                        })
                        .to_string();
                        let _ = dc_o.send_text(msg).await;
                    }
                    tokio::spawn(async move {
                        let mut last_x = -1.0f64;
                        let mut last_y = -1.0f64;
                        while !stop_c.load(Ordering::Relaxed) {
                            #[cfg(windows)]
                            {
                                use windows::Win32::Foundation::POINT;
                                use windows::Win32::UI::WindowsAndMessaging::{
                                    GetCursorPos, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
                                };
                                let mut pt = POINT { x: 0, y: 0 };
                                let (ok, sw, sh) = unsafe {
                                    (
                                        GetCursorPos(&mut pt).is_ok(),
                                        GetSystemMetrics(SM_CXSCREEN).max(1),
                                        GetSystemMetrics(SM_CYSCREEN).max(1),
                                    )
                                };
                                if ok {
                                    let xn = (pt.x as f64 / sw as f64).clamp(0.0, 1.0);
                                    let yn = (pt.y as f64 / sh as f64).clamp(0.0, 1.0);
                                    if (xn - last_x).abs() > 0.0005 || (yn - last_y).abs() > 0.0005
                                    {
                                        last_x = xn;
                                        last_y = yn;
                                        let msg = serde_json::json!({
                                            "type": "cursor.pos",
                                            "x_norm": xn,
                                            "y_norm": yn,
                                            "visible": true,
                                        })
                                        .to_string();
                                        if dc_o.send_text(msg).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                            }
                            tokio::time::sleep(Duration::from_millis(33)).await;
                        }
                    });
                })
            }));
            let mut dc_guard = state.chat_dc.lock().await;
            *dc_guard = Some(dc);
        }
        let track = peer.attach_h264_video_track().await?;
        peer.start_desktop_video_sender_with_pli(
            track,
            stop.clone(),
            30,
            2_000_000,
            Some(Arc::clone(&state.counters)),
        );
        let offer = peer
            .peer
            .create_offer(None)
            .await
            .map_err(|e| format!("create_offer failed: {e}"))?;
        peer.peer
            .set_local_description(offer.clone())
            .await
            .map_err(|e| format!("set_local_description failed: {e}"))?;
        let msg = serde_json::json!({
            "type": "signal.offer",
            "sessionId": session_id,
            "sdp": offer.sdp,
        });
        let guard = signaling.outbound_tx.lock().await;
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(msg.to_string());
        }
    } else {
        let audio_track = peer.attach_opus_audio_track().await?;
        state.mic_enabled.store(false, Ordering::SeqCst);
        crate::webrtc::audio::start_audio_capture_loop(
            audio_track,
            stop.clone(),
            Arc::clone(&state.mic_enabled),
        );
        let chat_dc_slot = Arc::clone(&state.chat_dc);
        let file_dc_slot = Arc::clone(&state.file_dc);
        let app_v = app.clone();
        peer.peer
            .on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
                let slot = Arc::clone(&chat_dc_slot);
                let fslot = Arc::clone(&file_dc_slot);
                let app_c = app_v.clone();
                Box::pin(async move {
                    if dc.label() == "file" {
                        attach_file_dc_handler(Arc::clone(&dc), app_c.clone());
                        *fslot.lock().await = Some(dc);
                        return;
                    }
                    if dc.label() == "chat" {
                        let app_m = app_c.clone();
                        let slot_for_msg = Arc::clone(&slot);
                        dc.on_message(Box::new(move |msg| {
                            let app_e = app_m.clone();
                            let slot_c = Arc::clone(&slot_for_msg);
                            Box::pin(async move {
                                if let Ok(text) = std::str::from_utf8(&msg.data) {
                                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(text)
                                    {
                                        if val.get("type").and_then(|v| v.as_str())
                                            == Some("control.perm")
                                        {
                                            if let Some(enabled) =
                                                val.get("enabled").and_then(|v| v.as_bool())
                                            {
                                                use tauri::{Emitter, Manager};
                                                let _ = app_e.emit("control-permission", enabled);
                                            }
                                        } else if val.get("type").and_then(|v| v.as_str())
                                            == Some("chat.msg")
                                        {
                                            use tauri::{Emitter, Manager};
                                            crate::core::diag_log::log_diag(
                                                "",
                                                "viewer",
                                                "chat",
                                                "chat_receive_raw",
                                                &format!("id={}", val.get("id").and_then(|v| v.as_str()).unwrap_or("")),
                                            );
                                            if let (Some(mid), Some(text)) = (
                                                val.get("id").and_then(|v| v.as_str()),
                                                val.get("text").and_then(|v| v.as_str()),
                                            ) {
                                                let sender = val
                                                    .get("sender")
                                                    .or_else(|| val.get("sender_id"))
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or("Remote")
                                                    .to_string();
                                                let features = app_e
                                                    .state::<crate::commands::features::FeatureState>();
                                                let ts = std::time::SystemTime::now()
                                                    .duration_since(std::time::UNIX_EPOCH)
                                                    .map(|d| d.as_millis() as u64)
                                                    .unwrap_or(0);
                                                features.chat.record_incoming(
                                                    mid.to_string(),
                                                    sender.clone(),
                                                    text.to_string(),
                                                    ts,
                                                );
                                                crate::core::diag_log::log_diag(
                                                    "",
                                                    "viewer",
                                                    "chat",
                                                    "chat_store_inserted",
                                                    &format!("id={} sender={} count={}", mid, sender, features.chat.list().len()),
                                                );
                                                let ack = serde_json::json!({
                                                    "type": "chat.ack",
                                                    "id": mid,
                                                })
                                                .to_string();
                                                let slot_ack = Arc::clone(&slot_c);
                                                let mid_log = mid.to_string();
                                                tokio::spawn(async move {
                                                    let dc_guard = slot_ack.lock().await;
                                                    if let Some(dc) = dc_guard.as_ref() {
                                                        crate::core::diag_log::log_diag(
                                                            "",
                                                            "viewer",
                                                            "chat_dc",
                                                            "chat_ack_send_begin",
                                                            &format!("id={mid_log}"),
                                                        );
                                                        match dc.send_text(ack).await {
                                                            Ok(_) => crate::core::diag_log::log_diag(
                                                                "",
                                                                "viewer",
                                                                "chat_dc",
                                                                "chat_ack_send_complete",
                                                                &format!("id={mid_log}"),
                                                            ),
                                                            Err(e) => crate::core::diag_log::log_diag(
                                                                "",
                                                                "viewer",
                                                                "chat_dc",
                                                                "chat_ack_send_failed",
                                                                &format!("id={mid_log} err={e}"),
                                                            ),
                                                        }
                                                    }
                                                });
                                            }
                                            let app_emit = app_e.clone();
                                            let val_emit = val.clone();
                                            tokio::spawn(async move {
                                                let _ = app_emit.emit("chat-message", val_emit);
                                            });
                                        } else if val.get("type").and_then(|v| v.as_str())
                                            == Some("reverse.request")
                                        {
                                            use tauri::Emitter;
                                            let _ = app_e.emit("reverse-share-request", serde_json::json!({}));
                                        } else if val.get("type").and_then(|v| v.as_str())
                                            == Some("reverse.respond")
                                        {
                                            use tauri::Emitter;
                                            let _ = app_e.emit("reverse-share-response", val.clone());
                                        } else if val.get("type").and_then(|v| v.as_str())
                                            == Some("chat.ack")
                                        {
                                            use tauri::{Emitter, Manager};
                                            if let Some(mid) = val.get("id").and_then(|v| v.as_str())
                                            {
                                                let features = app_e
                                                    .state::<crate::commands::features::FeatureState>();
                                                features.chat.mark_status(
                                                    mid,
                                                    crate::webrtc::datachannel::DeliveryStatus::Delivered,
                                                );
                                            }
                                            let app_ack = app_e.clone();
                                            let val_ack = val.clone();
                                            tokio::spawn(async move {
                                                let _ = app_ack.emit("chat-ack", val_ack);
                                            });
                                        } else if val.get("type").and_then(|v| v.as_str())
                                            == Some("quality.ack")
                                        {
                                            use tauri::Emitter;
                                            let _ = app_e.emit("quality-ack", val);
                                        } else if val.get("type").and_then(|v| v.as_str())
                                            == Some("cursor.pos")
                                        {
                                            use tauri::{Emitter, Manager};
                                            let _ = app_e.emit("remote-cursor", val);
                                        }
                                    }
                                }
                            })
                        }));
                        let mut guard = slot.lock().await;
                        *guard = Some(dc);
                    }
                })
            }));
    }

    {
        let mut guard = state.session.lock().await;
        if let Some(prev) = guard.take() {
            let _ = prev.close().await;
        }
        *guard = Some(peer);
    }
    if let Ok(mut sf) = state.stop_flag.lock() {
        if let Some(prev_stop) = sf.replace(stop) {
            prev_stop.store(true, Ordering::SeqCst);
        }
    }

    let out_diag = {
        let diag = state.diagnostics.lock().unwrap();
        let sid = diag
            .session_id
            .clone()
            .unwrap_or_else(|| "none".to_string());
        let role = diag.role.clone();
        let ice = diag.ice_state.clone();
        let dtls = diag.dtls_state.clone();
        drop(diag);
        crate::core::diag_log::log_diag(
            &sid,
            &role,
            "webrtc",
            "stop_webrtc_session_cmd",
            &format!("ice={ice}, dtls={dtls}"),
        );

        let mut diag = state.diagnostics.lock().unwrap();
        diag.session_id = Some(session_id.clone());
        diag.role = role;
        diag.ice_state = "checking".to_string();
        diag.dtls_state = "connecting".to_string();
        diag.negotiated_codec = "H264".to_string();
        diag.last_error = None;
        diag.clone()
    };

    let pending = state.pending_signals.lock().unwrap().remove(&session_id);
    if let Some(p) = pending {
        if let Some(offer_sdp) = p.offer {
            let _ = state
                .handle_incoming_signal(
                    &signaling,
                    Some(session_id.clone()),
                    "signal.offer".to_string(),
                    Some(offer_sdp),
                    None,
                )
                .await;
        }
        if let Some(answer_sdp) = p.answer {
            let _ = state
                .handle_incoming_signal(
                    &signaling,
                    Some(session_id.clone()),
                    "signal.answer".to_string(),
                    Some(answer_sdp),
                    None,
                )
                .await;
        }
        for cand in p.ice {
            let _ = state
                .handle_incoming_signal(
                    &signaling,
                    Some(session_id.clone()),
                    "signal.ice".to_string(),
                    None,
                    Some(cand),
                )
                .await;
        }
    }
    Ok(out_diag)
}

#[tauri::command]
pub async fn set_video_quality_cmd(
    state: State<'_, Arc<ActiveMediaState>>,
    mode: String,
) -> Result<crate::platform::capture::QualityProfile, String> {
    let profile = crate::platform::capture::profile_for_mode(&mode)
        .ok_or_else(|| format!("Unsupported quality mode: {mode}"))?;
    if state.session.lock().await.is_none() {
        return Err("No active WebRTC session".to_string());
    }
    let dc_guard = state.chat_dc.lock().await;
    if let Some(dc) = dc_guard.as_ref() {
        let msg = serde_json::json!({
            "type": "quality.set",
            "mode": profile.id,
        })
        .to_string();
        let _ = dc.send_text(msg).await;
    }
    Ok(profile)
}

#[tauri::command]
pub async fn handle_webrtc_signal_cmd(
    state: State<'_, Arc<ActiveMediaState>>,
    signaling: State<'_, Arc<SignalingState>>,
    signal_type: String,
    sdp: Option<String>,
    candidate: Option<RTCIceCandidateInit>,
) -> Result<(), String> {
    state
        .handle_incoming_signal(&signaling, None, signal_type, sdp, candidate)
        .await
}

#[tauri::command]
pub async fn stop_webrtc_session_cmd(
    app: tauri::AppHandle,
    state: State<'_, Arc<ActiveMediaState>>,
    frame_store: State<'_, Arc<LatestFrameStore>>,
) -> Result<MediaDiagnostics, String> {
    {
        use tauri::Manager;
        let features = app.state::<crate::commands::features::FeatureState>();
        features.chat.clear();
    }
    if let Ok(mut sf) = state.stop_flag.lock() {
        if let Some(stop) = sf.take() {
            stop.store(true, Ordering::SeqCst);
        }
    }
    {
        let mut dc_guard = state.chat_dc.lock().await;
        *dc_guard = None;
    }
    {
        let mut fdc_guard = state.file_dc.lock().await;
        *fdc_guard = None;
    }
    let prev = {
        let mut guard = state.session.lock().await;
        guard.take()
    };
    if let Some(peer) = prev {
        let _ = peer.close().await;
    }
    state.mic_enabled.store(false, Ordering::SeqCst);
    crate::platform::cursor_overlay::hide_viewer_cursor();
    frame_store.clear();

    let diag = state.diagnostics.lock().unwrap();
    let sid = diag
        .session_id
        .clone()
        .unwrap_or_else(|| "none".to_string());
    let role = diag.role.clone();
    let ice = diag.ice_state.clone();
    let dtls = diag.dtls_state.clone();
    drop(diag);
    crate::core::diag_log::log_diag(
        &sid,
        &role,
        "webrtc",
        "stop_webrtc_session_cmd",
        &format!("ice={ice}, dtls={dtls}"),
    );

    let mut diag = state.diagnostics.lock().unwrap();
    if let Some(sid) = diag.session_id.take() {
        state.pending_signals.lock().unwrap().remove(&sid);
    }
    *diag = MediaDiagnostics {
        role: "idle".to_string(),
        ice_state: "closed".to_string(),
        dtls_state: "closed".to_string(),
        negotiated_codec: "pending".to_string(),
        selected_candidate_pair: "none".to_string(),
        ..Default::default()
    };
    Ok(diag.clone())
}

#[tauri::command]
pub async fn get_media_diagnostics_cmd(
    state: State<'_, Arc<ActiveMediaState>>,
) -> Result<MediaDiagnostics, String> {
    let peer_opt = state
        .session
        .lock()
        .await
        .as_ref()
        .map(|s| Arc::clone(&s.peer));
    let mut diag = state.diagnostics.lock().unwrap().clone();
    diag.captured_frames = state.counters.captured.load(Ordering::Relaxed);
    diag.encoded_frames = state.counters.encoded.load(Ordering::Relaxed);
    diag.decoded_frames = state.counters.decoded.load(Ordering::Relaxed);
    diag.rendered_frames = state.counters.rendered.load(Ordering::Relaxed);
    if let Some(peer) = peer_opt {
        let report = peer.get_stats().await;
        for (_, stat) in report.reports {
            if let webrtc::stats::StatsReportType::CandidatePair(pair) = stat {
                if pair.nominated {
                    diag.selected_candidate_pair = format!(
                        "{} -> {} (rtt={:.1}ms, tx={}B, rx={}B)",
                        pair.local_candidate_id,
                        pair.remote_candidate_id,
                        pair.current_round_trip_time * 1000.0,
                        pair.bytes_sent,
                        pair.bytes_received
                    );
                    break;
                }
            }
        }
    }
    Ok(diag)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio::net::TcpListener;
    use tokio_tungstenite::{accept_async, connect_async, tungstenite::Message};

    #[tokio::test]
    async fn production_coordinator_handles_early_offer_and_ice_over_websocket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (relay_tx, _) = tokio::sync::broadcast::channel::<(usize, String)>(64);
        let relay_tx_srv = relay_tx.clone();

        tokio::spawn(async move {
            let mut client_id = 0usize;
            while let Ok((stream, _)) = listener.accept().await {
                client_id += 1;
                let id = client_id;
                let tx = relay_tx_srv.clone();
                let mut rx = relay_tx_srv.subscribe();
                tokio::spawn(async move {
                    let ws = accept_async(stream).await.unwrap();
                    let (mut write, mut read) = ws.split();
                    let w_task = tokio::spawn(async move {
                        while let Ok((sender, msg)) = rx.recv().await {
                            if sender != id && write.send(Message::Text(msg)).await.is_err() {
                                break;
                            }
                        }
                    });
                    while let Some(Ok(Message::Text(text))) = read.next().await {
                        let _ = tx.send((id, text));
                    }
                    w_task.abort();
                });
            }
        });

        let url = format!("ws://{addr}");
        let host_sig = Arc::new(SignalingState::default());
        let viewer_sig = Arc::new(SignalingState::default());
        let host_media = Arc::new(ActiveMediaState::default());
        let viewer_media = Arc::new(ActiveMediaState::default());

        for (sig, media) in [(&host_sig, &host_media), (&viewer_sig, &viewer_media)] {
            let (ws, _) = connect_async(&url).await.unwrap();
            let (mut write, mut read) = ws.split();
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
            *sig.outbound_tx.lock().await = Some(tx);
            tokio::spawn(async move {
                while let Some(m) = rx.recv().await {
                    if write.send(Message::Text(m)).await.is_err() {
                        break;
                    }
                }
            });
            let sig_c = Arc::clone(sig);
            let media_c = Arc::clone(media);
            tokio::spawn(async move {
                while let Some(Ok(Message::Text(text))) = read.next().await {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                        if let Some(t) = val.get("type").and_then(|v| v.as_str()) {
                            let sid = val
                                .get("sessionId")
                                .and_then(|v| v.as_str())
                                .map(str::to_string);
                            let sdp = val.get("sdp").and_then(|v| v.as_str()).map(str::to_string);
                            let cand = val
                                .get("candidate")
                                .and_then(|v| serde_json::from_value(v.clone()).ok());
                            let _ = media_c
                                .handle_incoming_signal(&sig_c, sid, t.to_string(), sdp, cand)
                                .await;
                        }
                    }
                }
            });
        }

        let sid = "test-session-v48".to_string();
        let cfg = WebRtcNetworkConfig::default();

        // Host starts FIRST and sends offer + ICE before viewer PeerSession exists
        let host_peer = Arc::new(PeerSession::new(sid.clone(), &cfg).await.unwrap());
        let _dc = host_peer
            .peer
            .create_data_channel("chat", None)
            .await
            .unwrap();
        let host_sig_c = Arc::clone(&host_sig);
        let sid_h = sid.clone();
        host_peer.peer.on_ice_candidate(Box::new(move |c| {
            let s = Arc::clone(&host_sig_c);
            let id = sid_h.clone();
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let msg = serde_json::json!({"type":"signal.ice","sessionId":id,"candidate":init});
                        if let Some(tx) = s.outbound_tx.lock().await.as_ref() {
                            let _ = tx.send(msg.to_string());
                        }
                    }
                }
            })
        }));
        {
            let mut d = host_media.diagnostics.lock().unwrap();
            d.session_id = Some(sid.clone());
            *host_media.session.lock().await = Some(Arc::clone(&host_peer));
        }
        let offer = host_peer.peer.create_offer(None).await.unwrap();
        host_peer
            .peer
            .set_local_description(offer.clone())
            .await
            .unwrap();
        host_sig
            .outbound_tx
            .lock()
            .await
            .as_ref()
            .unwrap()
            .send(
                serde_json::json!({"type":"signal.offer","sessionId":sid,"sdp":offer.sdp})
                    .to_string(),
            )
            .unwrap();

        // Wait briefly so viewer definitely receives offer BEFORE viewer PeerSession is created
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(viewer_media
            .pending_signals
            .lock()
            .unwrap()
            .contains_key(&sid));

        // Now Viewer creates PeerSession and drains pending_signals
        let viewer_peer = Arc::new(PeerSession::new(sid.clone(), &cfg).await.unwrap());
        let viewer_sig_c = Arc::clone(&viewer_sig);
        let sid_v = sid.clone();
        viewer_peer.peer.on_ice_candidate(Box::new(move |c| {
            let s = Arc::clone(&viewer_sig_c);
            let id = sid_v.clone();
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let msg = serde_json::json!({"type":"signal.ice","sessionId":id,"candidate":init});
                        if let Some(tx) = s.outbound_tx.lock().await.as_ref() {
                            let _ = tx.send(msg.to_string());
                        }
                    }
                }
            })
        }));
        let viewer_connected = Arc::new(AtomicBool::new(false));
        let vc_c = Arc::clone(&viewer_connected);
        viewer_peer
            .peer
            .on_peer_connection_state_change(Box::new(move |st| {
                if format!("{st:?}").to_lowercase() == "connected" {
                    vc_c.store(true, Ordering::SeqCst);
                }
                Box::pin(async {})
            }));
        {
            let mut d = viewer_media.diagnostics.lock().unwrap();
            d.session_id = Some(sid.clone());
            *viewer_media.session.lock().await = Some(Arc::clone(&viewer_peer));
        }
        let pending = viewer_media
            .pending_signals
            .lock()
            .unwrap()
            .remove(&sid)
            .unwrap();
        if let Some(offer_sdp) = pending.offer {
            viewer_media
                .handle_incoming_signal(
                    &viewer_sig,
                    Some(sid.clone()),
                    "signal.offer".to_string(),
                    Some(offer_sdp),
                    None,
                )
                .await
                .unwrap();
        }
        for cand in pending.ice {
            viewer_media
                .handle_incoming_signal(
                    &viewer_sig,
                    Some(sid.clone()),
                    "signal.ice".to_string(),
                    None,
                    Some(cand),
                )
                .await
                .unwrap();
        }

        for _ in 0..50 {
            if viewer_connected.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            viewer_connected.load(Ordering::SeqCst),
            "Viewer PeerConnection did not reach Connected"
        );
        let _ = host_peer.close().await;
        let _ = viewer_peer.close().await;
    }
}
