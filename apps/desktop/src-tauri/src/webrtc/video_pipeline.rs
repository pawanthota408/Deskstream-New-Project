use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::mpsc;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::{MediaEngine, MIME_TYPE_H264};
use webrtc::api::APIBuilder;
use webrtc::ice_transport::ice_candidate::RTCIceCandidate;
use webrtc::interceptor::registry::Registry;
use webrtc::media::Sample;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::rtp_transceiver::rtp_codec::RTCRtpCodecCapability;
use webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample;
use webrtc::track::track_local::TrackLocal;

use super::config::WebRtcNetworkConfig;

pub async fn run_h264_webrtc_video_test(
    encoded_packets: Vec<Vec<u8>>,
) -> Result<(usize, usize), String> {
    let cfg = WebRtcNetworkConfig {
        stun_urls: vec![],
        ..Default::default()
    };

    let mut m1 = MediaEngine::default();
    m1.register_default_codecs().map_err(|e| e.to_string())?;
    let r1 = register_default_interceptors(Registry::new(), &mut m1).map_err(|e| e.to_string())?;
    let api1 = APIBuilder::new()
        .with_media_engine(m1)
        .with_interceptor_registry(r1)
        .build();

    let mut m2 = MediaEngine::default();
    m2.register_default_codecs().map_err(|e| e.to_string())?;
    let r2 = register_default_interceptors(Registry::new(), &mut m2).map_err(|e| e.to_string())?;
    let api2 = APIBuilder::new()
        .with_media_engine(m2)
        .with_interceptor_registry(r2)
        .build();

    let rtc_cfg = RTCConfiguration {
        ice_servers: cfg.to_ice_servers(),
        ice_transport_policy: cfg.ice_transport_policy(),
        ..Default::default()
    };

    let offerer = Arc::new(
        api1.new_peer_connection(rtc_cfg.clone())
            .await
            .map_err(|e| e.to_string())?,
    );
    let answerer = Arc::new(
        api2.new_peer_connection(rtc_cfg)
            .await
            .map_err(|e| e.to_string())?,
    );

    let (off_ice_tx, mut off_ice_rx) = mpsc::unbounded_channel::<RTCIceCandidate>();
    let (ans_ice_tx, mut ans_ice_rx) = mpsc::unbounded_channel::<RTCIceCandidate>();

    offerer.on_ice_candidate(Box::new(move |c| {
        if let Some(cand) = c {
            let _ = off_ice_tx.send(cand);
        }
        Box::pin(async {})
    }));
    answerer.on_ice_candidate(Box::new(move |c| {
        if let Some(cand) = c {
            let _ = ans_ice_tx.send(cand);
        }
        Box::pin(async {})
    }));

    let ans_c = Arc::clone(&answerer);
    tokio::spawn(async move {
        while let Some(c) = off_ice_rx.recv().await {
            if let Ok(init) = c.to_json() {
                let _ = ans_c.add_ice_candidate(init).await;
            }
        }
    });
    let off_c = Arc::clone(&offerer);
    tokio::spawn(async move {
        while let Some(c) = ans_ice_rx.recv().await {
            if let Ok(init) = c.to_json() {
                let _ = off_c.add_ice_candidate(init).await;
            }
        }
    });

    let video_track = Arc::new(TrackLocalStaticSample::new(
        RTCRtpCodecCapability {
            mime_type: MIME_TYPE_H264.to_owned(),
            ..Default::default()
        },
        "video".to_owned(),
        "deskstream-h264".to_owned(),
    ));
    offerer
        .add_track(Arc::clone(&video_track) as Arc<dyn TrackLocal + Send + Sync>)
        .await
        .map_err(|e| e.to_string())?;

    let (rtp_tx, mut rtp_rx) = mpsc::unbounded_channel::<usize>();
    answerer.on_track(Box::new(move |track, _, _| {
        let rtp_tx = rtp_tx.clone();
        Box::pin(async move {
            tokio::spawn(async move {
                while let Ok((pkt, _)) = track.read_rtp().await {
                    let _ = rtp_tx.send(pkt.payload.len());
                }
            });
        })
    }));

    let (conn_tx, mut conn_rx) = mpsc::unbounded_channel::<RTCPeerConnectionState>();
    offerer.on_peer_connection_state_change(Box::new(move |s| {
        let _ = conn_tx.send(s);
        Box::pin(async {})
    }));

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

    let deadline = tokio::time::sleep(Duration::from_secs(10));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            Some(s) = conn_rx.recv() => {
                if s == RTCPeerConnectionState::Connected { break; }
            }
            _ = &mut deadline => return Err("H.264 WebRTC peer connection timed out".to_string()),
        }
    }

    let mut sent_aus = 0usize;
    for pkt in encoded_packets {
        if video_track
            .write_sample(&Sample {
                data: Bytes::from(pkt),
                duration: Duration::from_millis(33),
                ..Default::default()
            })
            .await
            .is_ok()
        {
            sent_aus += 1;
        }
    }

    let mut received_rtp_packets = 0usize;
    let rtp_deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < rtp_deadline {
        match tokio::time::timeout(Duration::from_millis(250), rtp_rx.recv()).await {
            Ok(Some(_len)) => received_rtp_packets += 1,
            _ => {
                if received_rtp_packets > 0 {
                    break;
                }
            }
        }
    }

    let _ = offerer.close().await;
    let _ = answerer.close().await;
    Ok((sent_aus, received_rtp_packets))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::capture::bgra_to_nv12;
    use crate::platform::encoder::MfH264Encoder;

    #[tokio::test]
    async fn transmits_encoded_h264_over_webrtc_rtp() {
        let w = 320u32;
        let h = 240u32;
        let enc = MfH264Encoder::new(w, h, 30, 800_000).expect("Encoder init");
        let bgra = vec![180u8; (w * h * 4) as usize];
        let nv12 = bgra_to_nv12(&bgra, w as usize, h as usize);

        let mut encoded = Vec::new();
        for i in 0..30u64 {
            if let Ok(pkts) = enc.encode_nv12(&nv12, i) {
                encoded.extend(pkts);
            }
        }
        assert!(!encoded.is_empty());

        let (sent_aus, recv_rtp) = run_h264_webrtc_video_test(encoded)
            .await
            .expect("H.264 WebRTC transmission should succeed");
        assert!(sent_aus > 0);
        assert!(
            recv_rtp > 0,
            "Expected remote peer to receive H.264 RTP packets"
        );
    }
}
