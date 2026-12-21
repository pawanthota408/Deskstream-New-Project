use std::io::Write;

pub fn log_diag(_session_id: &str, _role: &str, component: &str, event: &str, detail: &str) {
    let base = std::env::var("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let dir = base.join("Deskstream").join("logs");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("native-audio.log");
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "[{ts}] {component}/{event}: {detail}");
    }
}
