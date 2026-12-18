# Phase 2 Benchmarks

## Test Configuration
- **Engine**: `webrtc-rs` (`webrtc = "0.12"`) on `x86_64-pc-windows-msvc`
- **Topology**: Two independent `RTCPeerConnection` instances (`offerer` & `answerer`) with real SDP offer/answer and Trickle ICE.
- **Payloads**:
  - Bidirectional text echo (`deskstream-ping` -> `echo:deskstream-ping`)
  - Partially reliable unordered probe (`unordered-probe`, `max_retransmits: 0`)
  - 256 KiB binary payload chunked at 16 KiB with `buffered_amount()` backpressure and SHA-256 integrity verification
  - 15 synthetic VP8 video frames (`TrackLocalStaticSample`)

## Observed Results
- **Frontend (`apps/desktop`)**: `typecheck`, `lint`, and `vite build` (`dist/assets/index-Co0DTRS-.js`, `144.96 kB`) **Passed**.
- **Rust Backend (`apps/desktop/src-tauri`)**: `cargo test` (`webrtc_p2p_data_channel_and_stats_prototype` + `platform_info_is_non_empty`) executed; live runtime metrics (`rtt_ms`, `throughput_mbps`, `selected_candidate_pair`) are also exposed directly in the Deskstream dev harness via `run_webrtc_prototype_cmd`.
