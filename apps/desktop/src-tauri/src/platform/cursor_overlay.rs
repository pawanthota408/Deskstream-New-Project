use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::OnceLock;

static OVERLAY_ACTIVE: AtomicBool = AtomicBool::new(false);
static OVERLAY_X: AtomicI32 = AtomicI32::new(0);
static OVERLAY_Y: AtomicI32 = AtomicI32::new(0);
static OVERLAY_VISIBLE: AtomicBool = AtomicBool::new(false);
static OVERLAY_THREAD: OnceLock<()> = OnceLock::new();

pub fn update_viewer_cursor(x_norm: f64, y_norm: f64, visible: bool) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};
        let (sw, sh) = unsafe {
            (
                GetSystemMetrics(SM_CXSCREEN).max(1),
                GetSystemMetrics(SM_CYSCREEN).max(1),
            )
        };
        let px = ((x_norm.clamp(0.0, 1.0)) * sw as f64) as i32;
        let py = ((y_norm.clamp(0.0, 1.0)) * sh as f64) as i32;
        OVERLAY_X.store(px, Ordering::Relaxed);
        OVERLAY_Y.store(py, Ordering::Relaxed);
        OVERLAY_VISIBLE.store(visible, Ordering::Relaxed);
        OVERLAY_ACTIVE.store(true, Ordering::Relaxed);
        OVERLAY_THREAD.get_or_init(|| {
            std::thread::spawn(run_overlay_loop);
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (x_norm, y_norm, visible);
    }
}

pub fn hide_viewer_cursor() {
    OVERLAY_VISIBLE.store(false, Ordering::Relaxed);
    OVERLAY_ACTIVE.store(false, Ordering::Relaxed);
}

#[cfg(windows)]
fn run_overlay_loop() {
    use windows::core::w;
    use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, EndPaint, FillRect, PAINTSTRUCT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, PeekMessageW, RegisterClassW,
        SetLayeredWindowAttributes, SetWindowDisplayAffinity, SetWindowPos, ShowWindow,
        TranslateMessage, HWND_TOPMOST, LWA_ALPHA, MSG, PM_REMOVE, SWP_NOACTIVATE, SWP_NOSIZE,
        SW_HIDE, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE, WNDCLASSW, WS_EX_LAYERED,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == 0x000F {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let brush = CreateSolidBrush(COLORREF(0x002626DC));
            FillRect(hdc, &ps.rcPaint, brush);
            let _ = DeleteObject(brush);
            let _ = EndPaint(hwnd, &ps);
            return LRESULT(0);
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe {
        let class_name = w!("DeskstreamViewerCursorOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wnd_proc),
            hInstance: HINSTANCE::default(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("Viewer"),
            WS_POPUP,
            0,
            0,
            16,
            16,
            HWND(std::ptr::null_mut()),
            None,
            None,
            None,
        ) else {
            return;
        };

        let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 220, LWA_ALPHA);
        let _ = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);

        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if OVERLAY_ACTIVE.load(Ordering::Relaxed) && OVERLAY_VISIBLE.load(Ordering::Relaxed) {
                let x = OVERLAY_X.load(Ordering::Relaxed);
                let y = OVERLAY_Y.load(Ordering::Relaxed);
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            } else {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
            std::thread::sleep(std::time::Duration::from_millis(16));
        }
    }
}
