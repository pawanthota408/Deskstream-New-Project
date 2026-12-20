use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use tauri::State;

use crate::commands::webrtc::ActiveMediaState;
use crate::platform::input::{RemoteInputController, RemoteInputEvent};
use crate::webrtc::audio::{AudioPipeline, AudioStatus};
use crate::webrtc::datachannel::{ChatMessage, ChatStore, DeliveryStatus};
use crate::webrtc::file_transfer::{
    FileTransferInfo, FileTransferManager, TransferDirection, TransferStatus,
};
use webrtc::data_channel::data_channel_state::RTCDataChannelState;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SharingDirection {
    Idle,
    HostToViewer,
    ViewerToHost,
}

pub struct FeatureState {
    pub audio: Arc<AudioPipeline>,
    pub chat: Arc<ChatStore>,
    pub file_transfer: Arc<FileTransferManager>,
    pub remote_input: Arc<RemoteInputController>,
    pub sharing_direction: Mutex<SharingDirection>,
    pub reverse_share_pending: Mutex<bool>,
}

impl Default for FeatureState {
    fn default() -> Self {
        Self {
            audio: Arc::new(AudioPipeline::new()),
            chat: Arc::new(ChatStore::new()),
            file_transfer: Arc::new(FileTransferManager::new(
                FileTransferManager::default_download_dir(),
            )),
            remote_input: Arc::new(RemoteInputController::new()),
            sharing_direction: Mutex::new(SharingDirection::Idle),
            reverse_share_pending: Mutex::new(false),
        }
    }
}

#[tauri::command]
pub fn set_mic_permission_cmd(state: State<'_, FeatureState>, granted: bool) -> AudioStatus {
    state.audio.set_permission(granted);
    if granted {
        let _ = state.audio.start();
    }
    state.audio.status()
}

#[tauri::command]
pub fn set_mic_muted_cmd(
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    muted: bool,
) -> AudioStatus {
    state.audio.set_muted(muted);
    media
        .mic_enabled
        .store(!muted, std::sync::atomic::Ordering::SeqCst);
    crate::core::diag_log::log_diag(
        "",
        "",
        "audio",
        "set_mic_muted_cmd",
        &format!("muted={} mic_enabled={}", muted, !muted),
    );
    state.audio.status()
}

#[tauri::command]
pub fn get_audio_status_cmd(state: State<'_, FeatureState>) -> AudioStatus {
    state.audio.status()
}

#[tauri::command]
pub async fn send_chat_message_cmd(
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    sender_id: String,
    text: String,
    _authorized: bool,
) -> Result<ChatMessage, String> {
    // Authorization is derived from an active PeerSession and open WebRTC DataChannel.
    if media.session.lock().await.is_none() {
        return Err("No active remote session".to_string());
    }
    let dc = media
        .chat_dc
        .lock()
        .await
        .clone()
        .ok_or_else(|| "Chat DataChannel not connected".to_string())?;
    if dc.ready_state() != RTCDataChannelState::Open {
        return Err(format!(
            "Chat DataChannel not open ({:?})",
            dc.ready_state()
        ));
    }
    // Authorization is derived from the active open WebRTC DataChannel, never trusted from frontend.
    let mut msg = state.chat.create_outgoing(&sender_id, &text, true)?;
    let wire = serde_json::json!({
        "type": "chat.msg",
        "id": msg.id,
        "sender": msg.sender_id,
        "text": msg.text,
    })
    .to_string();
    dc.send_text(wire)
        .await
        .map_err(|e| format!("DataChannel send failed: {e}"))?;
    state.chat.mark_status(&msg.id, DeliveryStatus::Sent);
    msg.status = DeliveryStatus::Sent;
    crate::core::diag_log::log_diag(
        "",
        "",
        "chat",
        "send_chat_message_cmd",
        &format!("id={} sender={} status=sent", msg.id, sender_id),
    );
    Ok(msg)
}

