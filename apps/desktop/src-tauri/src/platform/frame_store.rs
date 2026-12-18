use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone)]
pub struct DecodedRgbaFrame {
    pub seq: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub struct LatestFrameStore {
    generation: AtomicU64,
    latest: Mutex<Option<DecodedRgbaFrame>>,
}

impl Default for LatestFrameStore {
    fn default() -> Self {
        Self {
            generation: AtomicU64::new(1),
            latest: Mutex::new(None),
        }
    }
}

impl LatestFrameStore {
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    pub fn store_frame(&self, frame: DecodedRgbaFrame) {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = Some(frame);
        }
    }

    pub fn store_frame_for_generation(&self, gen: u64, frame: DecodedRgbaFrame) -> bool {
        if self.generation.load(Ordering::Acquire) != gen {
            return false;
        }
        if let Ok(mut guard) = self.latest.lock() {
            if self.generation.load(Ordering::Acquire) != gen {
                return false;
            }
            *guard = Some(frame);
            return true;
        }
        false
    }

    pub fn clear(&self) {
        self.generation.fetch_add(1, Ordering::Release);
        if let Ok(mut guard) = self.latest.lock() {
            *guard = None;
        }
    }

    pub fn take_if_newer(&self, last_seq: u64) -> Option<Vec<u8>> {
        let guard = self.latest.lock().ok()?;
        let frame = guard.as_ref()?;
        if frame.seq <= last_seq {
            return None;
        }
        let mut out = Vec::with_capacity(16 + frame.rgba.len());
        out.extend_from_slice(&frame.seq.to_le_bytes());
        out.extend_from_slice(&frame.width.to_le_bytes());
        out.extend_from_slice(&frame.height.to_le_bytes());
        out.extend_from_slice(&frame.rgba);
        Some(out)
    }
}

pub fn nv12_to_rgba(nv12: &[u8], width: usize, height: usize) -> Vec<u8> {
    nv12_to_rgba_cropped(nv12, width, height, width, height)
}

pub fn nv12_to_rgba_cropped(
    nv12: &[u8],
    coded_w: usize,
    coded_h: usize,
    vis_w: usize,
    vis_h: usize,
) -> Vec<u8> {
    let y_size = coded_w * coded_h;
    let mut rgba = vec![255u8; vis_w * vis_h * 4];
    if nv12.len() < y_size + (coded_w / 2) * (coded_h / 2) * 2 {
        return rgba;
    }
    let (y_plane, uv_plane) = nv12.split_at(y_size);

    for row in 0..vis_h {
        for col in 0..vis_w {
            let y = y_plane[row * coded_w + col] as i32 - 16;
            let uv_idx = (row / 2) * coded_w + (col & !1);
            let u = uv_plane.get(uv_idx).copied().unwrap_or(128) as i32 - 128;
            let v = uv_plane.get(uv_idx + 1).copied().unwrap_or(128) as i32 - 128;

            let c = 298 * y;
            let r = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            let g = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            let b = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;

            let out_idx = (row * vis_w + col) * 4;
            rgba[out_idx] = r;
            rgba[out_idx + 1] = g;
            rgba[out_idx + 2] = b;
            rgba[out_idx + 3] = 255;
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::capture::bgra_to_nv12;

    #[test]
    fn nv12_to_rgba_roundtrip_and_latest_frame_store() {
        let w = 4;
        let h = 4;
        let bgra = vec![255u8; w * h * 4];
        let nv12 = bgra_to_nv12(&bgra, w, h);
        let rgba = nv12_to_rgba(&nv12, w, h);
        assert_eq!(rgba.len(), w * h * 4);
        assert!(rgba[0] > 240 && rgba[1] > 240 && rgba[2] > 240);

        let store = LatestFrameStore::default();
        store.store_frame(DecodedRgbaFrame {
            seq: 1,
            width: w as u32,
            height: h as u32,
            rgba,
        });
        let bin = store.take_if_newer(0).expect("Should return seq 1");
        assert_eq!(bin.len(), 16 + w * h * 4);
        assert!(store.take_if_newer(1).is_none());

        let gen1 = store.current_generation();
        store.clear();
        assert!(!store.store_frame_for_generation(
            gen1,
            DecodedRgbaFrame {
                seq: 2,
                width: w as u32,
                height: h as u32,
                rgba: vec![0u8; w * h * 4],
            }
        ));
        assert!(store.take_if_newer(0).is_none());
    }

    #[test]
    fn concurrent_clear_prevents_stale_worker_writes() {
        use std::sync::Arc;
        use std::thread;

        let store = Arc::new(LatestFrameStore::default());
        let gen1 = store.current_generation();
        store.clear();

        let mut handles = Vec::new();
        for seq in 1..=8u64 {
            let s = Arc::clone(&store);
            handles.push(thread::spawn(move || {
                s.store_frame_for_generation(
                    gen1,
                    DecodedRgbaFrame {
                        seq,
                        width: 4,
                        height: 4,
                        rgba: vec![255u8; 64],
                    },
                )
            }));
        }
        for h in handles {
            assert!(!h.join().unwrap());
        }
        assert!(store.take_if_newer(0).is_none());
    }

    #[test]
    fn nv12_to_rgba_cropped_removes_1088_padding() {
        let coded_w = 1920usize;
        let coded_h = 1088usize;
        let vis_w = 1920usize;
        let vis_h = 1080usize;
        let mut nv12 = vec![128u8; coded_w * coded_h * 3 / 2];
        // Set Y=235 (white) in visible region, Y=16 in padding rows
        for r in 0..vis_h {
            for c in 0..vis_w {
                nv12[r * coded_w + c] = 235;
            }
        }
        let rgba = nv12_to_rgba_cropped(&nv12, coded_w, coded_h, vis_w, vis_h);
        assert_eq!(rgba.len(), vis_w * vis_h * 4);
        assert_eq!(rgba[3], 255);
    }
}
