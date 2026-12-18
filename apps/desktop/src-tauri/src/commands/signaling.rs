use std::sync::Arc;
use tauri::{AppHandle, State};

use crate::commands::webrtc::ActiveMediaState;
use crate::core::identity::{
    load_or_create_auth_secret, load_or_create_identity, normalize_device_id,
};
use crate::signaling::client::{connect_and_register, SignalingState, SignalingStatus};

#[tauri::command]
pub async fn connect_signaling_cmd(
    app: AppHandle,
    url: String,
    state: State<'_, Arc<SignalingState>>,
    media: State<'_, Arc<ActiveMediaState>>,
) -> Result<SignalingStatus, String> {
    let id = load_or_create_identity();
    let canonical_id = normalize_device_id(&id.device_id).unwrap_or(id.device_id);
    let auth_token = load_or_create_auth_secret()?;
    connect_and_register(
        app,
        Arc::clone(&state),
        Some(Arc::clone(&media)),
        url,
        canonical_id,
        auth_token,
    )
    .await?;
    let st = state.status.lock().await;
    Ok(st.clone())
}

#[tauri::command]
pub async fn send_signaling_cmd(
    payload: String,
    state: State<'_, Arc<SignalingState>>,
) -> Result<(), String> {
    let guard = state.outbound_tx.lock().await;
    if let Some(tx) = guard.as_ref() {
        tx.send(payload).map_err(|e| e.to_string())
    } else {
        Err("Not connected to signaling server".to_string())
    }
}

#[tauri::command]
pub async fn get_signaling_status_cmd(
    state: State<'_, Arc<SignalingState>>,
) -> Result<SignalingStatus, String> {
    let st = state.status.lock().await;
    Ok(st.clone())
}
