use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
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
    },
    KeyUp {
        vk_code: u16,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

pub struct RemoteInputController {
    enabled: AtomicBool,
}

impl RemoteInputController {
    pub fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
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
            RemoteInputEvent::KeyDown { vk_code } => {
                let scan = unsafe {
                    windows::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW(
                        *vk_code as u32,
                        windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC,
                    ) as u16
                };
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(*vk_code),
                            wScan: scan,
                            dwFlags: Default::default(),
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                }
            }
            RemoteInputEvent::KeyUp { vk_code } => {
                let scan = unsafe {
                    windows::Win32::UI::Input::KeyboardAndMouse::MapVirtualKeyW(
                        *vk_code as u32,
                        windows::Win32::UI::Input::KeyboardAndMouse::MAPVK_VK_TO_VSC,
                    ) as u16
                };
                INPUT {
                    r#type: INPUT_KEYBOARD,
                    Anonymous: INPUT_0 {
                        ki: KEYBDINPUT {
                            wVk: VIRTUAL_KEY(*vk_code),
                            wScan: scan,
                            dwFlags: KEYEVENTF_KEYUP,
                            time: 0,
                            dwExtraInfo: 0,
                        },
                    },
                }
            }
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
        assert!(matches!(kd, RemoteInputEvent::KeyDown { vk_code: 65 }));
        let ku: RemoteInputEvent =
            serde_json::from_str(r#"{"kind":"key_up","vk_code":13}"#).unwrap();
        assert!(matches!(ku, RemoteInputEvent::KeyUp { vk_code: 13 }));
    }
}
