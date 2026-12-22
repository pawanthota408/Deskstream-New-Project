//! Background device registration & heartbeat sync to the Hostinger DeskStream Admin API.
//! Registers every device on startup (even without login) so it appears in the Admin panel
//! with its 9-digit Device ID, real MAC address, hostname, and online status.

use std::process::Command;
use std::time::Duration;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const REGISTER_URL: &str = "https://friendssoftwaresolutions.in/DeskStream/api/devices/register.php";

fn get_mac_address() -> String {
    let mut cmd = Command::new("getmac");
    cmd.args(["/fo", "csv", "/nh"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    if let Ok(out) = cmd.output() {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(first) = trimmed.split(',').next() {
                let mac = first.trim_matches('"').trim();
                if mac.len() >= 12 && !mac.eq_ignore_ascii_case("N/A") && mac.contains('-') {
                    return mac.to_uppercase();
                }
            }
        }
    }
    String::new()
}

fn post_register(device_id: &str, device_name: &str, mac: &str) {
    let clean_id: String = device_id.chars().filter(|c| c.is_ascii_digit()).collect();
    if clean_id.is_empty() {
        return;
    }
    let machine_id = if mac.is_empty() {
        format!("WIN-{}", clean_id)
    } else {
        mac.to_string()
    };
    let payload = serde_json::json!({
        "machine_identifier": machine_id,
        "device_id": clean_id,
        "device_uid": clean_id,
        "system_id": clean_id,
        "device_name": device_name,
        "os_type": "windows",
        "device_type": "pc",
    })
    .to_string();

    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-s",
        "-m",
        "10",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-d",
        &payload,
        REGISTER_URL,
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    match cmd.output() {
        Ok(out) => {
            let status = out.status.code().unwrap_or(-1);
            let body = String::from_utf8_lossy(&out.stdout);
            let snippet: String = body.chars().take(160).collect();
            crate::core::diag_log::log_diag(
                &clean_id,
                "",
                "device_sync",
                "register",
                &format!("exit={status} body={snippet}"),
            );
        }
        Err(e) => {
            crate::core::diag_log::log_diag(
                &clean_id,
                "",
                "device_sync",
                "register_err",
                &format!("{e}"),
            );
        }
    }
}

/// Spawns a daemon thread that registers immediately and refreshes online status every 60s.
pub fn spawn_device_sync(device_id: String, device_name: String) {
    let _ = std::thread::Builder::new()
        .name("ds-device-sync".into())
        .spawn(move || {
            let mac = get_mac_address();
            loop {
                post_register(&device_id, &device_name, &mac);
                std::thread::sleep(Duration::from_secs(60));
            }
        });
}
