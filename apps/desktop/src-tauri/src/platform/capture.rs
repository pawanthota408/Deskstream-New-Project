use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{BOOL, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
};

pub const FRAME_QUEUE_CAPACITY: usize = 4;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub device_name: String,
    pub width: i32,
    pub height: i32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QualityProfile {
    pub id: String,
    pub label: String,
    pub target_width: u32,
    pub target_height: u32,
    pub target_fps: u32,
    pub target_bitrate_kbps: u32,
}

pub fn default_quality_profiles() -> Vec<QualityProfile> {
    vec![
        QualityProfile {
            id: "speed".to_string(),
            label: "Speed (720p @ 30 FPS)".to_string(),
            target_width: 1280,
            target_height: 720,
            target_fps: 30,
            target_bitrate_kbps: 2000,
        },
        QualityProfile {
            id: "balanced".to_string(),
            label: "Balanced (1080p @ 30 FPS)".to_string(),
            target_width: 1920,
            target_height: 1080,
            target_fps: 30,
            target_bitrate_kbps: 4000,
        },
        QualityProfile {
            id: "high".to_string(),
            label: "High (Native @ 60 FPS)".to_string(),
            target_width: 0,
            target_height: 0,
            target_fps: 60,
            target_bitrate_kbps: 6000,
        },
        QualityProfile {
            id: "auto".to_string(),
            label: "Automatic (Adaptive)".to_string(),
            target_width: 1280,
            target_height: 720,
            target_fps: 30,
            target_bitrate_kbps: 2000,
        },
    ]
}

pub fn profile_for_mode(mode: &str) -> Option<QualityProfile> {
    default_quality_profiles()
        .into_iter()
        .find(|p| p.id == mode)
}

#[derive(Debug, Clone)]
pub struct AdaptiveQualityController {
    pub current_bitrate_kbps: u32,
    pub current_fps: u32,
    pub min_bitrate_kbps: u32,
    pub max_bitrate_kbps: u32,
    pub last_switch_ms: u64,
    pub cooldown_ms: u64,
}

impl AdaptiveQualityController {
    pub fn new(initial_bitrate_kbps: u32, initial_fps: u32) -> Self {
        Self {
            current_bitrate_kbps: initial_bitrate_kbps,
            current_fps: initial_fps,
            min_bitrate_kbps: 800,
            max_bitrate_kbps: 6000,
            last_switch_ms: 0,
            cooldown_ms: 3000,
        }
    }

    pub fn evaluate(
        &mut self,
        now_ms: u64,
        rtt_ms: f64,
        loss_pct: f64,
        queue_depth: usize,
    ) -> bool {
        if now_ms.saturating_sub(self.last_switch_ms) < self.cooldown_ms {
            return false;
        }
        let congested = rtt_ms > 150.0 || loss_pct > 2.0 || queue_depth >= 4;
        if congested && self.current_bitrate_kbps > self.min_bitrate_kbps {
            self.current_bitrate_kbps =
                (self.current_bitrate_kbps * 3 / 4).max(self.min_bitrate_kbps);
            if self.current_bitrate_kbps <= 1200 {
                self.current_fps = 20;
            }
            self.last_switch_ms = now_ms;
            return true;
        }
        let healthy = rtt_ms < 60.0 && loss_pct < 0.5 && queue_depth <= 1;
        if healthy && self.current_bitrate_kbps < self.max_bitrate_kbps {
            self.current_bitrate_kbps =
                (self.current_bitrate_kbps + 500).min(self.max_bitrate_kbps);
            if self.current_bitrate_kbps >= 2000 {
                self.current_fps = 30;
            }
            self.last_switch_ms = now_ms;
            return true;
        }
        false
    }
}

unsafe extern "system" fn monitor_enum_proc(
    hmonitor: HMONITOR,
    _hdc: HDC,
    _lprect: *mut RECT,
    lparam: LPARAM,
) -> BOOL {
    let monitors = &mut *(lparam.0 as *mut Vec<MonitorInfo>);
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
    if GetMonitorInfoW(hmonitor, &mut info as *mut MONITORINFOEXW as *mut _).as_bool() {
        let rc = info.monitorInfo.rcMonitor;
        let name_len = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let device_name = String::from_utf16_lossy(&info.szDevice[..name_len]);
        monitors.push(MonitorInfo {
            index: monitors.len(),
            device_name,
            width: rc.right - rc.left,
            height: rc.bottom - rc.top,
            is_primary: (info.monitorInfo.dwFlags & 1) != 0,
        });
    }
    BOOL(1)
}

