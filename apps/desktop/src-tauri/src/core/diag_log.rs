use serde::Serialize;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_BYTES: u64 = 2 * 1024 * 1024; // 2 MiB bounded rotation

static LOG_LOCK: Mutex<()> = Mutex::new(());

#[derive(Serialize)]
struct DiagEntry<'a> {
    ts_ms: u128,
    session_id: &'a str,
    role: &'a str,
    component: &'a str,
    event: &'a str,
    detail: &'a str,
}

pub fn diag_log_dir() -> PathBuf {
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        PathBuf::from(local).join("Deskstream").join("logs")
    } else if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile)
            .join("AppData")
            .join("Local")
            .join("Deskstream")
            .join("logs")
    } else {
        PathBuf::from(".").join("DeskstreamLogs")
    }
}

pub fn diag_log_path() -> PathBuf {
    diag_log_dir().join("deskstream-diag.log")
}

pub fn log_diag(session_id: &str, role: &str, component: &str, event: &str, detail: &str) {
    let _guard = match LOG_LOCK.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    let dir = diag_log_dir();
    if fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = diag_log_path();
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_LOG_BYTES {
            let rotated = dir.join("deskstream-diag.1.log");
            let _ = fs::remove_file(&rotated);
            let _ = fs::rename(&path, &rotated);
        }
    }
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let entry = DiagEntry {
        ts_ms,
        session_id,
        role,
        component,
        event,
        detail,
    };
    if let Ok(line) = serde_json::to_string(&entry) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn export_diagnostics_bundle(
    dest_path: Option<PathBuf>,
    diagnostics_json: &str,
) -> Result<String, String> {
    let _guard = LOG_LOCK.lock().map_err(|_| "Log lock poisoned")?;
    let dir = diag_log_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create log dir: {e}"))?;
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let out_path = dest_path.unwrap_or_else(|| dir.join(format!("deskstream-export-{ts_ms}.log")));
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed to create export dir: {e}"))?;
    }
    let mut out = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&out_path)
        .map_err(|e| format!("Failed to open export file: {e}"))?;

    writeln!(out, "=== Deskstream V64.12.1 Connection Diagnostics ===")
        .map_err(|e| e.to_string())?;
    writeln!(out, "ExportedAtMs: {ts_ms}").map_err(|e| e.to_string())?;
    writeln!(out, "MediaDiagnostics: {diagnostics_json}").map_err(|e| e.to_string())?;
    writeln!(out, "\n=== Recent Log Entries ===").map_err(|e| e.to_string())?;
    let log_path = diag_log_path();
    if log_path.exists() {
        if let Ok(contents) = fs::read_to_string(&log_path) {
            let _ = out.write_all(contents.as_bytes());
        }
    }
    Ok(out_path.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_exports_diagnostic_log() {
        log_diag("sess-test", "viewer", "test", "unit_event", "ok");
        assert!(diag_log_path().exists());
        let export_path = std::env::temp_dir().join("deskstream-diag-export-test.log");
        let _ = fs::remove_file(&export_path);
        let saved =
            export_diagnostics_bundle(Some(export_path.clone()), "{\"role\":\"viewer\"}").unwrap();
        let text = fs::read_to_string(&saved).unwrap();
        assert!(text.contains("Deskstream V64.12.1"));
        assert!(text.contains("unit_event"));
        let _ = fs::remove_file(&export_path);
    }
}
