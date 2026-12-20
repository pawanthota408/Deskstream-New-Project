pub mod commands;
pub mod core;
pub mod network;
pub mod platform;
pub mod signaling;
pub mod webrtc;

use tracing_subscriber::EnvFilter;

/// Initializes structured logging and launches the Tauri v2 application.
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(true)
        .try_init();

    let app_config = core::config::AppConfig::from_env();
    tracing::info!(
        version = %app_config.version,
        environment = %app_config.environment,
        "Starting Deskstream native backend"
    );

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(app_config)
        .manage(core::session::SessionState::default())
        .manage(commands::features::FeatureState::default())
        .manage(std::sync::Arc::new(
            commands::webrtc::ActiveMediaState::default(),
        ))
        .manage(std::sync::Arc::new(
            platform::frame_store::LatestFrameStore::default(),
        ))
        .manage(network::manager::NetworkManagerState::default())
        .manage(std::sync::Arc::new(
            signaling::client::SignalingState::default(),
        ))
        .invoke_handler(tauri::generate_handler![
            commands::capture::list_monitors_cmd,
            commands::capture::get_quality_profiles_cmd,
            commands::capture::get_latest_remote_frame_cmd,
            commands::capture::get_frame_ws_port_cmd,
            core::video_diag::report_viewer_render_stats_cmd,
            commands::health::health_check,
            commands::network::get_network_config_cmd,
            commands::network::update_network_config_cmd,
            commands::network::run_network_diagnostic_cmd,
            commands::session::get_device_identity_cmd,
            commands::session::get_session_permissions_cmd,
            commands::session::update_session_permissions_cmd,
            commands::signaling::connect_signaling_cmd,
            commands::signaling::send_signaling_cmd,
            commands::signaling::get_signaling_status_cmd,
            commands::webrtc::run_webrtc_prototype_cmd,
            commands::webrtc::start_webrtc_session_cmd,
            commands::webrtc::set_video_quality_cmd,
            commands::webrtc::handle_webrtc_signal_cmd,
            commands::webrtc::stop_webrtc_session_cmd,
            commands::webrtc::get_media_diagnostics_cmd,
            commands::features::set_mic_permission_cmd,
            commands::features::set_mic_muted_cmd,
            commands::features::get_audio_status_cmd,
            commands::features::send_chat_message_cmd,
            commands::features::get_chat_messages_cmd,
            commands::features::offer_file_transfer_cmd,
            commands::features::respond_file_transfer_cmd,
            commands::features::cancel_file_transfer_cmd,
            commands::features::list_file_transfers_cmd,
            commands::features::open_received_file_cmd,
            commands::features::open_received_folder_cmd,
            commands::features::diag_log_event_cmd,
            commands::features::export_diagnostics_cmd,
            commands::features::request_reverse_share_cmd,
            commands::features::respond_reverse_share_cmd,
            commands::features::get_sharing_direction_cmd,
            commands::features::set_remote_control_enabled_cmd,
            commands::features::get_remote_control_enabled_cmd,
            commands::features::send_remote_input_cmd,
            commands::features::send_viewer_cursor_cmd,
            commands::features::set_mic_enabled_cmd,
            commands::features::list_audio_devices_cmd,
            commands::features::set_speaker_muted_cmd,
            commands::features::open_session_window_cmd,
            commands::features::close_session_window_cmd,
            commands::features::open_chat_window_cmd,
            commands::features::close_chat_window_cmd,
            commands::features::open_chat_bubble_cmd,
            commands::features::close_chat_bubble_cmd,
            commands::features::open_file_transfer_window_cmd,
            commands::features::close_file_transfer_window_cmd
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
