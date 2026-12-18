# Deskstream v0.6.2 Production Media Pipeline Audit

## Answers to the 12 Critical Integration Questions
1. **Video track creation**: Test-only in `run_h264_webrtc_video_test` (`apps/desktop/src-tauri/src/webrtc/video_pipeline.rs#L67-L76`). **Gap**: Not yet in `PeerSession`.
2. **Desktop capture start**: `ContinuousCaptureWorker::start` (`apps/desktop/src-tauri/src/platform/capture.rs#L194`). **Gap**: Not yet triggered by host approval IPC.
3. **Captured frames -> `MfH264Encoder`**: Test-only (`encoder.rs`, `decoder.rs`). **Gap**: Not yet wired in production.
4. **Encoded AUs -> WebRTC**: Test-only in `run_h264_webrtc_video_test` (`video_pipeline.rs#L118-L128`). **Gap**: Not yet in `PeerSession`.
5. **Remote RTP reception**: Test-only in `run_h264_webrtc_video_test` (`video_pipeline.rs#L80-L89`). **Gap**: Not yet in `PeerSession`.
6. **H.264 AU reconstruction**: **Gap**: Not yet implemented (RTP payloads are counted, not depacketized into Annex B AUs).
7. **Received AUs -> `MfH264Decoder`**: Test-only (`decoder.rs#L140`). **Gap**: Not yet wired to `on_track`.
8. **Decoded frames -> `LatestFrameStore`**: `LatestFrameStore::store_frame` (`frame_store.rs#L22`) exists, **not yet called** by `on_track` decoder.
9. **Frontend retrieval command**: **Production**: `get_latest_remote_frame_cmd` (`commands/capture.rs#L15-L20`) returning `tauri::ipc::Response`.
10. **Frontend renderer**: **Production**: `RemoteViewport` (`apps/desktop/src/components/RemoteViewport.tsx#L10-L60`) using `getContext("2d")` + `putImageData`.
11. **Stop workers on permission revocation**: **Gap**: Not yet wired.
12. **Clear stored frames on disconnect**: `LatestFrameStore::clear` (`frame_store.rs#L28`) exists, **not yet called** on `session.end`.