pub fn enumerate_monitors() -> Vec<MonitorInfo> {
    let mut monitors: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(monitor_enum_proc),
            LPARAM(&mut monitors as *mut Vec<MonitorInfo> as isize),
        );
    }
    monitors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enumerates_at_least_one_windows_monitor() {
        let monitors = enumerate_monitors();
        assert!(
            !monitors.is_empty(),
            "Expected at least one Windows display monitor"
        );
        assert!(monitors[0].width > 0 && monitors[0].height > 0);
    }
}

use std::collections::VecDeque;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits,
    ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
};

#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub width: i32,
    pub height: i32,
    pub timestamp_ms: u128,
    pub bgra: Vec<u8>,
}

pub struct BoundedFrameQueue {
    capacity: usize,
    queue: VecDeque<CapturedFrame>,
    pub dropped_frames: u64,
}

impl BoundedFrameQueue {
    pub fn new(capacity: usize) -> Self {
        Self {
            capacity: capacity.max(1),
            queue: VecDeque::with_capacity(capacity.max(1)),
            dropped_frames: 0,
        }
    }

    pub fn push(&mut self, frame: CapturedFrame) {
        if self.queue.len() >= self.capacity {
            self.queue.pop_front();
            self.dropped_frames += 1;
        }
        self.queue.push_back(frame);
    }

    pub fn pop(&mut self) -> Option<CapturedFrame> {
        self.queue.pop_front()
    }

    pub fn pop_latest(&mut self) -> Option<CapturedFrame> {
        let latest = self.queue.pop_back()?;
        if !self.queue.is_empty() {
            self.dropped_frames += self.queue.len() as u64;
            self.queue.clear();
        }
        Some(latest)
    }

    pub fn len(&self) -> usize {
        self.queue.len()
    }

    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
}

pub struct DxgiCaptureSession {
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    duplication: windows::Win32::Graphics::Dxgi::IDXGIOutputDuplication,
    staging: Option<windows::Win32::Graphics::Direct3D11::ID3D11Texture2D>,
    width: u32,
    height: u32,
    bgra_buf: Vec<u8>,
}

impl DxgiCaptureSession {
    pub fn new() -> Result<Self, String> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
        use windows::Win32::Graphics::Direct3D11::{
            D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            D3D11_SDK_VERSION,
        };
        use windows::Win32::Graphics::Dxgi::{IDXGIDevice, IDXGIOutput1};

        unsafe {
            let mut device: Option<ID3D11Device> = None;
            let mut context: Option<ID3D11DeviceContext> = None;
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                None,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;

            let device = device.ok_or_else(|| "D3D11CreateDevice returned None".to_string())?;
            let context = context.ok_or_else(|| "D3D11CreateDevice context None".to_string())?;

            let dxgi_device: IDXGIDevice = device
                .cast()
                .map_err(|e| format!("IDXGIDevice cast failed: {e}"))?;
            let adapter = dxgi_device
                .GetAdapter()
                .map_err(|e| format!("GetAdapter failed: {e}"))?;
            let output = adapter
                .EnumOutputs(0)
                .map_err(|e| format!("EnumOutputs(0) failed: {e}"))?;
            let output1: IDXGIOutput1 = output
                .cast()
                .map_err(|e| format!("IDXGIOutput1 cast failed: {e}"))?;
            let duplication = output1
                .DuplicateOutput(&device)
                .map_err(|e| format!("DuplicateOutput failed: {e}"))?;

            Ok(Self {
                device,
                context,
                duplication,
                staging: None,
                width: 0,
                height: 0,
                bgra_buf: Vec::new(),
            })
        }
    }

    pub fn capture_into(&mut self, timeout_ms: u32) -> Result<Option<CapturedFrame>, String> {
        use windows::core::Interface;
        use windows::Win32::Graphics::Direct3D11::{
            ID3D11Texture2D, D3D11_CPU_ACCESS_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
            D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        };
        use windows::Win32::Graphics::Dxgi::{
            DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
        };

        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            let hr = self
                .duplication
                .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource);
            if let Err(e) = hr {
                if e.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    return Ok(None);
                }
                if e.code() == DXGI_ERROR_ACCESS_LOST {
                    return Err("DXGI_ERROR_ACCESS_LOST".to_string());
                }
                return Err(format!("AcquireNextFrame failed: {e}"));
            }

            let res = match resource {
                Some(r) => r,
                None => {
                    let _ = self.duplication.ReleaseFrame();
                    return Ok(None);
                }
            };

            let tex_result: Result<Option<CapturedFrame>, String> = (|| {
                let tex: ID3D11Texture2D = res
                    .cast()
                    .map_err(|e| format!("ID3D11Texture2D cast failed: {e}"))?;
                let mut desc = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut desc);

                if self.staging.is_none() || self.width != desc.Width || self.height != desc.Height
                {
                    let mut staging_desc = desc;
                    staging_desc.Usage = D3D11_USAGE_STAGING;
                    staging_desc.BindFlags = 0;
                    staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    staging_desc.MiscFlags = 0;
                    let mut staging_tex: Option<ID3D11Texture2D> = None;
                    self.device
                        .CreateTexture2D(&staging_desc, None, Some(&mut staging_tex))
                        .map_err(|e| format!("CreateTexture2D staging failed: {e}"))?;
                    self.staging = staging_tex;
                    self.width = desc.Width;
                    self.height = desc.Height;
                }

                let staging = self
                    .staging
                    .as_ref()
                    .ok_or_else(|| "Staging texture missing".to_string())?;
                self.context.CopyResource(staging, &tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|e| format!("Map staging texture failed: {e}"))?;

                let w = desc.Width as usize;
                let h = desc.Height as usize;
                let row_bytes = w * 4;
                let needed = row_bytes * h;
                if self.bgra_buf.len() != needed {
                    self.bgra_buf.resize(needed, 0);
                }

                let src_pitch = mapped.RowPitch as usize;
                let src_ptr = mapped.pData as *const u8;
                for y in 0..h {
                    let src_row = std::slice::from_raw_parts(src_ptr.add(y * src_pitch), row_bytes);
                    let dst_row = &mut self.bgra_buf[y * row_bytes..(y + 1) * row_bytes];
                    dst_row.copy_from_slice(src_row);
                }
                self.context.Unmap(staging, 0);

                let timestamp_ms = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);

                Ok(Some(CapturedFrame {
                    width: desc.Width as i32,
                    height: desc.Height as i32,
                    timestamp_ms,
                    bgra: self.bgra_buf.clone(),
                }))
            })();

            let _ = self.duplication.ReleaseFrame();
            tex_result
        }
    }
}

