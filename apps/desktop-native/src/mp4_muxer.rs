use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

/// Minimal pure-Rust MP4 (ISO BMFF) muxer for Annex-B H.264 video.
/// Collects SPS/PPS and length-prefixed AVCC samples and writes a standard playable `.mp4`.
pub struct SimpleMp4Muxer {
    width: u16,
    height: u16,
    fps: u32,
    sps: Option<Vec<u8>>,
    pps: Option<Vec<u8>>,
    samples: Vec<(Vec<u8>, bool)>, // (avcc_bytes, is_keyframe)
    audio_sample_rate: u32,
    audio_channels: u16,
    audio_pcm_be: Vec<u8>, // 16-bit big-endian PCM ('twos') for wide player support
}

impl SimpleMp4Muxer {
    pub fn new(width: u16, height: u16, fps: u32) -> Self {
        Self {
            width,
            height,
            fps: fps.max(1),
            sps: None,
            pps: None,
            samples: Vec::new(),
            audio_sample_rate: 48000,
            audio_channels: 1,
            audio_pcm_be: Vec::new(),
        }
    }

    pub fn set_audio_pcm(&mut self, sample_rate: u32, channels: u16, samples: &[i16]) {
        self.audio_sample_rate = sample_rate.max(8000);
        self.audio_channels = channels.max(1);
        self.audio_pcm_be.clear();
        self.audio_pcm_be.reserve(samples.len() * 2);
        for &s in samples {
            self.audio_pcm_be.extend_from_slice(&s.to_be_bytes());
        }
    }

    /// Push one Annex-B access unit (may contain SPS, PPS, SEI, IDR, P-slice NAL units).
    pub fn push_annexb(&mut self, data: &[u8]) {
        let mut avcc = Vec::with_capacity(data.len() + 16);
        let mut is_key = false;
        for nal in split_annexb(data) {
            if nal.is_empty() {
                continue;
            }
            let nal_type = nal[0] & 0x1f;
            match nal_type {
                7 => {
                    if self.sps.is_none() {
                        self.sps = Some(nal.to_vec());
                    }
                }
                8 => {
                    if self.pps.is_none() {
                        self.pps = Some(nal.to_vec());
                    }
                }
                5 => {
                    is_key = true;
                    avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
                1 => {
                    avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
                _ => {}
            }
        }
        if !avcc.is_empty() {
            self.samples.push((avcc, is_key));
        }
    }

    pub fn write_to_file(&self, path: &Path) -> io::Result<()> {
        let sps = self.sps.as_deref().unwrap_or(&[]);
        let pps = self.pps.as_deref().unwrap_or(&[]);
        if sps.is_empty() || pps.is_empty() || self.samples.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Missing SPS/PPS or video frames",
            ));
        }

        let mut ftyp = Vec::new();
        ftyp.extend_from_slice(b"isom");
        ftyp.extend_from_slice(&512u32.to_be_bytes());
        ftyp.extend_from_slice(b"isomiso2avc1mp41");
        let ftyp_box = make_box(b"ftyp", &ftyp);

        let mut mdat_body = Vec::new();
        let mut chunk_offsets: Vec<u32> = Vec::with_capacity(self.samples.len());
        let mut sample_sizes: Vec<u32> = Vec::with_capacity(self.samples.len());
        let mut sync_samples: Vec<u32> = Vec::new();

        // Reserve space for ftyp + mdat header (8 bytes) before samples
        let mdat_data_start = (ftyp_box.len() + 8) as u32;
        for (i, (bytes, is_key)) in self.samples.iter().enumerate() {
            chunk_offsets.push(mdat_data_start + mdat_body.len() as u32);
            sample_sizes.push(bytes.len() as u32);
            if *is_key {
                sync_samples.push((i + 1) as u32);
            }
            mdat_body.extend_from_slice(bytes);
        }
        let audio_chunk_offset = mdat_data_start + mdat_body.len() as u32;
        let has_audio = !self.audio_pcm_be.is_empty();
        if has_audio {
            mdat_body.extend_from_slice(&self.audio_pcm_be);
        }
        let mdat_box = make_box(b"mdat", &mdat_body);

