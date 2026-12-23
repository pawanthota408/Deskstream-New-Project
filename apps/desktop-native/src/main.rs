#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
mod file_transfer;
mod mp4_muxer;
mod platform;
mod signaling;
mod webrtc;
mod webrtc_engine;

use eframe::egui::{
    self, Align, Color32, Rounding, FontId, Frame, Layout, Margin, RichText, Stroke, Vec2,
};
use platform::frame_store::LatestFrameStore;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum NavTab {
    NewSession,
    RecentSessions,
    Settings,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConnectMode {
    Desktop,
    ViewOnly,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ViewScreen {
    Dashboard,
    ActiveSession,
}

struct RecentSession {
    name: &'static str,
    ip: &'static str,
    when: &'static str,
    badge_color: Color32,
    badge_label: &'static str,
}

struct DeskStreamNativeApp {
    tab: NavTab,
    settings_tab: usize,
    set_start_windows: bool,
    set_start_minimized: bool,
    set_notifications: bool,
    set_saved_flash: f64,
    account_email_input: String,
    account_password_input: String,
    account_name_input: String,
    account_signup_mode: bool,
    account_auth_msg: Option<(String, bool)>,
    account_signed_in_email: Option<String>,
    return_to_plans: bool,
    selected_plan_slug: Option<String>,
    selected_plan_label: String,
    remote_plans: Vec<core::device_sync::PlanInfo>,
    plans_loaded: bool,
    plans_error: Option<String>,
    payment_confirmed: bool,
    payment_ref_input: String,
    activation_key_input: String,
    license_key_input: String,
    license_active: bool,
    license_status_msg: Option<String>,
    /// Screen recording settings & state
    rec_enabled: bool,
    rec_use_custom_path: bool,
    rec_custom_path: String,
    rec_audio_mode: usize, // 0 = disabled, 1 = default
    rec_mic_mode: usize,   // 0 = disabled, 1 = default
    rec_stop: Option<Arc<std::sync::atomic::AtomicBool>>,
    rec_path: Option<std::path::PathBuf>,
    rec_status: Option<String>,
    show_swap_request_modal: bool,
    swap_status_msg: Option<String>,
    host_menu_open: bool,
    last_viewer_clip: String,
    last_clip_poll: f64,
    screen: ViewScreen,
    mode: ConnectMode,
    local_id: String,
    local_alias: String,
    editing_alias: bool,
    remote_id_input: String,
    status_text: String,
    /// Feedback for the Connect button (kept separate from the local-device status line).
    /// (text, is_error)
    connect_msg: Option<(String, bool)>,
    /// Last presence.status reply: (canonical target id, online)
    presence: Option<(String, bool)>,
    /// Last presence.lookup we sent: (canonical target id, egui time)
    lookup_sent: Option<(String, f64)>,
    signal_tx: tokio::sync::mpsc::UnboundedSender<signaling::SignalCmd>,
    signal_rx: std::sync::mpsc::Receiver<signaling::SignalEvent>,
    signal_online: bool,
    incoming_session_id: String,
    incoming_caller_id: String,
    show_incoming_modal: bool,
    perm_view: bool,
    perm_control: bool,
    perm_file: bool,
    remember_choice: bool,
    copied_flash: f64,
    fit_mode_fill: bool,
    remote_texture: Option<egui::TextureHandle>,
    logo_texture: Option<egui::TextureHandle>,
    fss_texture: Option<egui::TextureHandle>,
    remote_resolution: String,
    rendered_frames: u64,
    show_chat_panel: bool,
    mic_enabled: bool,
    speaker_muted: bool,
    chat_input: String,
    chat_messages: Vec<(String, String)>,
    recents: Vec<RecentSession>,
    rt: Arc<tokio::runtime::Runtime>,
    frame_store: Arc<LatestFrameStore>,
    last_frame_seq: u64,
    active_session_id: String,
    is_caller: bool,
    webrtc_handle: Option<Arc<webrtc_engine::NativeWebRtcHandle>>,
    /// Signals that arrive while the peer connection is still being built (the handle is only
    /// published on the next UI tick). Replayed in order once it exists.
    pending_answer: Option<String>,
    pending_ice: Vec<serde_json::Value>,
    webrtc_init_tx: std::sync::mpsc::Sender<Result<Arc<webrtc_engine::NativeWebRtcHandle>, String>>,
    webrtc_init_rx: std::sync::mpsc::Receiver<Result<Arc<webrtc_engine::NativeWebRtcHandle>, String>>,
    chat_in_tx: std::sync::mpsc::Sender<(String, String)>,
    chat_in_rx: std::sync::mpsc::Receiver<(String, String)>,
    /// File/folder transfer state
    show_file_menu: bool,
    incoming_file: Option<(String, String, bool, u64)>, // (id, name, is_folder, size)
    active_recv_file: Option<(String, String, bool, std::path::PathBuf, std::fs::File, u64)>,
    pending_send_file: Option<(String, std::path::PathBuf, bool)>, // (id, path_or_zip, is_temp_zip)
    file_status: Option<String>,
    /// Distinct viewer & host cursor positions (normalized 0..1)
    viewer_cursor_norm: Option<(f64, f64)>,
    host_cursor_norm: Option<(f64, f64)>,
    last_sent_move_time: f64,
}

fn load_local_identity() -> (String, String) {
    let base = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let path = base.join("Deskstream").join("native_device_id.json");
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            let id = v
                .get("device_id")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            let name = v
                .get("device_name")
                .and_then(|x| x.as_str())
                .unwrap_or("This PC")
                .to_string();
            if id.len() == 9 && id.chars().all(|c| c.is_ascii_digit()) {
                let fmt = format!("{} {} {}", &id[0..3], &id[3..6], &id[6..9]);
                return (fmt, name);
            }
        }
    }
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "DeskStream-PC".to_string());
    // Generate and persist a 9-digit Device ID if none exists yet.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(123_456_789);
    let pid = std::process::id() as u64;
    let num = ((nanos ^ (pid << 16)) % 900_000_000) + 100_000_000;
    let id = format!("{num:09}");
    let _ = std::fs::create_dir_all(base.join("Deskstream"));
    let json = serde_json::json!({
        "device_id": id,
        "device_name": host,
    });
    let _ = std::fs::write(&path, json.to_string());
    let fmt = format!("{} {} {}", &id[0..3], &id[3..6], &id[6..9]);
    (fmt, host)
}

impl Default for DeskStreamNativeApp {
    fn default() -> Self {
        let (local_id, local_alias) = load_local_identity();
        let canonical_id = local_id.replace(' ', "");
        let (signal_tx, signal_rx) =
            signaling::spawn_signaling_worker(canonical_id, local_alias.clone());
        let rt = Arc::new(
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .expect("tokio runtime"),
        );
        let (webrtc_init_tx, webrtc_init_rx) = std::sync::mpsc::channel();
        let (chat_in_tx, chat_in_rx) = std::sync::mpsc::channel();
        platform::kbd_hook::start_hook();
        core::device_sync::spawn_device_sync(local_id.clone(), local_alias.clone());
        let saved_json: Option<serde_json::Value> = std::env::var("LOCALAPPDATA")
            .ok()
            .and_then(|b| std::fs::read_to_string(std::path::PathBuf::from(b).join("Deskstream").join("native_settings.json")).ok())
            .and_then(|s| serde_json::from_str(&s).ok());
        let saved_email = saved_json.as_ref().and_then(|v| v.get("account_email")).and_then(|x| x.as_str()).map(|s| s.to_string()).filter(|s| !s.is_empty());
        let saved_lic_key = saved_json.as_ref().and_then(|v| v.get("license_key")).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let saved_lic_active = saved_json.as_ref().and_then(|v| v.get("license_active")).and_then(|x| x.as_bool()).unwrap_or(false);
        let saved_plan_slug = saved_json.as_ref().and_then(|v| v.get("selected_plan_slug")).and_then(|x| x.as_str()).map(|s| s.to_string()).filter(|s| !s.is_empty());
        let saved_plan_label = saved_json.as_ref().and_then(|v| v.get("selected_plan_label")).and_then(|x| x.as_str()).unwrap_or("").to_string();
        Self {
            tab: NavTab::NewSession,
            settings_tab: 0,
            set_start_windows: true,
            set_start_minimized: false,
            set_notifications: true,
            set_saved_flash: 0.0,
            account_email_input: String::new(),
            account_password_input: String::new(),
            account_name_input: String::new(),
            account_signup_mode: false,
            account_auth_msg: None,
            account_signed_in_email: saved_email,
            return_to_plans: false,
            selected_plan_slug: saved_plan_slug,
            selected_plan_label: saved_plan_label,
            remote_plans: Vec::new(),
            plans_loaded: false,
            plans_error: None,
            payment_confirmed: false,
            payment_ref_input: String::new(),
            activation_key_input: String::new(),
            license_key_input: saved_lic_key,
            license_active: saved_lic_active,
            license_status_msg: None,
            rec_enabled: true,
            rec_use_custom_path: false,
            rec_custom_path: String::new(),
            rec_audio_mode: 1,
            rec_mic_mode: 1,
            rec_stop: None,
            rec_path: None,
            rec_status: None,
            show_swap_request_modal: false,
            swap_status_msg: None,
            host_menu_open: false,
            last_viewer_clip: String::new(),
            last_clip_poll: 0.0,
            screen: ViewScreen::Dashboard,
            mode: ConnectMode::Desktop,
            local_id,
            local_alias,
            editing_alias: false,
            remote_id_input: String::new(),
            status_text: "Connecting to signaling...".to_string(),
            connect_msg: None,
            presence: None,
            lookup_sent: None,
            signal_tx,
            signal_rx,
            signal_online: false,
            incoming_session_id: String::new(),
            incoming_caller_id: "Remote".to_string(),
            show_incoming_modal: false,
            perm_view: true,
            perm_control: true,
            perm_file: true,
            remember_choice: false,
            copied_flash: 0.0,
            fit_mode_fill: true,
            remote_texture: None,
            logo_texture: None,
            fss_texture: None,
            remote_resolution: "Waiting for remote frame...".to_string(),
            rendered_frames: 0,
            show_chat_panel: false,
            mic_enabled: true,
            speaker_muted: false,
            chat_input: String::new(),
            chat_messages: Vec::new(),
            recents: Vec::new(),
            rt,
            frame_store: Arc::new(LatestFrameStore::default()),
            last_frame_seq: 0,
            active_session_id: String::new(),
            is_caller: false,
            webrtc_handle: None,
            pending_answer: None,
            pending_ice: Vec::new(),
            webrtc_init_tx,
            webrtc_init_rx,
            chat_in_tx,
            chat_in_rx,
            show_file_menu: false,
            incoming_file: None,
            active_recv_file: None,
            pending_send_file: None,
            file_status: None,
            viewer_cursor_norm: None,
            host_cursor_norm: None,
            last_sent_move_time: 0.0,
        }
    }
}

const ACCENT_RED: Color32 = Color32::from_rgb(225, 45, 57);
const ACCENT_RED_SOFT: Color32 = Color32::from_rgb(254, 242, 242);
const GREEN_OK: Color32 = Color32::from_rgb(22, 163, 74);
const BG_PAGE: Color32 = Color32::from_rgb(244, 246, 250);
const BG_CARD: Color32 = Color32::WHITE;
const BORDER_LIGHT: Color32 = Color32::from_rgb(226, 232, 240);
const TEXT_DARK: Color32 = Color32::from_rgb(15, 23, 42);
const TEXT_MUTED: Color32 = Color32::from_rgb(100, 116, 139);

fn is_device_id(s: &str) -> bool {
    s.len() == 9 && s.chars().all(|c| c.is_ascii_digit())
}

fn fmt_id(s: &str) -> String {
    if is_device_id(s) {
        format!("{} {} {}", &s[0..3], &s[3..6], &s[6..9])
    } else {
        s.to_string()
    }
}

fn card_frame() -> Frame {
    Frame::none()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0, BORDER_LIGHT))
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::same(18.0))
}

