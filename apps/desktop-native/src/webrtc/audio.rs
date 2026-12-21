use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

pub const OPUS_SAMPLE_RATE: u32 = 48_000;
pub const OPUS_CHANNELS: u8 = 1;
pub const OPUS_FRAME_SAMPLES: usize = 960; // 20ms at 48kHz
pub const MAX_AUDIO_QUEUE_FRAMES: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStatus {
    pub permission_granted: bool,
    pub muted: bool,
    pub active: bool,
    pub queued_frames: usize,
}

pub struct AudioPipeline {
    permission_granted: AtomicBool,
    muted: AtomicBool,
    active: AtomicBool,
    tx_queue: Arc<Mutex<VecDeque<Vec<u8>>>>,
    rx_queue: Arc<Mutex<VecDeque<Vec<u8>>>>,
}

impl AudioPipeline {
    pub fn new() -> Self {
        Self {
            permission_granted: AtomicBool::new(false),
            muted: AtomicBool::new(true),
            active: AtomicBool::new(false),
            tx_queue: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_AUDIO_QUEUE_FRAMES))),
            rx_queue: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_AUDIO_QUEUE_FRAMES))),
        }
    }

    pub fn set_permission(&self, granted: bool) {
        self.permission_granted.store(granted, Ordering::SeqCst);
        if !granted {
            self.stop();
        }
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Ordering::SeqCst);
        if muted {
            if let Ok(mut q) = self.tx_queue.lock() {
                q.clear();
            }
        }
    }

    pub fn start(&self) -> Result<(), String> {
        if !self.permission_granted.load(Ordering::SeqCst) {
            return Err("Microphone permission not granted".to_string());
        }
        self.active.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn stop(&self) {
        self.active.store(false, Ordering::SeqCst);
        if let Ok(mut q) = self.tx_queue.lock() {
            q.clear();
        }
        if let Ok(mut q) = self.rx_queue.lock() {
            q.clear();
        }
    }

    pub fn push_tx_opus_frame(&self, frame: Vec<u8>) -> bool {
        if !self.active.load(Ordering::SeqCst)
            || !self.permission_granted.load(Ordering::SeqCst)
            || self.muted.load(Ordering::SeqCst)
        {
            return false;
        }
        if let Ok(mut q) = self.tx_queue.lock() {
            if q.len() >= MAX_AUDIO_QUEUE_FRAMES {
                q.pop_front();
            }
            q.push_back(frame);
            return true;
        }
        false
    }

    pub fn pop_tx_opus_frame(&self) -> Option<Vec<u8>> {
        self.tx_queue.lock().ok()?.pop_front()
    }

    pub fn push_rx_opus_frame(&self, frame: Vec<u8>) {
        if !self.active.load(Ordering::SeqCst) {
            return;
        }
        if let Ok(mut q) = self.rx_queue.lock() {
            if q.len() >= MAX_AUDIO_QUEUE_FRAMES {
                q.pop_front();
            }
            q.push_back(frame);
        }
    }

    pub fn status(&self) -> AudioStatus {
        let queued = self.tx_queue.lock().map(|q| q.len()).unwrap_or(0);
        AudioStatus {
            permission_granted: self.permission_granted.load(Ordering::SeqCst),
            muted: self.muted.load(Ordering::SeqCst),
            active: self.active.load(Ordering::SeqCst),
            queued_frames: queued,
        }
    }
}

impl Default for AudioPipeline {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_pipeline_enforces_permission_mute_and_bounded_queue() {
        let audio = AudioPipeline::new();
        assert!(audio.start().is_err());

        audio.set_permission(true);
        audio.start().expect("start with permission");
        assert!(!audio.push_tx_opus_frame(vec![1, 2, 3])); // muted by default

        audio.set_muted(false);
        for i in 0..(MAX_AUDIO_QUEUE_FRAMES + 5) {
            assert!(audio.push_tx_opus_frame(vec![i as u8]));
        }
        assert_eq!(audio.status().queued_frames, MAX_AUDIO_QUEUE_FRAMES);

