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

/// Calls Hostinger's native_auth.php to sign up or sign in AND link this device's system_id
/// to the user so Device Owner & Owner Email update immediately in the Admin Portal.
/// Returns Ok((email, plan_name, plan_slug, license_active, license_key)) or Err(error_message).
pub fn auth_request(
    mode: &str,
    name: &str,
    email: &str,
    password: &str,
    device_id: &str,
) -> Result<(String, String, String, bool, String), String> {
    let clean_id: String = device_id.chars().filter(|c| c.is_ascii_digit()).collect();
    let payload = serde_json::json!({
        "mode": mode,
        "name": name,
        "email": email,
        "password": password,
        "device_id": clean_id,
    })
    .to_string();

    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-s",
        "-m",
        "12",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-d",
        &payload,
        "https://friendssoftwaresolutions.in/DeskStream/api/auth/native_auth.php",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Network error: {e}"))?;
    let body = String::from_utf8_lossy(&out.stdout);
    let val: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| format!("Invalid server response: {}", body.chars().take(120).collect::<String>()))?;
    if val.get("success").and_then(|v| v.as_bool()) == Some(true) {
        let user_email = val
            .get("user")
            .and_then(|u| u.get("email"))
            .and_then(|v| v.as_str())
            .unwrap_or(email)
            .to_string();
        let plan_name = val
            .get("plan_name")
            .and_then(|v| v.as_str())
            .unwrap_or("Free Plan")
            .to_string();
        let plan_slug = val
            .get("plan_slug")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let lic_active = val
            .get("license_active")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let lic_key = val
            .get("license_key")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        Ok((user_email, plan_name, plan_slug, lic_active, lic_key))
    } else {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Authentication failed.")
            .to_string();
        Err(msg)
    }
}

#[derive(Debug, Clone)]
pub struct PlanInfo {
    pub name: String,
    pub slug: String,
    pub price: f64,
    pub duration_days: i64,
    pub eligible_for: String,
    pub description: String,
}

/// Fetches live active plans from Hostinger's database via api/subscriptions/plans.php.
pub fn fetch_plans() -> Result<Vec<PlanInfo>, String> {
    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-s",
        "-m",
        "10",
        "https://friendssoftwaresolutions.in/DeskStream/api/subscriptions/plans.php",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Network error: {e}"))?;
    let body = String::from_utf8_lossy(&out.stdout);
    let val: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| "Could not load plans from server.".to_string())?;
    let Some(arr) = val.get("plans").and_then(|v| v.as_array()) else {
        return Err("No plans returned by server.".to_string());
    };
    let mut plans = Vec::new();
    for p in arr {
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        let slug = p.get("slug").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let price = p
            .get("price")
            .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0.0);
        let duration_days = p
            .get("duration_days")
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .unwrap_or(0);
        let eligible_for = p.get("eligible_for").and_then(|v| v.as_str()).unwrap_or("all").to_string();
        let description = p.get("description").and_then(|v| v.as_str()).unwrap_or("").to_string();
        plans.push(PlanInfo { name, slug, price, duration_days, eligible_for, description });
    }
    Ok(plans)
}

/// Temporary bypass while payment gateway is paused: generates a License Number + Activation Key
/// on Hostinger and emails both to the customer, returning Ok(message) or Err(error).
pub fn request_license(plan_slug: &str, device_id: &str, email: &str) -> Result<String, String> {
    let clean_id: String = device_id.chars().filter(|c| c.is_ascii_digit()).collect();
    let payload = serde_json::json!({
        "plan_slug": plan_slug,
        "device_id": clean_id,
        "email": email.trim(),
    })
    .to_string();

    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-s",
        "-m",
        "12",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-d",
        &payload,
        "https://friendssoftwaresolutions.in/DeskStream/api/subscriptions/request_license.php",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Network error: {e}"))?;
    let body = String::from_utf8_lossy(&out.stdout);
    let val: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| format!("Invalid server response: {}", body.chars().take(120).collect::<String>()))?;
    if val.get("success").and_then(|v| v.as_bool()) == Some(true) {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("License Key sent to your email.")
            .to_string();
        Ok(msg)
    } else {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Could not generate license key.")
            .to_string();
        Err(msg)
    }
}

/// Activates a license key against Hostinger's activate_license.php.
/// Returns Ok((plan_name, message)) or Err(error_message).
pub fn activate_license(
    license_key: &str,
    device_id: &str,
    email: &str,
) -> Result<(String, String), String> {
    let clean_id: String = device_id.chars().filter(|c| c.is_ascii_digit()).collect();
    let payload = serde_json::json!({
        "license_key": license_key.trim(),
        "device_id": clean_id,
        "email": email.trim(),
    })
    .to_string();

    let mut cmd = Command::new("curl.exe");
    cmd.args([
        "-s",
        "-m",
        "12",
        "-X",
        "POST",
        "-H",
        "Content-Type: application/json",
        "-d",
        &payload,
        "https://friendssoftwaresolutions.in/DeskStream/api/subscriptions/activate_license.php",
    ]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output().map_err(|e| format!("Network error: {e}"))?;
    let body = String::from_utf8_lossy(&out.stdout);
    let val: serde_json::Value = serde_json::from_str(&body)
        .map_err(|_| format!("Invalid server response: {}", body.chars().take(120).collect::<String>()))?;
    if val.get("success").and_then(|v| v.as_bool()) == Some(true) {
        let plan_name = val
            .get("plan_name")
            .and_then(|v| v.as_str())
            .unwrap_or("Premium Plan")
            .to_string();
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("License activated successfully.")
            .to_string();
        Ok((plan_name, msg))
    } else {
        let msg = val
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or("Invalid or expired license key.")
            .to_string();
        Err(msg)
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
