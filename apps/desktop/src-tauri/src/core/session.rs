use serde::{Deserialize, Serialize};
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionPermissions {
    pub mouse_control: bool,
    pub keyboard_control: bool,
    pub microphone: bool,
    pub file_transfer: bool,
    pub reverse_share: bool,
}

impl Default for SessionPermissions {
    fn default() -> Self {
        Self {
            mouse_control: false,
            keyboard_control: false,
            microphone: false,
            file_transfer: true,
            reverse_share: false,
        }
    }
}

pub struct SessionState {
    pub permissions: Mutex<SessionPermissions>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            permissions: Mutex::new(SessionPermissions::default()),
        }
    }
}
