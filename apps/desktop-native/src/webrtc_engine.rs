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
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_H264};
use webrtc::api::APIBuilder;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;
use webrtc::rtp_transceiver::rtp_codec::{RTCRtpCodecCapability, RTCRtpCodecParameters, RTPCodecType};
use webrtc::rtp_transceiver::rtp_transceiver_direction::RTCRtpTransceiverDirection;
use webrtc::rtp_transceiver::RTCRtpTransceiverInit;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;

pub struct NativeWebRtcHandle {
    pub peer: Arc<RTCPeerConnection>,
    pub chat_dc: Arc<Mutex<Option<Arc<RTCDataChannel>>>>,
    pub cancel: Arc<AtomicBool>,
}

impl NativeWebRtcHandle {
    pub async fn set_remote_answer(&self, sdp: String) -> Result<(), String> {
        let desc = RTCSessionDescription::answer(sdp).map_err(|e| format!("bad answer sdp: {e}"))?;
        self.peer
            .set_remote_description(desc)
            .await
            .map_err(|e| format!("set_remote_description failed: {e}"))
    }

    pub async fn add_ice_candidate(&self, cand: serde_json::Value) -> Result<(), String> {
        let init: RTCIceCandidateInit =
            serde_json::from_value(cand).map_err(|e| format!("bad ice json: {e}"))?;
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

    pub async fn send_input(&self, ev: &RemoteInputEvent) {
        let msg = serde_json::json!({
            "type": "input.event",
            "event": ev,
        })
        .to_string();
        if let Some(dc) = self.chat_dc.lock().await.clone() {
            let _ = dc.send_text(msg).await;
        }
    }

    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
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
    allow_input: bool,
) {
    let input = Arc::new(RemoteInputController::new());
    input.set_enabled(allow_input);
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
                Some("input.event") if allow_input => {
                    if let Some(ev_val) = val.get("event") {
                        if let Ok(ev) = serde_json::from_value::<RemoteInputEvent>(ev_val.clone()) {
                            let _ = input_c.inject(&ev);
                        }
                    }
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
    let chat_dc_slot = Arc::new(Mutex::new(None));

    wire_ice(&peer, session_id.clone(), signal_tx.clone());

    let dc = peer
        .create_data_channel("chat", None)
        .await
        .map_err(|e| format!("create_data_channel failed: {e}"))?;
    wire_chat_dc(Arc::clone(&dc), chat_rx_tx, false);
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

    let cancel_t = Arc::clone(&cancel);
    let store_t = Arc::clone(&frame_store);
    let seq_counter = Arc::new(AtomicU64::new(1));
    peer.on_track(Box::new(move |track, _, _| {
        let cancel_trk = Arc::clone(&cancel_t);
        let store = Arc::clone(&store_t);
        let seq_c = Arc::clone(&seq_counter);
        Box::pin(async move {
            let (au_tx, mut au_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
            let cancel_rtp = Arc::clone(&cancel_trk);
            tokio::spawn(async move {
                let mut assembler = H264AccessUnitAssembler::default();
                while !cancel_rtp.load(Ordering::Relaxed) {
                    match track.read_rtp().await {
                        Ok((pkt, _)) => {
                            if let Ok(Some(au)) = assembler.push_rtp_payload(
                                &pkt.payload,
                                pkt.header.timestamp,
                                pkt.header.marker,
                            ) {
                                let _ = au_tx.try_send(au);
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
                                1280,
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

    Ok(NativeWebRtcHandle {
        peer,
        chat_dc: chat_dc_slot,
        cancel,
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
    let chat_dc_slot = Arc::new(Mutex::new(None));

    wire_ice(&peer, session_id.clone(), signal_tx.clone());

    let dc_slot = Arc::clone(&chat_dc_slot);
    peer.on_data_channel(Box::new(move |dc| {
        let slot = Arc::clone(&dc_slot);
        let ctx_tx = chat_rx_tx.clone();
        Box::pin(async move {
            wire_chat_dc(Arc::clone(&dc), ctx_tx, allow_control);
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
    let _ = peer
        .add_track(Arc::clone(&track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| format!("add_track failed: {e}"))?;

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

    // Start DXGI -> NV12 -> Media Foundation H.264 -> RTP sender
    let fps = 30u32;
    let bitrate_bps = 2_000_000u32;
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
    std::thread::spawn(move || {
        let mut worker = ContinuousCaptureWorker::start(fps);
        let mut encoder: Option<MfH264Encoder> = None;
        let mut nv12_buf: Vec<u8> = Vec::new();
        let mut frame_idx: u64 = 0;
        while !cancel_cap.load(Ordering::Relaxed) {
            if let Some(frame) = worker.pop_frame() {
                let w = frame.width as u32;
                let h = frame.height as u32;
                if encoder.is_none() {
                    encoder = MfH264Encoder::new(w, h, fps, bitrate_bps).ok();
                }
                if let Some(enc) = encoder.as_ref() {
                    bgra_to_nv12_into(&frame.bgra, w as usize, h as usize, &mut nv12_buf);
                    if let Ok(aus) = enc.encode_nv12(&nv12_buf, frame_idx) {
                        frame_idx += 1;
                        for au in aus {
                            if rtp_tx.blocking_send(au).is_err() {
                                break;
                            }
                        }
                    }
                }
            } else {
                std::thread::sleep(Duration::from_millis(4));
            }
        }
        worker.stop();
    });

    Ok(NativeWebRtcHandle {
        peer,
        chat_dc: chat_dc_slot,
        cancel,
    })
}