        audio.set_permission(false);
        assert!(!audio.status().active);
        assert_eq!(audio.status().queued_frames, 0);
    }

    #[test]
    fn opus_encode_decode_roundtrip_960_samples() {
        let mut codec = OpusCodecEngine::new().expect("OpusCodecEngine init");
        let mut pcm_in = [0i16; OPUS_FRAME_SAMPLES];
        for (i, sample) in pcm_in.iter_mut().enumerate() {
            let t = i as f32 / OPUS_SAMPLE_RATE as f32;
            *sample = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12000.0) as i16;
        }
        let encoded = codec.encode_frame(&pcm_in).expect("encode 20ms frame");
        assert!(!encoded.is_empty());

        let mut pcm_out = [0i16; OPUS_FRAME_SAMPLES];
        let decoded_samples = codec
            .decode_frame(&encoded, &mut pcm_out, false)
            .expect("decode 20ms frame");
        assert_eq!(decoded_samples, OPUS_FRAME_SAMPLES);
        let max_amp = pcm_out.iter().map(|s| s.abs()).max().unwrap_or(0);
        assert!(
            max_amp > 1000,
            "Decoded PCM should contain non-silent 440Hz signal"
        );
    }
}

pub struct OpusCodecEngine {
    encoder: audiopus::coder::Encoder,
    decoder: audiopus::coder::Decoder,
}

impl OpusCodecEngine {
    pub fn new() -> Result<Self, String> {
        use audiopus::{coder::Decoder, coder::Encoder, Application, Channels, SampleRate};
        let mut encoder = Encoder::new(SampleRate::Hz48000, Channels::Mono, Application::Voip)
            .map_err(|e| format!("Opus encoder init failed: {e}"))?;
        let _ = encoder.set_bitrate(audiopus::Bitrate::BitsPerSecond(32_000));
        let _ = encoder.set_inband_fec(true);
        let decoder = Decoder::new(SampleRate::Hz48000, Channels::Mono)
            .map_err(|e| format!("Opus decoder init failed: {e}"))?;
        Ok(Self { encoder, decoder })
    }

    pub fn encode_frame(&mut self, pcm_960: &[i16]) -> Result<Vec<u8>, String> {
        if pcm_960.len() != OPUS_FRAME_SAMPLES {
            return Err(format!(
                "Expected {} samples, got {}",
                OPUS_FRAME_SAMPLES,
                pcm_960.len()
            ));
        }
        let mut out = vec![0u8; 1500];
        let len = self
            .encoder
            .encode(pcm_960, &mut out)
            .map_err(|e| format!("Opus encode failed: {e}"))?;
        out.truncate(len);
        Ok(out)
    }

    pub fn decode_frame(
        &mut self,
        packet: &[u8],
        out_pcm: &mut [i16; OPUS_FRAME_SAMPLES],
        fec: bool,
    ) -> Result<usize, String> {
        self.decoder
            .decode(Some(packet), out_pcm.as_mut_slice(), fec)
            .map_err(|e| format!("Opus decode failed: {e}"))
    }
}

