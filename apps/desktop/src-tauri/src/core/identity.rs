use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    BCryptGenRandom, CryptProtectData, CryptUnprotectData, BCRYPT_USE_SYSTEM_PREFERRED_RNG,
    CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};

static IDENTITY_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceIdentity {
    pub device_id: String,
    pub device_name: String,
    pub os: String,
    pub arch: String,
}

fn identity_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    base.join("Deskstream")
}

fn identity_file_path() -> PathBuf {
    identity_dir().join("device_id.json")
}

fn auth_secret_file_path() -> PathBuf {
    identity_dir().join("device_secret.dpapi")
}

pub fn normalize_device_id(raw: &str) -> Result<String, String> {
    let compact: String = raw.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if compact.len() == 9 && compact.chars().all(|c| c.is_ascii_digit()) {
        return Ok(compact);
    }
    Err("Device ID must be exactly 9 ASCII digits".to_string())
}

pub fn format_device_id_display(canonical: &str) -> String {
    if canonical.len() == 9 && canonical.chars().all(|c| c.is_ascii_digit()) {
        format!(
            "{} {} {}",
            &canonical[0..3],
            &canonical[3..6],
            &canonical[6..9]
        )
    } else {
        canonical.to_string()
    }
}

fn generate_device_id() -> String {
    let mut hasher = Sha256::new();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let host = std::env::var("COMPUTERNAME").unwrap_or_else(|_| "DESKSTREAM".to_string());
    hasher.update(format!("{now}-{pid}-{host}").as_bytes());
    let digest = hasher.finalize();
    let num = u64::from_be_bytes([
        digest[0], digest[1], digest[2], digest[3], digest[4], digest[5], digest[6], digest[7],
    ]) % 900_000_000
        + 100_000_000;
    num.to_string()
}

pub fn generate_auth_secret() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status.is_err() {
        return Err(format!("BCryptGenRandom failed: {status:?}"));
    }
    let mut hex = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(hex, "{b:02x}");
    }
    Ok(hex)
}

fn dpapi_protect(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let mut in_buf = plaintext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(in_buf.len()).map_err(|_| "Secret too large".to_string())?,
        pbData: in_buf.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("CryptProtectData failed: {e}"))?;
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pbData as _));
        Ok(result)
    }
}

fn dpapi_unprotect(ciphertext: &[u8]) -> Result<Vec<u8>, String> {
    let mut in_buf = ciphertext.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(in_buf.len()).map_err(|_| "Ciphertext too large".to_string())?,
        pbData: in_buf.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("CryptUnprotectData failed: {e}"))?;
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let result = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pbData as _));
        Ok(result)
    }
}

pub fn load_or_create_identity() -> DeviceIdentity {
    let _guard = IDENTITY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let path = identity_file_path();
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(id) = serde_json::from_str::<DeviceIdentity>(&raw) {
            return id;
        }
    }

    let id = DeviceIdentity {
        device_id: generate_device_id(),
        device_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Windows-PC".to_string()),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
    };

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(&id) {
        let _ = fs::write(&path, json);
    }
    id
}

