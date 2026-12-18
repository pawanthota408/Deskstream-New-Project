use std::io::{self, BufRead, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use webrtc::api::interceptor_registry::register_default_interceptors;
use webrtc::api::media_engine::MediaEngine;
use webrtc::api::APIBuilder;
use webrtc::data_channel::data_channel_init::RTCDataChannelInit;
use webrtc::data_channel::data_channel_message::DataChannelMessage;
use webrtc::data_channel::RTCDataChannel;
use webrtc::ice_transport::ice_server::RTCIceServer;
use webrtc::interceptor::registry::Registry;
use webrtc::peer_connection::configuration::RTCConfiguration;
use webrtc::peer_connection::peer_connection_state::RTCPeerConnectionState;
use webrtc::peer_connection::policy::ice_transport_policy::RTCIceTransportPolicy;
use webrtc::peer_connection::sdp::session_description::RTCSessionDescription;
use webrtc::stats::StatsReportType;

fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    format!("{:x}", hasher.finalize())
}

fn read_line_trimmed(prompt: &str) -> String {
    print!("{prompt}");
    let _ = io::stdout().flush();
    let mut line = String::new();
    let _ = io::stdin().lock().read_line(&mut line);
    line.trim().to_string()
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let mut role = "offerer".to_string();
    let mut mode = "auto".to_string();
    let mut stun_url = "stun:stun.l.google.com:19302".to_string();
    let mut turn_url: Option<String> = None;
    let mut turn_user = String::new();
    let mut turn_pass = String::new();

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--role" if i + 1 < args.len() => {
                role = args[i + 1].clone();
                i += 2;
            }
            "--mode" if i + 1 < args.len() => {
                mode = args[i + 1].clone();
                i += 2;
            }
            "--stun" if i + 1 < args.len() => {
                stun_url = args[i + 1].clone();
                i += 2;
            }
            "--turn" if i + 1 < args.len() => {
                turn_url = Some(args[i + 1].clone());
                i += 2;
            }
            "--turn-user" if i + 1 < args.len() => {
                turn_user = args[i + 1].clone();
                i += 2;
            }
            "--turn-pass" if i + 1 < args.len() => {
                turn_pass = args[i + 1].clone();
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    let mut ice_servers = vec![RTCIceServer {
        urls: vec![stun_url],
        ..Default::default()
    }];
    if let Some(t) = turn_url {
        ice_servers.push(RTCIceServer {
            urls: vec![t],
            username: turn_user,
            credential: turn_pass,
        });
    }

    let policy = match mode.as_str() {
        "relay" => RTCIceTransportPolicy::Relay,
        _ => RTCIceTransportPolicy::All,
    };

    let mut m = MediaEngine::default();
    m.register_default_codecs()?;
    let registry = register_default_interceptors(Registry::new(), &mut m)?;
    let api = APIBuilder::new()
        .with_media_engine(m)
        .with_interceptor_registry(registry)
        .build();

    let pc = Arc::new(
        api.new_peer_connection(RTCConfiguration {
            ice_servers,
            ice_transport_policy: policy,
            ..Default::default()
        })
        .await?,
    );

    let (conn_tx, mut conn_rx) = mpsc::unbounded_channel::<RTCPeerConnectionState>();
    pc.on_peer_connection_state_change(Box::new(move |s| {
        let _ = conn_tx.send(s);
        Box::pin(async {})
    }));

    let start = Instant::now();
    let (done_tx, mut done_rx) = mpsc::unbounded_channel::<()>();

    if role == "offerer" {
        let dc = pc
            .create_data_channel(
                "diag",
                Some(RTCDataChannelInit {
                    ordered: Some(true),
                    ..Default::default()
                }),
            )
            .await?;
        let dc_c = Arc::clone(&dc);
        dc.on_open(Box::new(move || {
            let dc_c = Arc::clone(&dc_c);
            Box::pin(async move {
                let _ = dc_c.send_text("deskstream-diag-ping").await;
                let payload = vec![0x5Au8; 64 * 1024];
                let _ = dc_c.send(&Bytes::from(payload)).await;
            })
        }));
        let done_c = done_tx.clone();
        dc.on_message(Box::new(move |msg: DataChannelMessage| {
            if msg.is_string {
                println!(
                    "[offerer] received text: {}",
                    String::from_utf8_lossy(&msg.data)
                );
            } else {
                println!(
                    "[offerer] received binary {} bytes, sha256={}",
                    msg.data.len(),
                    sha256_hex(&msg.data)
                );
                let _ = done_c.send(());
            }
            Box::pin(async {})
        }));

        let offer = pc.create_offer(None).await?;
        let mut gather_done = pc.gathering_complete_promise().await;
        pc.set_local_description(offer).await?;
        let _ = gather_done.recv().await;
        let local_sdp = pc.local_description().await.unwrap();
        let json_sdp = serde_json::to_string(&local_sdp)?;
        println!(
            "\n=== COPY OFFER TO COMPUTER B ===\n{}\n=== END OFFER ===\n",
            json_sdp
        );

        let answer_json = read_line_trimmed("Paste ANSWER JSON from Computer B: ");
        let answer: RTCSessionDescription = serde_json::from_str(&answer_json)?;
        pc.set_remote_description(answer).await?;
    } else {
        let done_c = done_tx.clone();
        pc.on_data_channel(Box::new(move |dc: Arc<RTCDataChannel>| {
            let dc_echo = Arc::clone(&dc);
            let done_c = done_c.clone();
            Box::pin(async move {
                dc.on_message(Box::new(move |msg: DataChannelMessage| {
                    let dc_echo = Arc::clone(&dc_echo);
                    let done_c = done_c.clone();
                    Box::pin(async move {
                        if msg.is_string {
                            let s = String::from_utf8_lossy(&msg.data).to_string();
                            println!("[answerer] received text: {s}");
                            let _ = dc_echo.send_text(format!("echo:{s}")).await;
                        } else {
                            println!(
                                "[answerer] received binary {} bytes, sha256={}",
                                msg.data.len(),
                                sha256_hex(&msg.data)
                            );
                            let _ = dc_echo.send(&msg.data).await;
                            let _ = done_c.send(());
                        }
                    })
                }));
            })
        }));

        let offer_json = read_line_trimmed("Paste OFFER JSON from Computer A: ");
        let offer: RTCSessionDescription = serde_json::from_str(&offer_json)?;
        pc.set_remote_description(offer).await?;
        let answer = pc.create_answer(None).await?;
        let mut gather_done = pc.gathering_complete_promise().await;
        pc.set_local_description(answer).await?;
        let _ = gather_done.recv().await;
        let local_sdp = pc.local_description().await.unwrap();
        let json_sdp = serde_json::to_string(&local_sdp)?;
        println!(
            "\n=== COPY ANSWER TO COMPUTER A ===\n{}\n=== END ANSWER ===\n",
            json_sdp
        );
    }

    while let Some(s) = conn_rx.recv().await {
        println!("[state] {s:?}");
        if s == RTCPeerConnectionState::Connected {
            break;
        }
    }

    let _ = tokio::time::timeout(Duration::from_secs(10), done_rx.recv()).await;
    let stats = pc.get_stats().await;
    for (_id, report) in stats.reports {
        if let StatsReportType::CandidatePair(pair) = report {
            if pair.nominated {
                println!(
                    "[stats] pair={} <-> {} rtt_ms={:.2} bytes_sent={} bytes_recv={} elapsed_ms={}",
                    pair.local_candidate_id,
                    pair.remote_candidate_id,
                    pair.current_round_trip_time * 1000.0,
                    pair.bytes_sent,
                    pair.bytes_received,
                    start.elapsed().as_millis()
                );
            }
        }
    }

    pc.close().await?;
    Ok(())
}