pub fn list_audio_devices() -> (Vec<String>, Vec<String>) {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    let inputs = host
        .input_devices()
        .map(|devs| devs.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default();
    let outputs = host
        .output_devices()
        .map(|devs| devs.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default();
    (inputs, outputs)
}

pub struct StatefulResampler {
    in_rate: u32,
    out_rate: u32,
    phase: f64,
    prev_sample: i16,
}

impl StatefulResampler {
    pub fn new(in_rate: u32, out_rate: u32) -> Self {
        Self {
            in_rate: in_rate.max(1),
            out_rate: out_rate.max(1),
            phase: 0.0,
            prev_sample: 0,
        }
    }

    pub fn push(&mut self, input: &[i16], output: &mut Vec<i16>) {
        if input.is_empty() {
            return;
        }
        if self.in_rate == self.out_rate {
            output.extend_from_slice(input);
            self.prev_sample = *input.last().unwrap_or(&self.prev_sample);
            return;
        }
        let step = self.in_rate as f64 / self.out_rate as f64;
        while self.phase < input.len() as f64 {
            let idx = self.phase.floor() as isize;
            let frac = self.phase - idx as f64;
            let s0 = if idx <= 0 {
                self.prev_sample as f64
            } else {
                input[(idx - 1) as usize] as f64
            };
            let s1 = input[idx.clamp(0, input.len() as isize - 1) as usize] as f64;
            let interp = (s0 + (s1 - s0) * frac).clamp(-32768.0, 32767.0) as i16;
            output.push(interp);
            self.phase += step;
        }
        self.phase -= input.len() as f64;
        self.prev_sample = *input.last().unwrap_or(&self.prev_sample);
    }
}

pub fn start_audio_playback_loop(cancel: Arc<AtomicBool>) -> std::sync::mpsc::SyncSender<Vec<i16>> {
    start_audio_playback_loop_with_mute(cancel, Arc::new(AtomicBool::new(false)))
}

pub fn start_audio_playback_loop_with_mute(
    cancel: Arc<AtomicBool>,
    speaker_muted: Arc<AtomicBool>,
) -> std::sync::mpsc::SyncSender<Vec<i16>> {
    let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<i16>>(8);
    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            crate::core::diag_log::log_diag("", "", "audio", "playback_error", "no default output device");
            return;
        };
        let Ok(supported) = device.default_output_config() else {
            crate::core::diag_log::log_diag("", "", "audio", "playback_error", "default_output_config failed");
            return;
        };
        let sample_format = supported.sample_format();
        let channels = supported.channels() as usize;
        let out_rate = supported.sample_rate().0;
        let config: cpal::StreamConfig = supported.into();
        let pcm_buf = Arc::new(Mutex::new(VecDeque::<i16>::with_capacity(
            OPUS_FRAME_SAMPLES * 4,
        )));
        let pcm_buf_cb = Arc::clone(&pcm_buf);
        let muted_cb = Arc::clone(&speaker_muted);

        let stream_res = match sample_format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    let mut q = pcm_buf_cb.lock().unwrap();
                    let muted = muted_cb.load(Ordering::Relaxed);
                    for frame in data.chunks_mut(channels.max(1)) {
                        let raw = q.pop_front().unwrap_or(0);
                        let s = if muted { 0.0 } else { raw as f32 / 32768.0 };
                        for ch in frame.iter_mut() {
                            *ch = s;
                        }
                    }
                },
                |err| {
                    crate::core::diag_log::log_diag(
                        "",
                        "",
                        "audio",
                        "playback_stream_err",
                        &err.to_string(),
                    );
                },
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config,
                move |data: &mut [i16], _: &cpal::OutputCallbackInfo| {
                    let mut q = pcm_buf_cb.lock().unwrap();
                    let muted = muted_cb.load(Ordering::Relaxed);
                    for frame in data.chunks_mut(channels.max(1)) {
                        let s = if muted { 0 } else { q.pop_front().unwrap_or(0) };
                        for ch in frame.iter_mut() {
                            *ch = s;
                        }
                    }
                },
                |err| {
                    crate::core::diag_log::log_diag(
                        "",
                        "",
                        "audio",
                        "playback_stream_err",
                        &err.to_string(),
                    );
                },
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                &config,
                move |data: &mut [u16], _: &cpal::OutputCallbackInfo| {
                    let mut q = pcm_buf_cb.lock().unwrap();
                    let muted = muted_cb.load(Ordering::Relaxed);
                    for frame in data.chunks_mut(channels.max(1)) {
                        let raw = if muted { 0 } else { q.pop_front().unwrap_or(0) };
                        let s = (raw as i32 + 32768).clamp(0, 65535) as u16;
                        for ch in frame.iter_mut() {
                            *ch = s;
                        }
                    }
                },
                |err| {
                    crate::core::diag_log::log_diag(
                        "",
                        "",
                        "audio",
                        "playback_stream_err",
                        &err.to_string(),
                    );
                },
                None,
            ),
            other => {
                crate::core::diag_log::log_diag(
                    "",
                    "",
                    "audio",
                    "playback_error",
                    &format!("unsupported output sample format: {other:?}"),
                );
                return;
            }
        };
        let stream = match stream_res {
            Ok(s) => s,
            Err(e) => {
                crate::core::diag_log::log_diag(
                    "",
                    "",
                    "audio",
                    "playback_error",
                    &format!("build_output_stream failed ({sample_format:?}, {out_rate}Hz, {channels}ch): {e}"),
                );
                return;
            }
        };
        if let Err(e) = stream.play() {
            crate::core::diag_log::log_diag("", "", "audio", "playback_error", &format!("stream.play failed: {e}"));
        } else {
            crate::core::diag_log::log_diag(
                "",
                "",
                "audio",
                "playback_started",
                &format!("format={sample_format:?} rate={out_rate} ch={channels}"),
            );
        }
        let mut resampler = StatefulResampler::new(OPUS_SAMPLE_RATE, out_rate);
        while !cancel.load(Ordering::Relaxed) {
            match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                Ok(samples) => {
                    if let Ok(mut q) = pcm_buf.lock() {
                        while q.len() > OPUS_FRAME_SAMPLES * 8 {
                            q.pop_front();
                        }
                        let mut out = Vec::with_capacity(samples.len() + 16);
                        resampler.push(&samples, &mut out);
                        q.extend(out);
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
    });
    tx
}

