//! Viewer-side low-level keyboard capture (Windows).
//!
//! While a remote-control session is active and one of OUR windows is the foreground window,
//! every key event is swallowed locally (so Alt+Tab, the Win key, Alt+Esc, Ctrl+Esc ... never reach
//! the local shell) and handed, in order and synchronously, to a sink that forwards it to the Host.
//!
//! Design notes
//! * The decision is made inside the hook callback (no dependency on egui's `focused` flag or on
//!   the UI thread repainting), and the sink only pushes onto an unbounded channel, so it is fast
//!   enough for the low-level-hook timeout.
//! * Every key (including Alt/Ctrl/Shift/Win) is forwarded as a real down/up pair, so the Host sees
//!   exactly what a physical keyboard would produce: Alt stays held while Tab is pressed repeatedly.
//! * `HELD` remembers which keys were forwarded as "down". If focus is lost (or the session ends)
//!   before the user releases them, the matching "up" is still forwarded, so nothing sticks on the Host.
//! * Ctrl+Alt+Del and Win+L are handled by Windows itself and can never be intercepted.

#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
    use std::sync::{Arc, Mutex};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetForegroundWindow, GetMessageW,
        GetWindowThreadProcessId, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx,
        KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG, WH_KEYBOARD_LL, WM_KEYDOWN,
        WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    #[derive(Debug, Clone, Copy)]
    pub struct HookKey {
        pub vk: u16,
        pub scan: u16,
        pub extended: bool,
        pub down: bool,
    }

    pub type KeySink = Arc<dyn Fn(HookKey) + Send + Sync>;

    static STARTED: AtomicBool = AtomicBool::new(false);
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    static ACTIVE: AtomicBool = AtomicBool::new(false);
    static MY_PID: AtomicU32 = AtomicU32::new(0);
    static SINK: Mutex<Option<KeySink>> = Mutex::new(None);
    /// Per virtual key: 0 = not forwarded as down; otherwise `1 | (extended << 1) | (scan << 8)`.
    const HELD_ZERO: AtomicU32 = AtomicU32::new(0);
    static HELD: [AtomicU32; 256] = [HELD_ZERO; 256];

    /// Enable/disable capturing (viewer session running, remote-control mode, chat panel closed).
    pub fn set_active(active: bool) {
        ACTIVE.store(active, Relaxed);
    }

    pub fn set_sink(sink: Option<KeySink>) {
        if let Ok(mut g) = SINK.lock() {
            *g = sink;
        }
    }

    pub fn is_installed() -> bool {
        INSTALLED.load(Relaxed)
    }

    fn current_sink() -> Option<KeySink> {
        SINK.lock().ok().and_then(|g| g.clone())
    }

    /// Forward "key up" for every key that is still held (call before ending a session or
    /// clearing the sink) so no modifier is left pressed on the Host.
    pub fn release_held() {
        let sink = current_sink();
        for (vk, slot) in HELD.iter().enumerate() {
            let v = slot.swap(0, Relaxed);
            if v != 0 {
                if let Some(s) = sink.as_ref() {
                    s(HookKey {
                        vk: vk as u16,
                        scan: (v >> 8) as u16,
                        extended: (v & 2) != 0,
                        down: false,
                    });
                }
            }
        }
    }

    pub fn start_hook() {
        if STARTED.swap(true, Relaxed) {
            return;
        }
        let _ = std::thread::Builder::new()
            .name("ds-kbd-hook".into())
            .spawn(|| unsafe {
                MY_PID.store(GetCurrentProcessId(), Relaxed);
                match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
                    Ok(h) => {
                        INSTALLED.store(true, Relaxed);
                        crate::core::diag_log::log_diag("", "", "kbd", "hook_installed", "ok");
                        let mut msg = MSG::default();
                        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        INSTALLED.store(false, Relaxed);
                        let _ = UnhookWindowsHookEx(h);
                    }
                    Err(e) => {
                        crate::core::diag_log::log_diag(
                            "",
                            "",
                            "kbd",
                            "hook_failed",
                            &format!("SetWindowsHookExW failed: {e:?}"),
                        );
                    }
                }
            });
    }

    fn is_modifier(vk: u16) -> bool {
        matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x5B | 0x5C)
    }

    /// True when the foreground window belongs to this process. (File pickers run in a separate
    /// PowerShell process, so they are never captured.)
    unsafe fn our_window_is_foreground() -> bool {
        let hwnd = GetForegroundWindow();
        if hwnd.0 as usize == 0 {
            return false;
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        pid != 0 && pid == MY_PID.load(Relaxed)
    }

    /// Returns true when the event must be swallowed locally.
    unsafe fn handle_key(key: HookKey) -> bool {
        static LAST_STATE: AtomicU32 = AtomicU32::new(99);
        let idx = (key.vk & 0xFF) as usize;
        let held = HELD[idx].load(Relaxed);
        if key.down {
            let active = ACTIVE.load(Relaxed);
            let fg_ours = our_window_is_foreground();
            let sink_opt = current_sink();
            let has_sink = sink_opt.is_some();
            let state = (active as u32) | ((fg_ours as u32) << 1) | ((has_sink as u32) << 2);
            if LAST_STATE.swap(state, Relaxed) != state {
                crate::core::diag_log::log_diag(
                    "",
                    "",
                    "kbd",
                    "hook_state",
                    &format!("vk=0x{:02X} active={active} fg_ours={fg_ours} has_sink={has_sink}", key.vk),
                );
            }
            if !active || !fg_ours {
                return false;
            }
            let Some(sink) = sink_opt else {
                return false;
            };
            if held != 0 && is_modifier(key.vk) {
                // Auto-repeat of a modifier: already forwarded, just keep it away from the local shell.
                return true;
            }
            HELD[idx].store(1 | ((key.extended as u32) << 1) | ((key.scan as u32) << 8), Relaxed);
            sink(key);
            true
        } else if held != 0 {
            // Matching release of a key we forwarded as down: always forward, even if focus
            // changed in between, otherwise the Host would keep the key pressed.
            HELD[idx].store(0, Relaxed);
            if let Some(sink) = current_sink() {
                sink(key);
            }
            true
        } else {
            false
        }
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == 0 {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if (kb.flags.0 & LLKHF_INJECTED.0) == 0 {
                let msg = wparam.0 as u32;
                let down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                if down || up {
                    let key = HookKey {
                        vk: kb.vkCode as u16,
                        scan: kb.scanCode as u16,
                        extended: (kb.flags.0 & LLKHF_EXTENDED.0) != 0,
                        down,
                    };
                    if handle_key(key) {
                        return LRESULT(1);
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

#[cfg(windows)]
pub use imp::{
    is_installed, release_held, set_active, set_sink, start_hook, HookKey, KeySink,
};