pub struct GdiCaptureSession {
    width: i32,
    height: i32,
    bgra_buf: Vec<u8>,
}

impl GdiCaptureSession {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            bgra_buf: Vec::new(),
        }
    }

    pub fn capture_into(&mut self) -> Result<CapturedFrame, String> {
        let frame = capture_primary_frame_bgra_with_buf(&mut self.bgra_buf)?;
        self.width = frame.width as i32;
        self.height = frame.height as i32;
        Ok(frame)
    }
}

pub fn capture_primary_frame_bgra() -> Result<CapturedFrame, String> {
    let mut buf = Vec::new();
    capture_primary_frame_bgra_with_buf(&mut buf)
}

pub fn capture_primary_frame_bgra_with_buf(
    bgra_buf: &mut Vec<u8>,
) -> Result<CapturedFrame, String> {
    let monitors = enumerate_monitors();
    let primary = monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| monitors.first())
        .ok_or_else(|| "No display monitor found".to_string())?;

    let width = primary.width;
    let height = primary.height;
    if width <= 0 || height <= 0 {
        return Err("Invalid monitor dimensions".to_string());
    }

    unsafe {
        let hdc_screen = GetDC(None);
        if hdc_screen.is_invalid() {
            return Err("GetDC failed".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        if hdc_mem.is_invalid() {
            ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleDC failed".to_string());
        }
        let hbitmap = CreateCompatibleBitmap(hdc_screen, width, height);
        if hbitmap.is_invalid() {
            let _ = DeleteDC(hdc_mem);
            ReleaseDC(None, hdc_screen);
            return Err("CreateCompatibleBitmap failed".to_string());
        }
        let old = SelectObject(hdc_mem, hbitmap);
        let blt_ok = BitBlt(hdc_mem, 0, 0, width, height, hdc_screen, 0, 0, SRCCOPY);
        if blt_ok.is_ok() {
            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width,
                    biHeight: -height, // top-down
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let byte_len = (width as usize) * (height as usize) * 4;
            if bgra_buf.len() != byte_len {
                bgra_buf.resize(byte_len, 0);
            }
            let lines = GetDIBits(
                hdc_mem,
                hbitmap,
                0,
                height as u32,
                Some(bgra_buf.as_mut_ptr() as *mut _),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if lines == 0 {
                SelectObject(hdc_mem, old);
                let _ = DeleteObject(hbitmap);
                let _ = DeleteDC(hdc_mem);
                ReleaseDC(None, hdc_screen);
                return Err("GetDIBits returned 0 scanlines".to_string());
            }
        }
        SelectObject(hdc_mem, old);
        let _ = DeleteObject(hbitmap);
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(None, hdc_screen);
        blt_ok.map_err(|e| format!("BitBlt failed: {e}"))?;

        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);

        Ok(CapturedFrame {
            width,
            height,
            timestamp_ms,
            bgra: bgra_buf.clone(),
        })
    }
}

#[cfg(test)]
mod capture_tests {
    use super::*;

    #[test]
    fn captures_real_desktop_frame_and_enforces_bounded_queue() {
        let frame = capture_primary_frame_bgra().expect("Real desktop capture should succeed");
        assert_eq!(
            frame.bgra.len(),
            (frame.width as usize) * (frame.height as usize) * 4
        );
        assert!(frame.timestamp_ms > 0);

        let mut q = BoundedFrameQueue::new(FRAME_QUEUE_CAPACITY);
        for _ in 0..6 {
            q.push(frame.clone());
        }
        assert_eq!(q.len(), FRAME_QUEUE_CAPACITY);
        assert_eq!(q.dropped_frames, 2);
    }
}

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub fn bgra_to_nv12(bgra: &[u8], width: usize, height: usize) -> Vec<u8> {
    let y_size = width * height;
    let uv_size = (width / 2) * (height / 2) * 2;
    let mut nv12 = vec![0u8; y_size + uv_size];
    bgra_to_nv12_into(bgra, width, height, &mut nv12);
    nv12
}

pub fn bgra_to_nv12_into(bgra: &[u8], width: usize, height: usize, nv12: &mut Vec<u8>) {
    let y_size = width * height;
    let uv_size = (width / 2) * (height / 2) * 2;
    let required = y_size + uv_size;
    if nv12.len() != required {
        nv12.resize(required, 0);
    }
    let (y_plane, uv_plane) = nv12.split_at_mut(y_size);
    let pair_rows = height / 2;
    let pair_cols = width / 2;
    let src_stride = width * 4;

    // Fast branchless 2x2 block-paired loop (eliminates per-pixel modulo and bounds checks).
    for ry in 0..pair_rows {
        let row0 = ry * 2;
        let row1 = row0 + 1;
        let s0 = &bgra[row0 * src_stride..(row0 + 1) * src_stride];
        let s1 = &bgra[row1 * src_stride..(row1 + 1) * src_stride];
        let y0 = &mut y_plane[row0 * width..(row0 + 1) * width];
        let y1 = &mut y_plane[row1 * width..(row1 + 1) * width];
        let uv = &mut uv_plane[ry * pair_cols * 2..(ry + 1) * pair_cols * 2];

        for cx in 0..pair_cols {
            let x0 = cx * 2;
            let x1 = x0 + 1;
            let i0 = x0 * 4;
            let i1 = x1 * 4;

            let b00 = s0[i0] as i32;
            let g00 = s0[i0 + 1] as i32;
            let r00 = s0[i0 + 2] as i32;
            y0[x0] = (((66 * r00 + 129 * g00 + 25 * b00 + 128) >> 8) + 16).clamp(0, 255) as u8;

            let b01 = s0[i1] as i32;
            let g01 = s0[i1 + 1] as i32;
            let r01 = s0[i1 + 2] as i32;
            y0[x1] = (((66 * r01 + 129 * g01 + 25 * b01 + 128) >> 8) + 16).clamp(0, 255) as u8;

            let b10 = s1[i0] as i32;
            let g10 = s1[i0 + 1] as i32;
            let r10 = s1[i0 + 2] as i32;
            y1[x0] = (((66 * r10 + 129 * g10 + 25 * b10 + 128) >> 8) + 16).clamp(0, 255) as u8;

            let b11 = s1[i1] as i32;
            let g11 = s1[i1 + 1] as i32;
            let r11 = s1[i1 + 2] as i32;
            y1[x1] = (((66 * r11 + 129 * g11 + 25 * b11 + 128) >> 8) + 16).clamp(0, 255) as u8;

            let u = ((-38 * r00 - 74 * g00 + 112 * b00 + 128) >> 8) + 128;
            let v = ((112 * r00 - 94 * g00 - 18 * b00 + 128) >> 8) + 128;
            let ui = cx * 2;
            uv[ui] = u.clamp(0, 255) as u8;
            uv[ui + 1] = v.clamp(0, 255) as u8;
        }
    }
}

pub struct ContinuousCaptureWorker {
    running: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    queue: Arc<Mutex<BoundedFrameQueue>>,
    handle: Option<JoinHandle<()>>,
}

impl ContinuousCaptureWorker {
    pub fn start(target_fps: u32) -> Self {
        let running = Arc::new(AtomicBool::new(true));
        let paused = Arc::new(AtomicBool::new(false));
        let queue = Arc::new(Mutex::new(BoundedFrameQueue::new(FRAME_QUEUE_CAPACITY)));

        let r = Arc::clone(&running);
        let p = Arc::clone(&paused);
        let q = Arc::clone(&queue);
        let interval = Duration::from_millis((1000 / target_fps.max(1)) as u64);

        let handle = thread::spawn(move || {
            let mut dxgi = match DxgiCaptureSession::new() {
                Ok(s) => {
                    tracing::info!("Capture backend active: DXGI Desktop Duplication");
                    crate::core::video_diag::vd()
                        .capture_backend
                        .store(1, Ordering::Relaxed);
                    Some(s)
                }
                Err(err) => {
                    tracing::warn!(
                        "DXGI Desktop Duplication unavailable ({err}); falling back to GDI"
                    );
                    crate::core::video_diag::vd()
                        .capture_backend
                        .store(2, Ordering::Relaxed);
                    None
                }
            };
            let mut gdi = GdiCaptureSession::new();
            while r.load(Ordering::Relaxed) {
                if !p.load(Ordering::Relaxed) {
                    let vdg = crate::core::video_diag::vd();
                    let cap_t = std::time::Instant::now();
                    let captured = if let Some(ref mut d) = dxgi {
                        match d.capture_into(interval.as_millis().max(1) as u32) {
                            Ok(Some(frame)) => Some(frame),
                            Ok(None) => {
                                vdg.cap_timeouts.fetch_add(1, Ordering::Relaxed);
                                None
                            }
                            Err(err) => {
                                tracing::warn!("DXGI capture error ({err}); falling back to GDI");
                                vdg.cap_dxgi_fallbacks.fetch_add(1, Ordering::Relaxed);
                                vdg.capture_backend.store(2, Ordering::Relaxed);
                                dxgi = None;
                                gdi.capture_into().ok()
                            }
                        }
                    } else {
                        gdi.capture_into().ok()
                    };
                    if let Some(frame) = captured {
                        vdg.cap_frames.fetch_add(1, Ordering::Relaxed);
                        crate::core::video_diag::add_us(&vdg.cap_us, cap_t);
                        if let Ok(mut guard) = q.lock() {
                            guard.push(frame);
                        }
                    }
                }
                if dxgi.is_none() {
                    thread::sleep(interval);
                }
            }
        });

        Self {
            running,
            paused,
            queue,
            handle: Some(handle),
        }
    }

    pub fn set_paused(&self, pause: bool) {
        self.paused.store(pause, Ordering::Relaxed);
    }

    pub fn pop_frame(&self) -> Option<CapturedFrame> {
        self.queue.lock().ok().and_then(|mut q| q.pop_latest())
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
mod nv12_tests {
    use super::*;

    #[test]
    fn bgra_to_nv12_produces_expected_luma_and_chroma_size() {
        let width = 4;
        let height = 4;
        // Solid white BGRA (255, 255, 255, 255)
        let bgra = vec![255u8; width * height * 4];
        let nv12 = bgra_to_nv12(&bgra, width, height);
        assert_eq!(nv12.len(), width * height * 3 / 2);
        assert_eq!(nv12[0], 235); // studio white Y
    }

    #[test]
    fn adaptive_quality_controller_respects_cooldown_and_congestion() {
        let mut ctrl = AdaptiveQualityController::new(2000, 30);
        assert!(ctrl.evaluate(4000, 200.0, 3.0, 5));
        let reduced = ctrl.current_bitrate_kbps;
        assert!(reduced < 2000);
        // Cooldown blocks immediate oscillation
        assert!(!ctrl.evaluate(5000, 20.0, 0.0, 0));
        // After cooldown, healthy network recovers bitrate
        assert!(ctrl.evaluate(8000, 25.0, 0.0, 0));
        assert!(ctrl.current_bitrate_kbps > reduced);
    }

    #[test]
    fn quality_profile_validation_and_ack_payload() {
        assert!(profile_for_mode("speed").is_some());
        assert!(profile_for_mode("balanced").is_some());
        assert!(profile_for_mode("high").is_some());
        assert!(profile_for_mode("auto").is_some());
        assert!(profile_for_mode("invalid_mode").is_none());
        let speed = profile_for_mode("speed").unwrap();
        assert_eq!(speed.target_width, 1280);
        assert_eq!(speed.target_height, 720);
        assert_eq!(speed.target_fps, 30);
    }
}
