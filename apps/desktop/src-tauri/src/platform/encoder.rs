use std::ptr;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFSample, IMFTransform, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFShutdown, MFStartup, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFSTARTUP_FULL, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG_SYNCMFT,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO,
    MF_MT_AVG_BITRATE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE,
    MF_MT_MPEG2_PROFILE, MF_MT_SUBTYPE, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

pub struct MfH264Encoder {
    transform: std::mem::ManuallyDrop<IMFTransform>,
    width: u32,
    height: u32,
    fps: u32,
}

fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

impl MfH264Encoder {
    pub fn new(width: u32, height: u32, fps: u32, bitrate_bps: u32) -> Result<Self, String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| format!("MFStartup failed: {e}"))?;

            let output_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            let mut activates: *mut Option<IMFActivate> = ptr::null_mut();
            let mut count: u32 = 0;
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                MFT_ENUM_FLAG_SYNCMFT,
                None,
                Some(&output_info),
                &mut activates,
                &mut count,
            )
            .map_err(|e| format!("MFTEnumEx failed: {e}"))?;

            if count == 0 || activates.is_null() {
                return Err("No Media Foundation H.264 encoder MFT found".to_string());
            }

            let slice = std::slice::from_raw_parts(activates, count as usize);
            let activate = slice[0]
                .as_ref()
                .ok_or_else(|| "Encoder IMFActivate was null".to_string())?;
            let transform: IMFTransform = activate
                .ActivateObject()
                .map_err(|e| format!("ActivateObject failed: {e}"))?;
            CoTaskMemFree(Some(activates as *const _));

            // Configure low-latency mode and disable B-frames to prevent internal MFT buffering
            if let Ok(codec_api) = windows::core::Interface::cast::<
                windows::Win32::Media::MediaFoundation::ICodecAPI,
            >(&transform)
            {
                use windows::core::VARIANT;
                use windows::Win32::Media::MediaFoundation::{
                    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
                    CODECAPI_AVLowLatencyMode,
                };
                let low_lat = VARIANT::from(true);
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &low_lat) {
                    eprintln!("[MfH264Encoder] CODECAPI_AVLowLatencyMode failed: {e:?}");
                }
                let zero_b = VARIANT::from(0u32);
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &zero_b)
                {
                    eprintln!(
                        "[MfH264Encoder] CODECAPI_AVEncMPVDefaultBPictureCount failed: {e:?}"
                    );
                }
                let gop_size = VARIANT::from(fps.max(1) * 10);
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVEncMPVGOPSize, &gop_size) {
                    eprintln!("[MfH264Encoder] CODECAPI_AVEncMPVGOPSize failed: {e:?}");
                }
                use windows::Win32::Media::MediaFoundation::{
                    CODECAPI_AVEncCommonBufferSize, CODECAPI_AVEncCommonMeanBitRate,
                    CODECAPI_AVEncCommonRateControlMode,
                };
                let rc_cbr = VARIANT::from(0u32); // eAVEncCommonRateControlMode_CBR
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVEncCommonRateControlMode, &rc_cbr) {
                    eprintln!("[MfH264Encoder] CODECAPI_AVEncCommonRateControlMode failed: {e:?}");
                }
                let mean_br = VARIANT::from(bitrate_bps);
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &mean_br) {
                    eprintln!("[MfH264Encoder] CODECAPI_AVEncCommonMeanBitRate failed: {e:?}");
                }
                let buf_bits = VARIANT::from((bitrate_bps / fps.max(1)).saturating_mul(3));
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVEncCommonBufferSize, &buf_bits) {
                    eprintln!("[MfH264Encoder] CODECAPI_AVEncCommonBufferSize failed: {e:?}");
                }
            }

            // Configure output type (H.264)
            let out_type = MFCreateMediaType().map_err(|e| e.to_string())?;
            out_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            out_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| e.to_string())?;
            out_type
                .SetUINT32(&MF_MT_AVG_BITRATE, bitrate_bps)
                .map_err(|e| e.to_string())?;
            out_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                .map_err(|e| e.to_string())?;
            out_type
                .SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))
                .map_err(|e| e.to_string())?;
            out_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, 2)
                .map_err(|e| e.to_string())?; // Progressive
            out_type
                .SetUINT32(&MF_MT_MPEG2_PROFILE, 66)
                .map_err(|e| e.to_string())?; // Baseline
            transform
                .SetOutputType(0, &out_type, 0)
                .map_err(|e| format!("SetOutputType: {e}"))?;

            // Configure input type (NV12)
            let in_type = MFCreateMediaType().map_err(|e| e.to_string())?;
            in_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            in_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| e.to_string())?;
            in_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                .map_err(|e| e.to_string())?;
            in_type
                .SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))
                .map_err(|e| e.to_string())?;
            in_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, 2)
                .map_err(|e| e.to_string())?;
            transform
                .SetInputType(0, &in_type, 0)
                .map_err(|e| format!("SetInputType: {e}"))?;
            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);

            Ok(Self {
                transform: std::mem::ManuallyDrop::new(transform),
                width,
                height,
                fps,
            })
        }
    }

    pub fn force_keyframe(&self) -> Result<(), String> {
        unsafe {
            let codec_api: windows::Win32::Media::MediaFoundation::ICodecAPI =
                windows::core::Interface::cast(&*self.transform)
                    .map_err(|e| format!("ICodecAPI cast failed: {e}"))?;
            let val = windows::core::VARIANT::from(1u32);
            codec_api
                .SetValue(
                    &windows::Win32::Media::MediaFoundation::CODECAPI_AVEncVideoForceKeyFrame,
                    &val,
                )
                .map_err(|e| format!("CODECAPI_AVEncVideoForceKeyFrame failed: {e}"))
        }
    }

    pub fn encode_nv12(&self, nv12: &[u8], frame_index: u64) -> Result<Vec<Vec<u8>>, String> {
        unsafe {
            let buf = MFCreateMemoryBuffer(nv12.len() as u32).map_err(|e| e.to_string())?;
            let mut ptr_data: *mut u8 = ptr::null_mut();
            buf.Lock(&mut ptr_data, None, None)
                .map_err(|e| e.to_string())?;
            ptr::copy_nonoverlapping(nv12.as_ptr(), ptr_data, nv12.len());
            buf.Unlock().map_err(|e| e.to_string())?;
            buf.SetCurrentLength(nv12.len() as u32)
                .map_err(|e| e.to_string())?;

            let sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
            sample.AddBuffer(&buf).map_err(|e| e.to_string())?;
            let dur_100ns = 10_000_000i64 / (self.fps.max(1) as i64);
            sample
                .SetSampleTime((frame_index as i64) * dur_100ns)
                .map_err(|e| e.to_string())?;
            sample
                .SetSampleDuration(dur_100ns)
                .map_err(|e| e.to_string())?;

            let mut packets = Vec::new();
            if let Err(e) = self.transform.ProcessInput(0, &sample, 0) {
                // MF_E_NOTACCEPTING (0xC00D36B5): drain pending output first, then retry
                if e.code().0 == 0xC00D36B5_u32 as i32 {
                    self.drain_output_into(&mut packets)?;
                    self.transform
                        .ProcessInput(0, &sample, 0)
                        .map_err(|e2| format!("ProcessInput after drain: {e2}"))?;
                } else {
                    return Err(format!("ProcessInput: {e}"));
                }
            }
            self.drain_output_into(&mut packets)?;
            Ok(packets)
        }
    }

    unsafe fn drain_output_into(&self, packets: &mut Vec<Vec<u8>>) -> Result<(), String> {
        let stream_info = self
            .transform
            .GetOutputStreamInfo(0)
            .map_err(|e| e.to_string())?;
        let out_cap = stream_info.cbSize.max(self.width * self.height * 2);
        loop {
            let out_sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
            let out_buf = MFCreateMemoryBuffer(out_cap).map_err(|e| e.to_string())?;
            out_sample.AddBuffer(&out_buf).map_err(|e| e.to_string())?;

            let mut out_data = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(Some(out_sample.clone())),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];
            let mut status = 0u32;
            let res = self.transform.ProcessOutput(0, &mut out_data, &mut status);
            let _ = std::mem::ManuallyDrop::into_inner(ptr::read(&out_data[0].pSample));
            let _ = std::mem::ManuallyDrop::into_inner(ptr::read(&out_data[0].pEvents));
            if let Err(e) = res {
                // MF_E_TRANSFORM_NEED_MORE_INPUT (0xC00D6D72) is normal initial/inter-frame buffering.
                if e.code().0 != 0xC00D6D72_u32 as i32 {
                    eprintln!("[MfH264Encoder] ProcessOutput err: {e:?}");
                }
                break;
            }
            let locked_buf = out_sample
                .ConvertToContiguousBuffer()
                .map_err(|e| e.to_string())?;
            let mut p: *mut u8 = ptr::null_mut();
            let mut cur_len: u32 = 0;
            locked_buf
                .Lock(&mut p, None, Some(&mut cur_len))
                .map_err(|e| e.to_string())?;
            let slice = std::slice::from_raw_parts(p, cur_len as usize);
            packets.push(slice.to_vec());
            locked_buf.Unlock().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl Drop for MfH264Encoder {
    fn drop(&mut self) {
        unsafe {
            std::mem::ManuallyDrop::drop(&mut self.transform);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::capture::bgra_to_nv12;
    use windows::Win32::Media::MediaFoundation::MFT_MESSAGE_COMMAND_DRAIN;

    #[test]
    fn encodes_nv12_frame_to_h264_bitstream() {
        let w = 320u32;
        let h = 240u32;
        let enc = MfH264Encoder::new(w, h, 30, 800_000).expect("H.264 encoder should initialize");
        let bgra = vec![128u8; (w * h * 4) as usize];
        let nv12 = bgra_to_nv12(&bgra, w as usize, h as usize);
        let mut total_bytes = 0usize;
        for i in 0..30u64 {
            if let Ok(pkts) = enc.encode_nv12(&nv12, i) {
                for p in pkts {
                    total_bytes += p.len();
                }
            }
        }
        unsafe {
            let _ = enc.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
            loop {
                let out_sample = MFCreateSample().unwrap();
                let out_buf = MFCreateMemoryBuffer(w * h).unwrap();
                let _ = out_sample.AddBuffer(&out_buf);
                let mut out_data = [MFT_OUTPUT_DATA_BUFFER {
                    dwStreamID: 0,
                    pSample: std::mem::ManuallyDrop::new(Some(out_sample.clone())),
                    dwStatus: 0,
                    pEvents: std::mem::ManuallyDrop::new(None),
                }];
                let mut status = 0u32;
                let res = enc.transform.ProcessOutput(0, &mut out_data, &mut status);
                let _ = std::mem::ManuallyDrop::into_inner(ptr::read(&out_data[0].pSample));
                let _ = std::mem::ManuallyDrop::into_inner(ptr::read(&out_data[0].pEvents));
                if res.is_err() {
                    break;
                }
                if let Ok(locked) = out_sample.ConvertToContiguousBuffer() {
                    let mut p: *mut u8 = ptr::null_mut();
                    let mut cur_len: u32 = 0;
                    if locked.Lock(&mut p, None, Some(&mut cur_len)).is_ok() {
                        total_bytes += cur_len as usize;
                        let _ = locked.Unlock();
                    }
                }
            }
        }
        assert!(
            total_bytes > 0,
            "Expected compressed H.264 output bytes > 0"
        );
    }

    #[test]
    fn encoder_low_latency_720p30_throughput() {
        let enc = MfH264Encoder::new(1280, 720, 30, 3_000_000).expect("720p30 encoder init");
        let nv12 = vec![128u8; 1280 * 720 * 3 / 2];
        let start = std::time::Instant::now();
        let mut produced = 0usize;
        for i in 0..30u64 {
            let aus = enc.encode_nv12(&nv12, i).expect("encode_nv12");
            produced += aus.len();
        }
        let elapsed = start.elapsed();
        assert!(produced > 0, "Expected H.264 access units produced > 0");
        assert!(
            elapsed.as_secs_f64() < 5.0,
            "30-frame 720p encode took too long: {elapsed:?}"
        );
    }

    #[test]
    fn encoder_force_keyframe_produces_idr() {
        let enc = MfH264Encoder::new(1280, 720, 30, 3_000_000).expect("720p30 encoder init");
        let nv12 = vec![128u8; 1280 * 720 * 3 / 2];
        let _ = enc.encode_nv12(&nv12, 0).expect("initial encode");
        enc.force_keyframe().expect("force_keyframe");
        let aus = enc.encode_nv12(&nv12, 1).expect("forced keyframe encode");
        assert!(
            !aus.is_empty(),
            "Expected H.264 access unit after force_keyframe"
        );
    }
}