#[tauri::command]
pub fn get_chat_messages_cmd(
    window: tauri::WebviewWindow,
    state: State<'_, FeatureState>,
) -> Vec<ChatMessage> {
    let _ = &window; // per-poll disk logging removed (was 2 writes/s of log noise)
    state.chat.list()
}

#[tauri::command]
pub async fn offer_file_transfer_cmd(
    app: tauri::AppHandle,
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    file_path: String,
) -> Result<FileTransferInfo, String> {
    use crate::webrtc::file_transfer::FileWirePacket;
    use tauri::Emitter;

    if media.session.lock().await.is_none() {
        return Err("No active remote session".to_string());
    }
    let dc = media
        .file_dc
        .lock()
        .await
        .clone()
        .ok_or_else(|| "File transfer DataChannel not connected".to_string())?;
    if dc.ready_state() != RTCDataChannelState::Open {
        return Err(format!(
            "File transfer DataChannel not open ({:?})",
            dc.ready_state()
        ));
    }

    let path = PathBuf::from(&file_path);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid file path".to_string())?
        .to_string();
    let (total_bytes, sha256_hex) = FileTransferManager::compute_file_sha256(&path)?;
    let transfer_id = format!(
        "tx-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis()
    );
    let info = FileTransferInfo {
        transfer_id: transfer_id.clone(),
        file_name: file_name.clone(),
        relative_path: file_name.clone(),
        total_bytes,
        transferred_bytes: 0,
        speed_bytes_per_sec: 0,
        sha256_hex: sha256_hex.clone(),
        direction: TransferDirection::Outgoing,
        status: TransferStatus::WaitingForAcceptance,
        sender_id: None,
        receiver_id: None,
        saved_path: None,
        error: None,
    };
    state.file_transfer.set_outgoing_path(&transfer_id, path);
    state.file_transfer.register_outgoing(info.clone());

    let offer_pkt = FileWirePacket::Offer {
        transfer_id: transfer_id.clone(),
        file_name,
        relative_path: info.relative_path.clone(),
        total_bytes,
        sha256_hex,
    };
    let bytes = serde_json::to_vec(&offer_pkt).map_err(|e| e.to_string())?;
    dc.send(&bytes.into())
        .await
        .map_err(|e| format!("Failed to send file offer: {e}"))?;
    let _ = app.emit("file-transfer-updated", info.clone());
    Ok(info)
}

#[tauri::command]
pub async fn respond_file_transfer_cmd(
    app: tauri::AppHandle,
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    transfer_id: String,
    accept: bool,
    save_path: Option<String>,
) -> Result<(), String> {
    use crate::webrtc::file_transfer::FileWirePacket;
    use tauri::Emitter;
    if accept {
        let has_dest = save_path
            .as_deref()
            .map(|p| !p.trim().is_empty())
            .unwrap_or(false);
        if !has_dest {
            crate::core::diag_log::log_diag(
                "",
                "",
                "file_transfer",
                "respond_file_transfer_cmd",
                &format!("transfer_id={transfer_id} accept=true rejected=missing_save_path"),
            );
            return Err("Receiver-selected destination path is required".to_string());
        }
    }
    crate::core::diag_log::log_diag(
        "",
        "",
        "file_transfer",
        "respond_file_transfer_cmd",
        &format!(
            "transfer_id={} accept={} has_save_path={}",
            transfer_id,
            accept,
            save_path
                .as_deref()
                .map(|p| !p.trim().is_empty())
                .unwrap_or(false)
        ),
    );

    if accept {
        let Some(ref p) = save_path else {
            return Err("Receiver must select a destination path".to_string());
        };
        if p.trim().is_empty() {
            return Err("Receiver must select a destination path".to_string());
        }
        state
            .file_transfer
            .accept_incoming_to_path(&transfer_id, Some(PathBuf::from(p)))?;
        if let Some(dc) = media.file_dc.lock().await.clone() {
            if dc.ready_state() == RTCDataChannelState::Open {
                let pkt = FileWirePacket::Accept {
                    transfer_id: transfer_id.clone(),
                };
                if let Ok(bytes) = serde_json::to_vec(&pkt) {
                    let _ = dc.send(&bytes.into()).await;
                }
            }
        }
    } else {
        state.file_transfer.reject_incoming(&transfer_id);
        if let Some(dc) = media.file_dc.lock().await.clone() {
            if dc.ready_state() == RTCDataChannelState::Open {
                let pkt = FileWirePacket::Reject {
                    transfer_id: transfer_id.clone(),
                };
                if let Ok(bytes) = serde_json::to_vec(&pkt) {
                    let _ = dc.send(&bytes.into()).await;
                }
            }
        }
    }
    if let Some(info) = state.file_transfer.get(&transfer_id) {
        let _ = app.emit("file-transfer-updated", info);
    }
    Ok(())
}

