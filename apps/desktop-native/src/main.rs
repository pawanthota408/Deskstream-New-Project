#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod core;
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
    AddressBook,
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
        Self {
            tab: NavTab::NewSession,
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
            // Brand header
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(28.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(rect, Rounding::same(7.0), ACCENT_RED);
                ui.painter().text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "D",
                    FontId::proportional(16.0),
                    Color32::WHITE,
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("DeskStream")
                        .size(20.0)
                        .strong()
                        .color(TEXT_DARK),
                );
            });
            ui.add_space(18.0);

            let nav_items = [
                (NavTab::NewSession, "  New Session"),
                (NavTab::RecentSessions, "  Recent Sessions"),
                (NavTab::AddressBook, "  Address Book"),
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

            ui.add_space(16.0);
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                card_frame().inner_margin(Margin::same(12.0)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new(&self.local_alias)
                            .strong()
                            .size(13.0)
                            .color(TEXT_DARK),
                    );
                    ui.add_space(2.0);
                    ui.label(RichText::new("Alias").size(11.0).color(TEXT_MUTED));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(&self.local_id)
                            .strong()
                            .size(17.0)
                            .color(TEXT_DARK),
                    );
                    ui.label(RichText::new("Your ID").size(11.0).color(TEXT_MUTED));
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("● {}", self.status_text))
                            .size(12.0)
                            .color(if self.signal_online {
                                GREEN_OK
                            } else {
                                ACCENT_RED
                            }),
                    );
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

    fn render_dashboard(&mut self, ui: &mut egui::Ui) {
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
                ui.add_space(18.0);
                ui.columns(2, |mcols| {
                    let desktop_active = self.mode == ConnectMode::Desktop;
                    let d_btn = egui::Button::new(
                        RichText::new("Desktop\nFull remote control")
                            .size(12.5)
                            .color(if desktop_active { ACCENT_RED } else { TEXT_DARK }),
                    )
                    .fill(if desktop_active {
                        ACCENT_RED_SOFT
                    } else {
                        BG_CARD
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if desktop_active {
                            Color32::from_rgb(252, 165, 165)
                        } else {
                            BORDER_LIGHT
                        },
                    ))
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(mcols[0].available_width(), 52.0));
                    if mcols[0].add(d_btn).clicked() {
                        self.mode = ConnectMode::Desktop;
                    }

                    let view_active = self.mode == ConnectMode::ViewOnly;
                    let v_btn = egui::Button::new(
                        RichText::new("View Only\nView remote screen")
                            .size(12.5)
                            .color(if view_active { ACCENT_RED } else { TEXT_DARK }),
                    )
                    .fill(if view_active {
                        ACCENT_RED_SOFT
                    } else {
                        BG_CARD
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if view_active {
                            Color32::from_rgb(252, 165, 165)
                        } else {
                            BORDER_LIGHT
                        },
                    ))
                    .rounding(Rounding::same(8.0))
                    .min_size(Vec2::new(mcols[1].available_width(), 52.0));
                    if mcols[1].add(v_btn).clicked() {
                        self.mode = ConnectMode::ViewOnly;
                    }
                });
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
                    ui.centered_and_justified(|ui| {
                        ui.add(egui::Image::new(tex).fit_to_exact_size(draw_size));
                    });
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
                            ui.label(RichText::new("Sayan-Workstation").strong().color(TEXT_DARK));
                            ui.end_row();
                            ui.label(RichText::new("Remote ID").color(TEXT_MUTED));
                            ui.label(RichText::new("875 621 389").strong().color(ACCENT_RED));
                            ui.end_row();
                            ui.label(RichText::new("IP Address").color(TEXT_MUTED));
                            ui.label(RichText::new("103.247.12.45").color(TEXT_DARK));
                            ui.end_row();
                            ui.label(RichText::new("Request Time").color(TEXT_MUTED));
                            ui.label(RichText::new("Today, 10:32 AM").color(TEXT_DARK));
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
                    self.webrtc_handle = Some(handle);
                }
                Err(e) => {
                    self.remote_resolution = format!("WebRTC error: {e}");
                }
            }
        }
        while let Ok((sender, text)) = self.chat_in_rx.try_recv() {
            self.chat_messages.push((sender, text));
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

        // Top bar for Active Session
        if self.screen == ViewScreen::ActiveSession {
            egui::TopBottomPanel::top("session_top")
                .frame(
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0, BORDER_LIGHT))
                        .inner_margin(Margin::symmetric(14.0, 10.0)),
                )
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("DeskStream")
                                .size(17.0)
                                .strong()
                                .color(TEXT_DARK),
                        );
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
                            let _ = ui.button("File Transfer");
                            if ui
                                .button(if self.fit_mode_fill {
                                    "Screen Fit: ON"
                                } else {
                                    "Screen Fit: 1:1"
                                })
                                .clicked()
                            {
                                self.fit_mode_fill = !self.fit_mode_fill;
                            }
                            if ui
                                .button(if self.speaker_muted {
                                    "Speaker: OFF"
                                } else {
                                    "Speaker: ON"
                                })
                                .clicked()
                            {
                                self.speaker_muted = !self.speaker_muted;
                                if let Some(h) = &self.webrtc_handle {
                                    h.speaker_muted.store(
                                        self.speaker_muted,
                                        std::sync::atomic::Ordering::Relaxed,
                                    );
                                }
                            }
                            if ui
                                .button(if self.mic_enabled {
                                    "Mic: ON"
                                } else {
                                    "Mic: OFF"
                                })
                                .clicked()
                            {
                                self.mic_enabled = !self.mic_enabled;
                                if let Some(h) = &self.webrtc_handle {
                                    h.mic_enabled.store(
                                        self.mic_enabled,
                                        std::sync::atomic::Ordering::Relaxed,
                                    );
                                }
                            }
                            if ui
                                .button(if self.show_chat_panel {
                                    "Hide Chat"
                                } else {
                                    "Chat"
                                })
                                .clicked()
                            {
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
                ViewScreen::Dashboard => self.render_dashboard(ui),
                ViewScreen::ActiveSession => self.render_active_session(ui),
            });

        if self.screen == ViewScreen::ActiveSession && self.show_chat_panel {
            egui::SidePanel::right("native_chat_panel")
                .exact_width(300.0)
                .resizable(false)
                .frame(
                    Frame::none()
                        .fill(BG_CARD)
                        .stroke(Stroke::new(1.0_f32, BORDER_LIGHT))
                        .inner_margin(Margin::same(12.0)),
                )
                .show(ctx, |ui| {
                    ui.label(RichText::new("Session Chat").strong().size(15.0).color(TEXT_DARK));
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .max_height(ui.available_height() - 56.0)
                        .show(ui, |ui| {
                            if self.chat_messages.is_empty() {
                                ui.label(RichText::new("No messages yet.").color(TEXT_MUTED));
                            }
                            for (sender, text) in &self.chat_messages {
                                ui.label(RichText::new(format!("{sender}: {text}")).color(TEXT_DARK));
                            }
                        });
                    ui.horizontal(|ui| {
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.chat_input)
                                .hint_text("Type a message...")
                                .desired_width(200.0),
                        );
                        let send = ui.button("Send").clicked()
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
        }

        if self.show_incoming_modal {
            self.render_incoming_modal(ctx);
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("DeskStream")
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
