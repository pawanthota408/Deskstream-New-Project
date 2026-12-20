use std::ptr;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFSample, IMFTransform, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFShutdown, MFStartup, MFTEnumEx, MFVideoFormat_H264, MFVideoFormat_NV12,
    MFSTARTUP_FULL, MFT_CATEGORY_VIDEO_DECODER, MFT_ENUM_FLAG_SYNCMFT, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_OUTPUT_DATA_BUFFER, MFT_REGISTER_TYPE_INFO,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_VERSION,
};
use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, COINIT_MULTITHREADED};

const MF_E_TRANSFORM_STREAM_CHANGE_HR: i32 = 0xC00D6D61u32 as i32;

fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

pub struct MfH264Decoder {
    transform: std::mem::ManuallyDrop<IMFTransform>,
    width: u32,
    height: u32,
}

impl MfH264Decoder {
    pub fn new(width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| format!("MFStartup: {e}"))?;

            let input_info = MFT_REGISTER_TYPE_INFO {
                guidMajorType: MFMediaType_Video,
                guidSubtype: MFVideoFormat_H264,
            };
            let mut activates: *mut Option<IMFActivate> = ptr::null_mut();
            let mut count: u32 = 0;
            MFTEnumEx(
                MFT_CATEGORY_VIDEO_DECODER,
                MFT_ENUM_FLAG_SYNCMFT,
                Some(&input_info),
                None,
                &mut activates,
                &mut count,
            )
            .map_err(|e| format!("MFTEnumEx decoder: {e}"))?;

            if count == 0 || activates.is_null() {
                return Err("No Media Foundation H.264 decoder MFT found".to_string());
            }

            let slice = std::slice::from_raw_parts(activates, count as usize);
            let activate = slice[0]
                .as_ref()
                .ok_or_else(|| "Decoder IMFActivate was null".to_string())?;
            let transform: IMFTransform = activate
                .ActivateObject()
                .map_err(|e| format!("ActivateObject decoder: {e}"))?;
            CoTaskMemFree(Some(activates as *const _));

            // Enable low-latency mode to prevent internal MFT decoder frame buffering
            if let Ok(codec_api) = windows::core::Interface::cast::<
                windows::Win32::Media::MediaFoundation::ICodecAPI,
            >(&transform)
            {
                use windows::core::VARIANT;
                use windows::Win32::Media::MediaFoundation::CODECAPI_AVLowLatencyMode;
                let low_lat = VARIANT::from(true);
                if let Err(e) = codec_api.SetValue(&CODECAPI_AVLowLatencyMode, &low_lat) {
                    eprintln!("[MfH264Decoder] CODECAPI_AVLowLatencyMode failed: {e:?}");
                }
            }

            let in_type = MFCreateMediaType().map_err(|e| e.to_string())?;
            in_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            in_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
                .map_err(|e| e.to_string())?;
            in_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                .map_err(|e| e.to_string())?;
            in_type
                .SetUINT32(&MF_MT_INTERLACE_MODE, 2)
                .map_err(|e| e.to_string())?;
            transform
                .SetInputType(0, &in_type, 0)
                .map_err(|e| format!("Decoder SetInputType: {e}"))?;

