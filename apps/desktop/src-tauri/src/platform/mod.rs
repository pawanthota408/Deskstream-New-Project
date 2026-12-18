pub mod capture;
pub mod cursor_overlay;
pub mod decoder;
pub mod encoder;
pub mod frame_store;
pub mod input;

pub struct PlatformInfo {
    pub os: String,
    pub arch: String,
}

pub fn current_platform_info() -> PlatformInfo {
    PlatformInfo {
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    }
}
