# WebRTC Engine Evaluation

## Candidates Evaluated
1. **`webrtc-rs` (`webrtc` crate v0.12.0)**: Pure Rust WebRTC implementation (ICE, STUN, TURN, DTLS, SCTP, RTP/SRTP, DataChannels, Media Tracks).
2. **Google `libwebrtc`**: C++ reference implementation; requires `depot_tools`, `gn`, `ninja`, and heavy FFI.
3. **`libdatachannel`**: C++17 DataChannel + media transport; requires CMake, OpenSSL, and custom Rust FFI bindings.
4. **WebView2 WebRTC**: Browser-hosted WebRTC; couples capture/encoding to JS/WebView2 rather than native Rust DXGI/WGC.

## Selection: `webrtc-rs` (`webrtc = "0.12"`)
- **Windows Compatibility**: Compiles natively with `cargo` on `x86_64-pc-windows-msvc` without C++ build-system friction.
- **Networking**: Supports Trickle ICE, ICE Restart, IPv4/IPv6, ICE-TCP, STUN, and TURN (UDP/TCP/TLS).
- **Data Channels**: Supports reliable ordered and partially reliable unordered (`max_retransmits: Some(0)`) SCTP data channels with backpressure (`buffered_amount()`).
- **Media**: Supports `TrackLocalStaticSample` for synthetic VP8/H264 frames and future native DXGI/WGC capture.
- **Licensing**: MIT / Apache-2.0.