            let out_type = MFCreateMediaType().map_err(|e| e.to_string())?;
            out_type
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(|e| e.to_string())?;
            out_type
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
                .map_err(|e| e.to_string())?;
            out_type
                .SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))
                .map_err(|e| e.to_string())?;
            transform
                .SetOutputType(0, &out_type, 0)
                .map_err(|e| format!("Decoder SetOutputType: {e}"))?;

            let _ = transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);

            Ok(Self {
                transform: std::mem::ManuallyDrop::new(transform),
                width,
                height,
            })
        }
    }

    fn pull_outputs(&self) -> Result<Vec<Vec<u8>>, String> {
        unsafe {
            let mut frames = Vec::new();
            for _ in 0..8 {
                let stream_info = self
                    .transform
                    .GetOutputStreamInfo(0)
                    .map_err(|e| e.to_string())?;
                let cap = stream_info.cbSize.max(self.width * self.height * 3 / 2);
                let out_sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
                let out_buf = MFCreateMemoryBuffer(cap).map_err(|e| e.to_string())?;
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

                match res {
                    Ok(()) => {
                        let locked = out_sample
                            .ConvertToContiguousBuffer()
                            .map_err(|e| e.to_string())?;
                        let mut p: *mut u8 = ptr::null_mut();
                        let mut cur_len: u32 = 0;
                        locked
                            .Lock(&mut p, None, Some(&mut cur_len))
                            .map_err(|e| e.to_string())?;
                        let bytes = std::slice::from_raw_parts(p, cur_len as usize).to_vec();
                        locked.Unlock().map_err(|e| e.to_string())?;
                        if !bytes.is_empty() {
                            frames.push(bytes);
                        }
                    }
                    Err(e) if e.code().0 == MF_E_TRANSFORM_STREAM_CHANGE_HR => {
                        if let Ok(avail) = self.transform.GetOutputAvailableType(0, 0) {
                            let _ = self.transform.SetOutputType(0, &avail, 0);
                        }
                    }
                    Err(_) => break,
                }
            }
            Ok(frames)
        }
    }

    pub fn output_dimensions(&self) -> (u32, u32) {
        unsafe {
            if let Ok(mt) = self.transform.GetOutputCurrentType(0) {
                if let Ok(packed) = mt.GetUINT64(&MF_MT_FRAME_SIZE) {
                    let w = (packed >> 32) as u32;
                    let h = (packed & 0xFFFF_FFFF) as u32;
                    if w > 0 && h > 0 {
                        return (w, h);
                    }
                }
            }
        }
        (self.width, self.height)
    }

    pub fn decode_h264(&self, h264: &[u8], frame_index: u64) -> Result<Vec<Vec<u8>>, String> {
        unsafe {
            let buf = MFCreateMemoryBuffer(h264.len() as u32).map_err(|e| e.to_string())?;
            let mut ptr_data: *mut u8 = ptr::null_mut();
            buf.Lock(&mut ptr_data, None, None)
                .map_err(|e| e.to_string())?;
            ptr::copy_nonoverlapping(h264.as_ptr(), ptr_data, h264.len());
            buf.Unlock().map_err(|e| e.to_string())?;
            buf.SetCurrentLength(h264.len() as u32)
                .map_err(|e| e.to_string())?;

            let sample: IMFSample = MFCreateSample().map_err(|e| e.to_string())?;
            sample.AddBuffer(&buf).map_err(|e| e.to_string())?;
            let dur = 10_000_000i64 / 30;
            sample
                .SetSampleTime((frame_index as i64) * dur)
                .map_err(|e| e.to_string())?;
            sample.SetSampleDuration(dur).map_err(|e| e.to_string())?;

            self.transform
                .ProcessInput(0, &sample, 0)
                .map_err(|e| format!("Decoder ProcessInput: {e}"))?;
            self.pull_outputs()
        }
    }

    pub fn drain(&self) -> Result<Vec<Vec<u8>>, String> {
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
        }
        self.pull_outputs()
    }
}

impl Drop for MfH264Decoder {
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
    use crate::platform::encoder::MfH264Encoder;

    #[test]
    fn encoder_and_decoder_roundtrip_produces_nv12_frames() {
        let w = 320u32;
        let h = 240u32;
        let enc = MfH264Encoder::new(w, h, 30, 800_000).expect("Encoder init");
        let dec = MfH264Decoder::new(w, h).expect("Decoder init");

        let bgra = vec![200u8; (w * h * 4) as usize];
        let nv12 = bgra_to_nv12(&bgra, w as usize, h as usize);

        let mut encoded_packets = Vec::new();
        for i in 0..30u64 {
            if let Ok(pkts) = enc.encode_nv12(&nv12, i) {
                encoded_packets.extend(pkts);
            }
        }
        assert!(
            !encoded_packets.is_empty(),
            "Expected encoded H.264 packets"
        );

        let mut decoded_frames = Vec::new();
        for (idx, pkt) in encoded_packets.iter().enumerate() {
            if let Ok(frames) = dec.decode_h264(pkt, idx as u64) {
                decoded_frames.extend(frames);
            }
        }
        if let Ok(drained) = dec.drain() {
            decoded_frames.extend(drained);
        }
        assert!(
            !decoded_frames.is_empty(),
            "Expected decoded NV12 frames > 0"
        );
        assert!(decoded_frames[0].len() >= (w * h * 3 / 2) as usize);
    }

    #[test]
    fn mf_encoder_decoder_100_iterations_clean_shutdown() {
        for _ in 0..100 {
            let enc = MfH264Encoder::new(320, 240, 30, 800_000).expect("enc");
            let dec = MfH264Decoder::new(320, 240).expect("dec");
            drop(dec);
            drop(enc);
        }
    }
}