#[tauri::command]
pub async fn cancel_file_transfer_cmd(
    app: tauri::AppHandle,
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    transfer_id: String,
) -> Result<(), String> {
    use crate::webrtc::file_transfer::FileWirePacket;
    use tauri::Emitter;

    state.file_transfer.cancel_transfer(&transfer_id);
    if let Some(dc) = media.file_dc.lock().await.clone() {
        if dc.ready_state() == RTCDataChannelState::Open {
            let pkt = FileWirePacket::Cancel {
                transfer_id: transfer_id.clone(),
            };
            if let Ok(bytes) = serde_json::to_vec(&pkt) {
                let _ = dc.send(&bytes.into()).await;
            }
        }
    }
    if let Some(info) = state.file_transfer.get(&transfer_id) {
        let _ = app.emit("file-transfer-updated", info);
    }
    Ok(())
}

#[tauri::command]
pub fn diag_log_event_cmd(
    session_id: String,
    role: String,
    component: String,
    event: String,
    detail: String,
) {
    crate::core::diag_log::log_diag(&session_id, &role, &component, &event, &detail);
}

#[tauri::command]
pub fn export_diagnostics_cmd(
    media: State<'_, Arc<ActiveMediaState>>,
    save_path: Option<String>,
) -> Result<String, String> {
    let diag_json = media
        .diagnostics
        .lock()
        .map(|d| serde_json::to_string(&*d).unwrap_or_else(|_| "{}".to_string()))
        .unwrap_or_else(|_| "{}".to_string());
    crate::core::diag_log::export_diagnostics_bundle(save_path.map(PathBuf::from), &diag_json)
}

#[tauri::command]
pub fn list_file_transfers_cmd(state: State<'_, FeatureState>) -> Vec<FileTransferInfo> {
    state.file_transfer.list()
}

