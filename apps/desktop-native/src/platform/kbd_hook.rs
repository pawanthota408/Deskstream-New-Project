#[cfg(windows)]
mod imp {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, VK_LMENU, VK_LWIN, VK_RMENU, VK_RWIN, VK_TAB,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, MSG, WH_KEYBOARD_LL, WM_KEYDOWN,
        WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    static HOOK_ACTIVE: AtomicBool = AtomicBool::new(false);
    static TX: OnceLock<Mutex<Option<std::sync::mpsc::Sender<(bool, u16, bool)>>>> = OnceLock::new();

    pub fn set_active(active: bool) {
        HOOK_ACTIVE.store(active, Ordering::Relaxed);
    }

    pub fn start_hook() -> std::sync::mpsc::Receiver<(bool, u16, bool)> {
        let (tx, rx) = std::sync::mpsc::channel();
        let slot = TX.get_or_init(|| Mutex::new(None));
        if let Ok(mut g) = slot.lock() {
            *g = Some(tx);
        }
        std::thread::spawn(|| unsafe {
            let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0);
            if let Ok(h) = hook {
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                let _ = UnhookWindowsHookEx(h);
            }
        });
        rx
    }

    unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && HOOK_ACTIVE.load(Ordering::Relaxed) {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let msg = wparam.0 as u32;
            let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
            let vk = kb.vkCode as u16;
            let alt_down = (kb.flags.0 & LLKHF_ALTDOWN.0) != 0
                || GetAsyncKeyState(VK_LMENU.0 as i32) < 0
                || GetAsyncKeyState(VK_RMENU.0 as i32) < 0;

            let intercept = (vk == VK_TAB.0 && alt_down) || vk == VK_LWIN.0 || vk == VK_RWIN.0;
            if intercept && (is_down || is_up) {
                if let Some(slot) = TX.get() {
                    if let Ok(g) = slot.lock() {
                        if let Some(tx) = g.as_ref() {
                            let _ = tx.send((is_down, vk, alt_down));
                        }
                    }
                }
                return LRESULT(1);
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }
}

#[cfg(windows)]
pub use imp::{set_active, start_hook};
