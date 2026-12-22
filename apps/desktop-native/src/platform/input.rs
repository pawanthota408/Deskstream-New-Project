use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYBD_EVENT_FLAGS,
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP,
    MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN,
    MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RemoteInputEvent {
    MouseMove {
        x_norm: f64,
        y_norm: f64,
    },
    MouseDown {
        button: MouseButton,
        x_norm: f64,
        y_norm: f64,
    },
    MouseUp {
        button: MouseButton,
        x_norm: f64,
        y_norm: f64,
    },
    MouseWheel {
        delta_y: i32,
    },
    KeyDown {
        vk_code: u16,
        /// Hardware scan code as seen by the Viewer (0 = let the Host derive it).
        #[serde(default)]
        scan: u16,
        /// Extended-key flag as seen by the Viewer (only trusted when `scan != 0`).
        #[serde(default)]
        extended: bool,
    },
    KeyUp {
        vk_code: u16,
        #[serde(default)]
        scan: u16,
        #[serde(default)]
        extended: bool,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

/// Keys whose hardware scan code carries the "extended" prefix (E0 xx).
fn is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x03 // VK_CANCEL (Ctrl+Break)
        | 0x21..=0x28 // PgUp PgDn End Home Left Up Right Down
        | 0x2C // Print Screen
        | 0x2D // Insert
        | 0x2E // Delete
        | 0x5B | 0x5C | 0x5D // Win L/R, Apps
        | 0x6F // Numpad divide
        | 0x90 // NumLock
        | 0xA3 // Right Ctrl
        | 0xA5 // Right Alt
    )
}

pub struct RemoteInputController {
    enabled: AtomicBool,
    /// Keys currently held down by injected input: vk -> (scan, extended).
    pressed: Mutex<HashMap<u16, (u16, bool)>>,
}

impl RemoteInputController {
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            pressed: Mutex::new(HashMap::new()),
        }
    }

    fn send_key_raw(vk: u16, scan_hint: u16, ext_hint: bool, up: bool) -> Result<(u16, bool), String> {
        let scan = if scan_hint != 0 {
            scan_hint
        } else {
            unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW(
                    vk as u32,
                    windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC,
                ) as u16
            }
        };
        // Trust the Viewer's flag when it supplied a real scan code; otherwise use the VK table.
        let ext = if scan_hint != 0 { ext_hint } else { is_extended_vk(vk) };
        let mut flags = KEYBD_EVENT_FLAGS(0);
        if ext {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if up {
            flags |= KEYEVENTF_KEYUP;
        }
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(vk),
                    wScan: scan,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err("SendInput blocked (e.g. protected desktop or UIPI boundary)".to_string());
        }
        Ok((scan, ext))
    }

    fn inject_key(&self, vk: u16, scan_hint: u16, ext_hint: bool, up: bool) -> Result<(), String> {
        let (scan, ext) = Self::send_key_raw(vk, scan_hint, ext_hint, up)?;
        if let Ok(mut p) = self.pressed.lock() {
            if up {
                p.remove(&vk);
            } else {
                p.insert(vk, (scan, ext));
            }
        }
        Ok(())
    }

    /// Release every key this controller pressed and has not released yet (viewer vanished,
    /// session ended, ...). Prevents stuck Alt/Ctrl/Shift/Win on the Host.
    pub fn release_all(&self) {
        let keys: Vec<(u16, (u16, bool))> = match self.pressed.lock() {
            Ok(mut p) => p.drain().collect(),
            Err(_) => Vec::new(),
        };
        for (vk, (scan, ext)) in keys {
            // `scan` is a real scan code here, so the stored `ext` flag is used as-is.
            let _ = Self::send_key_raw(vk, scan.max(1), ext, true);
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::SeqCst);
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::SeqCst)
    }

    /// Map normalized [0.0, 1.0] coordinates to Windows absolute virtual desktop [0, 65535].
    pub fn map_normalized_coords(x_norm: f64, y_norm: f64) -> (i32, i32) {
        let cx = (x_norm.clamp(0.0, 1.0) * 65535.0).round() as i32;
        let cy = (y_norm.clamp(0.0, 1.0) * 65535.0).round() as i32;
        (cx, cy)
    }

    /// Inject a remote input event using Windows SendInput.
    /// Does not bypass Windows UIPI / UAC / protected desktops.
    pub fn inject(&self, event: &RemoteInputEvent) -> Result<(), String> {
        if !self.is_enabled() {
            return Err("Remote control permission is not enabled".to_string());
        }

        // Keyboard events are injected one-by-one in arrival order (the Viewer sends real
        // down/up pairs for every key, including modifiers).
        match event {
            RemoteInputEvent::KeyDown {
                vk_code,
                scan,
                extended,
            } => return self.inject_key(*vk_code, *scan, *extended, false),
            RemoteInputEvent::KeyUp {
                vk_code,
                scan,
                extended,
            } => return self.inject_key(*vk_code, *scan, *extended, true),
            _ => {}
        }

        let input = match event {
            RemoteInputEvent::MouseMove { x_norm, y_norm } => {
                let (dx, dy) = Self::map_normalized_coords(*x_norm, *y_norm);
                INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_MOVE
                                | MOUSEEVENTF_ABSOLUTE
                                | MOUSEEVENTF_VIRTUALDESK,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                }
            }
            RemoteInputEvent::MouseDown {
                button,
                x_norm,
                y_norm,
            } => {
                let (dx, dy) = Self::map_normalized_coords(*x_norm, *y_norm);
                // Move cursor first in a separate event so Windows reliably clicks at the target point.
                let move_input = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_MOVE
                                | MOUSEEVENTF_ABSOLUTE
                                | MOUSEEVENTF_VIRTUALDESK,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                unsafe {
                    let _ = SendInput(&[move_input], std::mem::size_of::<INPUT>() as i32);
                }
                let btn_flag = match button {
                    MouseButton::Left => MOUSEEVENTF_LEFTDOWN,
                    MouseButton::Right => MOUSEEVENTF_RIGHTDOWN,
                    MouseButton::Middle => MOUSEEVENTF_MIDDLEDOWN,
                };
                INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouseData: 0,
                            dwFlags: btn_flag,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                }
            }
            RemoteInputEvent::MouseUp {
                button,
                x_norm,
                y_norm,
            } => {
                let (dx, dy) = Self::map_normalized_coords(*x_norm, *y_norm);
                let move_input = INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx,
                            dy,
                            mouseData: 0,
                            dwFlags: MOUSEEVENTF_MOVE
                                | MOUSEEVENTF_ABSOLUTE
                                | MOUSEEVENTF_VIRTUALDESK,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                };
                unsafe {
                    let _ = SendInput(&[move_input], std::mem::size_of::<INPUT>() as i32);
                }
                let btn_flag = match button {
                    MouseButton::Left => MOUSEEVENTF_LEFTUP,
                    MouseButton::Right => MOUSEEVENTF_RIGHTUP,
                    MouseButton::Middle => MOUSEEVENTF_MIDDLEUP,
                };
                INPUT {
                    r#type: INPUT_MOUSE,
                    Anonymous: INPUT_0 {
                        mi: MOUSEINPUT {
                            dx: 0,
                            dy: 0,
                            mouseData: 0,
                            dwFlags: btn_flag,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                }
            }
            RemoteInputEvent::MouseWheel { delta_y } => INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: *delta_y as u32,
                        dwFlags: MOUSEEVENTF_WHEEL,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            },
            // Handled above.
            RemoteInputEvent::KeyDown { .. } | RemoteInputEvent::KeyUp { .. } => return Ok(()),
        };

        let sent = unsafe { SendInput(&[input], std::mem::size_of::<INPUT>() as i32) };
        if sent == 0 {
            return Err("SendInput blocked (e.g. protected desktop or UIPI boundary)".to_string());
        }
        Ok(())
    }
}