        let timescale = self.fps * 1000;
        let sample_delta = 1000u32;
        let total_duration = sample_delta * self.samples.len() as u32;

        // mvhd
        let mut mvhd = Vec::new();
        mvhd.extend_from_slice(&0u32.to_be_bytes()); // version + flags
        mvhd.extend_from_slice(&0u32.to_be_bytes()); // creation time
        mvhd.extend_from_slice(&0u32.to_be_bytes()); // mod time
        mvhd.extend_from_slice(&timescale.to_be_bytes());
        mvhd.extend_from_slice(&total_duration.to_be_bytes());
        mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // rate 1.0
        mvhd.extend_from_slice(&0x0100u16.to_be_bytes()); // volume 1.0
        mvhd.extend_from_slice(&[0u8; 10]); // reserved
        mvhd.extend_from_slice(&UNITY_MATRIX);
        mvhd.extend_from_slice(&[0u8; 24]); // pre_defined
        mvhd.extend_from_slice(&2u32.to_be_bytes()); // next_track_id
        let mvhd_box = make_box(b"mvhd", &mvhd);

        // tkhd
        let mut tkhd = Vec::new();
        tkhd.extend_from_slice(&3u32.to_be_bytes()); // version 0, flags 3 (enabled + in movie)
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&1u32.to_be_bytes()); // track_id
        tkhd.extend_from_slice(&0u32.to_be_bytes());
        tkhd.extend_from_slice(&total_duration.to_be_bytes());
        tkhd.extend_from_slice(&[0u8; 8]);
        tkhd.extend_from_slice(&0u16.to_be_bytes()); // layer
        tkhd.extend_from_slice(&0u16.to_be_bytes()); // alt group
        tkhd.extend_from_slice(&0u16.to_be_bytes()); // volume
        tkhd.extend_from_slice(&0u16.to_be_bytes()); // reserved
        tkhd.extend_from_slice(&UNITY_MATRIX);
        tkhd.extend_from_slice(&((self.width as u32) << 16).to_be_bytes());
        tkhd.extend_from_slice(&((self.height as u32) << 16).to_be_bytes());
        let tkhd_box = make_box(b"tkhd", &tkhd);

        // mdhd
        let mut mdhd = Vec::new();
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&0u32.to_be_bytes());
        mdhd.extend_from_slice(&timescale.to_be_bytes());
        mdhd.extend_from_slice(&total_duration.to_be_bytes());
        mdhd.extend_from_slice(&0x55c4u16.to_be_bytes()); // 'und'
        mdhd.extend_from_slice(&0u16.to_be_bytes());
        let mdhd_box = make_box(b"mdhd", &mdhd);

        // hdlr
        let mut hdlr = Vec::new();
        hdlr.extend_from_slice(&0u32.to_be_bytes());
        hdlr.extend_from_slice(&0u32.to_be_bytes());
        hdlr.extend_from_slice(b"vide");
        hdlr.extend_from_slice(&[0u8; 12]);
        hdlr.extend_from_slice(b"VideoHandler\0");
        let hdlr_box = make_box(b"hdlr", &hdlr);

        // vmhd
        let mut vmhd = Vec::new();
        vmhd.extend_from_slice(&1u32.to_be_bytes());
        vmhd.extend_from_slice(&[0u8; 8]);
        let vmhd_box = make_box(b"vmhd", &vmhd);

        // dinf -> dref -> url
        let url_box = make_box(b"url ", &1u32.to_be_bytes());
        let mut dref = Vec::new();
        dref.extend_from_slice(&0u32.to_be_bytes());
        dref.extend_from_slice(&1u32.to_be_bytes());
        dref.extend_from_slice(&url_box);
        let dref_box = make_box(b"dref", &dref);
        let dinf_box = make_box(b"dinf", &dref_box);

        // avcC
        let mut avcc = Vec::new();
        avcc.push(1); // configurationVersion
        avcc.push(if sps.len() > 1 { sps[1] } else { 0x42 }); // AVCProfileIndication
        avcc.push(if sps.len() > 2 { sps[2] } else { 0x00 }); // profile_compatibility
        avcc.push(if sps.len() > 3 { sps[3] } else { 0x1f }); // AVCLevelIndication
        avcc.push(0xff); // lengthSizeMinusOne = 3 (4-byte lengths)
        avcc.push(0xe1); // 1 SPS
        avcc.extend_from_slice(&(sps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(sps);
        avcc.push(1); // 1 PPS
        avcc.extend_from_slice(&(pps.len() as u16).to_be_bytes());
        avcc.extend_from_slice(pps);
        let avcc_box = make_box(b"avcC", &avcc);

        // avc1
        let mut avc1 = Vec::new();
        avc1.extend_from_slice(&[0u8; 6]);
        avc1.extend_from_slice(&1u16.to_be_bytes()); // data_reference_index
        avc1.extend_from_slice(&[0u8; 16]);
        avc1.extend_from_slice(&self.width.to_be_bytes());
        avc1.extend_from_slice(&self.height.to_be_bytes());
        avc1.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // horiz res 72 dpi
        avc1.extend_from_slice(&0x0048_0000u32.to_be_bytes()); // vert res 72 dpi
        avc1.extend_from_slice(&0u32.to_be_bytes());
        avc1.extend_from_slice(&1u16.to_be_bytes()); // frame count
        avc1.extend_from_slice(&[0u8; 32]); // compressor name
        avc1.extend_from_slice(&0x0018u16.to_be_bytes()); // depth
        avc1.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined
        avc1.extend_from_slice(&avcc_box);
        let avc1_box = make_box(b"avc1", &avc1);

        // stsd
        let mut stsd = Vec::new();
        stsd.extend_from_slice(&0u32.to_be_bytes());
        stsd.extend_from_slice(&1u32.to_be_bytes());
        stsd.extend_from_slice(&avc1_box);
        let stsd_box = make_box(b"stsd", &stsd);

        // stts
        let mut stts = Vec::new();
        stts.extend_from_slice(&0u32.to_be_bytes());
        stts.extend_from_slice(&1u32.to_be_bytes());
        stts.extend_from_slice(&(self.samples.len() as u32).to_be_bytes());
        stts.extend_from_slice(&sample_delta.to_be_bytes());
        let stts_box = make_box(b"stts", &stts);

        // stsc (1 sample per chunk)
        let mut stsc = Vec::new();
        stsc.extend_from_slice(&0u32.to_be_bytes());
        stsc.extend_from_slice(&1u32.to_be_bytes());
        stsc.extend_from_slice(&1u32.to_be_bytes());
        stsc.extend_from_slice(&1u32.to_be_bytes());
        stsc.extend_from_slice(&1u32.to_be_bytes());
        let stsc_box = make_box(b"stsc", &stsc);

        // stsz
        let mut stsz = Vec::new();
        stsz.extend_from_slice(&0u32.to_be_bytes());
        stsz.extend_from_slice(&0u32.to_be_bytes());
        stsz.extend_from_slice(&(sample_sizes.len() as u32).to_be_bytes());
        for s in &sample_sizes {
            stsz.extend_from_slice(&s.to_be_bytes());
        }
        let stsz_box = make_box(b"stsz", &stsz);

        // stco
        let mut stco = Vec::new();
        stco.extend_from_slice(&0u32.to_be_bytes());
        stco.extend_from_slice(&(chunk_offsets.len() as u32).to_be_bytes());
        for o in &chunk_offsets {
            stco.extend_from_slice(&o.to_be_bytes());
        }
        let stco_box = make_box(b"stco", &stco);

        // stss (sync/keyframe indices)
        let mut stbl_body = Vec::new();
        stbl_body.extend_from_slice(&stsd_box);
        stbl_body.extend_from_slice(&stts_box);
        stbl_body.extend_from_slice(&stsc_box);
        stbl_body.extend_from_slice(&stsz_box);
        stbl_body.extend_from_slice(&stco_box);
        if !sync_samples.is_empty() {
            let mut stss = Vec::new();
            stss.extend_from_slice(&0u32.to_be_bytes());
            stss.extend_from_slice(&(sync_samples.len() as u32).to_be_bytes());
            for k in &sync_samples {
                stss.extend_from_slice(&k.to_be_bytes());
            }
            stbl_body.extend_from_slice(&make_box(b"stss", &stss));
        }
        let stbl_box = make_box(b"stbl", &stbl_body);

        let mut minf_body = Vec::new();
        minf_body.extend_from_slice(&vmhd_box);
        minf_body.extend_from_slice(&dinf_box);
        minf_body.extend_from_slice(&stbl_box);
        let minf_box = make_box(b"minf", &minf_body);

        let mut mdia_body = Vec::new();
        mdia_body.extend_from_slice(&mdhd_box);
        mdia_body.extend_from_slice(&hdlr_box);
        mdia_body.extend_from_slice(&minf_box);
        let mdia_box = make_box(b"mdia", &mdia_body);

        let mut trak_body = Vec::new();
        trak_body.extend_from_slice(&tkhd_box);
        trak_body.extend_from_slice(&mdia_box);
        let trak_box = make_box(b"trak", &trak_body);

        let mut moov_body = Vec::new();
        moov_body.extend_from_slice(&mvhd_box);
        moov_body.extend_from_slice(&trak_box);
        if has_audio {
            let num_frames = (self.audio_pcm_be.len() / (2 * self.audio_channels as usize)) as u32;
            let audio_dur = ((num_frames as u64 * timescale as u64) / self.audio_sample_rate as u64) as u32;
            let mut a_tkhd = Vec::new();
            a_tkhd.extend_from_slice(&3u32.to_be_bytes());
            a_tkhd.extend_from_slice(&0u32.to_be_bytes());
            a_tkhd.extend_from_slice(&0u32.to_be_bytes());
            a_tkhd.extend_from_slice(&2u32.to_be_bytes()); // track_id 2
            a_tkhd.extend_from_slice(&0u32.to_be_bytes());
            a_tkhd.extend_from_slice(&audio_dur.to_be_bytes());
            a_tkhd.extend_from_slice(&[0u8; 8]);
            a_tkhd.extend_from_slice(&0u16.to_be_bytes());
            a_tkhd.extend_from_slice(&0u16.to_be_bytes());
            a_tkhd.extend_from_slice(&0x0100u16.to_be_bytes());
            a_tkhd.extend_from_slice(&0u16.to_be_bytes());
            a_tkhd.extend_from_slice(&UNITY_MATRIX);
            a_tkhd.extend_from_slice(&0u32.to_be_bytes());
            a_tkhd.extend_from_slice(&0u32.to_be_bytes());
            let a_tkhd_box = make_box(b"tkhd", &a_tkhd);

            let mut a_mdhd = Vec::new();
            a_mdhd.extend_from_slice(&0u32.to_be_bytes());
            a_mdhd.extend_from_slice(&0u32.to_be_bytes());
            a_mdhd.extend_from_slice(&0u32.to_be_bytes());
            a_mdhd.extend_from_slice(&self.audio_sample_rate.to_be_bytes());
            a_mdhd.extend_from_slice(&num_frames.to_be_bytes());
            a_mdhd.extend_from_slice(&0x55c4u16.to_be_bytes());
            a_mdhd.extend_from_slice(&0u16.to_be_bytes());
            let a_mdhd_box = make_box(b"mdhd", &a_mdhd);

            let mut a_hdlr = Vec::new();
            a_hdlr.extend_from_slice(&0u32.to_be_bytes());
            a_hdlr.extend_from_slice(&0u32.to_be_bytes());
            a_hdlr.extend_from_slice(b"soun");
            a_hdlr.extend_from_slice(&[0u8; 12]);
            a_hdlr.extend_from_slice(b"SoundHandler\0");
            let a_hdlr_box = make_box(b"hdlr", &a_hdlr);

            let smhd_box = make_box(b"smhd", &[0u8; 8]);
            let mut twos = Vec::new();
            twos.extend_from_slice(&[0u8; 6]);
            twos.extend_from_slice(&1u16.to_be_bytes());
            twos.extend_from_slice(&[0u8; 8]);
            twos.extend_from_slice(&self.audio_channels.to_be_bytes());
            twos.extend_from_slice(&16u16.to_be_bytes());
            twos.extend_from_slice(&0u32.to_be_bytes());
            twos.extend_from_slice(&(self.audio_sample_rate << 16).to_be_bytes());
            let twos_box = make_box(b"twos", &twos);

            let mut a_stsd = Vec::new();
            a_stsd.extend_from_slice(&0u32.to_be_bytes());
            a_stsd.extend_from_slice(&1u32.to_be_bytes());
            a_stsd.extend_from_slice(&twos_box);
            let a_stsd_box = make_box(b"stsd", &a_stsd);

            let mut a_stts = Vec::new();
            a_stts.extend_from_slice(&0u32.to_be_bytes());
            a_stts.extend_from_slice(&1u32.to_be_bytes());
            a_stts.extend_from_slice(&num_frames.to_be_bytes());
            a_stts.extend_from_slice(&1u32.to_be_bytes());
            let a_stts_box = make_box(b"stts", &a_stts);

            let mut a_stsc = Vec::new();
            a_stsc.extend_from_slice(&0u32.to_be_bytes());
            a_stsc.extend_from_slice(&1u32.to_be_bytes());
            a_stsc.extend_from_slice(&1u32.to_be_bytes());
            a_stsc.extend_from_slice(&num_frames.to_be_bytes());
            a_stsc.extend_from_slice(&1u32.to_be_bytes());
            let a_stsc_box = make_box(b"stsc", &a_stsc);

            let mut a_stsz = Vec::new();
            a_stsz.extend_from_slice(&0u32.to_be_bytes());
            a_stsz.extend_from_slice(&(2u32 * self.audio_channels as u32).to_be_bytes());
            a_stsz.extend_from_slice(&num_frames.to_be_bytes());
            let a_stsz_box = make_box(b"stsz", &a_stsz);

            let mut a_stco = Vec::new();
            a_stco.extend_from_slice(&0u32.to_be_bytes());
            a_stco.extend_from_slice(&1u32.to_be_bytes());
            a_stco.extend_from_slice(&audio_chunk_offset.to_be_bytes());
            let a_stco_box = make_box(b"stco", &a_stco);

            let mut a_stbl = Vec::new();
            a_stbl.extend_from_slice(&a_stsd_box);
            a_stbl.extend_from_slice(&a_stts_box);
            a_stbl.extend_from_slice(&a_stsc_box);
            a_stbl.extend_from_slice(&a_stsz_box);
            a_stbl.extend_from_slice(&a_stco_box);
            let a_stbl_box = make_box(b"stbl", &a_stbl);

            let mut a_minf = Vec::new();
            a_minf.extend_from_slice(&smhd_box);
            a_minf.extend_from_slice(&dinf_box);
            a_minf.extend_from_slice(&a_stbl_box);
            let a_minf_box = make_box(b"minf", &a_minf);

            let mut a_mdia = Vec::new();
            a_mdia.extend_from_slice(&a_mdhd_box);
            a_mdia.extend_from_slice(&a_hdlr_box);
            a_mdia.extend_from_slice(&a_minf_box);
            let a_mdia_box = make_box(b"mdia", &a_mdia);

            let mut a_trak = Vec::new();
            a_trak.extend_from_slice(&a_tkhd_box);
            a_trak.extend_from_slice(&a_mdia_box);
            moov_body.extend_from_slice(&make_box(b"trak", &a_trak));
        }
        let moov_box = make_box(b"moov", &moov_body);

        let mut f = File::create(path)?;
        f.write_all(&ftyp_box)?;
        f.write_all(&mdat_box)?;
        f.write_all(&moov_box)?;
        f.flush()
    }
}

const UNITY_MATRIX: [u8; 36] = [
    0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0x40, 0, 0, 0,
];

fn make_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(8 + payload.len());
    out.extend_from_slice(&size.to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    out
}

fn split_annexb(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else if i + 4 < data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            starts.push((i, i + 4));
            i += 4;
        } else {
            i += 1;
        }
    }
    let mut nals = Vec::new();
    for idx in 0..starts.len() {
        let s = starts[idx].1;
        let e = if idx + 1 < starts.len() {
            starts[idx + 1].0
        } else {
            data.len()
        };
        if s < e {
            nals.push(&data[s..e]);
        }
    }
    nals
}
