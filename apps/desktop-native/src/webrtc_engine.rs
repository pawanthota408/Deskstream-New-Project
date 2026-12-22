use crate::platform::capture::{bgra_to_nv12_into, ContinuousCaptureWorker};
use crate::platform::decoder::MfH264Decoder;
use crate::platform::encoder::MfH264Encoder;
use crate::platform::frame_store::{nv12_to_rgba_cropped_max_width, DecodedRgbaFrame, LatestFrameStore};
use crate::platform::input::{RemoteInputController, RemoteInputEvent};
use crate::signaling::SignalCmd;
use crate::webrtc::config::WebRtcNetworkConfig;
use crate::webrtc::h264_depacketizer::H264AccessUnitAssembler;
use bytes::Bytes;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc as tokio_mpsc, Mutex};
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_H264, MIME_TYPE_OPUS};
use webrtc::api::APIBuilder;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtp_transceiver::rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType};
use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;
use webrtc::rtp_transceiver::RTCRtpTransceiverInit;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;
use crate::webrtc::audio::{
    start_audio_capture_loop, start_audio_playback_loop_with_mute, OpusCodecEngine,
};

/// Single consumer that serialises input events onto the DataChannel in FIFO order.
/// (Spawning one task per event lets the multi-threaded runtime reorder KeyDown/KeyUp.)
fn spawn_input_pump(
    slot: Arc<Mutex<Option<Arc<RTCDataChannel>>>>,
) -> tokio::sync::mpsc::UnboundedSender<RemoteInputEvent> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<RemoteInputEvent>();
    tokio::spawn(async move {
        while let Some(ev) = rx.recv().await {
            let msg = serde_json::json!({
                "type": "input.event",
                "event": ev,
            })
            .to_string();
            if let Some(dc) = slot.lock().await.clone() {
                let _ = dc.send_text(msg).await;
            }
        }
    });
    tx
}

pub struct NativeWebRtcHandle {
    pub peer: Arc<RTCPeerConnection>,
    pub chat_dc: Arc<Mutex<Option<Arc<RTCDataChannel>>>>,
    pub cancel: Arc<AtomicBool>,
    pub mic_enabled: Arc<AtomicBool>,
    pub speaker_muted: Arc<AtomicBool>,
    rt: tokio::runtime::Handle,
    /// Ordered input pipe: every input event goes through ONE consumer task, so key/mouse
    /// events reach the DataChannel in exactly the order they were produced.
    input_tx: tokio::sync::mpsc::UnboundedSender<RemoteInputEvent>,
    /// (remote description applied?, ICE candidates that arrived before it was)
    ice_gate: Arc<Mutex<(bool, Vec<RTCIceCandidateInit>)>>,
}

/// True when the Annex-B access unit contains an IDR slice (NAL type 5).
fn is_idr_access_unit(au: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < au.len() {
        if au[i] == 0 && au[i + 1] == 0 {
            if au[i + 2] == 1 && (au[i + 3] & 0x1f) == 5 {
                return true;
            }
            if i + 4 < au.len() && au[i + 2] == 0 && au[i + 3] == 1 && (au[i + 4] & 0x1f) == 5 {
                return true;
            }
        }
        i += 1;
    }
    false
}

async fn send_pli(peer: &std::sync::Weak<RTCPeerConnection>, media_ssrc: u32) {
    if let Some(p) = peer.upgrade() {
        let pli = PictureLossIndication {
            sender_ssrc: 0,
            media_ssrc,
        };
        let _ = p.write_rtcp(&[Box::new(pli)]).await;
    }
}