impl Default for RemoteInputController {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_normalized_coordinates_with_clamping() {
        assert_eq!(
            RemoteInputController::map_normalized_coords(0.0, 0.0),
            (0, 0)
        );
        assert_eq!(
            RemoteInputController::map_normalized_coords(1.0, 1.0),
            (65535, 65535)
        );
        assert_eq!(
            RemoteInputController::map_normalized_coords(0.5, 0.5),
            (32768, 32768)
        );
        assert_eq!(
            RemoteInputController::map_normalized_coords(-0.5, 1.5),
            (0, 65535)
        );
    }

    #[test]
    fn rejects_input_when_permission_revoked() {
        let ctrl = RemoteInputController::new();
        assert!(!ctrl.is_enabled());
        let err = ctrl
            .inject(&RemoteInputEvent::MouseMove {
                x_norm: 0.5,
                y_norm: 0.5,
            })
            .unwrap_err();
        assert!(err.contains("permission"));
    }

    #[test]
    fn deserializes_frontend_mouse_and_keyboard_events() {
        let md: RemoteInputEvent = serde_json::from_str(
            r#"{"kind":"mouse_down","button":"left","x_norm":0.25,"y_norm":0.75}"#,
        )
        .unwrap();
        assert!(matches!(
            md,
            RemoteInputEvent::MouseDown {
                button: MouseButton::Left,
                ..
            }
        ));
        let mu: RemoteInputEvent = serde_json::from_str(
            r#"{"kind":"mouse_up","button":"right","x_norm":0.5,"y_norm":0.5}"#,
        )
        .unwrap();
        assert!(matches!(
            mu,
            RemoteInputEvent::MouseUp {
                button: MouseButton::Right,
                ..
            }
        ));
        let kd: RemoteInputEvent =
            serde_json::from_str(r#"{"kind":"key_down","vk_code":65}"#).unwrap();
        assert!(matches!(kd, RemoteInputEvent::KeyDown { vk_code: 65, scan: 0, extended: false }));
        let ku: RemoteInputEvent =
            serde_json::from_str(r#"{"kind":"key_up","vk_code":13}"#).unwrap();
        assert!(matches!(ku, RemoteInputEvent::KeyUp { vk_code: 13, scan: 0, extended: false }));
    }
}
