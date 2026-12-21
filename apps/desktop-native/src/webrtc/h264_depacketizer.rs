use webrtc::rtp::codecs::h264::H264Packet;
use webrtc::rtp::packetizer::Depacketizer;

pub const MAX_ACCESS_UNIT_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub struct H264AccessUnitAssembler {
    depacketizer: H264Packet,
    current_au: Vec<u8>,
    current_timestamp: Option<u32>,
}

impl H264AccessUnitAssembler {
    pub fn push_rtp_payload(
        &mut self,
        payload: &[u8],
        rtp_timestamp: u32,
        marker: bool,
    ) -> Result<Option<Vec<u8>>, String> {
        if payload.is_empty() {
            return Err("Empty RTP payload".to_string());
        }
        let nal = self
            .depacketizer
            .depacketize(&bytes::Bytes::copy_from_slice(payload))
            .map_err(|e| format!("H264 depacketize error: {e}"))?;

        if let Some(ts) = self.current_timestamp {
            if ts != rtp_timestamp && !self.current_au.is_empty() {
                self.current_au.clear();
            }
        }
        self.current_timestamp = Some(rtp_timestamp);

        if self.current_au.len() + nal.len() + 4 > MAX_ACCESS_UNIT_BYTES {
            self.current_au.clear();
            return Err("Access unit exceeded MAX_ACCESS_UNIT_BYTES".to_string());
        }
        if !nal.starts_with(&[0, 0, 0, 1]) && !nal.starts_with(&[0, 0, 1]) {
            self.current_au.extend_from_slice(&[0, 0, 0, 1]);
        }
        self.current_au.extend_from_slice(&nal);

        if marker && !self.current_au.is_empty() {
            let au = std::mem::take(&mut self.current_au);
            self.current_timestamp = None;
            return Ok(Some(au));
        }
        Ok(None)
    }

    pub fn reset(&mut self) {
        self.current_au.clear();
        self.current_timestamp = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_payload_and_assembles_single_nal_with_marker() {
        let mut asm = H264AccessUnitAssembler::default();
        assert!(asm.push_rtp_payload(&[], 1000, true).is_err());

        // Single NAL unit (SPS: 0x67 ...)
        let nal = vec![0x67, 0x42, 0x00, 0x1E];
        let au = asm
            .push_rtp_payload(&nal, 9000, true)
            .expect("valid single NAL")
            .expect("marker=true should emit AU");
        assert!(!au.is_empty());
    }
}