impl NativeWebRtcHandle {
    pub async fn set_remote_answer(&self, sdp: String) -> Result<(), String> {
        let desc = RTCSessionDescription::answer(sdp).map_err(|e| format!("bad answer sdp: {e}"))?;
        self.peer
            .set_remote_description(desc)
            .await
            .map_err(|e| format!("set_remote_description failed: {e}"))?;
        // Open the gate and apply candidates that arrived before the answer.
        let queued = {
            let mut g = self.ice_gate.lock().await;
            g.0 = true;
            std::mem::take(&mut g.1)
        };
        for c in queued {
            let _ = self.peer.add_ice_candidate(c).await;
        }
        Ok(())
    }

    pub async fn add_ice_candidate(&self, cand: serde_json::Value) -> Result<(), String> {
        let init: RTCIceCandidateInit =
            serde_json::from_value(cand).map_err(|e| format!("bad ice json: {e}"))?;
        {
            let mut g = self.ice_gate.lock().await;
            if !g.0 {
                g.1.push(init);
                return Ok(());
            }
        }
        self.peer
            .add_ice_candidate(init)
            .await
            .map_err(|e| format!("add_ice_candidate failed: {e}"))
    }

    pub async fn send_chat_text(&self, sender: &str, text: &str) {
        let msg = serde_json::json!({
            "type": "chat.msg",
            "id": format!("msg-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)),
            "sender": sender,
            "text": text,
        })
        .to_string();
        if let Some(dc) = self.chat_dc.lock().await.clone() {
            let _ = dc.send_text(msg).await;
        }
    }

    pub async fn send_json(&self, val: serde_json::Value) {
        if let Some(dc) = self.chat_dc.lock().await.clone() {
            let _ = dc.send_text(val.to_string()).await;
        }
    }

    /// Non-blocking, order-preserving. Safe to call from any thread (UI thread, keyboard hook).
    pub fn queue_input(&self, ev: RemoteInputEvent) {
        let _ = self.input_tx.send(ev);
    }

    pub async fn send_input(&self, ev: &RemoteInputEvent) {
        self.queue_input(ev.clone());
    }

    /// Stops capture/decode threads and closes the peer connection (so the remote side
    /// sees the session end instead of a frozen picture).
    pub fn stop(&self) {
        // Viewer: release any key still held on the Host, then stop capturing the keyboard.
        crate::platform::kbd_hook::release_held();
        crate::platform::kbd_hook::set_sink(None);
        self.cancel.store(true, Ordering::Relaxed);
        let peer = Arc::clone(&self.peer);
        self.rt.spawn(async move {
            let _ = peer.close().await;
        });
    }
}

async fn build_peer_connection() -> Result<Arc<RTCPeerConnection>, String> {
    let mut m = MediaEngine::default();
    let _ = m.register_codec(
        RTCRtpCodecParameters {
            capability: RTCRtpCodecCapability {
                mime_type: MIME_TYPE_H264.to_owned(),
                clock_rate: 90000,
                channels: 0,
                sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f".to_owned(),
                rtcp_feedback: vec![],
            },
            payload_type: 96,
            ..Default::default()
        },
        RTPCodecType::Video,
    );
    let _ = m.register_codec(
        RTCRtpCodecParameters {
            capability: RTCRtpCodecCapability {
                mime_type: MIME_TYPE_OPUS.to_owned(),
                clock_rate: 48000,
                channels: 2,
                sdp_fmtp_line: "minptime=10;useinbandfec=1".to_owned(),
                rtcp_feedback: vec![],
            },
            payload_type: 111,
            ..Default::default()
        },
        RTPCodecType::Audio,
    );
    let mut registry = Registry::new();
    registry = register_default_interceptors(registry, &mut m)
        .map_err(|e| format!("interceptors failed: {e}"))?;
    let api = APIBuilder::new()
        .with_media_engine(m)
        .with_interceptor_registry(registry)
        .build();
    let net_cfg = WebRtcNetworkConfig::default();
    let cfg = RTCConfiguration {
        ice_servers: net_cfg.to_ice_servers(),
        ..Default::default()
    };
    api.new_peer_connection(cfg)
        .await
        .map_err(|e| format!("new_peer_connection failed: {e}"))
        .map(Arc::new)
}

fn wire_ice(peer: &Arc<RTCPeerConnection>, session_id: String, signal_tx: tokio_mpsc::UnboundedSender<SignalCmd>) {
    peer.on_ice_candidate(Box::new(move |c| {
        let sid = session_id.clone();
        let tx = signal_tx.clone();
        Box::pin(async move {
            if let Some(cand) = c {
                if let Ok(init) = cand.to_json() {
                    if let Ok(val) = serde_json::to_value(init) {
                        let _ = tx.send(SignalCmd::SendIce {
                            session_id: sid,
                            candidate: val,
                        });
                    }
                }
            }
        })
    }));
}

fn wire_chat_dc(
    dc: Arc<RTCDataChannel>,
    chat_rx_tx: std::sync::mpsc::Sender<(String, String)>,
    input: Arc<RemoteInputController>,
) {
    // If the channel goes away while keys are held, release them on the Host.
    let input_close = Arc::clone(&input);
    dc.on_close(Box::new(move || {
        let i = Arc::clone(&input_close);
        Box::pin(async move {
            i.release_all();
        })
    }));
    dc.on_message(Box::new(move |msg| {
        let chat_tx = chat_rx_tx.clone();
        let input_c = Arc::clone(&input);
        Box::pin(async move {
            let Ok(text) = std::str::from_utf8(&msg.data) else {
                return;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(text) else {
                return;
            };
            match val.get("type").and_then(|v| v.as_str()) {
                Some("chat.msg") => {
                    if let Some(body) = val.get("text").and_then(|v| v.as_str()) {
                        let sender = val
                            .get("sender")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Remote")
                            .to_string();
                        let _ = chat_tx.send((sender, body.to_string()));
                    }
                }
                Some("input.event") => {
                    // Permission is enforced by RemoteInputController::inject (disabled on the Viewer side).
                    if let Some(ev_val) = val.get("event") {
                        if let Ok(ev) = serde_json::from_value::<RemoteInputEvent>(ev_val.clone()) {
                            let _ = input_c.inject(&ev);
                        }
                    }
                }
                Some("clipboard.sync") => {
                    if let Some(clip_text) = val.get("text").and_then(|v| v.as_str()) {
                        let _ = crate::platform::clipboard::set_text(clip_text);
                    }
                }
                Some("file.offer")
                | Some("file.accept")
                | Some("file.reject")
                | Some("file.chunk")
                | Some("file.done")
                | Some("role.swap.request")
                | Some("role.swap.accept")
                | Some("role.swap.reject")
                | Some("cursor.host") => {
                    let _ = chat_tx.send(("__FILE__".to_string(), text.to_string()));
                }
                _ => {}
            }
        })
    }));
}

pub async fn start_viewer_session(
    session_id: String,
    signal_tx: tokio_mpsc::UnboundedSender<SignalCmd>,
    frame_store: Arc<LatestFrameStore>,
    chat_rx_tx: std::sync::mpsc::Sender<(String, String)>,
) -> Result<NativeWebRtcHandle, String> {
    let peer = build_peer_connection().await?;
    let cancel = Arc::new(AtomicBool::new(false));
    let mic_enabled = Arc::new(AtomicBool::new(true));
    let speaker_muted = Arc::new(AtomicBool::new(false));
    let chat_dc_slot = Arc::new(Mutex::new(None));

    wire_ice(&peer, session_id.clone(), signal_tx.clone());

    let dc = peer
        .create_data_channel("chat", None)
        .await
        .map_err(|e| format!("create_data_channel failed: {e}"))?;
    // Viewer side never injects input locally: controller stays disabled.
    wire_chat_dc(Arc::clone(&dc), chat_rx_tx, Arc::new(RemoteInputController::new()));
    *chat_dc_slot.lock().await = Some(dc);

    let _ = peer
        .add_transceiver_from_kind(
            RTPCodecType::Video,
            Some(RTCRtpTransceiverInit {
                direction: RTCRtpTransceiverDirection::Recvonly,
                send_encodings: vec![],
            }),
        )
        .await;

    // Outgoing viewer microphone (Opus)
    let viewer_audio_track = Arc::new(TrackLocalStaticSample::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_OPUS.to_owned(),
            clock_rate: 48000,
            channels: 2,
            ..Default::default()
        },
        "audio".to_owned(),
        "deskstream-native-audio".to_owned(),
    ));
    let _ = peer
        .add_track(Arc::clone(&viewer_audio_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await;
    start_audio_capture_loop(
        viewer_audio_track,
        Arc::clone(&cancel),
        Arc::clone(&mic_enabled),
    );

    let cancel_t = Arc::clone(&cancel);
    let spk_t = Arc::clone(&speaker_muted);
    let store_t = Arc::clone(&frame_store);
    let seq_counter = Arc::new(AtomicU64::new(1));
    let peer_weak = Arc::downgrade(&peer);
    peer.on_track(Box::new(move |track, _, _| {
        let cancel_trk = Arc::clone(&cancel_t);
        let spk_trk = Arc::clone(&spk_t);
        let store = Arc::clone(&store_t);
        let seq_c = Arc::clone(&seq_counter);
        let peer_w = peer_weak.clone();
        Box::pin(async move {
            if track.kind() == RTPCodecType::Audio {
                let pcm_tx = start_audio_playback_loop_with_mute(Arc::clone(&cancel_trk), spk_trk);
                tokio::spawn(async move {
                    let Ok(mut decoder) = OpusCodecEngine::new() else {
                        return;
                    };
                    let mut pcm_buf = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
                    while !cancel_trk.load(Ordering::Relaxed) {
                        match track.read_rtp().await {
                            Ok((pkt, _)) => {
                                if let Ok(n) = decoder.decode_frame(&pkt.payload, &mut pcm_buf, false) {
                                    let _ = pcm_tx.try_send(pcm_buf[..n].to_vec());
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });
                return;
            }
            let (au_tx, mut au_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
            let cancel_rtp = Arc::clone(&cancel_trk);
            tokio::spawn(async move {
                let mut assembler = H264AccessUnitAssembler::default();
                let ssrc = track.ssrc();
                // Start by waiting for a keyframe: the first IDR may have been sent before
                // the connection was up. Ask for a fresh one right away.
                let mut wait_for_idr = true;
                send_pli(&peer_w, ssrc).await;
                let mut last_pli = std::time::Instant::now();
                while !cancel_rtp.load(Ordering::Relaxed) {
                    match track.read_rtp().await {
                        Ok((pkt, _)) => {
                            if let Ok(Some(au)) = assembler.push_rtp_payload(
                                &pkt.payload,
                                pkt.header.timestamp,
                                pkt.header.marker,
                            ) {
                                if wait_for_idr && !is_idr_access_unit(&au) {
                                    if last_pli.elapsed() >= Duration::from_millis(300) {
                                        send_pli(&peer_w, ssrc).await;
                                        last_pli = std::time::Instant::now();
                                    }
                                    continue;
                                }
                                match au_tx.try_send(au) {
                                    Ok(()) => wait_for_idr = false,
                                    Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                                        // A dropped access unit breaks the P-frame chain:
                                        // discard until the next keyframe and request one.
                                        wait_for_idr = true;
                                        if last_pli.elapsed() >= Duration::from_millis(150) {
                                            send_pli(&peer_w, ssrc).await;
                                            last_pli = std::time::Instant::now();
                                        }
                                    }
                                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break,
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
            });
            std::thread::spawn(move || {
                let Ok(decoder) = MfH264Decoder::new(1280, 720) else {
                    return;
                };
                let mut idx = 0u64;
                while !cancel_trk.load(Ordering::Relaxed) {
                    let Some(au) = au_rx.blocking_recv() else {
                        break;
                    };
                    if let Ok(frames) = decoder.decode_h264(&au, idx) {
                        idx += 1;
                        let (out_w, out_h) = decoder.output_dimensions();
                        let vis_h = if out_w == 1920 && out_h == 1088 { 1080 } else { out_h };
                        for nv12 in frames {
                            let (rgba, disp_w, disp_h) = nv12_to_rgba_cropped_max_width(
                                &nv12,
                                out_w as usize,
                                out_h as usize,
                                out_w as usize,
                                vis_h as usize,
                                1920,
                            );
                            let seq = seq_c.fetch_add(1, Ordering::Relaxed);
                            store.store_frame(DecodedRgbaFrame {
                                seq,
                                width: disp_w,
                                height: disp_h,
                                rgba,
                            });
                        }
                    }
                }
            });
        })
    }));

    let offer = peer
        .create_offer(None)
        .await
        .map_err(|e| format!("create_offer failed: {e}"))?;
    let sdp = offer.sdp.clone();
    peer.set_local_description(offer)
        .await
        .map_err(|e| format!("set_local_description failed: {e}"))?;
    let _ = signal_tx.send(SignalCmd::SendOffer { session_id, sdp });

    let input_tx = spawn_input_pump(Arc::clone(&chat_dc_slot));
    Ok(NativeWebRtcHandle {
        peer,
        chat_dc: chat_dc_slot,
        cancel,
        mic_enabled,
        speaker_muted,
        rt: tokio::runtime::Handle::current(),
        input_tx,
        ice_gate: Arc::new(Mutex::new((false, Vec::new()))),
    })
}

pub async fn start_host_session(
    session_id: String,
    offer_sdp: String,
    signal_tx: tokio_mpsc::UnboundedSender<SignalCmd>,
    chat_rx_tx: std::sync::mpsc::Sender<(String, String)>,
    allow_control: bool,
) -> Result<NativeWebRtcHandle, String> {
    let peer = build_peer_connection().await?;
    let cancel = Arc::new(AtomicBool::new(false));
    let mic_enabled = Arc::new(AtomicBool::new(true));
    let speaker_muted = Arc::new(AtomicBool::new(false));
    let chat_dc_slot = Arc::new(Mutex::new(None));

    wire_ice(&peer, session_id.clone(), signal_tx.clone());

    // Incoming viewer microphone (Opus) playback on host
    let cancel_ha = Arc::clone(&cancel);
    let spk_ha = Arc::clone(&speaker_muted);
    peer.on_track(Box::new(move |track, _, _| {
        let cancel_trk = Arc::clone(&cancel_ha);
        let spk_trk = Arc::clone(&spk_ha);
        Box::pin(async move {
            if track.kind() == RTPCodecType::Audio {
                let pcm_tx = start_audio_playback_loop_with_mute(Arc::clone(&cancel_trk), spk_trk);
                tokio::spawn(async move {
                    let Ok(mut decoder) = OpusCodecEngine::new() else {
                        return;
                    };
                    let mut pcm_buf = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
                    while !cancel_trk.load(Ordering::Relaxed) {
                        match track.read_rtp().await {
                            Ok((pkt, _)) => {
                                if let Ok(n) = decoder.decode_frame(&pkt.payload, &mut pcm_buf, false) {
                                    let _ = pcm_tx.try_send(pcm_buf[..n].to_vec());
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });
            }
        })
    }));

    // Outgoing host microphone (Opus)
    let host_audio_track = Arc::new(TrackLocalStaticSample::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_OPUS.to_owned(),
            clock_rate: 48000,
            channels: 2,
            ..Default::default()
        },
        "audio".to_owned(),
        "deskstream-native-audio".to_owned(),
    ));
    let _ = peer
        .add_track(Arc::clone(&host_audio_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await;
    start_audio_capture_loop(
        host_audio_track,
        Arc::clone(&cancel),
        Arc::clone(&mic_enabled),
    );

    let host_input = Arc::new(RemoteInputController::new());
    host_input.set_enabled(allow_control);
    let dc_slot = Arc::clone(&chat_dc_slot);
    let host_input_dc = Arc::clone(&host_input);
    peer.on_data_channel(Box::new(move |dc| {
        let slot = Arc::clone(&dc_slot);
        let ctx_tx = chat_rx_tx.clone();
        let ctl = Arc::clone(&host_input_dc);
        Box::pin(async move {
            wire_chat_dc(Arc::clone(&dc), ctx_tx, ctl);
            *slot.lock().await = Some(dc);
        })
    }));

    let track = Arc::new(TrackLocalStaticSample::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_H264.to_owned(),
            ..Default::default()
        },
        "video".to_owned(),
        "deskstream-native".to_owned(),
    ));
    let sender = peer
        .add_track(Arc::clone(&track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| format!("add_track failed: {e}"))?;

    // Keyframe requests: PLI/FIR from the viewer, plus one as soon as the connection is up
    // (frames encoded before DTLS/ICE completes are lost, and a static screen produces no
    // new frames to carry a later keyframe).
    let force_idr = Arc::new(AtomicBool::new(true));
    {
        let fi = Arc::clone(&force_idr);
        let cancel_r = Arc::clone(&cancel);
        tokio::spawn(async move {
            while !cancel_r.load(Ordering::Relaxed) {
                match sender.read_rtcp().await {
                    Ok((pkts, _)) => {
                        for p in pkts {
                            let any = p.as_any();
                            if any.downcast_ref::<PictureLossIndication>().is_some()
                                || any.downcast_ref::<FullIntraRequest>().is_some()
                            {
                                fi.store(true, Ordering::Relaxed);
                            }
                        }
                    }
                    Err(_) => break,
                }
            }
        });
        let fi2 = Arc::clone(&force_idr);
        let host_input_state = Arc::clone(&host_input);
        peer.on_peer_connection_state_change(Box::new(move |s| {
            if s == RTCPeerConnectionState::Connected {
                fi2.store(true, Ordering::Relaxed);
            }
            if matches!(
                s,
                RTCPeerConnectionState::Disconnected
                    | RTCPeerConnectionState::Failed
                    | RTCPeerConnectionState::Closed
            ) {
                // Viewer vanished: never leave Alt/Ctrl/Shift/Win pressed on this PC.
                host_input_state.release_all();
            }
            Box::pin(async {})
        }));
    }

    let offer = RTCSessionDescription::offer(offer_sdp).map_err(|e| format!("bad offer sdp: {e}"))?;
    peer.set_remote_description(offer)
        .await
        .map_err(|e| format!("set_remote_description failed: {e}"))?;
    let answer = peer
        .create_answer(None)
        .await
        .map_err(|e| format!("create_answer failed: {e}"))?;
    let sdp = answer.sdp.clone();
    peer.set_local_description(answer)
        .await
        .map_err(|e| format!("set_local_description failed: {e}"))?;
    let _ = signal_tx.send(SignalCmd::SendAnswer { session_id, sdp });

    // Host OS cursor broadcast task (so the Viewer always sees the real Host cursor).
    let cancel_cur = Arc::clone(&cancel);
    let dc_cur = Arc::clone(&chat_dc_slot);
    tokio::spawn(async move {
        let mut last = (-1i32, -1i32);
        while !cancel_cur.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(33)).await;
            #[cfg(windows)]
            {
                let (pt_opt, w, h) = unsafe {
                    use windows::Win32::Foundation::POINT;
                    use windows::Win32::UI::WindowsAndMessaging::{
                        GetCursorPos, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
                    };
                    let mut pt = POINT { x: 0, y: 0 };
                    let ok = GetCursorPos(&mut pt).is_ok();
                    let w = GetSystemMetrics(SM_CXSCREEN).max(1);
                    let h = GetSystemMetrics(SM_CYSCREEN).max(1);
                    (if ok { Some(pt) } else { None }, w, h)
                };
                if let Some(pt) = pt_opt {
                    if (pt.x, pt.y) != last {
                        last = (pt.x, pt.y);
                        let xn = (pt.x as f64 / w as f64).clamp(0.0, 1.0);
                        let yn = (pt.y as f64 / h as f64).clamp(0.0, 1.0);
                        if let Some(dc) = dc_cur.lock().await.clone() {
                            let msg = serde_json::json!({
                                "type": "cursor.host",
                                "x": xn,
                                "y": yn,
                            })
                            .to_string();
                            let _ = dc.send_text(msg).await;
                        }
                    }
                }
            }
        }
    });

    // Start DXGI -> NV12 -> Media Foundation H.264 -> RTP sender
    let fps = 30u32;
    let bitrate_bps = 8_000_000u32;
    let frame_dur = Duration::from_millis((1000 / fps) as u64);
    let (rtp_tx, mut rtp_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(2);
    let cancel_rtp = Arc::clone(&cancel);
    let track_rtp = Arc::clone(&track);
    tokio::spawn(async move {
        while !cancel_rtp.load(Ordering::Relaxed) {
            match rtp_rx.recv().await {
                Some(au) => {
                    let _ = track_rtp
                        .write_sample(&Sample {
                            data: Bytes::from(au),
                            duration: frame_dur,
                            ..Default::default()
                        })
                        .await;
                }
                None => break,
            }
        }
    });

    let cancel_cap = Arc::clone(&cancel);
    let force_idr_cap = Arc::clone(&force_idr);
    std::thread::spawn(move || {
        let mut worker = ContinuousCaptureWorker::start(fps);
        let mut encoder: Option<MfH264Encoder> = None;
        let mut nv12_buf: Vec<u8> = Vec::new();
        let mut have_nv12 = false;
        let mut frame_idx: u64 = 0;
        while !cancel_cap.load(Ordering::Relaxed) {
            let popped = worker.pop_frame();
            // On a static screen DXGI delivers no frames; if a keyframe was requested,
            // re-encode the last frame as an IDR instead of waiting for the screen to change.
            if popped.is_none() && !(force_idr_cap.load(Ordering::Relaxed) && have_nv12) {
                std::thread::sleep(Duration::from_millis(1));
                continue;
            }
            if let Some(frame) = popped {
                let w = frame.width as u32;
                let h = frame.height as u32;
                if encoder.is_none() {
                    encoder = MfH264Encoder::new(w, h, fps, bitrate_bps).ok();
                }
                bgra_to_nv12_into(&frame.bgra, w as usize, h as usize, &mut nv12_buf);
                have_nv12 = true;
            }
            let Some(enc) = encoder.as_ref() else {
                std::thread::sleep(Duration::from_millis(50));
                continue;
            };
            if force_idr_cap.swap(false, Ordering::Relaxed) {
                let _ = enc.force_keyframe();
            }
            if let Ok(aus) = enc.encode_nv12(&nv12_buf, frame_idx) {
                frame_idx += 1;
                for au in aus {
                    if rtp_tx.blocking_send(au).is_err() {
                        break;
                    }
                }
            }
        }
        worker.stop();
    });

    let input_tx = spawn_input_pump(Arc::clone(&chat_dc_slot));
    Ok(NativeWebRtcHandle {
        peer,
        chat_dc: chat_dc_slot,
        cancel,
        mic_enabled,
        speaker_muted,
        rt: tokio::runtime::Handle::current(),
        input_tx,
        // The remote offer is already applied, so candidates can be added immediately.
        ice_gate: Arc::new(Mutex::new((true, Vec::new()))),
    })
}
