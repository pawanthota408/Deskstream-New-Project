use crate::core::identity::{load_or_create_identity, DeviceIdentity};
use crate::core::session::{SessionPermissions, SessionState};
use tauri::State;

#[tauri::command]
pub fn get_device_identity_cmd() -> DeviceIdentity {
    load_or_create_identity()
}

#[tauri::command]
pub fn get_session_permissions_cmd(
    state: State<'_, SessionState>,
) -> Result<SessionPermissions, String> {
    state
        .permissions
        .lock()
        .map(|p| p.clone())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn update_session_permissions_cmd(
    permissions: SessionPermissions,
    state: State<'_, SessionState>,
) -> Result<SessionPermissions, String> {
    let mut guard = state.permissions.lock().map_err(|e| e.to_string())?;
    *guard = permissions.clone();
    Ok(permissions)
}