pub fn start_audio_capture_loop(
    track: Arc<webrtc::track::track_local::track_local_static_sample::TrackLocalStaticSample>,
    cancel: Arc<AtomicBool>,
    mic_enabled: Arc<AtomicBool>,
) {
    let rt = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let Ok(mut codec) = OpusCodecEngine::new() else {
            crate::core::diag_log::log_diag("", "", "audio", "capture_error", "OpusCodecEngine::new failed");
            return;
        };
        let host = cpal::default_host();
        while !cancel.load(Ordering::Relaxed) {
            if !mic_enabled.load(Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(50));
                continue;
            }
            let Some(device) = host.default_input_device() else {
                crate::core::diag_log::log_diag("", "", "audio", "capture_error", "no default input device");
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            };
            let supported = match device.default_input_config() {
                Ok(c) => c,
                Err(e) => {
                    crate::core::diag_log::log_diag(
                        "",
                        "",
                        "audio",
                        "capture_error",
                        &format!("default_input_config failed: {e}"),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                }
            };
            let sample_format = supported.sample_format();
            let channels = supported.channels() as usize;
            let in_rate = supported.sample_rate().0;
            let config: cpal::StreamConfig = supported.into();
            let (tx, rx) = std::sync::mpsc::sync_channel::<Vec<i16>>(8);

            let stream_res = match sample_format {
                cpal::SampleFormat::F32 => device.build_input_stream(
                    &config,
                    move |data: &[f32], _: &cpal::InputCallbackInfo| {
                        let mut mono = Vec::with_capacity(data.len() / channels.max(1));
                        for frame in data.chunks(channels.max(1)) {
                            let sum: f32 = frame.iter().copied().sum();
                            let s = ((sum / channels.max(1) as f32) * 32767.0)
                                .clamp(-32768.0, 32767.0) as i16;
                            mono.push(s);
                        }
                        let _ = tx.try_send(mono);
                    },
                    |err| {
                        crate::core::diag_log::log_diag(
                            "",
                            "",
                            "audio",
                            "capture_stream_err",
                            &err.to_string(),
                        );
                    },
                    None,
                ),
                cpal::SampleFormat::I16 => device.build_input_stream(
                    &config,
                    move |data: &[i16], _: &cpal::InputCallbackInfo| {
                        let mut mono = Vec::with_capacity(data.len() / channels.max(1));
                        for frame in data.chunks(channels.max(1)) {
                            let sum: i32 = frame.iter().map(|&s| s as i32).sum();
                            let s = (sum / channels.max(1) as i32).clamp(-32768, 32767) as i16;
                            mono.push(s);
                        }
                        let _ = tx.try_send(mono);
                    },
                    |err| {
                        crate::core::diag_log::log_diag(
                            "",
                            "",
                            "audio",
                            "capture_stream_err",
                            &err.to_string(),
                        );
                    },
                    None,
                ),
                cpal::SampleFormat::U16 => device.build_input_stream(
                    &config,
                    move |data: &[u16], _: &cpal::InputCallbackInfo| {
                        let mut mono = Vec::with_capacity(data.len() / channels.max(1));
                        for frame in data.chunks(channels.max(1)) {
                            let sum: i32 = frame.iter().map(|&s| s as i32 - 32768).sum();
                            let s = (sum / channels.max(1) as i32).clamp(-32768, 32767) as i16;
                            mono.push(s);
                        }
                        let _ = tx.try_send(mono);
                    },
                    |err| {
                        crate::core::diag_log::log_diag(
                            "",
                            "",
                            "audio",
                            "capture_stream_err",
                            &err.to_string(),
                        );
                    },
                    None,
                ),
                other => {
                    crate::core::diag_log::log_diag(
                        "",
                        "",
                        "audio",
                        "capture_error",
                        &format!("unsupported input sample format: {other:?}"),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    continue;
                }
            };
            let stream = match stream_res {
                Ok(s) => s,
                Err(e) => {
                    crate::core::diag_log::log_diag(
                        "",
                        "",
                        "audio",
                        "capture_error",
                        &format!("build_input_stream failed ({sample_format:?}, {in_rate}Hz, {channels}ch): {e}"),
                    );
                    std::thread::sleep(std::time::Duration::from_millis(200));
                    continue;
                }
            };
            if let Err(e) = stream.play() {
                crate::core::diag_log::log_diag(
                    "",
                    "",
                    "audio",
                    "capture_error",
                    &format!("input stream.play failed: {e}"),
                );
                std::thread::sleep(std::time::Duration::from_millis(200));
                continue;
            }
            crate::core::diag_log::log_diag(
                "",
                "",
                "audio",
                "capture_started",
                &format!("format={sample_format:?} rate={in_rate} ch={channels}"),
            );

            let mut acc = Vec::with_capacity(OPUS_FRAME_SAMPLES * 2);
            let mut resampler = StatefulResampler::new(in_rate, OPUS_SAMPLE_RATE);
            while !cancel.load(Ordering::Relaxed) && mic_enabled.load(Ordering::Relaxed) {
                match rx.recv_timeout(std::time::Duration::from_millis(50)) {
                    Ok(chunk) => {
                        resampler.push(&chunk, &mut acc);
                        while acc.len() >= OPUS_FRAME_SAMPLES {
                            let frame: Vec<i16> = acc.drain(..OPUS_FRAME_SAMPLES).collect();
                            if let Ok(pkt) = codec.encode_frame(&frame) {
                                let t = Arc::clone(&track);
                                let _ = rt.block_on(async move {
                                    t.write_sample(&webrtc::media::Sample {
                                        data: bytes::Bytes::from(pkt),
                                        duration: std::time::Duration::from_millis(20),
                                        ..Default::default()
                                    })
                                    .await
                                });
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            drop(stream);
            acc.clear();
        }
    });
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    #[test]
    fn audio_mute_state_synchronizes_with_atomic_flag() {
        let pipeline = AudioPipeline::new();
        let mic_enabled = AtomicBool::new(false);
        assert!(pipeline.status().muted);
        assert!(!mic_enabled.load(Ordering::SeqCst));

        // Unmute
        pipeline.set_muted(false);
        mic_enabled.store(true, Ordering::SeqCst);
        assert!(!pipeline.status().muted);
        assert!(mic_enabled.load(Ordering::SeqCst));

        // Mute
        pipeline.set_muted(true);
        mic_enabled.store(false, Ordering::SeqCst);
        assert!(pipeline.status().muted);
        assert!(!mic_enabled.load(Ordering::SeqCst));
    }
}
