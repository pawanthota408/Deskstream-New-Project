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
