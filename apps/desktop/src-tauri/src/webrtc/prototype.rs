use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_VP8};
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_candidate::RTCIceCandidate;
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::stats::StatsReportType;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;

use super::config::WebRtcNetworkConfig;

#[derive(Debug, Clone, Serialize)]
pub struct WebRtcPrototypeReport {
    pub connected: bool,
    pub peer_state: String,
    pub text_echo_ok: bool,
    pub binary_integrity_ok: bool,
    pub binary_payload_bytes: usize,
    pub sha256_hex: String,
    pub unordered_channel_ok: bool,
    pub synthetic_video_frames_sent: u32,
    pub selected_candidate_pair: Option<String>,
    pub rtt_ms: Option<f64>,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    pub elapsed_ms: u128,
    pub throughput_mbps: f64,
}

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

async fn create_peer(
    config: &WebRtcNetworkConfig,
) -> Result<Arc<webrtc::peer_connection::RTCPeerConnection>, String> {
    let mut m = MediaEngine::default();
    m.register_default_codecs().map_err(|e| e.to_string())?;

    let mut registry = Registry::new();
    registry = register_default_interceptors(registry, &mut m).map_err(|e| e.to_string())?;

    let api = APIBuilder::new()
        .with_media_engine(m)
        .with_interceptor_registry(registry)
        .build();

    let rtc_config = RTCConfiguration {
        ice_servers: config.to_ice_servers(),
        ice_transport_policy: config.ice_transport_policy(),
        ..Default::default()
    };

    api.new_peer_connection(rtc_config)
        .await
        .map(Arc::new)
        .map_err(|e| e.to_string())
}

