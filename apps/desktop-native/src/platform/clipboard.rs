//! Lightweight Windows clipboard helper (CF_UNICODETEXT) using raw Win32 FFI
//! so we don't need any extra crates or Cargo features.

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr;

    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;

    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(hwnd_new_owner: isize) -> i32;
        fn CloseClipboard() -> i32;
        fn EmptyClipboard() -> i32;
        fn GetClipboardData(format: u32) -> isize;
        fn SetClipboardData(format: u32, mem: isize) -> isize;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> isize;
        fn GlobalLock(mem: isize) -> *mut c_void;
        fn GlobalUnlock(mem: isize) -> i32;
    }

    pub fn get_text() -> Option<String> {
        unsafe {
            if OpenClipboard(0) == 0 {
                return None;
            }
            let h = GetClipboardData(CF_UNICODETEXT);
            if h == 0 {
                CloseClipboard();
                return None;
            }
            let p = GlobalLock(h) as *const u16;
            if p.is_null() {
                CloseClipboard();
                return None;
            }
            let mut len = 0usize;
            while len < 1_000_000 && *p.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(p, len);
            let s = String::from_utf16_lossy(slice);
            GlobalUnlock(h);
            CloseClipboard();
            Some(s)
        }
    }

    pub fn set_text(text: &str) -> bool {
        let mut utf16: Vec<u16> = text.encode_utf16().collect();
        utf16.push(0);
        let bytes = utf16.len() * 2;
        unsafe {
            if OpenClipboard(0) == 0 {
                return false;
            }
            EmptyClipboard();
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if h == 0 {
                CloseClipboard();
                return false;
            }
            let p = GlobalLock(h) as *mut u16;
            if p.is_null() {
                CloseClipboard();
                return false;
            }
            ptr::copy_nonoverlapping(utf16.as_ptr(), p, utf16.len());
            GlobalUnlock(h);
            let ok = SetClipboardData(CF_UNICODETEXT, h) != 0;
            CloseClipboard();
            ok
        }
    }
}

#[cfg(windows)]
pub use imp::{get_text, set_text};

#[cfg(not(windows))]
pub fn get_text() -> Option<String> {
    None
}
#[cfg(not(windows))]
pub fn set_text(_text: &str) -> bool {
    false
}
