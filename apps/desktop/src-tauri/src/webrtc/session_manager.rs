use std::sync::Arc;
use tokio::sync::Mutex;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::APIBuilder;
use webrtc::ice_transport::ice_candidate::RTCIceCandidateInit;
use webrtc::interceptor::registry::Registry;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::peer_connection::RTCPeerConnection;

use super::config::WebRtcNetworkConfig;

pub fn is_idr_access_unit(au: &[u8]) -> bool {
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

#[derive(Debug, Default)]
pub struct MediaCounters {
    pub captured: AtomicU64,
    pub encoded: AtomicU64,
    pub decoded: AtomicU64,
    pub rendered: AtomicU64,
}

pub struct PeerSession {
    pub session_id: String,
    pub peer: Arc<RTCPeerConnection>,
    pub pending_ice: Mutex<Vec<RTCIceCandidateInit>>,
    pub remote_desc_set: Mutex<bool>,
    pub force_idr: Arc<AtomicBool>,
    pub speaker_muted: Arc<AtomicBool>,
    pub video_quality: Arc<std::sync::Mutex<crate::platform::capture::QualityProfile>>,
}

impl PeerSession {
    pub async fn new(session_id: String, config: &WebRtcNetworkConfig) -> Result<Self, String> {
        let mut m = MediaEngine::default();
        m.register_default_codecs().map_err(|e| e.to_string())?;
        let registry =
            register_default_interceptors(Registry::new(), &mut m).map_err(|e| e.to_string())?;
        let api = APIBuilder::new()
            .with_media_engine(m)
            .with_interceptor_registry(registry)
            .build();

        let peer = api
            .new_peer_connection(RTCConfiguration {
                ice_servers: config.to_ice_servers(),
                ice_transport_policy: config.ice_transport_policy(),
                ..Default::default()
            })
            .await
            .map(Arc::new)
            .map_err(|e| e.to_string())?;

        Ok(Self {
            session_id,
            peer,
            pending_ice: Mutex::new(Vec::new()),
            remote_desc_set: Mutex::new(false),
            force_idr: Arc::new(AtomicBool::new(false)),
            speaker_muted: Arc::new(AtomicBool::new(false)),
            video_quality: Arc::new(std::sync::Mutex::new(
                crate::platform::capture::profile_for_mode("speed").unwrap(),
            )),
        })
    }

    pub async fn set_remote_sdp_and_flush(&self, sdp: RTCSessionDescription) -> Result<(), String> {
        self.peer
            .set_remote_description(sdp)
            .await
            .map_err(|e| e.to_string())?;
        {
            let mut flag = self.remote_desc_set.lock().await;
            *flag = true;
        }
        let mut buffered = self.pending_ice.lock().await;
        for cand in buffered.drain(..) {
            self.peer
                .add_ice_candidate(cand)
                .await
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub async fn add_or_buffer_ice(&self, cand: RTCIceCandidateInit) -> Result<(), String> {
        let ready = *self.remote_desc_set.lock().await;
        if ready {
            self.peer
                .add_ice_candidate(cand)
                .await
                .map_err(|e| e.to_string())?;
        } else {
            self.pending_ice.lock().await.push(cand);
        }
        Ok(())
    }

    pub async fn close(&self) -> Result<(), String> {
        self.peer.close().await.map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn buffers_ice_until_remote_description_is_set() {
        let cfg = WebRtcNetworkConfig {
            stun_urls: vec![],
            ..Default::default()
        };
        let session = PeerSession::new("test-session".to_string(), &cfg)
            .await
            .expect("PeerSession::new should succeed");
        let dummy_cand = RTCIceCandidateInit {
            candidate: "candidate:1 1 UDP 2122252543 127.0.0.1 50000 typ host".to_string(),
            sdp_mid: Some("0".to_string()),
            sdp_mline_index: Some(0),
            username_fragment: None,
        };
        session
            .add_or_buffer_ice(dummy_cand)
            .await
            .expect("buffering ICE before remote SDP should succeed");
        assert_eq!(session.pending_ice.lock().await.len(), 1);
        session.close().await.expect("close should succeed");
    }
}

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use webrtc::api::media_engine::MIME_TYPE_H264;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;

use crate::platform::decoder::MfH264Decoder;
use crate::platform::frame_store::{DecodedRgbaFrame, LatestFrameStore};
use crate::webrtc::h264_depacketizer::H264AccessUnitAssembler;

impl PeerSession {
    pub async fn attach_opus_audio_track(&self) -> Result<Arc<TrackLocalStaticSample>, String> {
        let track = Arc::new(TrackLocalStaticSample::new(
            RTCRtpCodecCapability {
                mime_type: webrtc::api::media_engine::MIME_TYPE_OPUS.to_owned(),
                clock_rate: 48_000,
                channels: 2,
                ..Default::default()
            },
            "audio".to_owned(),
            "deskstream-audio".to_owned(),
        ));
        self.peer
            .add_track(Arc::clone(&track) as Arc<dyn TrackLocal + Send + Sync>)
            .await
            .map_err(|e| format!("add_track(opus) failed: {e}"))?;
        Ok(track)
    }

    pub async fn attach_h264_video_track(&self) -> Result<Arc<TrackLocalStaticSample>, String> {
        let track = Arc::new(TrackLocalStaticSample::new(
            RTCRtpCodecCapability {
                mime_type: MIME_TYPE_H264.to_owned(),
                ..Default::default()
            },
            "video".to_owned(),
            format!("deskstream-{}", self.session_id),
        ));
        let rtp_sender = self
            .peer
            .add_track(Arc::clone(&track) as Arc<dyn TrackLocal + Send + Sync>)
            .await
            .map_err(|e| e.to_string())?;
        let force_idr = Arc::clone(&self.force_idr);
        tokio::spawn(async move {
            while let Ok((rtcp_packets, _)) = rtp_sender.read_rtcp().await {
                for pkt in rtcp_packets {
                    let any = pkt.as_any();
                    if any
                        .downcast_ref::<webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication>()
                        .is_some()
                        || any
                            .downcast_ref::<webrtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest>()
                            .is_some()
                    {
                        force_idr.store(true, Ordering::Relaxed);
                    }
                }
            }
        });
        Ok(track)
    }

    pub fn attach_remote_h264_receiver(
        &self,
        frame_store: Arc<LatestFrameStore>,
        cancel: Arc<AtomicBool>,
        width: u32,
        height: u32,
        counters: Option<Arc<MediaCounters>>,
    ) {
        let seq_counter = Arc::new(AtomicU64::new(1));
        let peer_for_pli = Arc::clone(&self.peer);
        let speaker_muted_outer = Arc::clone(&self.speaker_muted);
        self.peer.on_track(Box::new(move |track, _, _| {
            let frame_store = Arc::clone(&frame_store);
            let cancel = Arc::clone(&cancel);
            let speaker_muted = Arc::clone(&speaker_muted_outer);
            let seq_counter = Arc::clone(&seq_counter);
            let counters_dec = counters.clone();
            let peer_for_pli = Arc::clone(&peer_for_pli);
            Box::pin(async move {
                if track
                    .codec()
                    .capability
                    .mime_type
                    .to_lowercase()
                    .contains("opus")
                {
                    let play_tx = crate::webrtc::audio::start_audio_playback_loop_with_mute(
                        Arc::clone(&cancel),
                        Arc::clone(&speaker_muted),
                    );
                    let cancel_aud = Arc::clone(&cancel);
                    let (pkt_tx, pkt_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(16);
                    tokio::spawn(async move {
                        while !cancel_aud.load(Ordering::Relaxed) {
                            match track.read_rtp().await {
                                Ok((pkt, _)) => {
                                    if !pkt.payload.is_empty() {
                                        let _ = pkt_tx.try_send(pkt.payload.to_vec());
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    });
                    std::thread::spawn(move || {
                        let mut codec = match crate::webrtc::audio::OpusCodecEngine::new() {
                            Ok(c) => c,
                            Err(e) => {
                                crate::core::diag_log::log_diag(
                                    "",
                                    "",
                                    "audio",
                                    "decode_error",
                                    &format!("OpusCodecEngine::new failed: {e}"),
                                );
                                return;
                            }
                        };
                        let mut pcm_out = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
                        while !cancel.load(Ordering::Relaxed) {
                            match pkt_rx.recv_timeout(Duration::from_millis(50)) {
                                Ok(pkt) => {
                                    if let Ok(n) = codec.decode_frame(&pkt, &mut pcm_out, false) {
                                        let _ = play_tx.try_send(pcm_out[..n].to_vec());
                                    }
                                }
                                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                            }
                        }
                    });
                    return;
                }
                let (au_tx, mut au_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
                let cancel_rtp = Arc::clone(&cancel);
                tokio::spawn(async move {
                    let mut assembler = H264AccessUnitAssembler::default();
                    let mut wait_for_idr = false;
                    let mut last_pli_sent = std::time::Instant::now() - std::time::Duration::from_secs(1);
                    while !cancel_rtp.load(Ordering::Relaxed) {
                        match track.read_rtp().await {
                            Ok((pkt, _)) => {
                                let vdg = crate::core::video_diag::vd();
                                vdg.rtp_recv.fetch_add(1, Ordering::Relaxed);
                                vdg.rtp_recv_bytes
                                    .fetch_add(pkt.payload.len() as u64, Ordering::Relaxed);
                                if let Ok(Some(au)) = assembler.push_rtp_payload(
                                    &pkt.payload,
                                    pkt.header.timestamp,
                                    pkt.header.marker,
                                ) {
                                    vdg.au_assembled.fetch_add(1, Ordering::Relaxed);
                                    if wait_for_idr && !is_idr_access_unit(&au) {
                                        vdg.au_dropped_wait_idr.fetch_add(1, Ordering::Relaxed);
                                        continue;
                                    }
                                    match tokio::time::timeout(
                                        std::time::Duration::from_millis(250),
                                        au_tx.send(au),
                                    )
                                    .await
                                    {
                                        Ok(Ok(())) => {
                                            wait_for_idr = false;
                                        }
                                        Ok(Err(_)) => {
                                            break;
                                        }
                                        Err(_) => {
                                            vdg.au_send_timeouts.fetch_add(1, Ordering::Relaxed);
                                            wait_for_idr = true;
                                            if last_pli_sent.elapsed() >= std::time::Duration::from_millis(150) {
                                                let pli = webrtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication {
                                                    sender_ssrc: 0,
                                                    media_ssrc: track.ssrc(),
                                                };
                                                let _ = peer_for_pli.write_rtcp(&[Box::new(pli)]).await;
                                                vdg.pli_sent.fetch_add(1, Ordering::Relaxed);
                                                last_pli_sent = std::time::Instant::now();
                                            }
                                        }
                                    }
                                }
                            }
                            Err(_) => break,
                        }
                    }
                });

                std::thread::spawn(move || {
                    let Ok(decoder) = MfH264Decoder::new(width, height) else {
                        return;
                    };
                    let mut idx = 0u64;
                    while !cancel.load(Ordering::Relaxed) {
                        match au_rx.blocking_recv() {
                            Some(au) => {
                                let vdg = crate::core::video_diag::vd();
                                vdg.dec_in.fetch_add(1, Ordering::Relaxed);
                                let dec_t = std::time::Instant::now();
                                let dec_res = decoder.decode_h264(&au, idx);
                                crate::core::video_diag::add_us(&vdg.dec_us, dec_t);
                                crate::core::video_diag::max_us(&vdg.dec_max_us, dec_t);
                                if dec_res.is_err() {
                                    vdg.dec_errors.fetch_add(1, Ordering::Relaxed);
                                }
                                if let Ok(frames) = dec_res {
                                    idx += 1;
                                    vdg.dec_out.fetch_add(frames.len() as u64, Ordering::Relaxed);
                                    let (out_w, out_h) = decoder.output_dimensions();
                                    let vis_w = out_w;
                                    let vis_h = if out_w == 1920 && out_h == 1088 {
                                        1080
                                    } else {
                                        out_h
                                    };
                                    for nv12 in frames {
                                        if cancel.load(Ordering::Relaxed) {
                                            break;
                                        }
                                        let rgba_t = std::time::Instant::now();
                                        let (rgba, disp_w, disp_h) =
                                            crate::platform::frame_store::nv12_to_rgba_cropped_max_width(
                                                &nv12,
                                                out_w as usize,
                                                out_h as usize,
                                                vis_w as usize,
                                                vis_h as usize,
                                                1280,
                                            );
                                        crate::core::video_diag::add_us(&vdg.rgba_us, rgba_t);
                                        vdg.store_frames.fetch_add(1, Ordering::Relaxed);
                                        let seq = seq_counter.fetch_add(1, Ordering::Relaxed);
                                        frame_store.store_frame(DecodedRgbaFrame {
                                            seq,
                                            width: disp_w,
                                            height: disp_h,
                                            rgba,
                                        });
                                        if let Some(ref c) = counters_dec {
                                            c.decoded.fetch_add(1, Ordering::Relaxed);
                                        }
                                    }
                                }
                            }
                            None => break,
                        }
                    }
                });
            })
        }));
    }
}

use crate::platform::capture::{bgra_to_nv12, bgra_to_nv12_into, ContinuousCaptureWorker};
use crate::platform::encoder::MfH264Encoder;
use bytes::Bytes;
use std::time::Duration;
use webrtc::media::Sample;

impl PeerSession {
    pub fn start_desktop_video_sender(
        track: Arc<TrackLocalStaticSample>,
        cancel: Arc<AtomicBool>,
        fps: u32,
        bitrate_bps: u32,
        counters: Option<Arc<MediaCounters>>,
    ) {
        Self::start_desktop_video_sender_inner(track, cancel, fps, bitrate_bps, counters, None);
    }

    pub fn start_desktop_video_sender_with_pli(
        &self,
        track: Arc<TrackLocalStaticSample>,
        cancel: Arc<AtomicBool>,
        fps: u32,
        bitrate_bps: u32,
        counters: Option<Arc<MediaCounters>>,
    ) {
        Self::start_desktop_video_sender_inner(
            track,
            cancel,
            fps,
            bitrate_bps,
            counters,
            Some(Arc::clone(&self.force_idr)),
        );
    }

    fn start_desktop_video_sender_inner(
        track: Arc<TrackLocalStaticSample>,
        cancel: Arc<AtomicBool>,
        fps: u32,
        bitrate_bps: u32,
        counters: Option<Arc<MediaCounters>>,
        force_idr: Option<Arc<AtomicBool>>,
    ) {
        let rt = tokio::runtime::Handle::current();
        let (rtp_tx, mut rtp_rx) = tokio::sync::mpsc::channel::<Vec<u8>>(2);
        let track_rtp = Arc::clone(&track);
        let cancel_rtp = Arc::clone(&cancel);
        let frame_dur = Duration::from_millis((1000 / fps.max(1)) as u64);
        rt.spawn(async move {
            while !cancel_rtp.load(Ordering::Relaxed) {
                match rtp_rx.recv().await {
                    Some(au) => {
                        let vdg = crate::core::video_diag::vd();
                        let au_len = au.len() as u64;
                        let ws_t = std::time::Instant::now();
                        let _ = track_rtp
                            .write_sample(&Sample {
                                data: Bytes::from(au),
                                duration: frame_dur,
                                ..Default::default()
                            })
                            .await;
                        crate::core::video_diag::add_us(&vdg.write_sample_us, ws_t);
                        vdg.rtp_sent.fetch_add(1, Ordering::Relaxed);
                        vdg.rtp_sent_bytes.fetch_add(au_len, Ordering::Relaxed);
                    }
                    None => break,
                }
            }
        });
        std::thread::spawn(move || {
            let mut worker = ContinuousCaptureWorker::start(fps);
            let mut encoder: Option<MfH264Encoder> = None;
            let mut frame_idx = 0u64;
            let mut prev_hash: Option<u64> = None;
            let mut skipped_streak = 0u32;
            let frame_dur = Duration::from_millis((1000 / fps.max(1)) as u64);
            let mut next_deadline = std::time::Instant::now() + frame_dur;

            let mut nv12_buf: Vec<u8> = Vec::new();
            while !cancel.load(Ordering::Relaxed) {
                if let Some(frame) = worker.pop_frame() {
                    if let Some(ref c) = counters {
                        c.captured.fetch_add(1, Ordering::Relaxed);
                    }
                    let w = frame.width as u32;
                    let h = frame.height as u32;

                    // Sample 1 in 4 u64 chunks so small changes (timer digits, carets) are caught
                    let mut hash: u64 = 0xcbf29ce484222325 ^ ((w as u64) << 32) ^ (h as u64);
                    let hash_t = std::time::Instant::now();
                    let vdg = crate::core::video_diag::vd();
                    for chunk in frame.bgra.chunks_exact(8).step_by(4) {
                        let v = u64::from_ne_bytes(chunk.try_into().unwrap());
                        hash ^= v;
                        hash = hash.wrapping_mul(0x100000001b3);
                    }
                    crate::core::video_diag::add_us(&vdg.hash_us, hash_t);
                    let need_idr = force_idr
                        .as_ref()
                        .map(|f| f.swap(false, Ordering::Relaxed))
                        .unwrap_or(false);
                    if !need_idr && prev_hash == Some(hash) && skipped_streak < 2 {
                        vdg.skipped_dup.fetch_add(1, Ordering::Relaxed);
                        skipped_streak += 1;
                        let now = std::time::Instant::now();
                        if next_deadline > now {
                            std::thread::sleep((next_deadline - now).min(Duration::from_millis(4)));
                        }
                        next_deadline = std::time::Instant::now() + frame_dur;
                        continue;
                    }
                    next_deadline = std::time::Instant::now() + frame_dur;
                    prev_hash = Some(hash);
                    skipped_streak = 0;
                    if encoder.is_none() {
                        encoder = MfH264Encoder::new(w, h, fps, bitrate_bps).ok();
                    }
                    if let Some(enc) = encoder.as_ref() {
                        if need_idr {
                            let _ = enc.force_keyframe();
                            vdg.keyframes_forced.fetch_add(1, Ordering::Relaxed);
                        }
                        let nv_t = std::time::Instant::now();
                        bgra_to_nv12_into(&frame.bgra, w as usize, h as usize, &mut nv12_buf);
                        crate::core::video_diag::add_us(&vdg.nv12_us, nv_t);
                        let enc_t = std::time::Instant::now();
                        let enc_res = enc.encode_nv12(&nv12_buf, frame_idx);
                        crate::core::video_diag::add_us(&vdg.enc_us, enc_t);
                        crate::core::video_diag::max_us(&vdg.enc_max_us, enc_t);
                        if let Ok(aus) = enc_res {
                            frame_idx += 1;
                            if !aus.is_empty() {
                                vdg.encoded_frames.fetch_add(1, Ordering::Relaxed);
                                if let Some(ref c) = counters {
                                    c.encoded.fetch_add(1, Ordering::Relaxed);
                                }
                            } else {
                                vdg.enc_empty_outputs.fetch_add(1, Ordering::Relaxed);
                            }
                            for au in aus {
                                vdg.enc_bytes.fetch_add(au.len() as u64, Ordering::Relaxed);
                                let tx_t = std::time::Instant::now();
                                if rtp_tx.blocking_send(au).is_err() {
                                    break;
                                }
                                if tx_t.elapsed() > Duration::from_millis(2) {
                                    vdg.rtp_queue_full_waits.fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                    }
                } else {
                    crate::core::video_diag::vd()
                        .pop_empty
                        .fetch_add(1, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            worker.stop();
        });
    }
}

#[cfg(test)]
mod e2e_tests {
    use super::*;
    use webrtc::ice_transport::ice_candidate::RTCIceCandidate;
    use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;

    #[tokio::test]
    async fn production_peer_session_streams_h264_to_latest_frame_store() {
        let cfg = WebRtcNetworkConfig {
            stun_urls: vec![],
            ..Default::default()
        };
        let host = PeerSession::new("e2e-host".to_string(), &cfg)
            .await
            .unwrap();
        let viewer = PeerSession::new("e2e-viewer".to_string(), &cfg)
            .await
            .unwrap();

        let track = host.attach_h264_video_track().await.unwrap();
        let store = Arc::new(LatestFrameStore::default());
        let cancel = Arc::new(AtomicBool::new(false));
        viewer.attach_remote_h264_receiver(Arc::clone(&store), Arc::clone(&cancel), 320, 240, None);

        let (h_tx, mut h_rx) = tokio::sync::mpsc::unbounded_channel::<RTCIceCandidate>();
        let (v_tx, mut v_rx) = tokio::sync::mpsc::unbounded_channel::<RTCIceCandidate>();
        host.peer.on_ice_candidate(Box::new(move |c| {
            if let Some(cand) = c {
                let _ = h_tx.send(cand);
            }
            Box::pin(async {})
        }));
        viewer.peer.on_ice_candidate(Box::new(move |c| {
            if let Some(cand) = c {
                let _ = v_tx.send(cand);
            }
            Box::pin(async {})
        }));

        let v_peer = Arc::clone(&viewer.peer);
        tokio::spawn(async move {
            while let Some(c) = h_rx.recv().await {
                if let Ok(init) = c.to_json() {
                    let _ = v_peer.add_ice_candidate(init).await;
                }
            }
        });
        let h_peer = Arc::clone(&host.peer);
        tokio::spawn(async move {
            while let Some(c) = v_rx.recv().await {
                if let Ok(init) = c.to_json() {
                    let _ = h_peer.add_ice_candidate(init).await;
                }
            }
        });

        let (conn_tx, mut conn_rx) =
            tokio::sync::mpsc::unbounded_channel::<RTCPeerConnectionState>();
        host.peer
            .on_peer_connection_state_change(Box::new(move |s| {
                let _ = conn_tx.send(s);
                Box::pin(async {})
            }));

        let offer = host.peer.create_offer(None).await.unwrap();
        host.peer
            .set_local_description(offer.clone())
            .await
            .unwrap();
        viewer.set_remote_sdp_and_flush(offer).await.unwrap();

        let answer = viewer.peer.create_answer(None).await.unwrap();
        viewer
            .peer
            .set_local_description(answer.clone())
            .await
            .unwrap();
        host.set_remote_sdp_and_flush(answer).await.unwrap();

        while let Some(s) = conn_rx.recv().await {
            if s == RTCPeerConnectionState::Connected {
                break;
            }
        }

        let enc = MfH264Encoder::new(320, 240, 30, 800_000).unwrap();
        let bgra = vec![160u8; 320 * 240 * 4];
        let nv12 = bgra_to_nv12(&bgra, 320, 240);
        for i in 0..45u64 {
            if let Ok(aus) = enc.encode_nv12(&nv12, i) {
                for au in aus {
                    let _ = track
                        .write_sample(&Sample {
                            data: Bytes::from(au),
                            duration: Duration::from_millis(33),
                            ..Default::default()
                        })
                        .await;
                }
            }
            tokio::time::sleep(Duration::from_millis(33)).await;
        }

        let mut got_frame = false;
        for _ in 0..30 {
            if store.take_if_newer(0).is_some() {
                got_frame = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        cancel.store(true, Ordering::Relaxed);
        let _ = host.close().await;
        let _ = viewer.close().await;
        assert!(
            got_frame,
            "Expected PeerSession receiver to decode H.264 into LatestFrameStore"
        );
        let _ = host.close().await;
        let _ = viewer.close().await;
    }

    #[tokio::test]
    async fn bidirectional_opus_audio_track_negotiates_and_streams_rtp() {
        let cfg = WebRtcNetworkConfig::default();
        let host = Arc::new(
            PeerSession::new("opus-host".to_string(), &cfg)
                .await
                .unwrap(),
        );
        let viewer = Arc::new(
            PeerSession::new("opus-viewer".to_string(), &cfg)
                .await
                .unwrap(),
        );

        let viewer_ice = Arc::clone(&viewer);
        host.peer.on_ice_candidate(Box::new(move |c| {
            let v = Arc::clone(&viewer_ice);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = v.add_or_buffer_ice(init).await;
                    }
                }
            })
        }));
        let host_ice = Arc::clone(&host);
        viewer.peer.on_ice_candidate(Box::new(move |c| {
            let h = Arc::clone(&host_ice);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = h.add_or_buffer_ice(init).await;
                    }
                }
            })
        }));

        let host_audio = host.attach_opus_audio_track().await.unwrap();
        let viewer_audio = viewer.attach_opus_audio_track().await.unwrap();

        let host_rx_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let viewer_rx_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let h_cnt = Arc::clone(&host_rx_count);
        host.peer.on_track(Box::new(move |track, _, _| {
            let c = Arc::clone(&h_cnt);
            Box::pin(async move {
                if track
                    .codec()
                    .capability
                    .mime_type
                    .to_lowercase()
                    .contains("opus")
                {
                    while let Ok((_pkt, _)) = track.read_rtp().await {
                        c.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        }));

        let v_cnt = Arc::clone(&viewer_rx_count);
        viewer.peer.on_track(Box::new(move |track, _, _| {
            let c = Arc::clone(&v_cnt);
            Box::pin(async move {
                if track
                    .codec()
                    .capability
                    .mime_type
                    .to_lowercase()
                    .contains("opus")
                {
                    while let Ok((_pkt, _)) = track.read_rtp().await {
                        c.fetch_add(1, Ordering::Relaxed);
                    }
                }
            })
        }));

        let host_connected = Arc::new(AtomicBool::new(false));
        let hc = Arc::clone(&host_connected);
        host.peer
            .on_peer_connection_state_change(Box::new(move |st| {
                if format!("{st:?}").to_lowercase() == "connected" {
                    hc.store(true, Ordering::SeqCst);
                }
                Box::pin(async {})
            }));

        let offer = host.peer.create_offer(None).await.unwrap();
        assert!(offer.sdp.contains("opus/48000/2"));
        host.peer
            .set_local_description(offer.clone())
            .await
            .unwrap();
        viewer.set_remote_sdp_and_flush(offer).await.unwrap();

        let answer = viewer.peer.create_answer(None).await.unwrap();
        assert!(answer.sdp.contains("opus/48000/2"));
        viewer
            .peer
            .set_local_description(answer.clone())
            .await
            .unwrap();
        host.set_remote_sdp_and_flush(answer).await.unwrap();

        for _ in 0..40 {
            if host_connected.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(
            host_connected.load(Ordering::SeqCst),
            "ICE/DTLS did not connect"
        );

        let pkt = Bytes::from_static(&[0xf8, 0xff, 0xfe]);
        for _ in 0..5 {
            let _ = host_audio
                .write_sample(&Sample {
                    data: pkt.clone(),
                    duration: Duration::from_millis(20),
                    ..Default::default()
                })
                .await;
            let _ = viewer_audio
                .write_sample(&Sample {
                    data: pkt.clone(),
                    duration: Duration::from_millis(20),
                    ..Default::default()
                })
                .await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        for _ in 0..20 {
            if host_rx_count.load(Ordering::Relaxed) > 0
                && viewer_rx_count.load(Ordering::Relaxed) > 0
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        assert!(
            host_rx_count.load(Ordering::Relaxed) > 0,
            "Host did not receive Opus RTP"
        );
        assert!(
            viewer_rx_count.load(Ordering::Relaxed) > 0,
            "Viewer did not receive Opus RTP"
        );
        let _ = host.close().await;
        let _ = viewer.close().await;
    }

    #[tokio::test]
    async fn bidirectional_real_opus_pcm_roundtrip_over_webrtc() {
        let cfg = WebRtcNetworkConfig::default();
        let host = Arc::new(
            PeerSession::new("real-opus-host".to_string(), &cfg)
                .await
                .unwrap(),
        );
        let viewer = Arc::new(
            PeerSession::new("real-opus-viewer".to_string(), &cfg)
                .await
                .unwrap(),
        );

        let viewer_ice = Arc::clone(&viewer);
        host.peer.on_ice_candidate(Box::new(move |c| {
            let v = Arc::clone(&viewer_ice);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = v.add_or_buffer_ice(init).await;
                    }
                }
            })
        }));
        let host_ice = Arc::clone(&host);
        viewer.peer.on_ice_candidate(Box::new(move |c| {
            let h = Arc::clone(&host_ice);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = h.add_or_buffer_ice(init).await;
                    }
                }
            })
        }));

        let host_audio = host.attach_opus_audio_track().await.unwrap();
        let viewer_audio = viewer.attach_opus_audio_track().await.unwrap();

        let host_decoded = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let viewer_decoded = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let hd = Arc::clone(&host_decoded);
        host.peer.on_track(Box::new(move |track, _, _| {
            let c = Arc::clone(&hd);
            Box::pin(async move {
                if track
                    .codec()
                    .capability
                    .mime_type
                    .to_lowercase()
                    .contains("opus")
                {
                    let mut dec = crate::webrtc::audio::OpusCodecEngine::new().unwrap();
                    let mut pcm = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
                    while let Ok((pkt, _)) = track.read_rtp().await {
                        if !pkt.payload.is_empty()
                            && dec.decode_frame(&pkt.payload, &mut pcm, false).is_ok()
                        {
                            if pcm.iter().map(|s| s.abs()).max().unwrap_or(0) > 200 {
                                c.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            })
        }));

        let vd = Arc::clone(&viewer_decoded);
        viewer.peer.on_track(Box::new(move |track, _, _| {
            let c = Arc::clone(&vd);
            Box::pin(async move {
                if track
                    .codec()
                    .capability
                    .mime_type
                    .to_lowercase()
                    .contains("opus")
                {
                    let mut dec = crate::webrtc::audio::OpusCodecEngine::new().unwrap();
                    let mut pcm = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
                    while let Ok((pkt, _)) = track.read_rtp().await {
                        if !pkt.payload.is_empty()
                            && dec.decode_frame(&pkt.payload, &mut pcm, false).is_ok()
                        {
                            if pcm.iter().map(|s| s.abs()).max().unwrap_or(0) > 200 {
                                c.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                    }
                }
            })
        }));

        let host_connected = Arc::new(AtomicBool::new(false));
        let hc = Arc::clone(&host_connected);
        host.peer
            .on_peer_connection_state_change(Box::new(move |st| {
                if format!("{st:?}").to_lowercase() == "connected" {
                    hc.store(true, Ordering::SeqCst);
                }
                Box::pin(async {})
            }));

        let offer = host.peer.create_offer(None).await.unwrap();
        host.peer
            .set_local_description(offer.clone())
            .await
            .unwrap();
        viewer.set_remote_sdp_and_flush(offer).await.unwrap();
        let answer = viewer.peer.create_answer(None).await.unwrap();
        viewer
            .peer
            .set_local_description(answer.clone())
            .await
            .unwrap();
        host.set_remote_sdp_and_flush(answer).await.unwrap();

        for _ in 0..40 {
            if host_connected.load(Ordering::SeqCst) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(host_connected.load(Ordering::SeqCst));

        let mut host_enc = crate::webrtc::audio::OpusCodecEngine::new().unwrap();
        let mut viewer_enc = crate::webrtc::audio::OpusCodecEngine::new().unwrap();
        let mut h_pcm = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
        let mut v_pcm = [0i16; crate::webrtc::audio::OPUS_FRAME_SAMPLES];
        for i in 0..crate::webrtc::audio::OPUS_FRAME_SAMPLES {
            let t = i as f32 / 48_000.0;
            h_pcm[i] = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12000.0) as i16;
            v_pcm[i] = ((2.0 * std::f32::consts::PI * 880.0 * t).sin() * 12000.0) as i16;
        }
        let h_pkt = Bytes::from(host_enc.encode_frame(&h_pcm).unwrap());
        let v_pkt = Bytes::from(viewer_enc.encode_frame(&v_pcm).unwrap());

        for _ in 0..5 {
            let _ = host_audio
                .write_sample(&Sample {
                    data: h_pkt.clone(),
                    duration: Duration::from_millis(20),
                    ..Default::default()
                })
                .await;
            let _ = viewer_audio
                .write_sample(&Sample {
                    data: v_pkt.clone(),
                    duration: Duration::from_millis(20),
                    ..Default::default()
                })
                .await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        for _ in 0..20 {
            if host_decoded.load(Ordering::Relaxed) > 0
                && viewer_decoded.load(Ordering::Relaxed) > 0
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }

        assert!(
            host_decoded.load(Ordering::Relaxed) > 0,
            "Host did not decode real Opus PCM"
        );
        assert!(
            viewer_decoded.load(Ordering::Relaxed) > 0,
            "Viewer did not decode real Opus PCM"
        );
        let _ = host.close().await;
        let _ = viewer.close().await;
    }

    #[test]
    fn benchmark_720p30_changing_content_pipeline() {
        let width = 1280u32;
        let height = 720u32;
        let mut enc = crate::platform::encoder::MfH264Encoder::new(width, height, 30, 2_000_000)
            .expect("720p30 encoder");
        let mut dec = crate::platform::decoder::MfH264Decoder::new(width, height).expect("decoder");

        let mut nv12 = vec![0u8; (width * height * 3 / 2) as usize];
        let frames = 30u32;
        let start = std::time::Instant::now();
        let mut encoded_count = 0u32;
        let mut decoded_count = 0u32;

        for i in 0..frames {
            // Simulate changing content across frames
            let luma_val = ((i * 17) % 240) as u8;
            nv12[..(width * height) as usize].fill(luma_val);
            if let Ok(aus) = enc.encode_nv12(&nv12, i as u64) {
                for au in aus {
                    encoded_count += 1;
                    if let Ok(frames_out) = dec.decode_h264(&au, i as u64) {
                        decoded_count += frames_out.len() as u32;
                    }
                }
            }
        }
        let before_drain = decoded_count;
        if let Ok(drained) = dec.drain() {
            decoded_count += drained.len() as u32;
        }
        let elapsed = start.elapsed().as_secs_f64();
        let fps = encoded_count as f64 / elapsed.max(0.001);
        eprintln!(
            "720p30 changing-content benchmark: encoded={encoded_count}, decoded_before_drain={before_drain}, decoded_after_drain={decoded_count}, elapsed={elapsed:.3}s, fps={fps:.1}"
        );
        assert!(encoded_count >= 25, "expected >= 25 encoded frames");
        assert!(fps >= 25.0, "expected >= 25 FPS, got {fps:.1}");
    }

    #[tokio::test]
    async fn quality_reconfiguration_updates_peer_session_and_idr() {
        let cfg = crate::webrtc::config::WebRtcNetworkConfig::default();
        let sess = PeerSession::new("quality-reconfig".to_string(), &cfg)
            .await
            .unwrap();
        {
            let q = sess.video_quality.lock().unwrap();
            assert_eq!(q.id, "speed");
            assert_eq!(q.target_width, 1280);
            assert_eq!(q.target_height, 720);
        }
        let balanced = crate::platform::capture::profile_for_mode("balanced").unwrap();
        {
            let mut q = sess.video_quality.lock().unwrap();
            *q = balanced.clone();
        }
        sess.force_idr.store(true, Ordering::SeqCst);
        assert!(sess.force_idr.load(Ordering::SeqCst));
        assert_eq!(sess.video_quality.lock().unwrap().target_width, 1920);
        let _ = sess.close().await;
    }
}

impl PeerSession {
    pub async fn restart_ice(&self) -> Result<RTCSessionDescription, String> {
        use webrtc::peer_connection::offer_answer_options::RTCOfferOptions;
        let offer = self
            .peer
            .create_offer(Some(RTCOfferOptions {
                ice_restart: true,
                ..Default::default()
            }))
            .await
            .map_err(|e| e.to_string())?;
        self.peer
            .set_local_description(offer.clone())
            .await
            .map_err(|e| e.to_string())?;
        Ok(offer)
    }
}
