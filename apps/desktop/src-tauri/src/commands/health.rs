use serde::Serialize;
use tauri::State;

use crate::core::config::AppConfig;
use crate::core::error::AppError;
use crate::platform;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthCheckResponse {
    pub app_version: String,
    pub os: String,
    pub arch: String,
    pub native_backend_status: String,
}

/// Returns native backend health, version, OS, and architecture metadata.
#[tauri::command]
pub fn health_check(config: State<'_, AppConfig>) -> Result<HealthCheckResponse, AppError> {
    let info = platform::current_platform_info();
    Ok(HealthCheckResponse {
        app_version: config.version.clone(),
        os: info.os,
        arch: info.arch,
        native_backend_status: "ok".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_info_is_non_empty() {
        let info = platform::current_platform_info();
        assert!(!info.os.is_empty());
        assert!(!info.arch.is_empty());
    }
}