impl DeskStreamNativeApp {
    fn render_sidebar(&mut self, ui: &mut egui::Ui) {
        ui.vertical(|ui| {
            ui.add_space(6.0);
            // Brand header (official DeskStream logo)
            if self.fss_texture.is_none() {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [68, 42],
                    include_bytes!("../assets/fss_logo.rgba"),
                );
                self.fss_texture = Some(ui.ctx().load_texture(
                    "fss_logo",
                    img,
                    egui::TextureOptions::LINEAR,
                ));
            }
            if self.logo_texture.is_none() {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [190, 60],
                    include_bytes!("../assets/logo_wide.rgba"),
                );
                self.logo_texture = Some(ui.ctx().load_texture(
                    "deskstream_logo",
                    img,
                    egui::TextureOptions::LINEAR,
                ));
            }
            if let Some(logo) = &self.logo_texture {
                ui.add(egui::Image::new(logo).fit_to_exact_size(Vec2::new(186.0, 58.0)));
            }
            ui.add_space(12.0);

            let nav_items = [
                (NavTab::NewSession, "  New Session"),
                (NavTab::RecentSessions, "  Recent Sessions"),
            ];
            for (tab, label) in nav_items {
                self.nav_button(ui, tab, label);
                ui.add_space(6.0);
            }

            ui.add_space(10.0);
            ui.separator();
            ui.add_space(10.0);

            self.nav_button(ui, NavTab::Settings, "  Settings");
            ui.add_space(6.0);
            self.nav_button(ui, NavTab::About, "  About");

            let remaining = (ui.available_height() - 125.0).max(16.0);
            ui.add_space(remaining);
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                let navy = Color32::from_rgb(15, 23, 62);
                card_frame().inner_margin(Margin::same(12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new("Powered by").size(10.5).color(TEXT_MUTED));
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if let Some(fss) = &self.fss_texture {
                                ui.add(egui::Image::new(fss).fit_to_exact_size(Vec2::new(40.0, 25.0)));
                                ui.add_space(2.0);
                            }
                            ui.label(RichText::new("FSS").size(20.0).strong().color(navy));
                        });
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new("Friends Software Solutions")
                                .size(11.5)
                                .strong()
                                .color(navy),
                        );
                        ui.label(
                            RichText::new("Your Friendly IT Partner.")
                                .size(10.0)
                                .italics()
                                .color(TEXT_MUTED),
                        );
                    });
                });
            });
        });
    }

    fn nav_button(&mut self, ui: &mut egui::Ui, tab: NavTab, label: &str) {
        let active = self.tab == tab;
        let fill = if active { ACCENT_RED_SOFT } else { BG_CARD };
        let text_color = if active { ACCENT_RED } else { TEXT_DARK };
        let stroke = if active {
            Stroke::new(1.0, Color32::from_rgb(254, 202, 202))
        } else {
            Stroke::new(1.0, BORDER_LIGHT)
        };
        let btn = egui::Button::new(RichText::new(label).size(13.5).color(text_color))
            .fill(fill)
            .stroke(stroke)
            .rounding(Rounding::same(8.0))
            .min_size(Vec2::new(ui.available_width(), 38.0));
        if ui.add(btn).clicked() {
            self.tab = tab;
        }
    }

    fn save_settings_to_disk(&self) {
        let base = std::env::var("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        let dir = base.join("Deskstream");
        let _ = std::fs::create_dir_all(&dir);
        let json = serde_json::json!({
            "start_windows": self.set_start_windows,
            "start_minimized": self.set_start_minimized,
            "notifications": self.set_notifications,
            "perm_view": self.perm_view,
            "perm_control": self.perm_control,
            "perm_file": self.perm_file,
            "mic_enabled": self.mic_enabled,
            "speaker_muted": self.speaker_muted,
            "fit_mode_fill": self.fit_mode_fill,
            "account_email": self.account_signed_in_email,
            "license_key": self.license_key_input,
            "license_active": self.license_active,
            "selected_plan_slug": self.selected_plan_slug,
            "selected_plan_label": self.selected_plan_label,
        });
        let _ = std::fs::write(dir.join("native_settings.json"), json.to_string());
    }

    fn apply_autostart(&self) {
        let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
        if self.set_start_windows {
            if let Ok(exe) = std::env::current_exe() {
                let _ = std::process::Command::new("reg")
                    .args([
                        "add",
                        key,
                        "/v",
                        "DeskStream Native",
                        "/t",
                        "REG_SZ",
                        "/d",
                        &format!("\"{}\"", exe.to_string_lossy()),
                        "/f",
                    ])
                    .status();
            }
        } else {
            let _ = std::process::Command::new("reg")
                .args(["delete", key, "/v", "DeskStream Native", "/f"])
                .status();
        }
    }

    fn recording_dir(&self) -> std::path::PathBuf {
        if self.rec_use_custom_path && !self.rec_custom_path.trim().is_empty() {
            std::path::PathBuf::from(self.rec_custom_path.trim())
        } else {
            let home = std::env::var("USERPROFILE")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|_| std::env::temp_dir());
            home.join("Videos").join("DeskStream").join("screen recordings")
        }
    }

    fn toggle_screen_recording(&mut self) {
        if let Some(stop) = self.rec_stop.take() {
            stop.store(true, std::sync::atomic::Ordering::Relaxed);
            let msg = if let Some(p) = self.rec_path.take() {
                format!("Recording stopped and saved to {}", p.display())
            } else {
                "Recording stopped and saved.".to_string()
            };
            self.rec_status = Some(msg);
            return;
        }
        if !self.rec_enabled {
            self.rec_status = Some("Enable Screen Recording first.".to_string());
            return;
        }
        let dir = self.recording_dir();
        let _ = std::fs::create_dir_all(&dir);
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let out_file = dir.join(format!("deskstream_rec_{ts}.mp4"));
        let record_mic = self.rec_mic_mode == 1;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shared_audio: Arc<std::sync::Mutex<(u32, u16, Vec<i16>)>> =
            Arc::new(std::sync::Mutex::new((48000, 1, Vec::new())));
        let audio_done = Arc::new(std::sync::atomic::AtomicBool::new(!record_mic));
        if record_mic {
            let stop_a = Arc::clone(&stop);
            let audio_c = Arc::clone(&shared_audio);
            let done_a = Arc::clone(&audio_done);
            std::thread::spawn(move || {
                use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
                let host = cpal::default_host();
                let Some(device) = host.default_input_device() else {
                    done_a.store(true, std::sync::atomic::Ordering::Relaxed);
                    return;
                };
                let Ok(cfg) = device.default_input_config() else {
                    done_a.store(true, std::sync::atomic::Ordering::Relaxed);
                    return;
                };
                let sample_rate = cfg.sample_rate().0;
                let channels = cfg.channels();
                if let Ok(mut g) = audio_c.lock() {
                    g.0 = sample_rate;
                    g.1 = channels;
                }
                let err_fn = |e| eprintln!("rec audio err: {e}");
                let audio_cb = Arc::clone(&audio_c);
                let stream = match cfg.sample_format() {
                    cpal::SampleFormat::F32 => device.build_input_stream(
                        &cfg.into(),
                        move |data: &[f32], _| {
                            if let Ok(mut g) = audio_cb.lock() {
                                for &s in data { g.2.push((s.clamp(-1.0, 1.0) * 32767.0) as i16); }
                            }
                        },
                        err_fn,
                        None,
                    ),
                    cpal::SampleFormat::I16 => device.build_input_stream(
                        &cfg.into(),
                        move |data: &[i16], _| {
                            if let Ok(mut g) = audio_cb.lock() { g.2.extend_from_slice(data); }
                        },
                        err_fn,
                        None,
                    ),
                    cpal::SampleFormat::U16 => device.build_input_stream(
                        &cfg.into(),
                        move |data: &[u16], _| {
                            if let Ok(mut g) = audio_cb.lock() {
                                for &s in data { g.2.push(s as i16 - i16::MIN); }
                            }
                        },
                        err_fn,
                        None,
                    ),
                    _ => {
                        done_a.store(true, std::sync::atomic::Ordering::Relaxed);
                        return;
                    }
                };
                if let Ok(s) = stream {
                    let _ = s.play();
                    while !stop_a.load(std::sync::atomic::Ordering::Relaxed) {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    drop(s);
                }
                done_a.store(true, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let stop_t = Arc::clone(&stop);
        let audio_v = Arc::clone(&shared_audio);
        let done_v = Arc::clone(&audio_done);
        let out_t = out_file.clone();
        std::thread::spawn(move || {
            let fps = 30u32;
            let mut worker = platform::capture::ContinuousCaptureWorker::start(fps);
            let mut encoder: Option<platform::encoder::MfH264Encoder> = None;
            let mut muxer: Option<mp4_muxer::SimpleMp4Muxer> = None;
            let mut nv12_buf: Vec<u8> = Vec::new();
            let mut frame_idx = 0u64;
            while !stop_t.load(std::sync::atomic::Ordering::Relaxed) {
                if let Some(frame) = worker.pop_frame() {
                    let w = frame.width as u32;
                    let h = frame.height as u32;
                    if encoder.is_none() {
                        encoder = platform::encoder::MfH264Encoder::new(w, h, fps, 6_000_000).ok();
                        muxer = Some(mp4_muxer::SimpleMp4Muxer::new(w as u16, h as u16, fps));
                    }
                    if let (Some(enc), Some(mx)) = (encoder.as_ref(), muxer.as_mut()) {
                        platform::capture::bgra_to_nv12_into(&frame.bgra, w as usize, h as usize, &mut nv12_buf);
                        if let Ok(aus) = enc.encode_nv12(&nv12_buf, frame_idx) {
                            frame_idx += 1;
                            for au in aus {
                                mx.push_annexb(&au);
                            }
                        }
                    }
                } else {
                    std::thread::sleep(std::time::Duration::from_millis(8));
                }
            }
            worker.stop();
            // Wait briefly for the audio thread to finish flushing
            for _ in 0..50 {
                if done_v.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if let Some(mut mx) = muxer {
                if let Ok(g) = audio_v.lock() {
                    if !g.2.is_empty() {
                        mx.set_audio_pcm(g.0, g.1, &g.2);
                    }
                }
                let _ = mx.write_to_file(&out_t);
            }
        });
        self.rec_stop = Some(stop);
        self.rec_path = Some(out_file.clone());
        self.rec_status = Some(format!("Recording combined Video+Audio MP4 to {}", out_file.display()));
    }

    fn render_recent_sessions_page(&mut self, ui: &mut egui::Ui) {
        card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Recent Sessions").size(20.0).strong().color(TEXT_DARK));
            ui.add_space(4.0);
            ui.label(
                RichText::new("Devices you have connected to from this PC.")
                    .size(12.5)
                    .color(TEXT_MUTED),
            );
            ui.add_space(16.0);
            if self.recents.is_empty() {
                ui.label(
                    RichText::new("No recent sessions yet. Go to New Session and enter a Remote ID to connect.")
                        .size(13.5)
                        .color(TEXT_MUTED),
                );
            } else {
                for item in &self.recents {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(item.name).strong().color(TEXT_DARK));
                        ui.label(RichText::new(item.ip).color(TEXT_MUTED));
                        ui.label(RichText::new(item.when).size(12.0).color(TEXT_MUTED));
                    });
                    ui.add_space(6.0);
                }
            }
        });
    }

    fn toggle_row(ui: &mut egui::Ui, title: &str, desc: &str, value: &mut bool) {
        Frame::none()
            .fill(Color32::from_rgb(248, 250, 252))
            .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::symmetric(14.0, 10.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(title).size(13.5).strong().color(TEXT_DARK));
                        ui.label(RichText::new(desc).size(11.5).color(TEXT_MUTED));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let desired = Vec2::new(42.0, 22.0);
                        let (rect, resp) = ui.allocate_exact_size(desired, egui::Sense::click());
                        if resp.clicked() {
                            *value = !*value;
                        }
                        let bg = if *value { ACCENT_RED } else { Color32::from_rgb(203, 213, 225) };
                        ui.painter().rect_filled(rect, Rounding::same(11.0), bg);
                        let cx = if *value { rect.right() - 11.0 } else { rect.left() + 11.0 };
                        ui.painter().circle_filled(egui::pos2(cx, rect.center().y), 8.0, Color32::WHITE);
                    });
                });
            });
        ui.add_space(6.0);
    }

    fn render_settings_page(&mut self, ui: &mut egui::Ui) {
        let navy = Color32::from_rgb(15, 23, 62);
        ui.label(RichText::new("Settings").size(24.0).strong().color(navy));
        ui.label(
            RichText::new("Configure DeskStream to work the way you want.")
                .size(12.5)
                .color(TEXT_MUTED),
        );
        let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(140.0, 4.0), egui::Sense::hover());
        ui.painter().rect_filled(bar_rect, Rounding::same(2.0), BORDER_LIGHT);
        ui.painter().rect_filled(
            egui::Rect::from_min_size(bar_rect.min, Vec2::new(44.0, 4.0)),
            Rounding::same(2.0),
            ACCENT_RED,
        );
        ui.add_space(14.0);

        ui.horizontal_top(|ui| {
            // Left sub-nav
            ui.vertical(|ui| {
                ui.set_width(175.0);
                let tabs = [
                    "General",
                    "Security",
                    "Remote Access",
                    "Display",
                    "Audio",
                    "Network",
                    "Account & License",
                    "Screen Recording",
                    "Plans & Billing",
                ];
                for (idx, name) in tabs.iter().enumerate() {
                    let active = self.settings_tab == idx;
                    let fill = if active { ACCENT_RED_SOFT } else { Color32::TRANSPARENT };
                    let color = if active { ACCENT_RED } else { TEXT_DARK };
                    let btn = egui::Button::new(RichText::new(*name).size(13.5).strong().color(color))
                        .fill(fill)
                        .stroke(Stroke::NONE)
                        .rounding(Rounding::same(8.0))
                        .min_size(Vec2::new(170.0, 36.0));
                    if ui.add(btn).clicked() {
                        self.settings_tab = idx;
                    }
                    ui.add_space(4.0);
                }
            });

            ui.add_space(14.0);

            // Right card
            card_frame().inner_margin(Margin::same(20.0)).show(ui, |ui| {
                ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                match self.settings_tab {
                    0 => {
                        ui.label(RichText::new("General Settings").size(18.0).strong().color(navy));
                        ui.label(RichText::new("Basic application preferences and behavior.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        Self::toggle_row(ui, "Start with Windows", "Launch DeskStream automatically when Windows starts.", &mut self.set_start_windows);
                        Self::toggle_row(ui, "Start Minimized", "Start DeskStream in the system tray.", &mut self.set_start_minimized);
                        Self::toggle_row(ui, "Show Notifications", "Get notified about connections, messages and file transfers.", &mut self.set_notifications);
                    }
                    1 => {
                        ui.label(RichText::new("Security & Permissions").size(18.0).strong().color(navy));
                        ui.label(RichText::new("Default permissions for incoming connections.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        Self::toggle_row(ui, "Allow View Screen", "Permit remote peer to see your display.", &mut self.perm_view);
                        Self::toggle_row(ui, "Allow Control Input", "Permit remote mouse clicks and keyboard input.", &mut self.perm_control);
                        Self::toggle_row(ui, "Allow File Transfer", "Permit incoming file and folder transfer requests.", &mut self.perm_file);
                    }
                    2 => {
                        ui.label(RichText::new("Remote Access").size(18.0).strong().color(navy));
                        ui.label(RichText::new("Default session behavior.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        let mut full_ctrl = self.mode == ConnectMode::Desktop;
                        Self::toggle_row(ui, "Full Control by Default", "Start outgoing sessions in Desktop (Full Control) mode.", &mut full_ctrl);
                        self.mode = if full_ctrl { ConnectMode::Desktop } else { ConnectMode::ViewOnly };
                    }
                    3 => {
                        ui.label(RichText::new("Display").size(18.0).strong().color(navy));
                        ui.label(RichText::new("Remote viewport scaling and quality.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        Self::toggle_row(ui, "Screen Fit to Window", "Scale remote screen to fit your window (turn off for 1:1 sharpness).", &mut self.fit_mode_fill);
                        ui.label(RichText::new("Target Encoding: 1080p H.264 @ 6 Mbps (30 FPS)").size(12.0).color(TEXT_MUTED));
                    }
                    4 => {
                        ui.label(RichText::new("Audio").size(18.0).strong().color(navy));
                        ui.label(RichText::new("WebRTC Opus bidirectional voice defaults.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        Self::toggle_row(ui, "Microphone Enabled", "Stream your microphone to the remote peer.", &mut self.mic_enabled);
                        let mut spk_on = !self.speaker_muted;
                        Self::toggle_row(ui, "Speaker Enabled", "Play remote peer voice through your speakers.", &mut spk_on);
                        self.speaker_muted = !spk_on;
                    }
                    5 => {
                        ui.label(RichText::new("Network & Diagnostics").size(18.0).strong().color(navy));
                        ui.label(RichText::new("Signaling server and troubleshooting logs.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Signaling Server:").color(TEXT_MUTED));
                            ui.label(RichText::new("wss://signal.friendssoftwaresolutions.in/ws").strong().color(TEXT_DARK));
                        });
                        ui.add_space(10.0);
                        if ui.button("Open Logs Folder").clicked() {
                            if let Ok(base) = std::env::var("LOCALAPPDATA") {
                                let path = std::path::PathBuf::from(base).join("Deskstream").join("logs");
                                let _ = std::fs::create_dir_all(&path);
                                let _ = std::process::Command::new("explorer").arg(path).spawn();
                            }
                        }
                    }
                    6 => {
                        ui.label(RichText::new("Account & License").size(18.0).strong().color(navy));
                        ui.label(RichText::new("View your assigned plan, sign in or sign up, and activate a Premium license key.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        // Assigned Plan card (always visible, even on Free plan without login)
                        let plan_name = if self.license_active { "Premium Plan" } else { "Free Plan" };
                        let plan_note = if self.license_active {
                            "License activated · Full remote desktop features unlocked"
                        } else {
                            "Active without login · Sign in and activate a license key for Premium features"
                        };
                        let plan_bg = if self.license_active {
                            Color32::from_rgb(240, 253, 244)
                        } else {
                            Color32::from_rgb(248, 250, 252)
                        };
                        let plan_border = if self.license_active {
                            Color32::from_rgb(187, 247, 208)
                        } else {
                            BORDER_LIGHT
                        };
                        Frame::none()
                            .fill(plan_bg)
                            .stroke(Stroke::new(1.0_f32, plan_border))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.label(RichText::new("Assigned Plan").size(11.5).color(TEXT_MUTED));
                                        ui.label(
                                            RichText::new(plan_name)
                                                .strong()
                                                .size(16.0)
                                                .color(if self.license_active { GREEN_OK } else { navy }),
                                        );
                                        ui.label(RichText::new(plan_note).size(11.5).color(TEXT_MUTED));
                                    });
                                });
                            });
                        ui.add_space(14.0);
                        if let Some(email) = self.account_signed_in_email.clone() {
                            Frame::none()
                                .fill(Color32::from_rgb(240, 253, 244))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(187, 247, 208)))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::same(12.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new(format!("Signed in as: {email}")).strong().color(GREEN_OK));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if ui.button("Sign Out").clicked() {
                                                self.account_signed_in_email = None;
                                                self.save_settings_to_disk();
                                            }
                                        });
                                    });
                                });
                            ui.add_space(16.0);
                            ui.separator();
                            ui.add_space(12.0);
                            ui.label(RichText::new("License Activation").strong().size(13.5).color(TEXT_DARK));
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Status:").color(TEXT_MUTED));
                                if self.license_active {
                                    ui.label(RichText::new("Active").strong().color(GREEN_OK));
                                } else {
                                    ui.label(RichText::new("Not Activated").strong().color(ACCENT_RED));
                                }
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add(egui::TextEdit::singleline(&mut self.license_key_input).hint_text("Enter license key (e.g. DS-XXXX-XXXX-XXXX)").desired_width(280.0));
                                if ui.add(egui::Button::new(RichText::new("Activate").strong().color(Color32::WHITE)).fill(ACCENT_RED).rounding(Rounding::same(6.0)).min_size(Vec2::new(90.0, 28.0))).clicked() {
                                    let key = self.license_key_input.trim().to_string();
                                    if key.len() < 6 {
                                        self.license_active = false;
                                        self.license_status_msg = Some("Enter a valid license key.".to_string());
                                    } else {
                                        match core::device_sync::activate_license(&key, &self.local_id, &email) {
                                            Ok((_plan_name, msg)) => {
                                                self.license_active = true;
                                                self.license_status_msg = Some(msg);
                                                self.save_settings_to_disk();
                                            }
                                            Err(err) => {
                                                self.license_active = false;
                                                self.license_status_msg = Some(err);
                                            }
                                        }
                                    }
                                }
                            });
                            if let Some(msg) = &self.license_status_msg {
                                ui.add_space(4.0);
                                ui.label(RichText::new(msg).size(12.0).color(if self.license_active { GREEN_OK } else { ACCENT_RED }));
                            }
                        } else {
                            ui.horizontal(|ui| {
                                let login_active = !self.account_signup_mode;
                                if ui.add(
                                    egui::Button::new(RichText::new("Sign In").strong().color(if login_active { Color32::WHITE } else { TEXT_DARK }))
                                        .fill(if login_active { navy } else { Color32::from_rgb(241, 245, 249) })
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(96.0, 30.0)),
                                ).clicked() {
                                    self.account_signup_mode = false;
                                    self.account_auth_msg = None;
                                }
                                ui.add_space(6.0);
                                let signup_active = self.account_signup_mode;
                                if ui.add(
                                    egui::Button::new(RichText::new("Sign Up").strong().color(if signup_active { Color32::WHITE } else { TEXT_DARK }))
                                        .fill(if signup_active { ACCENT_RED } else { Color32::from_rgb(241, 245, 249) })
                                        .rounding(Rounding::same(6.0))
                                        .min_size(Vec2::new(96.0, 30.0)),
                                ).clicked() {
                                    self.account_signup_mode = true;
                                    self.account_auth_msg = None;
                                }
                            });
                            ui.add_space(10.0);
                            if self.account_signup_mode {
                                ui.label(RichText::new("Create Account").strong().size(13.5).color(TEXT_DARK));
                                ui.add_space(4.0);
                                ui.add(egui::TextEdit::singleline(&mut self.account_name_input).hint_text("Full name").desired_width(280.0));
                                ui.add_space(4.0);
                                ui.add(egui::TextEdit::singleline(&mut self.account_email_input).hint_text("Email address").desired_width(280.0));
                                ui.add_space(4.0);
                                ui.add(egui::TextEdit::singleline(&mut self.account_password_input).password(true).hint_text("Password (min 6 chars)").desired_width(280.0));
                                ui.add_space(8.0);
                                if ui.add(egui::Button::new(RichText::new("Create Account").strong().color(Color32::WHITE)).fill(ACCENT_RED).rounding(Rounding::same(6.0)).min_size(Vec2::new(140.0, 32.0))).clicked() {
                                    let name = self.account_name_input.trim().to_string();
                                    let email = self.account_email_input.trim().to_string();
                                    let pass = self.account_password_input.clone();
                                    if name.is_empty() || !email.contains('@') || pass.len() < 6 {
                                        self.account_auth_msg = Some(("Enter name, valid email, and password (6+ chars).".to_string(), true));
                                    } else {
                                        match core::device_sync::auth_request("signup", &name, &email, &pass, &self.local_id) {
                                            Ok((user_email, plan, slug, lic_active, lic_key)) => {
                                                self.account_signed_in_email = Some(user_email);
                                                self.account_password_input.clear();
                                                if lic_active {
                                                    self.license_active = true;
                                                    self.license_key_input = lic_key;
                                                    self.selected_plan_slug = Some(slug);
                                                    self.selected_plan_label = plan.clone();
                                                }
                                                self.account_auth_msg = Some((format!("Account created · Plan: {plan}"), false));
                                                self.account_signup_mode = false;
                                                self.save_settings_to_disk();
                                                if self.return_to_plans {
                                                    self.return_to_plans = false;
                                                    self.settings_tab = 8;
                                                }
                                            }
                                            Err(err) => {
                                                self.account_auth_msg = Some((err, true));
                                            }
                                        }
                                    }
                                }
                            } else {
                                ui.label(RichText::new("Account Login").strong().size(13.5).color(TEXT_DARK));
                                ui.add_space(4.0);
                                ui.add(egui::TextEdit::singleline(&mut self.account_email_input).hint_text("Email address").desired_width(280.0));
                                ui.add_space(4.0);
                                ui.add(egui::TextEdit::singleline(&mut self.account_password_input).password(true).hint_text("Password").desired_width(280.0));
                                ui.add_space(8.0);
                                if ui.add(egui::Button::new(RichText::new("Sign In").strong().color(Color32::WHITE)).fill(navy).rounding(Rounding::same(6.0)).min_size(Vec2::new(110.0, 32.0))).clicked() {
                                    let email = self.account_email_input.trim().to_string();
                                    let pass = self.account_password_input.clone();
                                    if email.contains('@') && !pass.is_empty() {
                                        match core::device_sync::auth_request("login", "", &email, &pass, &self.local_id) {
                                            Ok((user_email, plan, slug, lic_active, lic_key)) => {
                                                self.account_signed_in_email = Some(user_email);
                                                self.account_password_input.clear();
                                                if lic_active {
                                                    self.license_active = true;
                                                    self.license_key_input = lic_key;
                                                    self.selected_plan_slug = Some(slug);
                                                    self.selected_plan_label = plan.clone();
                                                }
                                                self.account_auth_msg = Some((format!("Signed in · Plan: {plan}"), false));
                                                self.save_settings_to_disk();
                                                if self.return_to_plans {
                                                    self.return_to_plans = false;
                                                    self.settings_tab = 8;
                                                }
                                            }
                                            Err(err) => {
                                                self.account_auth_msg = Some((err, true));
                                            }
                                        }
                                    } else {
                                        self.account_auth_msg = Some(("Enter a valid email and password.".to_string(), true));
                                    }
                                }
                            }
                            if let Some((msg, is_err)) = &self.account_auth_msg {
                                ui.add_space(6.0);
                                ui.label(RichText::new(msg).size(12.0).color(if *is_err { ACCENT_RED } else { GREEN_OK }));
                            }
                            ui.add_space(10.0);
                            ui.label(RichText::new("Sign in or sign up above to unlock License Key activation.").size(12.0).color(TEXT_MUTED));
                        }
                    }
                    8 => {
                        if !self.plans_loaded {
                            self.plans_loaded = true;
                            match core::device_sync::fetch_plans() {
                                Ok(list) => {
                                    self.remote_plans = list;
                                    self.plans_error = None;
                                }
                                Err(e) => {
                                    self.plans_error = Some(e);
                                }
                            }
                        }
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(RichText::new("Plans & Billing").size(18.0).strong().color(navy));
                                ui.label(RichText::new("Live plans loaded directly from the server database.").size(12.0).color(TEXT_MUTED));
                            });
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if ui.button("Refresh Plans").clicked() {
                                    self.plans_loaded = false;
                                }
                            });
                        });
                        ui.add_space(12.0);
                        if let Some(err) = &self.plans_error {
                            ui.label(RichText::new(err).size(12.5).color(ACCENT_RED));
                            ui.add_space(6.0);
                        }
                        if self.remote_plans.is_empty() && self.plans_error.is_none() {
                            ui.label(RichText::new("No active plans found in database.").size(12.5).color(TEXT_MUTED));
                        }
                        let plans_snapshot = self.remote_plans.clone();
                        if !plans_snapshot.is_empty() {
                            let n = plans_snapshot.len();
                            ui.columns(n, |cols| {
                                for (i, p) in plans_snapshot.iter().enumerate() {
                                    let is_sel = self.selected_plan_slug.as_deref() == Some(p.slug.as_str());
                                    let is_active_card = self.license_active && is_sel;
                                    let price_label = if p.price <= 0.0 {
                                        "Rs. 0".to_string()
                                    } else {
                                        format!("Rs. {:.0}", p.price)
                                    };
                                    let dur_label = if p.duration_days <= 0 {
                                        "/ lifetime".to_string()
                                    } else {
                                        format!("/ {} days", p.duration_days)
                                    };
                                    let border = if is_active_card {
                                        GREEN_OK
                                    } else if is_sel || p.slug == "enterprise" {
                                        ACCENT_RED
                                    } else {
                                        BORDER_LIGHT
                                    };
                                    let bg = Color32::WHITE;
                                    Frame::none()
                                        .fill(bg)
                                        .stroke(Stroke::new(if is_sel || is_active_card { 2.0_f32 } else { 1.0_f32 }, border))
                                        .rounding(Rounding::same(10.0))
                                        .inner_margin(Margin::same(14.0))
                                        .show(&mut cols[i], |ui| {
                                            ui.vertical_centered(|ui| {
                                                if is_active_card {
                                                    ui.label(RichText::new("ACTIVE").size(10.5).strong().color(GREEN_OK));
                                                } else if p.slug == "enterprise" {
                                                    ui.label(RichText::new("RECOMMENDED").size(10.5).strong().color(ACCENT_RED));
                                                } else {
                                                    ui.add_space(13.0);
                                                }
                                                ui.add_space(4.0);
                                                ui.label(RichText::new(&p.name).strong().size(14.5).color(navy));
                                                ui.add_space(6.0);
                                                ui.label(RichText::new(&price_label).strong().size(26.0).color(navy));
                                                ui.label(RichText::new(&dur_label).size(11.0).color(TEXT_MUTED));
                                                ui.add_space(10.0);
                                                ui.separator();
                                                ui.add_space(8.0);
                                            });
                                            let bullets: Vec<&str> = if p.slug == "free" {
                                                vec!["Remote desktop access", "No login required", "Standard quality"]
                                            } else if p.slug == "welcome-plan" {
                                                vec!["Full remote control", "Audio & file transfer", "Screen recording"]
                                            } else {
                                                vec!["Full control & recording", "Up to 10 devices", "Priority support"]
                                            };
                                            for b in bullets {
                                                ui.label(RichText::new(format!("✓  {b}")).size(11.5).color(TEXT_DARK));
                                                ui.add_space(3.0);
                                            }
                                            ui.add_space(12.0);
                                            ui.vertical_centered(|ui| {
                                                if is_active_card {
                                                    ui.label(RichText::new("Activated").strong().size(12.5).color(GREEN_OK));
                                                } else if self.license_active {
                                                    ui.label(RichText::new("Plan Active").size(11.5).color(TEXT_MUTED));
                                                } else if p.slug == "free" {
                                                    ui.label(RichText::new("Default Plan").strong().size(12.0).color(GREEN_OK));
                                                } else if ui.add(
                                                    egui::Button::new(RichText::new("Select Plan").strong().size(12.0).color(Color32::WHITE))
                                                        .fill(if p.slug == "enterprise" { ACCENT_RED } else { navy })
                                                        .rounding(Rounding::same(6.0))
                                                        .min_size(Vec2::new(115.0, 30.0)),
                                                ).clicked() {
                                                    self.selected_plan_slug = Some(p.slug.clone());
                                                    self.selected_plan_label = format!("{} — {price_label}", p.name);
                                                    self.payment_confirmed = false;
                                                    if self.account_signed_in_email.is_none() {
                                                        self.return_to_plans = true;
                                                        self.account_auth_msg = Some(("Please sign in or create an account first to purchase this plan.".to_string(), true));
                                                        self.settings_tab = 6;
                                                    } else {
                                                        self.license_status_msg = None;
                                                    }
                                                }
                                            });
                                        });
                                }
                            });
                        }
                        if self.license_active {
                            ui.add_space(14.0);
                            let active_name = if self.selected_plan_label.trim().is_empty() {
                                "Your Plan".to_string()
                            } else {
                                self.selected_plan_label
                                    .split('—')
                                    .next()
                                    .unwrap_or("Your Plan")
                                    .trim()
                                    .to_string()
                            };
                            Frame::none()
                                .fill(Color32::from_rgb(240, 253, 244))
                                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(187, 247, 208)))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::same(14.0))
                                .show(ui, |ui| {
                                    ui.label(RichText::new(format!("✓  {active_name} is Activated")).strong().size(15.0).color(GREEN_OK));
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(format!("License Number: {}", self.license_key_input.trim()))
                                            .size(13.0)
                                            .color(TEXT_DARK),
                                    );
                                });
                        } else if let Some(slug) = self.selected_plan_slug.clone() {
                            if self.account_signed_in_email.is_some() {
                                ui.add_space(10.0);
                                ui.separator();
                                ui.add_space(10.0);
                                ui.label(RichText::new(format!("Checkout: {}", self.selected_plan_label)).strong().size(14.0).color(navy));
                                ui.add_space(6.0);
                                if !self.payment_confirmed {
                                    if slug == "welcome-plan" {
                                        self.payment_confirmed = true;
                                    } else {
                                        ui.label(RichText::new("Step 1: Complete Order & Receive License Key").strong().size(12.5).color(TEXT_DARK));
                                        ui.label(RichText::new("Payment gateway is temporarily skipped — click below to receive your License Number & Activation Key by email.").size(11.5).color(TEXT_MUTED));
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            if ui.add(
                                                egui::Button::new(RichText::new("Complete & Send License Key").strong().color(Color32::WHITE))
                                                    .fill(ACCENT_RED)
                                                    .rounding(Rounding::same(6.0))
                                                    .min_size(Vec2::new(210.0, 32.0)),
                                            ).clicked() {
                                                let email = self.account_signed_in_email.clone().unwrap_or_default();
                                                match core::device_sync::request_license(&slug, &self.local_id, &email) {
                                                    Ok(msg) => {
                                                        self.payment_confirmed = true;
                                                        self.license_status_msg = Some(msg);
                                                    }
                                                    Err(err) => {
                                                        self.license_status_msg = Some(err);
                                                    }
                                                }
                                            }
                                            ui.add_space(8.0);
                                            if ui.button("I already have a License Key").clicked() {
                                                self.payment_confirmed = true;
                                                self.license_status_msg = None;
                                            }
                                        });
                                    }
                                } else {
                                    ui.label(RichText::new("Step 2: Enter License Number & Activation Key").strong().size(12.5).color(GREEN_OK));
                                    ui.add_space(4.0);
                                    ui.add(egui::TextEdit::singleline(&mut self.license_key_input).hint_text("License Number (e.g. DS-XXXX-XXXX)").desired_width(280.0));
                                    ui.add_space(4.0);
                                    ui.add(egui::TextEdit::singleline(&mut self.activation_key_input).hint_text("Activation Key").desired_width(280.0));
                                    ui.add_space(6.0);
                                    if ui.add(
                                        egui::Button::new(RichText::new("Verify & Activate").strong().color(Color32::WHITE))
                                            .fill(ACCENT_RED)
                                            .rounding(Rounding::same(6.0))
                                            .min_size(Vec2::new(140.0, 30.0)),
                                    ).clicked() {
                                        let email = self.account_signed_in_email.clone().unwrap_or_default();
                                        let key = self.license_key_input.trim().to_string();
                                        if key.len() < 6 {
                                            self.license_active = false;
                                            self.license_status_msg = Some("Enter a valid License Number.".to_string());
                                        } else {
                                            match core::device_sync::activate_license(&key, &self.local_id, &email) {
                                                Ok((_plan_name, msg)) => {
                                                    self.license_active = true;
                                                    self.license_status_msg = Some(msg);
                                                    self.save_settings_to_disk();
                                                }
                                                Err(err) => {
                                                    self.license_active = false;
                                                    self.license_status_msg = Some(err);
                                                }
                                            }
                                        }
                                    }
                                }
                                if let Some(msg) = &self.license_status_msg {
                                    ui.add_space(6.0);
                                    ui.label(RichText::new(msg).size(12.0).color(if self.license_active || self.payment_confirmed { GREEN_OK } else { ACCENT_RED }));
                                }
                            }
                        }
                    }
                    _ => {
                        ui.label(RichText::new("Screen Recording").size(18.0).strong().color(navy));
                        ui.label(RichText::new("Configure screen recording path, audio capture, and start/stop recording.").size(12.0).color(TEXT_MUTED));
                        ui.add_space(12.0);
                        Self::toggle_row(ui, "Enable Screen Recording", "Allow recording the desktop or active session to disk.", &mut self.rec_enabled);
                        ui.add_space(8.0);
                        ui.label(RichText::new("Screen Recording Path").strong().size(13.5).color(TEXT_DARK));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.rec_use_custom_path, false, "Default");
                            ui.radio_value(&mut self.rec_use_custom_path, true, "Custom");
                            if self.rec_use_custom_path && ui.button("Browse...").clicked() {
                                if let Some(dir) = file_transfer::pick_folder() {
                                    self.rec_custom_path = dir.to_string_lossy().to_string();
                                }
                            }
                        });
                        let rec_dir = self.recording_dir();
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(rec_dir.to_string_lossy()).size(12.0).color(TEXT_MUTED));
                            if ui.small_button("Open Folder").clicked() {
                                let _ = std::fs::create_dir_all(&rec_dir);
                                let _ = std::process::Command::new("explorer").arg(&rec_dir).spawn();
                            }
                        });
                        ui.add_space(10.0);
                        ui.label(RichText::new("Audio Input (System Sound)").strong().size(13.5).color(TEXT_DARK));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.rec_audio_mode, 0, "Disabled");
                            ui.radio_value(&mut self.rec_audio_mode, 1, "Default audio device");
                        });
                        ui.add_space(8.0);
                        ui.label(RichText::new("Microphone Input").strong().size(13.5).color(TEXT_DARK));
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.rec_mic_mode, 0, "Disabled");
                            ui.radio_value(&mut self.rec_mic_mode, 1, "Default audio device");
                        });
                        ui.add_space(12.0);
                        let is_rec = self.rec_stop.is_some();
                        if ui.add(
                            egui::Button::new(
                                RichText::new(if is_rec { "Stop Recording" } else { "Start Recording" })
                                    .strong()
                                    .color(Color32::WHITE),
                            )
                            .fill(if is_rec { Color32::from_rgb(71, 85, 105) } else { ACCENT_RED })
                            .rounding(Rounding::same(6.0))
                            .min_size(Vec2::new(136.0, 32.0)),
                        ).clicked() {
                            self.toggle_screen_recording();
                        }
                        if let Some(st) = &self.rec_status {
                            ui.add_space(6.0);
                            ui.label(RichText::new(st).size(12.0).color(if is_rec { ACCENT_RED } else { GREEN_OK }));
                        }
                    }
                }
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let save_btn = egui::Button::new(
                        RichText::new(if self.set_saved_flash > 0.0 { "Saved!" } else { "Save Changes" })
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(ACCENT_RED)
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(124.0, 36.0));
                    if ui.add(save_btn).clicked() {
                        self.save_settings_to_disk();
                        self.apply_autostart();
                        if let Some(h) = &self.webrtc_handle {
                            h.mic_enabled.store(self.mic_enabled, std::sync::atomic::Ordering::Relaxed);
                            h.speaker_muted.store(self.speaker_muted, std::sync::atomic::Ordering::Relaxed);
                        }
                        self.set_saved_flash = 1.5;
                    }
                    ui.add_space(8.0);
                    let reset_btn = egui::Button::new(RichText::new("Reset to Default").color(TEXT_DARK))
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .rounding(Rounding::same(8.0))
                        .min_size(Vec2::new(124.0, 36.0));
                    if ui.add(reset_btn).clicked() {
                        self.set_start_windows = true;
                        self.set_start_minimized = false;
                        self.set_notifications = true;
                        self.perm_view = true;
                        self.perm_control = true;
                        self.perm_file = true;
                        self.mic_enabled = true;
                        self.speaker_muted = false;
                        self.fit_mode_fill = true;
                    }
                });
                if self.set_saved_flash > 0.0 {
                    self.set_saved_flash = (self.set_saved_flash - ui.ctx().input(|i| i.unstable_dt as f64)).max(0.0);
                }
                });
            });
        });
    }

    fn render_about_page(&mut self, ui: &mut egui::Ui) {
        let navy = Color32::from_rgb(15, 23, 62);
        egui::ScrollArea::vertical().show(ui, |ui| {
            card_frame().inner_margin(Margin::same(24.0)).show(ui, |ui| {
                ui.set_width(ui.available_width());

                // Heading with red accent underline
                ui.label(
                    RichText::new("About DeskStream")
                        .size(24.0)
                        .strong()
                        .color(navy),
                );
                let (bar_rect, _) =
                    ui.allocate_exact_size(Vec2::new(190.0, 4.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(bar_rect, Rounding::same(2.0), BORDER_LIGHT);
                let red_bar =
                    egui::Rect::from_min_size(bar_rect.min, Vec2::new(48.0, 4.0));
                ui.painter()
                    .rect_filled(red_bar, Rounding::same(2.0), ACCENT_RED);

                ui.add_space(22.0);

                // Hero section: Logo + tagline + description
                if let Some(logo) = &self.logo_texture {
                    ui.add(egui::Image::new(logo).fit_to_exact_size(Vec2::new(280.0, 88.0)));
                } else {
                    ui.label(
                        RichText::new("DeskStream")
                            .size(34.0)
                            .strong()
                            .color(ACCENT_RED),
                    );
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Secure Remote Desktop Solution")
                        .size(16.5)
                        .strong()
                        .color(navy),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "DeskStream is a fast, lightweight and secure remote desktop solution built with Rust,\ndesigned for seamless remote access, support and collaboration.",
                    )
                    .size(13.5)
                    .color(TEXT_DARK),
                );

                ui.add_space(26.0);

                // 5-column feature highlights row
                let features = [
                    ("Secure", "End-to-end WebRTC"),
                    ("Fast", "Low-latency H.264"),
                    ("Lightweight", "No WebView2"),
                    ("Reliable", "Auto-reconnect"),
                    ("Cross-Platform", "(Windows, Android)"),
                ];
                Frame::none()
                    .fill(Color32::from_rgb(248, 250, 252))
                    .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(12.0, 16.0))
                    .show(ui, |ui| {
                        ui.columns(5, |cols| {
                            for (i, (title, sub)) in features.iter().enumerate() {
                                cols[i].vertical_centered(|ui| {
                                    let (dot_rect, _) = ui.allocate_exact_size(
                                        Vec2::splat(28.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(
                                        dot_rect.center(),
                                        13.0,
                                        ACCENT_RED_SOFT,
                                    );
                                    ui.painter().circle_stroke(
                                        dot_rect.center(),
                                        13.0,
                                        Stroke::new(1.5_f32, ACCENT_RED),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(*title)
                                            .size(13.5)
                                            .strong()
                                            .color(navy),
                                    );
                                    ui.label(
                                        RichText::new(*sub)
                                            .size(11.0)
                                            .color(TEXT_MUTED),
                                    );
                                });
                            }
                        });
                    });

                ui.add_space(24.0);

                // Developed by card: FSS | Friends Software Solutions + contact info
                Frame::none()
                    .fill(Color32::from_rgb(254, 248, 248))
                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(241, 226, 226)))
                    .rounding(Rounding::same(12.0))
                    .inner_margin(Margin::same(20.0))
                    .show(ui, |ui| {
                        ui.columns(2, |cols| {
                            cols[0].vertical(|ui| {
                                ui.label(
                                    RichText::new("Developed by")
                                        .size(12.5)
                                        .strong()
                                        .color(navy),
                                );
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if let Some(fss) = &self.fss_texture {
                                        ui.add(egui::Image::new(fss).fit_to_exact_size(Vec2::new(56.0, 35.0)));
                                        ui.add_space(4.0);
                                    }
                                    ui.label(
                                        RichText::new("FSS")
                                            .size(28.0)
                                            .strong()
                                            .color(navy),
                                    );
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.add_space(8.0);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new("Friends Software Solutions")
                                                .size(15.5)
                                                .strong()
                                                .color(navy),
                                        );
                                        ui.label(
                                            RichText::new("Your Friendly IT Partner.")
                                                .size(12.5)
                                                .italics()
                                                .color(TEXT_DARK),
                                        );
                                        let (u_rect, _) = ui.allocate_exact_size(
                                            Vec2::new(110.0, 3.0),
                                            egui::Sense::hover(),
                                        );
                                        ui.painter().rect_filled(
                                            u_rect,
                                            Rounding::same(2.0),
                                            ACCENT_RED,
                                        );
                                    });
                                });
                            });

                            cols[1].vertical(|ui| {
                                ui.label(
                                    RichText::new("Ameerpet, Hyderabad, Telangana, India")
                                        .size(13.0)
                                        .color(TEXT_DARK),
                                );
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new("www.friendssoftwaresolutions.in")
                                        .size(13.0)
                                        .color(TEXT_DARK),
                                );
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new("info@friendssoftwaresolutions.in")
                                        .size(13.0)
                                        .color(TEXT_DARK),
                                );
                                ui.add_space(5.0);
                                ui.label(
                                    RichText::new("+91 99855 17651")
                                        .size(13.0)
                                        .color(TEXT_DARK),
                                );
                            });
                        });
                    });

                ui.add_space(20.0);

                // Footer row: version pill + copyright
                ui.horizontal(|ui| {
                    Frame::none()
                        .fill(Color32::from_rgb(241, 245, 249))
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .rounding(Rounding::same(12.0))
                        .inner_margin(Margin::symmetric(12.0, 4.0))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "DeskStream v{}",
                                    env!("CARGO_PKG_VERSION")
                                ))
                                .size(12.0)
                                .strong()
                                .color(navy),
                            );
                        });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(
                                "© 2026 Friends Software Solutions. All Rights Reserved.",
                            )
                            .size(12.0)
                            .color(TEXT_MUTED),
                        );
                    });
                });
            });
        });
    }

    fn render_dashboard(&mut self, ui: &mut egui::Ui) {
        let navy = Color32::from_rgb(15, 23, 62);
        // Dark-navy Hero Banner
        Frame::none()
            .fill(Color32::from_rgb(12, 24, 60))
            .rounding(Rounding::same(12.0))
            .inner_margin(Margin::symmetric(22.0, 16.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Desk").size(26.0).strong().color(Color32::WHITE));
                            ui.label(RichText::new("Stream").size(26.0).strong().color(ACCENT_RED));
                        });
                        ui.label(
                            RichText::new("Secure Remote Desktop Access")
                                .size(13.0)
                                .color(Color32::from_rgb(203, 213, 225)),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Secure   |   Fast   |   Lightweight   |   Reliable")
                                .size(11.5)
                                .color(Color32::from_rgb(148, 163, 184)),
                        );
                    });
                });
            });
        ui.add_space(12.0);

        // Top two cards side by side
        ui.columns(2, |cols| {
            // Left card: This Device
            card_frame().show(&mut cols[0], |ui| {
                ui.set_min_height(190.0);
                ui.label(RichText::new("This Device").size(18.0).strong().color(TEXT_DARK));
                ui.label(
                    RichText::new("Your device can be accessed with this address.")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(12.0);
                ui.label(RichText::new("Your ID").size(12.0).color(TEXT_MUTED));
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.local_id)
                            .size(28.0)
                            .strong()
                            .color(ACCENT_RED),
                    );
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(if self.copied_flash > 0.0 {
                                "Copied"
                            } else {
                                "Copy"
                            })
                            .min_size(Vec2::new(56.0, 30.0)),
                        )
                        .clicked()
                    {
                        ui.ctx().copy_text(self.local_id.replace(' ', ""));
                        self.copied_flash = 1.5;
                    }
                });
                ui.add_space(10.0);
                ui.label(RichText::new("Alias").size(12.0).color(TEXT_MUTED));
                ui.horizontal(|ui| {
                    if self.editing_alias {
                        ui.text_edit_singleline(&mut self.local_alias);
                        if ui.button("Save").clicked() {
                            self.editing_alias = false;
                        }
                    } else {
                        ui.label(
                            RichText::new(&self.local_alias)
                                .size(15.0)
                                .strong()
                                .color(TEXT_DARK),
                        );
                        if ui.small_button("Edit").clicked() {
                            self.editing_alias = true;
                        }
                    }
                });
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!("● {}", self.status_text))
                        .size(12.5)
                        .color(if self.signal_online {
                            GREEN_OK
                        } else {
                            ACCENT_RED
                        }),
                );
            });

            // Right card: Connect to Remote Device
            card_frame().show(&mut cols[1], |ui| {
                ui.set_min_height(190.0);
                ui.label(
                    RichText::new("Connect to Remote Device")
                        .size(18.0)
                        .strong()
                        .color(TEXT_DARK),
                );
                ui.label(
                    RichText::new("Enter the remote device ID to start a session.")
                        .size(12.0)
                        .color(TEXT_MUTED),
                );
                ui.add_space(16.0);
                ui.horizontal(|ui| {
                    let edit = egui::TextEdit::singleline(&mut self.remote_id_input)
                        .hint_text("Enter Remote ID")
                        .desired_width(ui.available_width() - 120.0)
                        .margin(Margin::symmetric(10.0, 10.0));
                    if ui.add(edit).changed() {
                        self.connect_msg = None;
                    }
                    ui.add_space(8.0);
                    let connect_btn = egui::Button::new(
                        RichText::new("Connect  ->")
                            .size(14.0)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(ACCENT_RED)
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(108.0, 38.0));
                    if ui.add(connect_btn).clicked() {
                        let target: String = self
                            .remote_id_input
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .collect();
                        if target.is_empty() {
                            self.connect_msg =
                                Some(("Enter the remote Device ID first.".into(), true));
                        } else if target == self.local_id.replace(' ', "") {
                            self.connect_msg =
                                Some(("That is this device's own ID.".into(), true));
                        } else if !self.signal_online {
                            self.connect_msg = Some((
                                "Not connected to the signaling server yet. Wait for the green status.".into(),
                                true,
                            ));
                        } else {
                            self.is_caller = true;
                            let _ = self.signal_tx.send(signaling::SignalCmd::RequestSession {
                                target_id: target.clone(),
                            });
                            self.connect_msg =
                                Some((format!("Requesting connection to {}...", fmt_id(&target)), false));
                        }
                    }
                });
                // Live presence of the typed ID (answered by the server's presence.lookup)
                {
                    let target: String = self
                        .remote_id_input
                        .chars()
                        .filter(|c| !c.is_whitespace())
                        .collect();
                    if is_device_id(&target) {
                        ui.add_space(6.0);
                        let (text, color) = match &self.presence {
                            Some((t, true)) if *t == target => {
                                ("● Device is online and ready".to_string(), GREEN_OK)
                            }
                            Some((t, false)) if *t == target => (
                                "● Device is offline. Open DeskStream on it and check its ID."
                                    .to_string(),
                                ACCENT_RED,
                            ),
                            _ => ("● Checking device...".to_string(), TEXT_MUTED),
                        };
                        ui.label(RichText::new(text).size(12.5).color(color));
                    }
                    if let Some((msg, is_err)) = &self.connect_msg {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(msg.as_str())
                                .size(12.5)
                                .color(if *is_err { ACCENT_RED } else { TEXT_MUTED }),
                        );
                    }
                }
            });
        });

        ui.add_space(16.0);

        // Recent Sessions card
        card_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Recent Sessions")
                        .size(18.0)
                        .strong()
                        .color(TEXT_DARK),
                );
            });
            ui.add_space(12.0);
            if self.recents.is_empty() {
                ui.label(
                    RichText::new("No recent sessions yet. Enter a Remote ID above to connect.")
                        .size(13.0)
                        .color(TEXT_MUTED),
                );
                return;
            }
            let mut clicked_target: Option<String> = None;
            egui::Grid::new("recent_sessions_grid")
                .num_columns(3)
                .spacing([12.0, 12.0])
                .show(ui, |ui| {
                    for (i, item) in self.recents.iter().enumerate() {
                        let resp = Frame::none()
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.0, BORDER_LIGHT))
                            .rounding(Rounding::same(8.0))
                            .inner_margin(Margin::same(12.0))
                            .show(ui, |ui| {
                                ui.set_width(210.0);
                                ui.horizontal(|ui| {
                                    let (rect, _) = ui
                                        .allocate_exact_size(Vec2::splat(36.0), egui::Sense::hover());
                                    ui.painter().circle_filled(
                                        rect.center(),
                                        18.0,
                                        item.badge_color,
                                    );
                                    ui.painter().text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        item.badge_label,
                                        FontId::proportional(10.0),
                                        Color32::WHITE,
                                    );
                                    ui.add_space(6.0);
                                    ui.vertical(|ui| {
                                        ui.label(
                                            RichText::new(item.name)
                                                .strong()
                                                .size(13.5)
                                                .color(TEXT_DARK),
                                        );
                                        ui.label(
                                            RichText::new(item.ip)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        );
                                        ui.label(
                                            RichText::new(item.when)
                                                .size(11.0)
                                                .color(TEXT_MUTED),
                                        );
                                    });
                                });
                            });
                        if resp.response.interact(egui::Sense::click()).clicked() {
                            clicked_target = Some(item.ip.to_string());
                        }
                        if (i + 1) % 3 == 0 {
                            ui.end_row();
                        }
                    }
                });
            if let Some(target) = clicked_target {
                self.remote_id_input = target;
            }
        });
    }

    fn render_active_session(&mut self, ui: &mut egui::Ui) {
        Frame::none()
            .fill(Color32::from_rgb(15, 23, 42))
            .rounding(Rounding::same(8.0))
            .show(ui, |ui| {
                let avail = ui.available_size();
                ui.set_min_size(avail);
                if let Some(tex) = &self.remote_texture {
                    let tex_size = tex.size_vec2();
                    let scale = if self.fit_mode_fill {
                        (avail.x / tex_size.x).min(avail.y / tex_size.y).max(0.01)
                    } else {
                        1.0
                    };
                    let draw_size = tex_size * scale;
                    let (_, avail_rect) = ui.allocate_space(avail);
                    let img_rect = egui::Rect::from_center_size(avail_rect.center(), draw_size);
                    ui.put(
                        img_rect,
                        egui::Image::new(tex)
                            .fit_to_exact_size(draw_size)
                            .sense(egui::Sense::click_and_drag()),
                    );
                    // Capture viewer mouse & keyboard input using the EXACT drawn image rect (zero click offset!)
                    if self.is_caller && self.mode == ConnectMode::Desktop && img_rect.width() > 1.0 && img_rect.height() > 1.0 {
                        if let Some(h) = self.webrtc_handle.clone() {
                            if let Some(pos) = ui.ctx().input(|i| i.pointer.hover_pos()) {
                                if img_rect.contains(pos) {
                                    let xn = ((pos.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0) as f64;
                                    let yn = ((pos.y - img_rect.top()) / img_rect.height()).clamp(0.0, 1.0) as f64;
                                    self.viewer_cursor_norm = Some((xn, yn));
                                }
                            }
                            let events = ui.ctx().input(|i| i.events.clone());
                            for ev in events {
                                match ev {
                                    egui::Event::PointerButton { pos, button, pressed, .. } if img_rect.contains(pos) => {
                                        let xn = ((pos.x - img_rect.left()) / img_rect.width()).clamp(0.0, 1.0) as f64;
                                        let yn = ((pos.y - img_rect.top()) / img_rect.height()).clamp(0.0, 1.0) as f64;
                                        let btn = match button {
                                            egui::PointerButton::Primary => platform::input::MouseButton::Left,
                                            egui::PointerButton::Secondary => platform::input::MouseButton::Right,
                                            egui::PointerButton::Middle => platform::input::MouseButton::Middle,
                                            _ => continue,
                                        };
                                        let inp = if pressed {
                                            platform::input::RemoteInputEvent::MouseDown { button: btn, x_norm: xn, y_norm: yn }
                                        } else {
                                            platform::input::RemoteInputEvent::MouseUp { button: btn, x_norm: xn, y_norm: yn }
                                        };
                                        h.queue_input(inp);
                                    }
                                    egui::Event::MouseWheel { delta, .. } => {
                                        let dy = (delta.y * 4.0) as i32;
                                        if dy != 0 {
                                            h.queue_input(platform::input::RemoteInputEvent::MouseWheel { delta_y: dy });
                                        }
                                    }
                                    // Fallback only: when the low-level keyboard hook is installed it captures
                                    // every key (including Alt/Win combos) with exact ordering.
                                    egui::Event::Key { key, pressed, repeat: false, modifiers, .. }
                                        if !self.show_chat_panel && !platform::kbd_hook::is_installed() =>
                                    {
                                        if let Some(vk) = egui_key_to_vk(key) {
                                            use platform::input::RemoteInputEvent as Ev;
                                            let mut seq: Vec<Ev> = Vec::new();
                                            let mods: [(bool, u16); 3] = [
                                                (modifiers.alt, 0xA4),
                                                (modifiers.ctrl, 0xA2),
                                                (modifiers.shift, 0xA0),
                                            ];
                                            if pressed {
                                                for (on, m) in mods {
                                                    if on { seq.push(Ev::KeyDown { vk_code: m, scan: 0, extended: false }); }
                                                }
                                                seq.push(Ev::KeyDown { vk_code: vk, scan: 0, extended: false });
                                            } else {
                                                seq.push(Ev::KeyUp { vk_code: vk, scan: 0, extended: false });
                                                for (on, m) in mods.into_iter().rev() {
                                                    if on { seq.push(Ev::KeyUp { vk_code: m, scan: 0, extended: false }); }
                                                }
                                            }
                                            for ev in seq {
                                                h.queue_input(ev);
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                    }
                    // Draw live Host OS cursor as a real arrow pointer (red fill, white border)
                    if let Some((hxn, hyn)) = self.host_cursor_norm {
                        let hx = img_rect.left() + (hxn as f32) * img_rect.width();
                        let hy = img_rect.top() + (hyn as f32) * img_rect.height();
                        let hp = egui::pos2(hx, hy);
                        let pts = vec![
                            hp,
                            hp + egui::vec2(0.0, 18.0),
                            hp + egui::vec2(4.5, 13.5),
                            hp + egui::vec2(8.0, 20.0),
                            hp + egui::vec2(10.5, 18.8),
                            hp + egui::vec2(7.0, 12.2),
                            hp + egui::vec2(13.0, 12.0),
                        ];
                        ui.painter().add(egui::Shape::convex_polygon(
                            pts.clone(),
                            ACCENT_RED,
                            Stroke::new(1.5_f32, Color32::WHITE),
                        ));
                    }
                    // Draw distinct Viewer cursor as a crisp arrow pointer (blue fill, white border)
                    if self.is_caller && self.mode == ConnectMode::Desktop && img_rect.width() > 1.0 {
                        if let Some((xn, yn)) = self.viewer_cursor_norm {
                            let cx = img_rect.left() + (xn as f32) * img_rect.width();
                            let cy = img_rect.top() + (yn as f32) * img_rect.height();
                            let p = egui::pos2(cx, cy);
                            let pts = vec![
                                p,
                                p + egui::vec2(0.0, 16.0),
                                p + egui::vec2(4.0, 12.0),
                                p + egui::vec2(7.0, 18.0),
                                p + egui::vec2(9.2, 16.8),
                                p + egui::vec2(6.2, 11.0),
                                p + egui::vec2(11.5, 10.8),
                            ];
                            ui.painter().add(egui::Shape::convex_polygon(
                                pts,
                                Color32::from_rgb(59, 130, 246),
                                Stroke::new(1.5_f32, Color32::WHITE),
                            ));
                        }
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "Native GPU Viewport — {}\n{} | Rendered Frames: {}\n(Direct3D / OpenGL, zero WebView2)",
                                self.remote_id_input, self.remote_resolution, self.rendered_frames
                            ))
                            .size(16.0)
                            .color(Color32::from_rgb(203, 213, 225)),
                        );
                    });
                }
            });
    }

    fn render_incoming_modal(&mut self, ctx: &egui::Context) {
        egui::Window::new("Incoming Connection Request")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([440.0, 340.0])
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("Someone is trying to connect to your device")
                            .size(13.0)
                            .color(TEXT_MUTED),
                    );
                });
                ui.add_space(10.0);
                card_frame().inner_margin(Margin::same(12.0)).show(ui, |ui| {
                    egui::Grid::new("incoming_info")
                        .num_columns(2)
                        .spacing([24.0, 6.0])
                        .show(ui, |ui| {
                            ui.label(RichText::new("Remote Device").color(TEXT_MUTED));
                            ui.label(RichText::new("DeskStream Peer").strong().color(TEXT_DARK));
                            ui.end_row();
                            ui.label(RichText::new("Remote ID").color(TEXT_MUTED));
                            ui.label(RichText::new(fmt_id(&self.incoming_caller_id)).strong().color(ACCENT_RED));
                            ui.end_row();
                        });
                });
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Allow the remote device to:")
                        .strong()
                        .size(13.0)
                        .color(TEXT_DARK),
                );
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.perm_view, "View Screen");
                    ui.checkbox(&mut self.perm_control, "Control Input");
                    ui.checkbox(&mut self.perm_file, "File Transfer");
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let deny = egui::Button::new(
                        RichText::new("Deny").strong().color(ACCENT_RED),
                    )
                    .fill(ACCENT_RED_SOFT)
                    .stroke(Stroke::new(1.0, Color32::from_rgb(252, 165, 165)))
                    .min_size(Vec2::new(180.0, 40.0));
                    if ui.add(deny).clicked() {
                        if !self.incoming_session_id.is_empty() {
                            let _ = self.signal_tx.send(signaling::SignalCmd::RejectSession {
                                session_id: self.incoming_session_id.clone(),
                            });
                        }
                        self.show_incoming_modal = false;
                    }
                    ui.add_space(10.0);
                    let accept = egui::Button::new(
                        RichText::new("Accept").strong().color(Color32::WHITE),
                    )
                    .fill(GREEN_OK)
                    .min_size(Vec2::new(180.0, 40.0));
                    if ui.add(accept).clicked() {
                        self.is_caller = false;
                        if !self.incoming_session_id.is_empty() {
                            let _ = self.signal_tx.send(signaling::SignalCmd::AcceptSession {
                                session_id: self.incoming_session_id.clone(),
                            });
                        }
                        self.show_incoming_modal = false;
                        self.screen = ViewScreen::ActiveSession;
                    }
                });
                ui.add_space(8.0);
                ui.checkbox(&mut self.remember_choice, "Remember my choice for this device");
            });
    }
}

