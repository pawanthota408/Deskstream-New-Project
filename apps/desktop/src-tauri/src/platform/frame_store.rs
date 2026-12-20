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

pub fn nv12_to_rgba_cropped_max_width(
    nv12: &[u8],
    coded_w: usize,
    coded_h: usize,
    vis_w: usize,
    vis_h: usize,
    max_w: usize,
) -> (Vec<u8>, u32, u32) {
    if vis_w <= max_w || max_w == 0 || vis_w == 0 || vis_h == 0 {
        return (
            nv12_to_rgba_cropped(nv12, coded_w, coded_h, vis_w, vis_h),
            vis_w as u32,
            vis_h as u32,
        );
    }
    let out_w = (max_w & !1).max(2);
    let out_h = (((vis_h as u64 * out_w as u64) / vis_w as u64) as usize & !1).max(2);
    let y_size = coded_w * coded_h;
    let out_len = out_w * out_h * 4;
    if nv12.len() < y_size + (coded_w / 2) * (coded_h / 2) * 2 {
        return (vec![255u8; out_len], out_w as u32, out_h as u32);
    }
    let mut rgba = vec![0u8; out_len];
    let (y_plane, uv_plane) = nv12.split_at(y_size);
    let x_map: Vec<usize> = (0..out_w).map(|ox| (ox * vis_w) / out_w).collect();
    for oy in 0..out_h {
        let sy = (oy * vis_h) / out_h;
        let y_row = &y_plane[sy * coded_w..sy * coded_w + vis_w];
        let uv_row = &uv_plane[(sy / 2) * coded_w..];
        let out_row = &mut rgba[oy * out_w * 4..(oy + 1) * out_w * 4];
        for (ox, &sx) in x_map.iter().enumerate() {
            let y = y_row[sx] as i32 - 16;
            let uv_idx = sx & !1;
            let u = uv_row[uv_idx] as i32 - 128;
            let v = uv_row[uv_idx + 1] as i32 - 128;
            let c = 298 * y;
            let o = ox * 4;
            out_row[o] = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            out_row[o + 1] = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            out_row[o + 2] = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;
            out_row[o + 3] = 255;
        }
    }
    (rgba, out_w as u32, out_h as u32)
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
    let out_len = vis_w * vis_h * 4;
    if nv12.len() < y_size + (coded_w / 2) * (coded_h / 2) * 2 {
        return vec![255u8; out_len];
    }
    let mut rgba = vec![0u8; out_len];
    let (y_plane, uv_plane) = nv12.split_at(y_size);
    let out_stride = vis_w * 4;

    // Process 2x2 blocks so each UV pair is loaded and converted once per 4 pixels.
    let pair_rows = vis_h / 2;
    let pair_cols = vis_w / 2;
    for ry in 0..pair_rows {
        let row0 = ry * 2;
        let row1 = row0 + 1;
        let y_row0 = &y_plane[row0 * coded_w..row0 * coded_w + vis_w];
        let y_row1 = &y_plane[row1 * coded_w..row1 * coded_w + vis_w];
        let uv_row = &uv_plane[ry * coded_w..ry * coded_w + pair_cols * 2];
        let (out_top, out_rest) = rgba[row0 * out_stride..].split_at_mut(out_stride);
        let out_bot = &mut out_rest[..out_stride];

        for cx in 0..pair_cols {
            let u = uv_row[cx * 2] as i32 - 128;
            let v = uv_row[cx * 2 + 1] as i32 - 128;
            let rv = 409 * v + 128;
            let guv = -100 * u - 208 * v + 128;
            let bu = 516 * u + 128;

            let x0 = cx * 2;
            let x1 = x0 + 1;
            let o0 = x0 * 4;
            let o1 = x1 * 4;

            let c00 = 298 * (y_row0[x0] as i32 - 16);
            out_top[o0] = ((c00 + rv) >> 8).clamp(0, 255) as u8;
            out_top[o0 + 1] = ((c00 + guv) >> 8).clamp(0, 255) as u8;
            out_top[o0 + 2] = ((c00 + bu) >> 8).clamp(0, 255) as u8;
            out_top[o0 + 3] = 255;

            let c01 = 298 * (y_row0[x1] as i32 - 16);
            out_top[o1] = ((c01 + rv) >> 8).clamp(0, 255) as u8;
            out_top[o1 + 1] = ((c01 + guv) >> 8).clamp(0, 255) as u8;
            out_top[o1 + 2] = ((c01 + bu) >> 8).clamp(0, 255) as u8;
            out_top[o1 + 3] = 255;

            let c10 = 298 * (y_row1[x0] as i32 - 16);
            out_bot[o0] = ((c10 + rv) >> 8).clamp(0, 255) as u8;
            out_bot[o0 + 1] = ((c10 + guv) >> 8).clamp(0, 255) as u8;
            out_bot[o0 + 2] = ((c10 + bu) >> 8).clamp(0, 255) as u8;
            out_bot[o0 + 3] = 255;

            let c11 = 298 * (y_row1[x1] as i32 - 16);
            out_bot[o1] = ((c11 + rv) >> 8).clamp(0, 255) as u8;
            out_bot[o1 + 1] = ((c11 + guv) >> 8).clamp(0, 255) as u8;
            out_bot[o1 + 2] = ((c11 + bu) >> 8).clamp(0, 255) as u8;
            out_bot[o1 + 3] = 255;
        }
        // Handle odd trailing column if vis_w is odd.
        if vis_w & 1 != 0 {
            let col = vis_w - 1;
            let uv_idx = ry * coded_w + (col & !1);
            let u = uv_plane.get(uv_idx).copied().unwrap_or(128) as i32 - 128;
            let v = uv_plane.get(uv_idx + 1).copied().unwrap_or(128) as i32 - 128;
            let rv = 409 * v + 128;
            let guv = -100 * u - 208 * v + 128;
            let bu = 516 * u + 128;
            let o = col * 4;
            let c0 = 298 * (y_row0[col] as i32 - 16);
            out_top[o] = ((c0 + rv) >> 8).clamp(0, 255) as u8;
            out_top[o + 1] = ((c0 + guv) >> 8).clamp(0, 255) as u8;
            out_top[o + 2] = ((c0 + bu) >> 8).clamp(0, 255) as u8;
            out_top[o + 3] = 255;
            let c1 = 298 * (y_row1[col] as i32 - 16);
            out_bot[o] = ((c1 + rv) >> 8).clamp(0, 255) as u8;
            out_bot[o + 1] = ((c1 + guv) >> 8).clamp(0, 255) as u8;
            out_bot[o + 2] = ((c1 + bu) >> 8).clamp(0, 255) as u8;
            out_bot[o + 3] = 255;
        }
    }
    // Handle odd trailing row if vis_h is odd.
    if vis_h & 1 != 0 {
        let row = vis_h - 1;
        for col in 0..vis_w {
            let y = y_plane[row * coded_w + col] as i32 - 16;
            let uv_idx = (row / 2) * coded_w + (col & !1);
            let u = uv_plane.get(uv_idx).copied().unwrap_or(128) as i32 - 128;
            let v = uv_plane.get(uv_idx + 1).copied().unwrap_or(128) as i32 - 128;
            let c = 298 * y;
            let out_idx = (row * vis_w + col) * 4;
            rgba[out_idx] = ((c + 409 * v + 128) >> 8).clamp(0, 255) as u8;
            rgba[out_idx + 1] = ((c - 100 * u - 208 * v + 128) >> 8).clamp(0, 255) as u8;
            rgba[out_idx + 2] = ((c + 516 * u + 128) >> 8).clamp(0, 255) as u8;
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
