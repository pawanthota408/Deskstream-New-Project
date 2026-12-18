use tauri::State;

use crate::network::manager::{NetworkConfig, NetworkManagerState};
use crate::webrtc::prototype::{run_webrtc_prototype, WebRtcPrototypeReport};

#[tauri::command]
pub fn get_network_config_cmd(
    state: State<'_, NetworkManagerState>,
) -> Result<NetworkConfig, String> {
    state
        .config
        .lock()
        .map(|c| c.clone())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_network_config_cmd(
    config: NetworkConfig,
    state: State<'_, NetworkManagerState>,
) -> Result<NetworkConfig, String> {
    config.validate()?;
    let mut guard = state.config.lock().map_err(|e| e.to_string())?;
    *guard = config.clone();
    Ok(config)
}

#[tauri::command]
pub async fn run_network_diagnostic_cmd(
    state: State<'_, NetworkManagerState>,
) -> Result<WebRtcPrototypeReport, String> {
    let rtc_cfg = {
        let guard = state.config.lock().map_err(|e| e.to_string())?;
        guard.to_webrtc_config()
    };
    run_webrtc_prototype(rtc_cfg, 256 * 1024, 15).await
}