impl eframe::App for DeskStreamNativeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        while let Ok(ev) = self.signal_rx.try_recv() {
            match ev {
                signaling::SignalEvent::Status(signaling::SignalStatus::Connecting) => {
                    self.signal_online = false;
                    self.status_text = "Connecting to signaling...".to_string();
                }
                signaling::SignalEvent::Status(signaling::SignalStatus::Online) => {
                    self.signal_online = true;
                    self.status_text = "Ready for connections".to_string();
                }
                signaling::SignalEvent::Status(signaling::SignalStatus::Offline(err)) => {
                    self.signal_online = false;
                    self.status_text = format!("Offline: {err}");
                }
                signaling::SignalEvent::IncomingSession {
                    session_id,
                    caller_id,
                } => {
                    self.incoming_session_id = session_id;
                    self.incoming_caller_id = caller_id;
                    self.show_incoming_modal = true;
                }
                signaling::SignalEvent::SessionPending { target_id } => {
                    self.connect_msg = Some((
                        format!("Waiting for {} to accept...", fmt_id(&target_id)),
                        false,
                    ));
                }
                signaling::SignalEvent::PresenceStatus { target_id, online } => {
                    self.presence = Some((target_id, online));
                }
                signaling::SignalEvent::SessionAccepted { session_id } => {
                    self.connect_msg = None;
                    self.status_text = "Session accepted".to_string();
                    self.active_session_id = session_id.clone();
                    self.pending_answer = None;
                    self.pending_ice.clear();
                    self.screen = ViewScreen::ActiveSession;
                    if self.is_caller {
                        self.remote_resolution = "Starting WebRTC viewer...".to_string();
                        if let Some(old) = self.webrtc_handle.take() {
                            old.stop();
                        }
                        let sig_tx = self.signal_tx.clone();
                        let store = Arc::clone(&self.frame_store);
                        let chat_tx = self.chat_in_tx.clone();
                        let init_tx = self.webrtc_init_tx.clone();
                        self.rt.spawn(async move {
                            let res = webrtc_engine::start_viewer_session(
                                session_id, sig_tx, store, chat_tx,
                            )
                            .await
                            .map(Arc::new);
                            let _ = init_tx.send(res);
                        });
                    } else {
                        self.remote_resolution = "Waiting for viewer offer...".to_string();
                    }
                }
                signaling::SignalEvent::SessionRejected => {
                    self.connect_msg =
                        Some(("The remote device declined the request.".into(), true));
                }
                signaling::SignalEvent::ServerError { code, message } => {
                    if code == "TARGET_OFFLINE" {
                        let t: String = self
                            .remote_id_input
                            .chars()
                            .filter(|c| !c.is_whitespace())
                            .collect();
                        self.connect_msg = Some((
                            format!(
                                "Device {} is offline or not registered. Check the ID and that DeskStream is running on it.",
                                fmt_id(&t)
                            ),
                            true,
                        ));
                        self.presence = Some((t, false));
                    } else if self.signal_online {
                        // Errors about a request must not overwrite the local device status.
                        self.connect_msg = Some((message, true));
                    } else {
                        // Registration problems (INVALID_CREDENTIALS, RATE_LIMITED, ...)
                        self.status_text = message;
                    }
                }
                signaling::SignalEvent::WebRtcOffer { session_id, sdp } => {
                    self.active_session_id = session_id.clone();
                    self.pending_answer = None;
                    self.pending_ice.clear();
                    self.screen = ViewScreen::ActiveSession;
                    self.remote_resolution = "Sharing this screen...".to_string();
                    if let Some(old) = self.webrtc_handle.take() {
                        old.stop();
                    }
                    let sig_tx = self.signal_tx.clone();
                    let chat_tx = self.chat_in_tx.clone();
                    let init_tx = self.webrtc_init_tx.clone();
                    let allow_control = self.perm_control;
                    self.rt.spawn(async move {
                        let res = webrtc_engine::start_host_session(
                            session_id,
                            sdp,
                            sig_tx,
                            chat_tx,
                            allow_control,
                        )
                        .await
                        .map(Arc::new);
                        let _ = init_tx.send(res);
                    });
                }
                signaling::SignalEvent::WebRtcAnswer { session_id, sdp } => {
                    if session_id != self.active_session_id {
                        continue;
                    }
                    if let Some(handle) = self.webrtc_handle.clone() {
                        let init_tx = self.webrtc_init_tx.clone();
                        self.rt.spawn(async move {
                            if let Err(e) = handle.set_remote_answer(sdp).await {
                                let _ = init_tx.send(Err(e));
                            }
                        });
                    } else {
                        self.pending_answer = Some(sdp);
                    }
                }
                signaling::SignalEvent::WebRtcIce { session_id, candidate } => {
                    if session_id != self.active_session_id {
                        continue;
                    }
                    if let Some(handle) = self.webrtc_handle.clone() {
                        // The engine queues candidates until the remote description is set.
                        self.rt.spawn(async move {
                            let _ = handle.add_ice_candidate(candidate).await;
                        });
                    } else {
                        self.pending_ice.push(candidate);
                    }
                }
                signaling::SignalEvent::SessionEnded { reason } => {
                    if let Some(h) = self.webrtc_handle.take() {
                        h.stop();
                    }
                    self.pending_answer = None;
                    self.pending_ice.clear();
                    self.remote_texture = None;
                    self.active_session_id.clear();
                    self.last_frame_seq = 0;
                    self.rendered_frames = 0;
                    self.remote_resolution = "Waiting for remote frame...".to_string();
                    self.screen = ViewScreen::Dashboard;
                    self.connect_msg = Some((format!("Session ended: {reason}"), true));
                }
            }
        }
        while let Ok(res) = self.webrtc_init_rx.try_recv() {
            match res {
                Ok(handle) => {
                    // Replay anything that arrived while the connection was being built.
                    if self.is_caller {
                        let hk = Arc::clone(&handle);
                        platform::kbd_hook::set_sink(Some(Arc::new(
                            move |k: platform::kbd_hook::HookKey| {
                                use platform::input::RemoteInputEvent as Ev;
                                hk.queue_input(if k.down {
                                    Ev::KeyDown { vk_code: k.vk, scan: k.scan, extended: k.extended }
                                } else {
                                    Ev::KeyUp { vk_code: k.vk, scan: k.scan, extended: k.extended }
                                });
                            },
                        )));
                    }
                    let answer = self.pending_answer.take();
                    let ices = std::mem::take(&mut self.pending_ice);
                    if answer.is_some() || !ices.is_empty() {
                        let h = Arc::clone(&handle);
                        let init_tx = self.webrtc_init_tx.clone();
                        self.rt.spawn(async move {
                            if let Some(sdp) = answer {
                                if let Err(e) = h.set_remote_answer(sdp).await {
                                    let _ = init_tx.send(Err(e));
                                }
                            }
                            for c in ices {
                                let _ = h.add_ice_candidate(c).await;
                            }
                        });
                    }
                    // Sync current Mic/Speaker state immediately so a muted mic never transmits!
                    handle.mic_enabled.store(self.mic_enabled, std::sync::atomic::Ordering::SeqCst);
                    handle.speaker_muted.store(self.speaker_muted, std::sync::atomic::Ordering::SeqCst);
                    self.webrtc_handle = Some(handle);
                }
                Err(e) => {
                    self.remote_resolution = format!("WebRTC error: {e}");
                }
            }
        }
        while let Ok((sender, text)) = self.chat_in_rx.try_recv() {
            if sender == "__FILE__" {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) {
                    match val.get("type").and_then(|v| v.as_str()) {
                        Some("file.offer") => {
                            let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            if !self.perm_file {
                                if let Some(h) = self.webrtc_handle.clone() {
                                    self.rt.spawn(async move {
                                        h.send_json(serde_json::json!({ "type": "file.reject", "id": id })).await;
                                    });
                                }
                            } else {
                                let name = val.get("name").and_then(|v| v.as_str()).unwrap_or("file").to_string();
                                let is_folder = val.get("is_folder").and_then(|v| v.as_bool()).unwrap_or(false);
                                let size = val.get("size").and_then(|v| v.as_u64()).unwrap_or(0);
                                self.incoming_file = Some((id, name, is_folder, size));
                            }
                        }
                        Some("file.accept") => {
                            let id = val.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            if let Some((pid, path, is_temp_zip)) = self.pending_send_file.take() {
                                if pid == id {
                                    if let Some(h) = self.webrtc_handle.clone() {
                                        self.file_status = Some("Sending...".to_string());
                                        let id_c = pid.clone();
                                        self.rt.spawn(async move {
                                            use std::io::Read;
                                            if let Ok(mut f) = std::fs::File::open(&path) {
                                                let mut buf = vec![0u8; file_transfer::CHUNK_SIZE];
                                                loop {
                                                    match f.read(&mut buf) {
                                                        Ok(0) => break,
                                                        Ok(n) => {
                                                            let b64 = file_transfer::base64_encode(&buf[..n]);
                                                            h.send_json(serde_json::json!({
                                                                "type": "file.chunk",
                                                                "id": id_c,
                                                                "data": b64,
                                                            })).await;
                                                        }
                                                        Err(_) => break,
                                                    }
                                                }
                                            }
                                            h.send_json(serde_json::json!({
                                                "type": "file.done",
                                                "id": id_c,
                                            })).await;
                                            if is_temp_zip {
                                                let _ = std::fs::remove_file(&path);
                                            }
                                        });
                                    }
                                }
                            }
                        }
                        Some("file.reject") => {
                            self.pending_send_file = None;
                            self.file_status = Some("Transfer declined by receiver.".to_string());
                        }
                        Some("file.chunk") => {
                            if let Some(b64) = val.get("data").and_then(|v| v.as_str()) {
                                if let Ok(bytes) = file_transfer::base64_decode(b64) {
                                    if let Some((_, _, _, _, file, written)) = self.active_recv_file.as_mut() {
                                        use std::io::Write;
                                        let _ = file.write_all(&bytes);
                                        *written += bytes.len() as u64;
                                    }
                                }
                            }
                        }
                        Some("file.done") => {
                            if let Some((_id, name, is_folder, dest, file, written)) = self.active_recv_file.take() {
                                drop(file);
                                if is_folder {
                                    if let Some(extract_dir) = file_transfer::pick_save_folder() {
                                        let _ = file_transfer::unzip_to_folder(&dest, &extract_dir);
                                        self.file_status = Some(format!("Folder received to {}", extract_dir.display()));
                                    }
                                } else {
                                    self.file_status = Some(format!("Saved {name} ({} KB)", written / 1024));
                                }
                            }
                        }
                        Some("cursor.host") => {
                            if let (Some(x), Some(y)) = (
                                val.get("x").and_then(|v| v.as_f64()),
                                val.get("y").and_then(|v| v.as_f64()),
                            ) {
                                self.host_cursor_norm = Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
                            }
                        }
                        Some("role.swap.request") => {
                            self.show_swap_request_modal = true;
                        }
                        Some("role.swap.reject") => {
                            self.swap_status_msg = Some("Swap screen request declined.".to_string());
                        }
                        Some("role.swap.accept") => {
                            self.swap_status_msg = None;
                            // Opposite peer accepted: swap roles and re-negotiate.
                            self.is_caller = !self.is_caller;
                            self.remote_texture = None;
                            self.last_frame_seq = 0;
                            self.rendered_frames = 0;
                            self.pending_answer = None;
                            self.pending_ice.clear();
                            if self.is_caller {
                                self.remote_resolution = "Starting WebRTC viewer (swapped)...".to_string();
                                if let Some(old) = self.webrtc_handle.take() {
                                    old.stop();
                                }
                                let sid = self.active_session_id.clone();
                                let sig_tx = self.signal_tx.clone();
                                let store = Arc::clone(&self.frame_store);
                                let chat_tx = self.chat_in_tx.clone();
                                let init_tx = self.webrtc_init_tx.clone();
                                self.rt.spawn(async move {
                                    let res = webrtc_engine::start_viewer_session(sid, sig_tx, store, chat_tx)
                                        .await
                                        .map(Arc::new);
                                    let _ = init_tx.send(res);
                                });
                            } else {
                                self.remote_resolution = "Waiting for viewer offer (swapped)...".to_string();
                            }
                        }
                        _ => {}
                    }
                }
            } else {
                self.chat_messages.push((sender, text));
            }
        }
        if self.screen == ViewScreen::ActiveSession {
            if let Some(raw) = self.frame_store.take_if_newer(self.last_frame_seq) {
                if raw.len() >= 16 {
                    let seq = u64::from_le_bytes(raw[0..8].try_into().unwrap_or([0; 8]));
                    let w = u32::from_le_bytes(raw[8..12].try_into().unwrap_or([0; 4])) as usize;
                    let h = u32::from_le_bytes(raw[12..16].try_into().unwrap_or([0; 4])) as usize;
                    let pixels = &raw[16..];
                    if w > 0 && h > 0 && pixels.len() >= w * h * 4 {
                        self.last_frame_seq = seq;
                        self.rendered_frames += 1;
                        self.remote_resolution = format!("{w}x{h}");
                        let image = egui::ColorImage::from_rgba_unmultiplied(
                            [w, h],
                            &pixels[..w * h * 4],
                        );
                        if let Some(tex) = &mut self.remote_texture {
                            tex.set(image, egui::TextureOptions::LINEAR);
                        } else {
                            self.remote_texture = Some(ctx.load_texture(
                                "remote_viewport",
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                        ctx.request_repaint();
                    }
                }
            }
        }
        // Poll presence of the typed ID: on change, then every 5 s while it stays a valid ID.
        {
            let target: String = self
                .remote_id_input
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect();
            let now = ctx.input(|i| i.time);
            if self.signal_online && is_device_id(&target) {
                let due = match &self.lookup_sent {
                    Some((t, at)) => *t != target || now - *at > 5.0,
                    None => true,
                };
                if due {
                    let _ = self.signal_tx.send(signaling::SignalCmd::LookupPresence {
                        target_id: target.clone(),
                    });
                    self.lookup_sent = Some((target, now));
                }
            } else {
                self.lookup_sent = None;
                self.presence = None;
            }
        }
        if self.copied_flash > 0.0 {
            self.copied_flash = (self.copied_flash - ctx.input(|i| i.unstable_dt as f64)).max(0.0);
            ctx.request_repaint();
        }

        // Light native desktop theme
        let mut visuals = egui::Visuals::light();
        visuals.panel_fill = BG_PAGE;
        visuals.window_fill = BG_CARD;
        ctx.set_visuals(visuals);

        let is_viewer_session = self.screen == ViewScreen::ActiveSession && self.is_caller;
        let is_host_session = self.screen == ViewScreen::ActiveSession && !self.is_caller;
        // Capture the whole keyboard (Alt+Tab, Win, ...) while a remote-control viewer session
        // is running. The hook itself checks that one of our windows is in the foreground.
        let hook_wanted = is_viewer_session
            && self.mode == ConnectMode::Desktop
            && !self.show_chat_panel
            && self.webrtc_handle.is_some();
        platform::kbd_hook::set_active(hook_wanted);
        if !hook_wanted {
            // Anything still held (chat opened, session ended, ...) is released on the Host.
            platform::kbd_hook::release_held();
        }
        // Sync Viewer clipboard text -> Host every 0.4s so Ctrl+C / Ctrl+V works across PCs.
        if is_viewer_session && self.webrtc_handle.is_some() {
            let now = ctx.input(|i| i.time);
            if now - self.last_clip_poll >= 0.4 {
                self.last_clip_poll = now;
                if let Some(text) = platform::clipboard::get_text() {
                    if !text.is_empty() && text != self.last_viewer_clip {
                        self.last_viewer_clip = text.clone();
                        if let Some(h) = self.webrtc_handle.clone() {
                            self.rt.spawn(async move {
                                h.send_json(serde_json::json!({
                                    "type": "clipboard.sync",
                                    "text": text,
                                })).await;
                            });
                        }
                    }
                }
            }
        }
        // Keep Host main window normal; the floating control button below is a real OS topmost overlay.
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(egui::WindowLevel::Normal));
        // Viewer uses full-screen overlay pill toolbar instead of a solid top bar.
        if is_viewer_session {
            egui::Area::new(egui::Id::new("viewer_overlay_toolbar"))
                .movable(true)
                .default_pos(egui::pos2(240.0, 12.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    Frame::none()
                        .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 225))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(71, 85, 105)))
                        .rounding(Rounding::same(22.0))
                        .inner_margin(Margin::symmetric(12.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("● {}", fmt_id(&self.remote_id_input)))
                                        .size(12.0)
                                        .strong()
                                        .color(GREEN_OK),
                                );
                                ui.separator();
                                let is_rec = self.rec_stop.is_some();
                                let rec_btn = egui::Button::new(
                                    RichText::new(if is_rec { "■ Stop" } else { "● Rec" })
                                        .strong()
                                        .color(if is_rec { Color32::WHITE } else { ACCENT_RED }),
                                )
                                .fill(if is_rec { ACCENT_RED } else { Color32::from_rgb(30, 41, 59) })
                                .rounding(Rounding::same(12.0));
                                if ui.add(rec_btn).on_hover_text("Start / Stop Screen Recording").clicked() {
                                    self.toggle_screen_recording();
                                }
                                if ui.add(egui::Button::new(RichText::new("⇄ Swap").color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).rounding(Rounding::same(12.0))).on_hover_text("Request Swap Screen").clicked() {
                                    if let Some(h) = self.webrtc_handle.clone() {
                                        self.swap_status_msg = Some("Waiting for remote peer to accept swap...".to_string());
                                        self.rt.spawn(async move {
                                            h.send_json(serde_json::json!({ "type": "role.swap.request" })).await;
                                        });
                                    }
                                }
                                if ui.add(egui::Button::new(RichText::new("📁 Files").color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).rounding(Rounding::same(12.0))).on_hover_text("File / Folder Transfer").clicked() {
                                    self.show_file_menu = !self.show_file_menu;
                                }
                                if ui.add(egui::Button::new(RichText::new(if self.fit_mode_fill { "⊞ Fit" } else { "⊞ 1:1" }).color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).rounding(Rounding::same(12.0))).on_hover_text("Toggle Screen Fit / 1:1").clicked() {
                                    self.fit_mode_fill = !self.fit_mode_fill;
                                }
                                let mic_btn = egui::Button::new(
                                    RichText::new(if self.mic_enabled { "🎙 Mic" } else { "🔇 Muted" })
                                        .strong()
                                        .color(if self.mic_enabled { GREEN_OK } else { ACCENT_RED }),
                                )
                                .fill(Color32::from_rgb(30, 41, 59))
                                .rounding(Rounding::same(12.0));
                                if ui.add(mic_btn).on_hover_text("Toggle Microphone").clicked() {
                                    self.mic_enabled = !self.mic_enabled;
                                    if let Some(h) = &self.webrtc_handle {
                                        h.mic_enabled.store(self.mic_enabled, std::sync::atomic::Ordering::SeqCst);
                                    }
                                }
                                if ui.add(egui::Button::new(RichText::new("💬 Chat").color(Color32::WHITE)).fill(if self.show_chat_panel { Color32::from_rgb(51, 65, 85) } else { Color32::from_rgb(30, 41, 59) }).rounding(Rounding::same(12.0))).on_hover_text("Toggle Session Chat").clicked() {
                                    self.show_chat_panel = !self.show_chat_panel;
                                }
                                if ui.add(egui::Button::new(RichText::new("End").strong().color(Color32::WHITE)).fill(ACCENT_RED).rounding(Rounding::same(12.0))).clicked() {
                                    if !self.active_session_id.is_empty() {
                                        let _ = self.signal_tx.send(signaling::SignalCmd::EndSession {
                                            session_id: self.active_session_id.clone(),
                                        });
                                    }
                                    if let Some(h) = self.webrtc_handle.take() {
                                        h.stop();
                                    }
                                    self.pending_answer = None;
                                    self.pending_ice.clear();
                                    self.remote_texture = None;
                                    self.active_session_id.clear();
                                    self.last_frame_seq = 0;
                                    self.rendered_frames = 0;
                                    self.remote_resolution = "Waiting for remote frame...".to_string();
                                    self.screen = ViewScreen::Dashboard;
                                    self.status_text = "Ready for connections".to_string();
                                }
                            });
                        });
                });
        } else if false {
            egui::TopBottomPanel::top("session_top")
                .frame(
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER_LIGHT))
                        .inner_margin(Margin::symmetric(14.0, 10.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if let Some(logo) = &self.logo_texture {
                            ui.add(egui::Image::new(logo).fit_to_exact_size(Vec2::new(108.0, 34.0)));
                        } else {
                            ui.label(
                                RichText::new("DeskStream")
                                    .size(17.0)
                                    .strong()
                                    .color(TEXT_DARK),
                            );
                        }
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                "{}  |  {}  |  ● Connected",
                                self.remote_id_input,
                                if self.mode == ConnectMode::Desktop {
                                    "Full Control"
                                } else {
                                    "View Only"
                                }
                            ))
                            .size(13.0)
                            .color(GREEN_OK),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let end_btn = egui::Button::new(
                                RichText::new("End Session").color(ACCENT_RED).strong(),
                            )
                            .fill(BG_CARD)
                            .stroke(Stroke::new(1.0, Color32::from_rgb(252, 165, 165)))
                            .min_size(Vec2::new(100.0, 30.0));
                            if ui.add(end_btn).clicked() {
                                if !self.active_session_id.is_empty() {
                                    let _ = self.signal_tx.send(signaling::SignalCmd::EndSession {
                                        session_id: self.active_session_id.clone(),
                                    });
                                }
                                if let Some(h) = self.webrtc_handle.take() {
                                    h.stop();
                                }
                                self.pending_answer = None;
                                self.pending_ice.clear();
                                self.remote_texture = None;
                                self.active_session_id.clear();
                                self.last_frame_seq = 0;
                                self.rendered_frames = 0;
                                self.remote_resolution = "Waiting for remote frame...".to_string();
                                self.screen = ViewScreen::Dashboard;
                                self.status_text = "Ready for connections".to_string();
                            }
                            let _ = ui.button("Settings");
                            let is_rec = self.rec_stop.is_some();
                            let rec_btn = egui::Button::new(
                                RichText::new(if is_rec { "■ Stop" } else { "● Rec" })
                                    .strong()
                                    .color(if is_rec { Color32::WHITE } else { ACCENT_RED }),
                            )
                            .fill(if is_rec { ACCENT_RED } else { ACCENT_RED_SOFT })
                            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(252, 165, 165)))
                            .rounding(Rounding::same(6.0));
                            if ui.add(rec_btn).on_hover_text("Start / Stop Screen Recording").clicked() {
                                self.toggle_screen_recording();
                            }
                            let swap_btn = egui::Button::new(RichText::new("⇄ Swap").color(TEXT_DARK))
                                .fill(BG_CARD)
                                .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                                .rounding(Rounding::same(6.0));
                            if ui.add(swap_btn).on_hover_text("Request Swap Screen").clicked() {
                                if let Some(h) = self.webrtc_handle.clone() {
                                    self.swap_status_msg = Some("Waiting for remote peer to accept swap...".to_string());
                                    self.rt.spawn(async move {
                                        h.send_json(serde_json::json!({ "type": "role.swap.request" })).await;
                                    });
                                }
                            }
                            let ft_btn = egui::Button::new(RichText::new("📁 Files").color(TEXT_DARK))
                                .fill(BG_CARD)
                                .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                                .rounding(Rounding::same(6.0));
                            if ui.add(ft_btn).on_hover_text("File / Folder Transfer").clicked() {
                                self.show_file_menu = !self.show_file_menu;
                            }
                            let fit_btn = egui::Button::new(RichText::new(if self.fit_mode_fill { "⊞ Fit" } else { "⊞ 1:1" }).color(TEXT_DARK))
                                .fill(BG_CARD)
                                .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                                .rounding(Rounding::same(6.0));
                            if ui.add(fit_btn).on_hover_text("Toggle Screen Fit / 1:1").clicked() {
                                self.fit_mode_fill = !self.fit_mode_fill;
                            }
                            let mic_btn = egui::Button::new(
                                RichText::new(if self.mic_enabled { "🎙 Mic" } else { "🔇 Muted" })
                                    .strong()
                                    .color(if self.mic_enabled { GREEN_OK } else { ACCENT_RED }),
                            )
                            .fill(if self.mic_enabled { Color32::from_rgb(240, 253, 244) } else { ACCENT_RED_SOFT })
                            .stroke(Stroke::new(1.0_f32, if self.mic_enabled { Color32::from_rgb(134, 239, 172) } else { Color32::from_rgb(252, 165, 165) }))
                            .rounding(Rounding::same(6.0));
                            if ui.add(mic_btn).on_hover_text("Toggle Microphone").clicked() {
                                self.mic_enabled = !self.mic_enabled;
                                if let Some(h) = &self.webrtc_handle {
                                    h.mic_enabled.store(
                                        self.mic_enabled,
                                        std::sync::atomic::Ordering::SeqCst,
                                    );
                                }
                            }
                            let chat_btn = egui::Button::new(RichText::new(if self.show_chat_panel { "💬 Hide" } else { "💬 Chat" }).color(TEXT_DARK))
                                .fill(if self.show_chat_panel { ACCENT_RED_SOFT } else { BG_CARD })
                                .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                                .rounding(Rounding::same(6.0));
                            if ui.add(chat_btn).on_hover_text("Toggle Session Chat").clicked() {
                                self.show_chat_panel = !self.show_chat_panel;
                            }
                        });
                    });
                });
        } else {
            // Left sidebar for Dashboard
            egui::SidePanel::left("sidebar")
                .exact_width(220.0)
                .resizable(false)
                .frame(
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER_LIGHT))
                        .inner_margin(Margin::same(14.0)),
                )
                .show(ctx, |ui| {
                    self.render_sidebar(ui);
                });

            // Bottom status bar
            egui::TopBottomPanel::bottom("status_bar")
                .frame(
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER_LIGHT))
                        .inner_margin(Margin::symmetric(14.0, 6.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(&self.status_text)
                                .size(12.0)
                                .color(TEXT_MUTED),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(
                                RichText::new(format!(
                                    "v{}  |  Signaling: {}",
                                    env!("CARGO_PKG_VERSION"),
                                    if self.signal_online { "Online" } else { "Not connected" }
                                ))
                                .size(12.0)
                                .color(if self.signal_online { GREEN_OK } else { ACCENT_RED }),
                            );
                        });
                    });
                });
        }

        egui::CentralPanel::default()
            .frame(Frame::none().fill(BG_PAGE).inner_margin(Margin::same(18.0)))
            .show(ctx, |ui| match self.screen {
                ViewScreen::Dashboard => match self.tab {
                    NavTab::NewSession => self.render_dashboard(ui),
                    NavTab::RecentSessions => self.render_recent_sessions_page(ui),
                    NavTab::Settings => self.render_settings_page(ui),
                    NavTab::About => self.render_about_page(ui),
                },
                ViewScreen::ActiveSession if is_host_session => match self.tab {
                    NavTab::NewSession => self.render_dashboard(ui),
                    NavTab::RecentSessions => self.render_recent_sessions_page(ui),
                    NavTab::Settings => self.render_settings_page(ui),
                    NavTab::About => self.render_about_page(ui),
                },
                ViewScreen::ActiveSession => self.render_active_session(ui),
            });

        // Real OS-level always-on-top floating circular button + control card for Host.
        // Shows over ALL applications (even when DeskStream is minimized or behind another app).
        if is_host_session {
            let win_size = if self.host_menu_open {
                [280.0_f32, 340.0]
            } else {
                [60.0_f32, 60.0]
            };
            let vp_builder = egui::ViewportBuilder::default()
                .with_title("DeskStream Controls")
                .with_decorations(false)
                .with_transparent(true)
                .with_always_on_top()
                .with_taskbar(false)
                .with_resizable(false)
                .with_inner_size(win_size)
                .with_position([1080.0, 560.0]);
            ctx.show_viewport_immediate(
                egui::ViewportId::from_hash_of("host_floating_overlay"),
                vp_builder,
                |vp_ctx, _| {
                    egui::CentralPanel::default()
                        .frame(Frame::none().fill(Color32::TRANSPARENT))
                        .show(vp_ctx, |ui| {
                            if self.host_menu_open {
                                Frame::none()
                                    .fill(Color32::from_rgb(15, 23, 42))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85)))
                                    .rounding(Rounding::same(12.0))
                                    .inner_margin(Margin::same(16.0))
                                    .show(ui, |ui| {
                                        ui.set_width(240.0);
                                        let header_resp = ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.label(RichText::new(fmt_id(&self.incoming_caller_id)).strong().size(14.0).color(Color32::WHITE));
                                                ui.label(RichText::new("● Connected · Sharing Screen").size(11.5).color(GREEN_OK));
                                            });
                                            ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                                if ui.small_button("X").clicked() {
                                                    self.host_menu_open = false;
                                                }
                                            });
                                        }).response;
                                        if header_resp.interact(egui::Sense::drag()).drag_started() {
                                            vp_ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                        }
                                        ui.add_space(10.0);
                                        let btn_w = ui.available_width();
                                        let mic_label = if self.mic_enabled { "Mic On (Mute)" } else { "Mic Off (Unmute)" };
                                        if ui.add(egui::Button::new(RichText::new(mic_label).color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).min_size(Vec2::new(btn_w, 34.0))).clicked() {
                                            self.mic_enabled = !self.mic_enabled;
                                            if let Some(h) = &self.webrtc_handle {
                                                h.mic_enabled.store(self.mic_enabled, std::sync::atomic::Ordering::SeqCst);
                                            }
                                        }
                                        ui.add_space(4.0);
                                        if ui.add(egui::Button::new(RichText::new("Reverse Screen Sharing").color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).min_size(Vec2::new(btn_w, 34.0))).clicked() {
                                            if let Some(h) = self.webrtc_handle.clone() {
                                                self.rt.spawn(async move {
                                                    h.send_json(serde_json::json!({ "type": "role.swap.request" })).await;
                                                });
                                            }
                                        }
                                        ui.add_space(4.0);
                                        if ui.add(egui::Button::new(RichText::new("File Sharing").color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).min_size(Vec2::new(btn_w, 34.0))).clicked() {
                                            self.show_file_menu = !self.show_file_menu;
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                                        }
                                        ui.add_space(4.0);
                                        if ui.add(egui::Button::new(RichText::new("Chat").color(Color32::WHITE)).fill(Color32::from_rgb(30, 41, 59)).min_size(Vec2::new(btn_w, 34.0))).clicked() {
                                            self.show_chat_panel = !self.show_chat_panel;
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                                        }
                                        ui.add_space(10.0);
                                        if ui.add(egui::Button::new(RichText::new("Disconnect").strong().color(Color32::WHITE)).fill(ACCENT_RED).min_size(Vec2::new(btn_w, 36.0))).clicked() {
                                            if !self.active_session_id.is_empty() {
                                                let _ = self.signal_tx.send(signaling::SignalCmd::EndSession {
                                                    session_id: self.active_session_id.clone(),
                                                });
                                            }
                                            if let Some(h) = self.webrtc_handle.take() {
                                                h.stop();
                                            }
                                            self.host_menu_open = false;
                                            self.remote_texture = None;
                                            self.active_session_id.clear();
                                            self.screen = ViewScreen::Dashboard;
                                        }
                                    });
                            } else {
                                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(52.0), egui::Sense::click_and_drag());
                                ui.painter().circle_filled(rect.center(), 24.0, Color32::from_rgb(15, 23, 42));
                                ui.painter().circle_stroke(rect.center(), 24.0, Stroke::new(2.0_f32, ACCENT_RED));
                                for dy in [-7.0_f32, 0.0, 7.0] {
                                    ui.painter().circle_filled(egui::pos2(rect.center().x, rect.center().y + dy), 2.8, Color32::WHITE);
                                }
                                if resp.drag_started() {
                                    vp_ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                                }
                                if resp.on_hover_text("Session Controls (drag to move)").clicked() {
                                    self.host_menu_open = true;
                                }
                            }
                        });
                },
            );
        }

        if self.screen == ViewScreen::ActiveSession && self.show_chat_panel {
            egui::SidePanel::right("native_chat_panel")
                .exact_width(320.0)
                .resizable(false)
                .frame(
                    Frame::none()
                        .fill(BG_PAGE)
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .inner_margin(Margin::same(12.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Session Chat").strong().size(15.0).color(TEXT_DARK));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("X").clicked() {
                                self.show_chat_panel = false;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(6.0);
                    egui::ScrollArea::vertical()
                        .stick_to_bottom(true)
                        .max_height(ui.available_height() - 62.0)
                        .show(ui, |ui| {
                            if self.chat_messages.is_empty() {
                                ui.vertical_centered(|ui| {
                                    ui.add_space(40.0);
                                    ui.label(RichText::new("No messages yet").strong().color(TEXT_MUTED));
                                    ui.label(RichText::new("Say hello to start chatting").size(12.0).color(TEXT_MUTED));
                                });
                            }
                            for (sender, text) in &self.chat_messages {
                                let is_me = sender == &self.local_alias;
                                ui.with_layout(
                                    if is_me { Layout::right_to_left(Align::TOP) } else { Layout::left_to_right(Align::TOP) },
                                    |ui| {
                                        let bg = if is_me { ACCENT_RED } else { BG_CARD };
                                        let fg = if is_me { Color32::WHITE } else { TEXT_DARK };
                                        let border = if is_me { ACCENT_RED } else { BORDER_LIGHT };
                                        Frame::none()
                                            .fill(bg)
                                            .stroke(Stroke::new(1.0_f32, border))
                                            .rounding(Rounding::same(10.0))
                                            .inner_margin(Margin::symmetric(10.0, 7.0))
                                            .show(ui, |ui| {
                                                ui.set_max_width(230.0);
                                                ui.vertical(|ui| {
                                                    if !is_me {
                                                        ui.label(RichText::new(sender).size(10.5).strong().color(TEXT_MUTED));
                                                    }
                                                    ui.label(RichText::new(text).size(13.0).color(fg));
                                                });
                                            });
                                    },
                                );
                                ui.add_space(6.0);
                            }
                        });
                    ui.add_space(4.0);
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::symmetric(8.0, 6.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut self.chat_input)
                                        .frame(false)
                                        .hint_text("Type a message...")
                                        .desired_width(215.0),
                                );
                                let send = ui
                                    .add(
                                        egui::Button::new(RichText::new("Send").strong().color(Color32::WHITE))
                                            .fill(ACCENT_RED)
                                            .rounding(Rounding::same(6.0)),
                                    )
                                    .clicked()
                                    || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                                if send && !self.chat_input.trim().is_empty() {
                                    let msg = self.chat_input.trim().to_string();
                                    let sender = self.local_alias.clone();
                                    self.chat_messages.push((sender.clone(), msg.clone()));
                                    if let Some(h) = self.webrtc_handle.clone() {
                                        self.rt.spawn(async move {
                                            h.send_chat_text(&sender, &msg).await;
                                        });
                                    }
                                    self.chat_input.clear();
                                }
                            });
                        });
                });
        }

        if self.screen == ViewScreen::ActiveSession && self.show_file_menu {
            egui::Window::new("File Transfer")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::RIGHT_TOP, [-16.0, 56.0])
                .show(ctx, |ui| {
                    ui.label(RichText::new("Send any file or folder to the remote device.").size(12.0).color(TEXT_MUTED));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if ui.button("Send File...").clicked() {
                            self.show_file_menu = false;
                            if let Some(path) = file_transfer::pick_file() {
                                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                                let id = format!("ft-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
                                self.pending_send_file = Some((id.clone(), path, false));
                                self.file_status = Some(format!("Waiting for receiver to accept {name}..."));
                                if let Some(h) = self.webrtc_handle.clone() {
                                    self.rt.spawn(async move {
                                        h.send_json(serde_json::json!({
                                            "type": "file.offer",
                                            "id": id,
                                            "name": name,
                                            "is_folder": false,
                                            "size": size,
                                        })).await;
                                    });
                                }
                            }
                        }
                        if ui.button("Send Folder...").clicked() {
                            self.show_file_menu = false;
                            if let Some(folder) = file_transfer::pick_folder() {
                                if let Ok((zip_path, zip_name)) = file_transfer::zip_folder_to_temp(&folder) {
                                    let size = std::fs::metadata(&zip_path).map(|m| m.len()).unwrap_or(0);
                                    let id = format!("ft-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
                                    self.pending_send_file = Some((id.clone(), zip_path, true));
                                    self.file_status = Some(format!("Waiting for receiver to accept {zip_name}..."));
                                    if let Some(h) = self.webrtc_handle.clone() {
                                        self.rt.spawn(async move {
                                            h.send_json(serde_json::json!({
                                                "type": "file.offer",
                                                "id": id,
                                                "name": zip_name,
                                                "is_folder": true,
                                                "size": size,
                                            })).await;
                                        });
                                    }
                                }
                            }
                        }
                    });
                    if let Some(st) = &self.file_status {
                        ui.add_space(6.0);
                        ui.label(RichText::new(st).size(11.5).color(TEXT_MUTED));
                    }
                });
        }

        if let Some((fid, fname, is_folder, fsize)) = self.incoming_file.clone() {
            egui::Window::new("Incoming File Transfer")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(RichText::new(format!("{} wants to send: {}", if is_folder { "Folder" } else { "File" }, fname)).strong());
                    ui.label(RichText::new(format!("Size: {} KB", fsize / 1024)).size(12.0).color(TEXT_MUTED));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Deny").clicked() {
                            self.incoming_file = None;
                            let fid_r = fid.clone();
                            if let Some(h) = self.webrtc_handle.clone() {
                                self.rt.spawn(async move {
                                    h.send_json(serde_json::json!({ "type": "file.reject", "id": fid_r })).await;
                                });
                            }
                        }
                        if ui.button("Accept & Save...").clicked() {
                            self.incoming_file = None;
                            let dest = if is_folder {
                                Some(std::env::temp_dir().join(format!("deskstream_recv_{fid}.zip")))
                            } else {
                                file_transfer::pick_save_file(&fname)
                            };
                            if let Some(dest_path) = dest {
                                if let Ok(file) = std::fs::File::create(&dest_path) {
                                    self.active_recv_file = Some((fid.clone(), fname, is_folder, dest_path, file, 0));
                                    self.file_status = Some("Receiving...".to_string());
                                    if let Some(h) = self.webrtc_handle.clone() {
                                        self.rt.spawn(async move {
                                            h.send_json(serde_json::json!({ "type": "file.accept", "id": fid })).await;
                                        });
                                    }
                                }
                            } else if let Some(h) = self.webrtc_handle.clone() {
                                self.rt.spawn(async move {
                                    h.send_json(serde_json::json!({ "type": "file.reject", "id": fid })).await;
                                });
                            }
                        }
                    });
                });
        }

        if self.show_incoming_modal {
            self.render_incoming_modal(ctx);
        }
        if self.show_swap_request_modal {
            egui::Window::new("Swap Screen Request")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(RichText::new("The remote peer wants to swap screen sharing roles.").strong());
                    ui.label(RichText::new("Allow reversing who shares the screen?").size(12.0).color(TEXT_MUTED));
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Deny").clicked() {
                            self.show_swap_request_modal = false;
                            if let Some(h) = self.webrtc_handle.clone() {
                                self.rt.spawn(async move {
                                    h.send_json(serde_json::json!({ "type": "role.swap.reject" })).await;
                                });
                            }
                        }
                        if ui.add(egui::Button::new(RichText::new("Accept Swap").strong().color(Color32::WHITE)).fill(GREEN_OK)).clicked() {
                            self.show_swap_request_modal = false;
                            if let Some(h) = self.webrtc_handle.clone() {
                                self.rt.spawn(async move {
                                    h.send_json(serde_json::json!({ "type": "role.swap.accept" })).await;
                                });
                            }
                            self.is_caller = !self.is_caller;
                            self.remote_texture = None;
                            self.last_frame_seq = 0;
                            self.rendered_frames = 0;
                            self.pending_answer = None;
                            self.pending_ice.clear();
                            if self.is_caller {
                                self.remote_resolution = "Starting WebRTC viewer (swapped)...".to_string();
                                let sid = self.active_session_id.clone();
                                let sig_tx = self.signal_tx.clone();
                                let store = Arc::clone(&self.frame_store);
                                let chat_tx = self.chat_in_tx.clone();
                                let init_tx = self.webrtc_init_tx.clone();
                                self.rt.spawn(async move {
                                    let res = webrtc_engine::start_viewer_session(sid, sig_tx, store, chat_tx)
                                        .await
                                        .map(Arc::new);
                                    let _ = init_tx.send(res);
                                });
                            } else {
                                self.remote_resolution = "Waiting for viewer offer (swapped)...".to_string();
                            }
                        }
                    });
                });
        }
    }
}