#[tauri::command]
pub fn open_received_file_cmd(
    state: State<'_, FeatureState>,
    transfer_id: String,
) -> Result<(), String> {
    let info = state
        .file_transfer
        .get(&transfer_id)
        .ok_or_else(|| "Transfer not found".to_string())?;
    if info.direction != TransferDirection::Incoming || info.status != TransferStatus::Completed {
        return Err("Only completed incoming files can be opened".to_string());
    }
    let path = info
        .saved_path
        .ok_or_else(|| "Saved path not recorded".to_string())?;
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(&path)
            .spawn()
            .map_err(|e| format!("Failed to open file: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub fn open_received_folder_cmd(
    state: State<'_, FeatureState>,
    transfer_id: String,
) -> Result<(), String> {
    let info = state
        .file_transfer
        .get(&transfer_id)
        .ok_or_else(|| "Transfer not found".to_string())?;
    if info.direction != TransferDirection::Incoming || info.status != TransferStatus::Completed {
        return Err("Only completed incoming folders can be opened".to_string());
    }
    let path = info
        .saved_path
        .ok_or_else(|| "Saved path not recorded".to_string())?;
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg(format!("/select,{}", path))
            .spawn()
            .map_err(|e| format!("Failed to open folder: {e}"))?;
    }
    Ok(())
}

#[tauri::command]
pub async fn request_reverse_share_cmd(
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
) -> Result<bool, String> {
    {
        let mut pending = state
            .reverse_share_pending
            .lock()
            .map_err(|_| "Lock poisoned")?;
        *pending = true;
    }
    let dc = media.chat_dc.lock().await.clone();
    if let Some(dc) = dc {
        let wire = serde_json::json!({ "type": "reverse.request" }).to_string();
        let _ = dc.send_text(wire).await;
    }
    crate::core::diag_log::log_diag("", "", "reverse", "reverse_request_sent", "ok");
    Ok(true)
}

#[tauri::command]
pub async fn respond_reverse_share_cmd(
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    accept: bool,
) -> Result<SharingDirection, String> {
    if let Ok(mut pending) = state.reverse_share_pending.lock() {
        *pending = false;
    }
    let dc = media.chat_dc.lock().await.clone();
    if let Some(dc) = dc {
        let wire = serde_json::json!({ "type": "reverse.respond", "accept": accept }).to_string();
        let _ = dc.send_text(wire).await;
    }
    let mut dir = state
        .sharing_direction
        .lock()
        .map_err(|_| "Lock poisoned")?;
    if accept {
        *dir = match *dir {
            SharingDirection::HostToViewer | SharingDirection::Idle => {
                SharingDirection::ViewerToHost
            }
            SharingDirection::ViewerToHost => SharingDirection::HostToViewer,
        };
    }
    Ok(*dir)
}

#[tauri::command]
pub fn get_sharing_direction_cmd(state: State<'_, FeatureState>) -> SharingDirection {
    state
        .sharing_direction
        .lock()
        .map(|d| *d)
        .unwrap_or(SharingDirection::Idle)
}

#[tauri::command]
pub async fn set_remote_control_enabled_cmd(
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    enabled: bool,
) -> Result<bool, String> {
    state.remote_input.set_enabled(enabled);
    if let Some(dc) = media.chat_dc.lock().await.clone() {
        if dc.ready_state() == RTCDataChannelState::Open {
            let msg = serde_json::json!({
                "type": "control.perm",
                "enabled": enabled,
            })
            .to_string();
            let _ = dc.send_text(msg).await;
        }
    }
    Ok(state.remote_input.is_enabled())
}

#[tauri::command]
pub fn get_remote_control_enabled_cmd(state: State<'_, FeatureState>) -> bool {
    state.remote_input.is_enabled()
}

#[tauri::command]
pub async fn send_remote_input_cmd(
    media: State<'_, Arc<ActiveMediaState>>,
    event: RemoteInputEvent,
) -> Result<(), String> {
    // Authorization is derived from an active PeerSession and open WebRTC DataChannel.
    if media.session.lock().await.is_none() {
        return Err("No active remote session".to_string());
    }
    let dc = media
        .chat_dc
        .lock()
        .await
        .clone()
        .ok_or_else(|| "Control DataChannel not connected".to_string())?;
    if dc.ready_state() != RTCDataChannelState::Open {
        return Err(format!(
            "Control DataChannel not open ({:?})",
            dc.ready_state()
        ));
    }
    let wire = serde_json::json!({
        "type": "input.event",
        "event": event,
    })
    .to_string();
    dc.send_text(wire)
        .await
        .map(|_| ())
        .map_err(|e| format!("Control DataChannel send failed: {e}"))
}

#[tauri::command]
pub fn set_mic_enabled_cmd(media: State<'_, Arc<ActiveMediaState>>, enabled: bool) -> bool {
    use std::sync::atomic::Ordering;
    media.mic_enabled.store(enabled, Ordering::SeqCst);
    media.mic_enabled.load(Ordering::SeqCst)
}

#[tauri::command]
pub async fn send_viewer_cursor_cmd(
    media: State<'_, Arc<ActiveMediaState>>,
    x_norm: f64,
    y_norm: f64,
    visible: bool,
) -> Result<(), String> {
    if let Some(dc) = media.chat_dc.lock().await.clone() {
        if dc.ready_state() == RTCDataChannelState::Open {
            let wire = serde_json::json!({
                "type": "cursor.viewer",
                "x_norm": x_norm.clamp(0.0, 1.0),
                "y_norm": y_norm.clamp(0.0, 1.0),
                "visible": visible,
            })
            .to_string();
            let _ = dc.send_text(wire).await;
        }
    }
    Ok(())
}

#[derive(serde::Serialize)]
pub struct AudioDeviceLists {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
}

#[tauri::command]
pub fn list_audio_devices_cmd() -> AudioDeviceLists {
    let (inputs, outputs) = crate::webrtc::audio::list_audio_devices();
    AudioDeviceLists { inputs, outputs }
}

#[tauri::command]
pub async fn set_speaker_muted_cmd(
    state: State<'_, FeatureState>,
    media: State<'_, Arc<ActiveMediaState>>,
    muted: bool,
) -> Result<AudioStatus, String> {
    if let Some(session) = media.session.lock().await.as_ref() {
        session
            .speaker_muted
            .store(muted, std::sync::atomic::Ordering::SeqCst);
    }
    crate::core::diag_log::log_diag(
        "",
        "",
        "audio",
        "set_speaker_muted_cmd",
        &format!("speaker_muted={muted}"),
    );
    Ok(AudioStatus {
        muted,
        ..state.audio.status()
    })
}

#[tauri::command]
pub async fn open_session_window_cmd(
    app: tauri::AppHandle,
    session_id: String,
    role: String,
    local_id: Option<String>,
    remote_id: Option<String>,
) -> Result<(), String> {
    use tauri::Manager;
    if let Some(existing) = app.get_webview_window("remote-session") {
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(());
    }
    let init_script = format!(
        "window.__DESKSTREAM_SESSION__ = {{ sessionId: {:?}, role: {:?}, localId: {:?}, remoteId: {:?} }};",
        session_id,
        role,
        local_id.unwrap_or_default(),
        remote_id.unwrap_or_default(),
    );
    let is_host = role == "host";
    let mut builder = tauri::WebviewWindowBuilder::new(
        &app,
        "remote-session",
        tauri::WebviewUrl::App("session.html".into()),
    )
    .title(if is_host {
        "Deskstream Host Controls"
    } else {
        "Deskstream - Active Remote Session"
    })
    .inner_size(
        if is_host { 38.0 } else { 1280.0 },
        if is_host { 60.0 } else { 800.0 },
    )
    .resizable(!is_host)
    .initialization_script(&init_script);
    if is_host {
        builder = builder
            .decorations(false)
            .always_on_top(true)
            .skip_taskbar(true);
    }
    builder
        .build()
        .map_err(|e| format!("Failed to open session window: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn close_session_window_cmd(app: tauri::AppHandle) -> Result<(), String> {
    crate::core::diag_log::log_diag("", "", "window", "close_session_window_cmd", "requested");
    use tauri::Manager;
    for label in [
        "remote-session",
        "remote-chat",
        "chat-bubble",
        "remote-file-transfer",
    ] {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.destroy();
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn open_chat_window_cmd(
    app: tauri::AppHandle,
    session_id: String,
    local_id: Option<String>,
    remote_id: Option<String>,
) -> Result<(), String> {
    use tauri::Manager;
    if let Some(existing) = app.get_webview_window("remote-chat") {
        let _ = existing.show();
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        if let Some(bubble) = app.get_webview_window("chat-bubble") {
            let _ = bubble.hide();
        }
        return Ok(());
    }
    let init_script = format!(
        "window.__DESKSTREAM_SESSION__ = {{ mode: \"chat\", sessionId: {:?}, role: \"host\", localId: {:?}, remoteId: {:?} }};",
        session_id,
        local_id.unwrap_or_default(),
        remote_id.unwrap_or_default(),
    );
    let win = tauri::WebviewWindowBuilder::new(
        &app,
        "remote-chat",
        tauri::WebviewUrl::App("session.html?mode=chat".into()),
    )
    .title("Deskstream Chat")
    .inner_size(340.0, 500.0)
    .min_inner_size(280.0, 360.0)
    .decorations(false)
    .always_on_top(true)
    .resizable(true)
    .initialization_script(&init_script)
    .build()
    .map_err(|e| format!("Failed to open chat window: {e}"))?;
    if let Ok(Some(monitor)) = win.current_monitor() {
        let scale = monitor.scale_factor();
        let work = monitor.work_area();
        let x = (work.position.x as f64 + work.size.width as f64 - 360.0 * scale)
            .max(work.position.x as f64);
        let y = (work.position.y as f64 + (work.size.height as f64 - 500.0 * scale) / 2.0)
            .max(work.position.y as f64);
        let _ = win.set_position(tauri::PhysicalPosition::new(x as i32, y as i32));
    }
    if let Some(bubble) = app.get_webview_window("chat-bubble") {
        let _ = bubble.hide();
    }
    Ok(())
}

#[tauri::command]
pub async fn close_chat_window_cmd(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(win) = app.get_webview_window("remote-chat") {
        let _ = win.hide();
    }
    Ok(())
}

#[tauri::command]
pub async fn open_chat_bubble_cmd(
    app: tauri::AppHandle,
    session_id: String,
    local_id: Option<String>,
    remote_id: Option<String>,
) -> Result<(), String> {
    use tauri::Manager;
    if let Some(existing) = app.get_webview_window("chat-bubble") {
        let _ = existing.show();
        return Ok(());
    }
    let init_script = format!(
        "window.__DESKSTREAM_SESSION__ = {{ mode: \"bubble\", sessionId: {:?}, role: \"host\", localId: {:?}, remoteId: {:?} }};",
        session_id,
        local_id.unwrap_or_default(),
        remote_id.unwrap_or_default(),
    );
    tauri::WebviewWindowBuilder::new(
        &app,
        "chat-bubble",
        tauri::WebviewUrl::App("session.html?mode=bubble".into()),
    )
    .title("Deskstream Chat Notification")
    .inner_size(48.0, 48.0)
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .transparent(true)
    .initialization_script(&init_script)
    .build()
    .map_err(|e| format!("Failed to open chat bubble: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn close_chat_bubble_cmd(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(win) = app.get_webview_window("chat-bubble") {
        let _ = win.hide();
    }
    Ok(())
}

#[tauri::command]
pub async fn open_file_transfer_window_cmd(
    app: tauri::AppHandle,
    remote_id: Option<String>,
) -> Result<(), String> {
    use tauri::Manager;
    if let Some(existing) = app.get_webview_window("remote-file-transfer") {
        let _ = existing.show();
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(());
    }
    let init_script = format!(
        "window.__DESKSTREAM_SESSION__ = {{ mode: \"file-transfer\", remoteId: {:?} }};",
        remote_id.unwrap_or_default(),
    );
    crate::core::diag_log::log_diag(
        "",
        "",
        "file_transfer",
        "file_popup_open_begin",
        "window=remote-file-transfer",
    );
    tauri::WebviewWindowBuilder::new(
        &app,
        "remote-file-transfer",
        tauri::WebviewUrl::App("session.html?mode=file-transfer".into()),
    )
    .title("Deskstream File Transfer")
    .inner_size(380.0, 320.0)
    .min_inner_size(320.0, 260.0)
    .decorations(false)
    .always_on_top(true)
    .resizable(true)
    .initialization_script(&init_script)
    .build()
    .map_err(|e| format!("Failed to open file transfer window: {e}"))?;
    Ok(())
}

#[tauri::command]
pub async fn close_file_transfer_window_cmd(app: tauri::AppHandle) -> Result<(), String> {
    use tauri::Manager;
    if let Some(win) = app.get_webview_window("remote-file-transfer") {
        let _ = win.hide();
    }
    Ok(())
}