pub async fn run_webrtc_prototype(
    config: WebRtcNetworkConfig,
    binary_size_bytes: usize,
    video_frames: u32,
) -> Result<WebRtcPrototypeReport, String> {
    let start = Instant::now();
    let offerer = create_peer(&config).await?;
    let answerer = create_peer(&config).await?;

    // Trickle ICE exchange channels
    let (off_ice_tx, mut off_ice_rx) = mpsc::unbounded_channel::<RTCIceCandidate>();
    let (ans_ice_tx, mut ans_ice_rx) = mpsc::unbounded_channel::<RTCIceCandidate>();

    offerer.on_ice_candidate(Box::new(move |c: Option<RTCIceCandidate>| {
        if let Some(cand) = c {
            let _ = off_ice_tx.send(cand);
        }
        Box::pin(async {})
    }));

    answerer.on_ice_candidate(Box::new(move |c: Option<RTCIceCandidate>| {
        if let Some(cand) = c {
            let _ = ans_ice_tx.send(cand);
        }
        Box::pin(async {})
    }));

    let ans_clone = Arc::clone(&answerer);
    tokio::spawn(async move {
        while let Some(cand) = off_ice_rx.recv().await {
            if let Ok(init) = cand.to_json() {
                let _ = ans_clone.add_ice_candidate(init).await;
            }
        }
    });

    let off_clone = Arc::clone(&offerer);
    tokio::spawn(async move {
        while let Some(cand) = ans_ice_rx.recv().await {
            if let Ok(init) = cand.to_json() {
                let _ = off_clone.add_ice_candidate(init).await;
            }
        }
    });

    // Connection state notification
    let (conn_tx, mut conn_rx) = mpsc::unbounded_channel::<RTCPeerConnectionState>();
    offerer.on_peer_connection_state_change(Box::new(move |s: RTCPeerConnectionState| {
        let _ = conn_tx.send(s);
        Box::pin(async {})
    }));

    // Synthetic VP8 video track on offerer
    let video_track = Arc::new(TrackLocalStaticSample::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_VP8.to_owned(),
            ..Default::default()
        },
        "video".to_owned(),
        "deskstream-synthetic".to_owned(),
    ));
    offerer
        .add_track(Arc::clone(&video_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| e.to_string())?;

    // Reliable ordered data channel
    let reliable_dc = offerer
        .create_data_channel(
            "reliable-ordered",
            Some(RTCDataChannelInit {
                ordered: Some(true),
                ..Default::default()
            }),
        )
        .await
        .map_err(|e| e.to_string())?;

    // Partially reliable unordered data channel
    let unordered_dc = offerer
        .create_data_channel(
            "partial-unordered",
            Some(RTCDataChannelInit {
                ordered: Some(false),
                max_retransmits: Some(0),
                ..Default::default()
            }),
        )
        .await
        .map_err(|e| e.to_string())?;

    let (text_tx, mut text_rx) = mpsc::unbounded_channel::<String>();
    let (bin_tx, mut bin_rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let (unord_tx, mut unord_rx) = mpsc::unbounded_channel::<String>();

    let text_tx_c = text_tx.clone();
    let bin_tx_c = bin_tx.clone();
    let unord_tx_c = unord_tx.clone();

    answerer.on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
        let label = dc.label().to_owned();
        let t_tx = text_tx_c.clone();
        let b_tx = bin_tx_c.clone();
        let u_tx = unord_tx_c.clone();
        let dc_echo = Arc::clone(&dc);
        Box::pin(async move {
            dc.on_message(Box::new(move |msg: DataChannelMessage| {
                let label = label.clone();
                let t_tx = t_tx.clone();
                let b_tx = b_tx.clone();
                let u_tx = u_tx.clone();
                let dc_echo = Arc::clone(&dc_echo);
                Box::pin(async move {
                    if msg.is_string {
                        let s = String::from_utf8_lossy(&msg.data).to_string();
                        if label == "partial-unordered" {
                            let _ = u_tx.send(s.clone());
                        } else {
                            let _ = t_tx.send(s.clone());
                        }
                        let _ = dc_echo.send_text(format!("echo:{s}")).await;
                    } else {
                        let _ = b_tx.send(msg.data.to_vec());
                    }
                })
            }));
        })
    }));

    let (echo_tx, mut echo_rx) = mpsc::unbounded_channel::<String>();
    reliable_dc.on_message(Box::new(move |msg: DataChannelMessage| {
        if msg.is_string {
            let _ = echo_tx.send(String::from_utf8_lossy(&msg.data).to_string());
        }
        Box::pin(async {})
    }));

    let (dc_open_tx, mut dc_open_rx) = mpsc::unbounded_channel::<()>();
    let dc_open_tx_c = dc_open_tx.clone();
    reliable_dc.on_open(Box::new(move || {
        let _ = dc_open_tx_c.send(());
        Box::pin(async {})
    }));

    // SDP Offer/Answer
    let offer = offerer
        .create_offer(None)
        .await
        .map_err(|e| e.to_string())?;
    offerer
        .set_local_description(offer.clone())
        .await
        .map_err(|e| e.to_string())?;
    answerer
        .set_remote_description(offer)
        .await
        .map_err(|e| e.to_string())?;

    let answer = answerer
        .create_answer(None)
        .await
        .map_err(|e| e.to_string())?;
    answerer
        .set_local_description(answer.clone())
        .await
        .map_err(|e| e.to_string())?;
    offerer
        .set_remote_description(answer)
        .await
        .map_err(|e| e.to_string())?;

    // Wait for connection and data channel open
    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    let mut connected = false;
    loop {
        tokio::select! {
            Some(state) = conn_rx.recv() => {
                if state == RTCPeerConnectionState::Connected {
                    connected = true;
                    break;
                }
            }
            _ = &mut deadline => {
                break;
            }
        }
    }

    if !connected {
        let _ = offerer.close().await;
        let _ = answerer.close().await;
        return Err("WebRTC peer connection timed out before reaching Connected state".to_string());
    }

    let _ = tokio::time::timeout(Duration::from_secs(5), dc_open_rx.recv()).await;

    // 1. Bidirectional text test
    reliable_dc
        .send_text("deskstream-ping")
        .await
        .map_err(|e| e.to_string())?;
    let recv_text = tokio::time::timeout(Duration::from_secs(3), text_rx.recv())
        .await
        .ok()
        .flatten();
    let recv_echo = tokio::time::timeout(Duration::from_secs(3), echo_rx.recv())
        .await
        .ok()
        .flatten();
    let text_echo_ok = recv_text.as_deref() == Some("deskstream-ping")
        && recv_echo.as_deref() == Some("echo:deskstream-ping");

    // 2. Partially reliable unordered channel test
    let _ = unordered_dc.send_text("unordered-probe").await;
    let unordered_channel_ok = tokio::time::timeout(Duration::from_secs(3), unord_rx.recv())
        .await
        .ok()
        .flatten()
        .as_deref()
        == Some("unordered-probe");

    // 3. Binary payload integrity + backpressure
    let payload: Vec<u8> = (0..binary_size_bytes).map(|i| (i % 251) as u8).collect();
    let expected_hash = sha256_hex(&payload);
    let chunk_size = 16 * 1024;
    for chunk in payload.chunks(chunk_size) {
        while reliable_dc.buffered_amount().await > 512 * 1024 {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        reliable_dc
            .send(&Bytes::copy_from_slice(chunk))
            .await
            .map_err(|e| e.to_string())?;
    }

    let mut received = Vec::with_capacity(binary_size_bytes);
    let bin_deadline = Instant::now() + Duration::from_secs(5);
    while received.len() < binary_size_bytes && Instant::now() < bin_deadline {
        if let Ok(Some(chunk)) =
            tokio::time::timeout(Duration::from_millis(500), bin_rx.recv()).await
        {
            received.extend_from_slice(&chunk);
        }
    }
    let actual_hash = sha256_hex(&received);
    let binary_integrity_ok = received.len() == binary_size_bytes && actual_hash == expected_hash;

    // 4. Synthetic video frames
    let mut frames_sent = 0u32;
    let synthetic_frame = Bytes::from(vec![0xAAu8; 1024]);
    for _ in 0..video_frames {
        if video_track
            .write_sample(&Sample {
                data: synthetic_frame.clone(),
                duration: Duration::from_millis(33),
                ..Default::default()
            })
            .await
            .is_ok()
        {
            frames_sent += 1;
        }
    }

    // 5. Collect real WebRTC stats
    let stats = offerer.get_stats().await;
    let mut selected_candidate_pair = None;
    let mut rtt_ms = None;
    let mut bytes_sent = 0u64;
    let mut bytes_received = 0u64;

    for (_id, report) in stats.reports {
        if let StatsReportType::CandidatePair(pair) = report {
            if pair.nominated {
                selected_candidate_pair = Some(format!(
                    "{} <-> {} (state: {:?})",
                    pair.local_candidate_id, pair.remote_candidate_id, pair.state
                ));
                rtt_ms = Some(pair.current_round_trip_time * 1000.0);
                bytes_sent = pair.bytes_sent;
                bytes_received = pair.bytes_received;
            }
        }
    }

    let elapsed_ms = start.elapsed().as_millis();
    let throughput_mbps = if elapsed_ms > 0 {
        (binary_size_bytes as f64 * 8.0) / (elapsed_ms as f64 / 1000.0) / 1_000_000.0
    } else {
        0.0
    };

    let _ = offerer.close().await;
    let _ = answerer.close().await;

    Ok(WebRtcPrototypeReport {
        connected,
        peer_state: format!("{:?}", RTCPeerConnectionState::Connected),
        text_echo_ok,
        binary_integrity_ok,
        binary_payload_bytes: binary_size_bytes,
        sha256_hex: actual_hash,
        unordered_channel_ok,
        synthetic_video_frames_sent: frames_sent,
        selected_candidate_pair,
        rtt_ms,
        bytes_sent,
        bytes_received,
        elapsed_ms,
        throughput_mbps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn webrtc_p2p_data_channel_and_stats_prototype() {
        let cfg = WebRtcNetworkConfig {
            stun_urls: vec![],
            ..Default::default()
        };
        let report = run_webrtc_prototype(cfg, 256 * 1024, 10)
            .await
            .expect("WebRTC prototype should succeed");
        assert!(report.connected);
        assert!(report.text_echo_ok);
        assert!(report.binary_integrity_ok);
        assert!(report.unordered_channel_ok);
        assert_eq!(report.synthetic_video_frames_sent, 10);
    }
}
