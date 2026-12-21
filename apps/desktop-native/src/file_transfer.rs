use std::path::{Path, PathBuf};
use std::process::Command;

pub const CHUNK_SIZE: usize = 32 * 1024; // 32 KiB raw (~43 KiB base64) per DataChannel message

pub fn pick_file() -> Option<PathBuf> {
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.OpenFileDialog
$dlg.Title = 'Select file to send'
$dlg.Filter = 'All files (*.*)|*.*'
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    Write-Output $dlg.FileName
}
"#;
    run_ps_dialog(script)
}

pub fn pick_folder() -> Option<PathBuf> {
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.FolderBrowserDialog
$dlg.Description = 'Select folder to send'
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    Write-Output $dlg.SelectedPath
}
"#;
    run_ps_dialog(script)
}

pub fn pick_save_file(default_name: &str) -> Option<PathBuf> {
    let escaped = default_name.replace('\'', "''");
    let script = format!(
        r#"
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.SaveFileDialog
$dlg.Title = 'Save received file'
$dlg.FileName = '{escaped}'
$dlg.Filter = 'All files (*.*)|*.*'
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {{
    Write-Output $dlg.FileName
}}
"#
    );
    run_ps_dialog(&script)
}

pub fn pick_save_folder() -> Option<PathBuf> {
    let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$dlg = New-Object System.Windows.Forms.FolderBrowserDialog
$dlg.Description = 'Select where to extract the received folder'
if ($dlg.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) {
    Write-Output $dlg.SelectedPath
}
"#;
    run_ps_dialog(script)
}

fn run_ps_dialog(script: &str) -> Option<PathBuf> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-STA", "-Command", script])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(PathBuf::from(s))
    }
}

pub fn zip_folder_to_temp(folder: &Path) -> Result<(PathBuf, String), String> {
    let folder_name = folder
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("folder")
        .to_string();
    let zip_path = std::env::temp_dir().join(format!(
        "deskstream_send_{}_{}.zip",
        folder_name,
        std::process::id()
    ));
    let _ = std::fs::remove_file(&zip_path);
    let src = folder.to_string_lossy().replace('\'', "''");
    let dst = zip_path.to_string_lossy().replace('\'', "''");
    let script = format!("Compress-Archive -Path '{src}' -DestinationPath '{dst}' -Force");
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|e| format!("Compress-Archive failed: {e}"))?;
    if !status.success() {
        return Err("Failed to zip folder".to_string());
    }
    Ok((zip_path, format!("{folder_name}.zip")))
}

pub fn unzip_to_folder(zip_path: &Path, dest_dir: &Path) -> Result<(), String> {
    let src = zip_path.to_string_lossy().replace('\'', "''");
    let dst = dest_dir.to_string_lossy().replace('\'', "''");
    let script = format!("Expand-Archive -Path '{src}' -DestinationPath '{dst}' -Force");
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .map_err(|e| format!("Expand-Archive failed: {e}"))?;
    if !status.success() {
        return Err("Failed to extract folder".to_string());
    }
    let _ = std::fs::remove_file(zip_path);
    Ok(())
}

// Minimal pure-Rust base64 (zero extra dependencies)
const B64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TABLE[((n >> 18) & 63) as usize] as char);
        out.push(B64_TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(B64_TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(B64_TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if bytes.len() % 4 != 0 {
        return Err("Invalid base64 length".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let a = val(chunk[0]).ok_or("Invalid base64 char")? as u32;
        let b = val(chunk[1]).ok_or("Invalid base64 char")? as u32;
        let c = if chunk[2] == b'=' {
            None
        } else {
            Some(val(chunk[2]).ok_or("Invalid base64 char")? as u32)
        };
        let d = if chunk[3] == b'=' {
            None
        } else {
            Some(val(chunk[3]).ok_or("Invalid base64 char")? as u32)
        };
        let n = (a << 18) | (b << 12) | (c.unwrap_or(0) << 6) | d.unwrap_or(0);
        out.push(((n >> 16) & 0xff) as u8);
        if c.is_some() {
            out.push(((n >> 8) & 0xff) as u8);
        }
        if d.is_some() {
            out.push((n & 0xff) as u8);
        }
    }
    Ok(out)
}