struct FileLockGuard(std::path::PathBuf);
impl Drop for FileLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn acquire_cross_process_lock(secret_path: &Path) -> Result<FileLockGuard, String> {
    if let Some(parent) = secret_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create credential directory: {e}"))?;
    }
    let lock_path = secret_path.with_extension("dpapi.lock");
    for _ in 0..50 {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
        {
            Ok(_) => return Ok(FileLockGuard(lock_path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Err(e) => return Err(format!("Failed to acquire credential lock: {e}")),
        }
    }
    Err("Timed out waiting for credential initialization lock".to_string())
}

pub fn load_or_create_auth_secret_at(secret_path: &Path) -> Result<String, String> {
    let _guard = IDENTITY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _file_lock = acquire_cross_process_lock(secret_path)?;
    if secret_path.exists() {
        let encrypted =
            fs::read(secret_path).map_err(|e| format!("Failed to read credential store: {e}"))?;
        let plain = dpapi_unprotect(&encrypted)?;
        let secret =
            String::from_utf8(plain).map_err(|_| "Corrupted credential encoding".to_string())?;
        if secret.len() < 32 {
            return Err("Stored authentication secret is invalid".to_string());
        }
        return Ok(secret);
    }

    let secret = generate_auth_secret()?;
    let encrypted = dpapi_protect(secret.as_bytes())?;
    let tmp_path = secret_path.with_extension("dpapi.tmp");
    fs::write(&tmp_path, &encrypted)
        .map_err(|e| format!("Failed to write credential store: {e}"))?;
    fs::rename(&tmp_path, secret_path)
        .map_err(|e| format!("Failed to finalize credential store: {e}"))?;
    Ok(secret)
}

/// Explicitly authorized legacy credential recovery: backs up any existing
/// credential blob to `.dpapi.bak` and provisions a fresh DPAPI-protected secret.
pub fn recover_auth_secret_at(secret_path: &Path, authorized: bool) -> Result<String, String> {
    if !authorized {
        return Err("Explicit authorization required for legacy credential recovery".to_string());
    }
    let _guard = IDENTITY_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let _file_lock = acquire_cross_process_lock(secret_path)?;
    if secret_path.exists() {
        let backup_path = secret_path.with_extension("dpapi.bak");
        fs::rename(secret_path, &backup_path)
            .map_err(|e| format!("Failed to back up existing credential store: {e}"))?;
    }
    let secret = generate_auth_secret()?;
    let encrypted = dpapi_protect(secret.as_bytes())?;
    let tmp_path = secret_path.with_extension("dpapi.tmp");
    fs::write(&tmp_path, &encrypted)
        .map_err(|e| format!("Failed to write recovered credential store: {e}"))?;
    fs::rename(&tmp_path, secret_path)
        .map_err(|e| format!("Failed to finalize recovered credential store: {e}"))?;
    Ok(secret)
}

pub fn load_or_create_auth_secret() -> Result<String, String> {
    load_or_create_auth_secret_at(&auth_secret_file_path())
}

pub fn recover_auth_secret(authorized: bool) -> Result<String, String> {
    recover_auth_secret_at(&auth_secret_file_path(), authorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_unique_256bit_secret_independent_of_identity() {
        let s1 = generate_auth_secret().expect("secret 1");
        let s2 = generate_auth_secret().expect("secret 2");
        assert_eq!(s1.len(), 64);
        assert_eq!(s2.len(), 64);
        assert_ne!(s1, s2);
        assert!(!s1.contains("deskstream-auth-"));
    }

    #[test]
    fn dpapi_secret_persists_across_reloads_and_rejects_corruption() {
        let dir = std::env::temp_dir().join(format!("deskstream-auth-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let secret_path = dir.join("device_secret.dpapi");

        let first = load_or_create_auth_secret_at(&secret_path).expect("create secret");
        let second = load_or_create_auth_secret_at(&secret_path).expect("reload secret");
        assert_eq!(first, second);

        // Corrupted DPAPI blob must fail rather than silently overwriting
        fs::write(&secret_path, b"corrupted-bytes").unwrap();
        let err = load_or_create_auth_secret_at(&secret_path).unwrap_err();
        assert!(err.contains("CryptUnprotectData failed"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_secret_initialization_is_consistent() {
        let dir = std::env::temp_dir().join(format!("deskstream-auth-conc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let secret_path = dir.join("device_secret.dpapi");

        let handles: Vec<_> = (0..4)
            .map(|_| {
                let p = secret_path.clone();
                std::thread::spawn(move || load_or_create_auth_secret_at(&p).unwrap())
            })
            .collect();
        let results: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for r in &results {
            assert_eq!(r, &results[0]);
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