fn egui_key_to_vk(key: egui::Key) -> Option<u16> {
    use egui::Key::*;
    Some(match key {
        A => 0x41, B => 0x42, C => 0x43, D => 0x44, E => 0x45, F => 0x46, G => 0x47,
        H => 0x48, I => 0x49, J => 0x4A, K => 0x4B, L => 0x4C, M => 0x4D, N => 0x4E,
        O => 0x4F, P => 0x50, Q => 0x51, R => 0x52, S => 0x53, T => 0x54, U => 0x55,
        V => 0x56, W => 0x57, X => 0x58, Y => 0x59, Z => 0x5A,
        Num0 => 0x30, Num1 => 0x31, Num2 => 0x32, Num3 => 0x33, Num4 => 0x34,
        Num5 => 0x35, Num6 => 0x36, Num7 => 0x37, Num8 => 0x38, Num9 => 0x39,
        Space => 0x20, Enter => 0x0D, Backspace => 0x08, Tab => 0x09, Escape => 0x1B,
        Delete => 0x2E, ArrowLeft => 0x25, ArrowUp => 0x26, ArrowRight => 0x27, ArrowDown => 0x28,
        Home => 0x24, End => 0x23, PageUp => 0x21, PageDown => 0x22,
        Insert => 0x2D,
        Minus => 0xBD, Equals => 0xBB, OpenBracket => 0xDB, CloseBracket => 0xDD,
        Backslash => 0xDC, Semicolon => 0xBA, Quote => 0xDE, Comma => 0xBC,
        Period => 0xBE, Slash => 0xBF, Backtick => 0xC0,
        F1 => 0x70, F2 => 0x71, F3 => 0x72, F4 => 0x73, F5 => 0x74, F6 => 0x75,
        F7 => 0x76, F8 => 0x77, F9 => 0x78, F10 => 0x79, F11 => 0x7A, F12 => 0x7B,
        _ => return None,
    })
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DeskStream")
            .with_icon(egui::IconData {
                rgba: include_bytes!("../assets/icon_64.rgba").to_vec(),
                width: 64,
                height: 64,
            })
            .with_inner_size([1120.0, 680.0])
            .with_min_inner_size([920.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "DeskStream",
        options,
        Box::new(|_cc| Ok(Box::new(DeskStreamNativeApp::default()))),
    )
}
