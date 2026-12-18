use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

pub const FILE_CHUNK_SIZE: usize = 32 * 1024; // 32 KiB streaming chunks
pub const MAX_BUFFERED_CHUNKS: usize = 64; // Backpressure cap

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Outgoing,
    Incoming,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferStatus {
    Preparing,
    WaitingForAcceptance,
    SelectingDestination,
    Accepted,
    Transferring,
    Verifying,
    Completed,
    Delivered,
    Cancelled,
    Rejected,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileTransferInfo {
    pub transfer_id: String,
    pub file_name: String,
    pub relative_path: String,
    pub total_bytes: u64,
    pub transferred_bytes: u64,
    pub speed_bytes_per_sec: u64,
    pub sha256_hex: String,
    pub direction: TransferDirection,
    pub status: TransferStatus,
    pub sender_id: Option<String>,
    pub receiver_id: Option<String>,
    pub saved_path: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FileWirePacket {
    Offer {
        transfer_id: String,
        file_name: String,
        relative_path: String,
        total_bytes: u64,
        sha256_hex: String,
    },
    Accept {
        transfer_id: String,
    },
    Reject {
        transfer_id: String,
    },
    Cancel {
        transfer_id: String,
    },
    Chunk {
        transfer_id: String,
        seq: u64,
        data: Vec<u8>,
    },
    Complete {
        transfer_id: String,
    },
    Ack {
        transfer_id: String,
        ok: bool,
        error: Option<String>,
    },
}

struct ActiveIncomingWriter {
    writer: BufWriter<File>,
    hasher: Sha256,
    dest_path: PathBuf,
    expected_sha256: String,
    total_bytes: u64,
    written_bytes: u64,
}

pub struct FileTransferManager {
    transfers: Arc<Mutex<HashMap<String, FileTransferInfo>>>,
    incoming_writers: Arc<Mutex<HashMap<String, ActiveIncomingWriter>>>,
    started_at: Arc<Mutex<HashMap<String, std::time::Instant>>>,
    outgoing_paths: Arc<Mutex<HashMap<String, PathBuf>>>,
    base_download_dir: PathBuf,
}

impl FileTransferManager {
    pub fn new(base_download_dir: PathBuf) -> Self {
        Self {
            transfers: Arc::new(Mutex::new(HashMap::new())),
            incoming_writers: Arc::new(Mutex::new(HashMap::new())),
            started_at: Arc::new(Mutex::new(HashMap::new())),
            outgoing_paths: Arc::new(Mutex::new(HashMap::new())),
            base_download_dir,
        }
    }

    pub fn default_download_dir() -> PathBuf {
        if let Ok(profile) = std::env::var("USERPROFILE") {
            PathBuf::from(profile).join("Downloads").join("Deskstream")
        } else if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join("Downloads").join("Deskstream")
        } else {
            PathBuf::from(".").join("DeskstreamDownloads")
        }
    }

    /// Resolve a safe destination path inside `base_download_dir`, rejecting traversal.
    pub fn safe_destination_path(&self, relative_path: &str) -> Result<PathBuf, String> {
        let rel = Path::new(relative_path);
        let mut clean = PathBuf::new();
        for comp in rel.components() {
            match comp {
                Component::Normal(part) => clean.push(part),
                Component::CurDir => {}
                Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                    return Err("Unsafe relative path rejected".to_string());
                }
            }
        }
        if clean.as_os_str().is_empty() {
            return Err("Empty destination file name".to_string());
        }
        Ok(self.base_download_dir.join(clean))
    }

    /// Stream-hash a file without loading it into memory.
    pub fn compute_file_sha256(path: &Path) -> Result<(u64, String), String> {
        let file = File::open(path).map_err(|e| format!("Failed to open file: {e}"))?;
        let total_bytes = file
            .metadata()
            .map_err(|e| format!("Failed to read file metadata: {e}"))?
            .len();
        let mut reader = BufReader::with_capacity(FILE_CHUNK_SIZE, file);
        let mut hasher = Sha256::new();
        let mut buf = [0u8; FILE_CHUNK_SIZE];
        loop {
            let n = reader
                .read(&mut buf)
                .map_err(|e| format!("Failed to read file for hashing: {e}"))?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let hex = format!("{:x}", hasher.finalize());
        Ok((total_bytes, hex))
    }

    pub fn register_incoming_offer(
        &self,
        transfer_id: String,
        file_name: String,
        relative_path: String,
        total_bytes: u64,
        sha256_hex: String,
    ) -> Result<(), String> {
        let _ = self.safe_destination_path(&relative_path)?;
        let info = FileTransferInfo {
            transfer_id: transfer_id.clone(),
            file_name,
            relative_path,
            total_bytes,
            transferred_bytes: 0,
            speed_bytes_per_sec: 0,
            sha256_hex,
            direction: TransferDirection::Incoming,
            status: TransferStatus::WaitingForAcceptance,
            sender_id: None,
            receiver_id: None,
            saved_path: None,
            error: None,
        };
        if let Ok(mut map) = self.transfers.lock() {
            map.insert(transfer_id, info);
        }
        Ok(())
    }

    pub fn accept_incoming(&self, transfer_id: &str) -> Result<(), String> {
        self.accept_incoming_to_path(transfer_id, None)
    }

    pub fn accept_incoming_to_path(
        &self,
        transfer_id: &str,
        save_path: Option<PathBuf>,
    ) -> Result<(), String> {
        let info = {
            let mut map = self.transfers.lock().map_err(|_| "Lock poisoned")?;
            let entry = map
                .get_mut(transfer_id)
                .ok_or_else(|| "Transfer not found".to_string())?;
            if entry.status != TransferStatus::WaitingForAcceptance
                && entry.status != TransferStatus::SelectingDestination
            {
                return Err("Transfer is not pending approval".to_string());
            }
            entry.status = TransferStatus::Transferring;
            entry.clone()
        };
        if let Ok(mut starts) = self.started_at.lock() {
            starts.insert(transfer_id.to_string(), std::time::Instant::now());
        }

        let dest_path = match save_path {
            Some(p) => {
                if p.as_os_str().is_empty() {
                    return Err("Destination path cannot be empty".to_string());
                }
                p
            }
            None => {
                let p = self.safe_destination_path(&info.relative_path)?;
                if p.exists() {
                    return Err("Destination file already exists".to_string());
                }
                p
            }
        };
        if let Some(parent) = dest_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create destination directory: {e}"))?;
        }
        let file = File::create(&dest_path)
            .map_err(|e| format!("Failed to create destination file: {e}"))?;
        let writer = BufWriter::with_capacity(FILE_CHUNK_SIZE, file);

        let mut writers = self.incoming_writers.lock().map_err(|_| "Lock poisoned")?;
        writers.insert(
            transfer_id.to_string(),
            ActiveIncomingWriter {
                writer,
                hasher: Sha256::new(),
                dest_path,
                expected_sha256: info.sha256_hex,
                total_bytes: info.total_bytes,
                written_bytes: 0,
            },
        );
        Ok(())
    }

    pub fn write_incoming_chunk(&self, transfer_id: &str, data: &[u8]) -> Result<(), String> {
        let written = {
            let mut writers = self.incoming_writers.lock().map_err(|_| "Lock poisoned")?;
            let w = writers
                .get_mut(transfer_id)
                .ok_or_else(|| "Incoming transfer writer not active".to_string())?;
            w.writer
                .write_all(data)
                .map_err(|e| format!("Disk write failed: {e}"))?;
            w.hasher.update(data);
            w.written_bytes += data.len() as u64;
            w.written_bytes
        };
        let speed = self
            .started_at
            .lock()
            .ok()
            .and_then(|s| s.get(transfer_id).copied())
            .map(|t| {
                let secs = t.elapsed().as_secs_f64().max(0.001);
                (written as f64 / secs) as u64
            })
            .unwrap_or(0);
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.transferred_bytes = written;
                info.speed_bytes_per_sec = speed;
            }
        }
        Ok(())
    }

    pub fn finalize_incoming(&self, transfer_id: &str) -> Result<(), String> {
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.status = TransferStatus::Verifying;
            }
        }
        let mut active = {
            let mut writers = self.incoming_writers.lock().map_err(|_| "Lock poisoned")?;
            writers
                .remove(transfer_id)
                .ok_or_else(|| "Incoming transfer writer not found".to_string())?
        };
        active
            .writer
            .flush()
            .map_err(|e| format!("Failed to flush file: {e}"))?;
        let actual_hex = format!("{:x}", active.hasher.finalize());
        let ok = actual_hex.eq_ignore_ascii_case(&active.expected_sha256)
            && active.written_bytes == active.total_bytes;

        if !ok {
            let _ = fs::remove_file(&active.dest_path);
            if let Ok(mut map) = self.transfers.lock() {
                if let Some(info) = map.get_mut(transfer_id) {
                    info.status = TransferStatus::Failed;
                    info.error = Some("Integrity verification failed".to_string());
                }
            }
            return Err("File integrity verification failed".to_string());
        }

        let final_path = active.dest_path.to_string_lossy().to_string();
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.status = TransferStatus::Completed;
                info.saved_path = Some(final_path);
            }
        }
        Ok(())
    }

    pub fn cancel_transfer(&self, transfer_id: &str) {
        if let Ok(mut writers) = self.incoming_writers.lock() {
            if let Some(active) = writers.remove(transfer_id) {
                drop(active.writer);
                let _ = fs::remove_file(&active.dest_path);
            }
        }
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                if info.status != TransferStatus::Completed {
                    info.status = TransferStatus::Cancelled;
                }
            }
        }
    }

    pub fn register_outgoing(&self, info: FileTransferInfo) {
        if let Ok(mut map) = self.transfers.lock() {
            map.insert(info.transfer_id.clone(), info);
        }
    }

    pub fn reject_incoming(&self, transfer_id: &str) {
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                if info.status == TransferStatus::WaitingForAcceptance
                    || info.status == TransferStatus::SelectingDestination
                {
                    info.status = TransferStatus::Rejected;
                }
            }
        }
    }

    pub fn set_status(&self, transfer_id: &str, status: TransferStatus, error: Option<String>) {
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.status = status;
                info.error = error;
            }
        }
    }

    pub fn mark_delivered(&self, transfer_id: &str) {
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.status = TransferStatus::Delivered;
            }
        }
    }

    pub fn mark_failed(&self, transfer_id: &str, err: String) {
        if let Ok(mut writers) = self.incoming_writers.lock() {
            if let Some(active) = writers.remove(transfer_id) {
                drop(active.writer);
                let _ = fs::remove_file(&active.dest_path);
            }
        }
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.status = TransferStatus::Failed;
                info.error = Some(err);
            }
        }
    }

    pub fn get(&self, transfer_id: &str) -> Option<FileTransferInfo> {
        self.transfers
            .lock()
            .ok()
            .and_then(|m| m.get(transfer_id).cloned())
    }

    pub fn set_participants(
        &self,
        transfer_id: &str,
        sender_id: Option<String>,
        receiver_id: Option<String>,
    ) {
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                if sender_id.is_some() {
                    info.sender_id = sender_id;
                }
                if receiver_id.is_some() {
                    info.receiver_id = receiver_id;
                }
            }
        }
    }

    pub fn set_outgoing_path(&self, transfer_id: &str, path: PathBuf) {
        if let Ok(mut paths) = self.outgoing_paths.lock() {
            paths.insert(transfer_id.to_string(), path);
        }
    }

    pub fn get_outgoing_path(&self, transfer_id: &str) -> Option<PathBuf> {
        self.outgoing_paths
            .lock()
            .ok()
            .and_then(|p| p.get(transfer_id).cloned())
    }

    pub fn update_outgoing_progress(
        &self,
        transfer_id: &str,
        transferred_bytes: u64,
        status: TransferStatus,
    ) {
        if status == TransferStatus::Transferring {
            if let Ok(mut starts) = self.started_at.lock() {
                starts
                    .entry(transfer_id.to_string())
                    .or_insert_with(std::time::Instant::now);
            }
        }
        let speed = self
            .started_at
            .lock()
            .ok()
            .and_then(|s| s.get(transfer_id).copied())
            .map(|t| {
                let secs = t.elapsed().as_secs_f64().max(0.001);
                (transferred_bytes as f64 / secs) as u64
            })
            .unwrap_or(0);
        if let Ok(mut map) = self.transfers.lock() {
            if let Some(info) = map.get_mut(transfer_id) {
                info.transferred_bytes = transferred_bytes;
                info.speed_bytes_per_sec = speed;
                info.status = status;
            }
        }
    }

    pub fn list(&self) -> Vec<FileTransferInfo> {
        self.transfers
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_and_verifies_streaming_sha256() {
        let dir = std::env::temp_dir().join("deskstream_ft_test");
        let _ = fs::remove_dir_all(&dir);
        let mgr = FileTransferManager::new(dir.clone());

        assert!(mgr.safe_destination_path("../evil.exe").is_err());
        assert!(mgr.safe_destination_path("C:\\evil.exe").is_err());
        assert!(mgr.safe_destination_path("docs/report.pdf").is_ok());

        let payload = b"hello deskstream streaming file transfer";
        let expected_sha = format!("{:x}", Sha256::digest(payload));
        mgr.register_incoming_offer(
            "tx-1".to_string(),
            "hello.txt".to_string(),
            "hello.txt".to_string(),
            payload.len() as u64,
            expected_sha,
        )
        .unwrap();
        mgr.accept_incoming("tx-1").unwrap();
        mgr.write_incoming_chunk("tx-1", payload).unwrap();
        mgr.finalize_incoming("tx-1").unwrap();

        let saved = fs::read(dir.join("hello.txt")).unwrap();
        assert_eq!(saved, payload);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn two_peer_real_datachannel_1mb_file_transfer_sha256() {
        use sha2::{Digest, Sha256};
        use std::sync::Arc;
        use tokio::sync::Notify;
        use webrtc::api::APIBuilder;
        use webrtc::data_channel::data_channel_message::DataChannelMessage;
        use webrtc::ice_transport::ice_server::RTCIceServer;
        use webrtc::peer_connection::configuration::RTCConfiguration;

        let payload: Vec<u8> = (0..(1024 * 1024)).map(|i| (i % 251) as u8).collect();
        let src_sha = format!("{:x}", Sha256::digest(&payload));

        let api = APIBuilder::new().build();
        let cfg = RTCConfiguration {
            ice_servers: vec![RTCIceServer {
                urls: vec!["stun:stun.l.google.com:19302".to_string()],
                ..Default::default()
            }],
            ..Default::default()
        };

        let host_pc = Arc::new(api.new_peer_connection(cfg.clone()).await.unwrap());
        let viewer_pc = Arc::new(api.new_peer_connection(cfg).await.unwrap());

        let dc_open = Arc::new(Notify::new());
        let done = Arc::new(Notify::new());
        let received = Arc::new(std::sync::Mutex::new(Vec::<u8>::with_capacity(
            payload.len(),
        )));

        let host_dc = host_pc.create_data_channel("file", None).await.unwrap();
        let dc_open_c = Arc::clone(&dc_open);
        host_dc.on_open(Box::new(move || {
            dc_open_c.notify_one();
            Box::pin(async {})
        }));

        let rec_c = Arc::clone(&received);
        let done_c = Arc::clone(&done);
        let expected_len = payload.len();
        viewer_pc.on_data_channel(Box::new(move |dc| {
            let r = Arc::clone(&rec_c);
            let d = Arc::clone(&done_c);
            Box::pin(async move {
                dc.on_message(Box::new(move |msg: DataChannelMessage| {
                    let r2 = Arc::clone(&r);
                    let d2 = Arc::clone(&d);
                    Box::pin(async move {
                        let mut guard = r2.lock().unwrap();
                        guard.extend_from_slice(&msg.data);
                        if guard.len() >= expected_len {
                            d2.notify_one();
                        }
                    })
                }));
            })
        }));

        let hpc = Arc::clone(&host_pc);
        let vpc = Arc::clone(&viewer_pc);
        host_pc.on_ice_candidate(Box::new(move |c| {
            let vpc2 = Arc::clone(&vpc);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = vpc2.add_ice_candidate(init).await;
                    }
                }
            })
        }));
        viewer_pc.on_ice_candidate(Box::new(move |c| {
            let hpc2 = Arc::clone(&hpc);
            Box::pin(async move {
                if let Some(cand) = c {
                    if let Ok(init) = cand.to_json() {
                        let _ = hpc2.add_ice_candidate(init).await;
                    }
                }
            })
        }));

        let offer = host_pc.create_offer(None).await.unwrap();
        host_pc.set_local_description(offer.clone()).await.unwrap();
        viewer_pc.set_remote_description(offer).await.unwrap();
        let answer = viewer_pc.create_answer(None).await.unwrap();
        viewer_pc
            .set_local_description(answer.clone())
            .await
            .unwrap();
        host_pc.set_remote_description(answer).await.unwrap();

        tokio::time::timeout(std::time::Duration::from_secs(5), dc_open.notified())
            .await
            .expect("file DataChannel did not open");

        for chunk in payload.chunks(16 * 1024) {
            host_dc
                .send(&bytes::Bytes::copy_from_slice(chunk))
                .await
                .unwrap();
        }

        tokio::time::timeout(std::time::Duration::from_secs(10), done.notified())
            .await
            .expect("1 MB file transfer did not complete");

        let dst_bytes = received.lock().unwrap();
        assert_eq!(dst_bytes.len(), payload.len());
        let dst_sha = format!("{:x}", Sha256::digest(&*dst_bytes));
        assert_eq!(src_sha, dst_sha);
        eprintln!(
            "1 MB two-peer file transfer verified: bytes={}, sha256={dst_sha}",
            dst_bytes.len()
        );

        let _ = host_pc.close().await;
        let _ = viewer_pc.close().await;
    }

    #[test]
    fn accept_incoming_to_path_writes_to_selected_destination_and_verifies_sha256() {
        use sha2::{Digest, Sha256};
        let dir = std::env::temp_dir().join("deskstream-ft-dest-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let selected_dest = dir.join("custom-saved-name.bin");
        let mgr = FileTransferManager::new(dir.clone());
        let payload = b"receiver-selected-destination-payload";
        let sha = format!("{:x}", Sha256::digest(payload));
        mgr.register_incoming_offer(
            "tx-dest".into(),
            "ignored.bin".into(),
            "ignored.bin".into(),
            payload.len() as u64,
            sha,
        )
        .unwrap();
        mgr.accept_incoming_to_path("tx-dest", Some(selected_dest.clone()))
            .unwrap();
        mgr.write_incoming_chunk("tx-dest", payload).unwrap();
        mgr.finalize_incoming("tx-dest").unwrap();
        assert_eq!(fs::read(&selected_dest).unwrap(), payload);
        let info = mgr.get("tx-dest").unwrap();
        assert_eq!(info.status, TransferStatus::Completed);
        assert_eq!(
            info.saved_path.as_deref(),
            Some(selected_dest.to_string_lossy().as_ref())
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn receiver_authorization_and_security_guards() {
        use sha2::{Digest, Sha256};
        let dir = std::env::temp_dir().join("deskstream-ft-sec-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mgr = FileTransferManager::new(dir.clone());

        // 1. Invalid transfer ID
        assert!(mgr
            .accept_incoming_to_path("missing", Some(dir.join("a.bin")))
            .is_err());

        // 2. Unauthorized chunk before acceptance
        let payload = b"secret-bytes";
        let sha = format!("{:x}", Sha256::digest(payload));
        mgr.register_incoming_offer(
            "tx-1".into(),
            "a.bin".into(),
            "a.bin".into(),
            payload.len() as u64,
            sha.clone(),
        )
        .unwrap();
        assert!(mgr.write_incoming_chunk("tx-1", payload).is_err());

        // 3. Rejection prevents acceptance
        mgr.reject_incoming("tx-1");
        assert_eq!(mgr.get("tx-1").unwrap().status, TransferStatus::Rejected);
        assert!(mgr
            .accept_incoming_to_path("tx-1", Some(dir.join("a.bin")))
            .is_err());

        // 4. SHA-256 mismatch cleans up partial/corrupt file and marks Failed
        mgr.register_incoming_offer(
            "tx-2".into(),
            "b.bin".into(),
            "b.bin".into(),
            payload.len() as u64,
            sha.clone(),
        )
        .unwrap();
        let bad_dest = dir.join("b-bad.bin");
        mgr.accept_incoming_to_path("tx-2", Some(bad_dest.clone()))
            .unwrap();
        mgr.write_incoming_chunk("tx-2", b"wrong-bytes!").unwrap();
        assert!(mgr.finalize_incoming("tx-2").is_err());
        assert!(!bad_dest.exists());
        assert_eq!(mgr.get("tx-2").unwrap().status, TransferStatus::Failed);

        // 5. Cancel cleans up partial file and marks Cancelled
        mgr.register_incoming_offer(
            "tx-3".into(),
            "c.bin".into(),
            "c.bin".into(),
            payload.len() as u64,
            sha,
        )
        .unwrap();
        let cancel_dest = dir.join("c-cancel.bin");
        mgr.accept_incoming_to_path("tx-3", Some(cancel_dest.clone()))
            .unwrap();
        mgr.write_incoming_chunk("tx-3", b"part").unwrap();
        mgr.cancel_transfer("tx-3");
        assert!(!cancel_dest.exists());
        assert_eq!(mgr.get("tx-3").unwrap().status, TransferStatus::Cancelled);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_transfer_manager_1mib_10mib_100mib_and_ack() {
        use sha2::{Digest, Sha256};
        let dir = std::env::temp_dir().join("deskstream-ft-sizes-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        for (idx, size_mb) in [1usize, 10usize, 100usize].into_iter().enumerate() {
            let total_bytes = size_mb * 1024 * 1024;
            let sender_mgr = FileTransferManager::new(dir.clone());
            let receiver_mgr = FileTransferManager::new(dir.clone());
            let tx_id = format!("tx-size-{idx}");
            let mut hasher = Sha256::new();
            let chunk = vec![0xA5u8; FILE_CHUNK_SIZE];
            let mut remaining = total_bytes;
            while remaining > 0 {
                let n = remaining.min(FILE_CHUNK_SIZE);
                hasher.update(&chunk[..n]);
                remaining -= n;
            }
            let src_sha = format!("{:x}", hasher.finalize());

            sender_mgr.register_outgoing(FileTransferInfo {
                transfer_id: tx_id.clone(),
                file_name: format!("test-{size_mb}mib.bin"),
                relative_path: format!("test-{size_mb}mib.bin"),
                total_bytes: total_bytes as u64,
                transferred_bytes: 0,
                speed_bytes_per_sec: 0,
                sha256_hex: src_sha.clone(),
                direction: TransferDirection::Outgoing,
                status: TransferStatus::WaitingForAcceptance,
                sender_id: Some("111222333".into()),
                receiver_id: Some("444555666".into()),
                saved_path: None,
                error: None,
            });

            let dest = dir.join(format!("recv-{size_mb}mib.bin"));
            receiver_mgr
                .register_incoming_offer(
                    tx_id.clone(),
                    format!("test-{size_mb}mib.bin"),
                    format!("test-{size_mb}mib.bin"),
                    total_bytes as u64,
                    src_sha.clone(),
                )
                .unwrap();
            receiver_mgr
                .accept_incoming_to_path(&tx_id, Some(dest.clone()))
                .unwrap();

            let mut rem = total_bytes;
            while rem > 0 {
                let n = rem.min(FILE_CHUNK_SIZE);
                receiver_mgr
                    .write_incoming_chunk(&tx_id, &chunk[..n])
                    .unwrap();
                rem -= n;
            }
            receiver_mgr.finalize_incoming(&tx_id).unwrap();
            let rx_info = receiver_mgr.get(&tx_id).unwrap();
            assert_eq!(rx_info.status, TransferStatus::Completed);
            assert_eq!(
                rx_info.saved_path.as_deref(),
                Some(dest.to_string_lossy().as_ref())
            );

            let (dst_bytes, dst_sha) = FileTransferManager::compute_file_sha256(&dest).unwrap();
            assert_eq!(dst_bytes, total_bytes as u64);
            assert_eq!(dst_sha, src_sha);

            sender_mgr.mark_delivered(&tx_id);
            assert_eq!(
                sender_mgr.get(&tx_id).unwrap().status,
                TransferStatus::Delivered
            );
            let _ = fs::remove_file(&dest);
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
