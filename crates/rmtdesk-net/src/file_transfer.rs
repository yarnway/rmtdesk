use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

use sha2::{Digest, Sha256};

pub const FILE_CHUNK_SIZE: usize = 48 * 1024; // 48 KiB per chunk (friendly to interactive video latency)
pub const MAX_TRANSFER_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB safety limit

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferStatus {
    Transferring,
    Completed(String),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct FileTransferProgress {
    pub transfer_id: u64,
    pub file_name: String,
    pub is_upload: bool,
    pub transferred_bytes: u64,
    pub total_bytes: u64,
    pub speed_mbps: f32,
    pub status: TransferStatus,
}

pub fn default_receive_dir() -> PathBuf {
    if let Ok(profile) = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")) {
        let dir = PathBuf::from(profile).join("Downloads").join("RMTDesk");
        let _ = fs::create_dir_all(&dir);
        return dir;
    }
    let dir = std::env::temp_dir().join("RMTDesk-Files");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Sanitizes remote file name to prevent any path traversal attacks.
pub fn sanitize_file_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("received_file.bin");
    let cleaned: String = base
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\0' => '_',
            other => other,
        })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        "received_file.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn compute_file_sha256(path: &Path) -> std::io::Result<(u64, [u8; 32])> {
    let mut f = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    let digest: [u8; 32] = hasher.finalize().into();
    Ok((total, digest))
}

fn unique_dest_path(dir: &Path, safe_name: &str) -> PathBuf {
    let candidate = dir.join(safe_name);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(safe_name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let ext = p.extension().and_then(|s| s.to_str());
    for i in 1..10_000u32 {
        let name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{stem}_copy"))
}

pub struct TransferCompletion {
    pub ok: bool,
    pub saved_path: String,
    pub message: String,
}

pub struct ChunkApplyOutcome {
    pub received_bytes: u64,
    pub completion: Option<TransferCompletion>,
}

struct IncomingFile {
    file_name: String,
    part_path: PathBuf,
    final_path: PathBuf,
    writer: BufWriter<File>,
    total_size: u64,
    received: u64,
    expected_sha256: [u8; 32],
    hasher: Sha256,
    started_at: Instant,
}

pub struct IncomingTransferManager {
    receive_dir: PathBuf,
    active: HashMap<u64, IncomingFile>,
}

impl IncomingTransferManager {
    pub fn new(receive_dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&receive_dir);
        Self {
            receive_dir,
            active: HashMap::new(),
        }
    }

    pub fn on_offer(
        &mut self,
        transfer_id: u64,
        raw_name: &str,
        total_size: u64,
        sha256: [u8; 32],
    ) -> Result<(), String> {
        if total_size > MAX_TRANSFER_FILE_SIZE {
            return Err("文件超过单文件 2 GiB 传输上限".into());
        }
        let _ = fs::create_dir_all(&self.receive_dir);
        let safe_name = sanitize_file_name(raw_name);
        let final_path = unique_dest_path(&self.receive_dir, &safe_name);
        let part_path = self
            .receive_dir
            .join(format!(".rmtdesk_{transfer_id}_{safe_name}.part"));
        let file = File::create(&part_path).map_err(|e| format!("无法创建目标文件: {e}"))?;

        self.active.insert(
            transfer_id,
            IncomingFile {
                file_name: safe_name,
                part_path,
                final_path,
                writer: BufWriter::with_capacity(256 * 1024, file),
                total_size,
                received: 0,
                expected_sha256: sha256,
                hasher: Sha256::new(),
                started_at: Instant::now(),
            },
        );
        Ok(())
    }

    /// Writes a buffered chunk and returns total bytes received plus optional completion outcome.
    pub fn on_chunk(
        &mut self,
        transfer_id: u64,
        offset: u64,
        data: &[u8],
    ) -> Result<ChunkApplyOutcome, String> {
        let entry = self
            .active
            .get_mut(&transfer_id)
            .ok_or_else(|| "未知的文件传输 ID".to_string())?;
        if offset != entry.received {
            return Err(format!(
                "文件分块偏移异常 (expected {}, got {offset})",
                entry.received
            ));
        }
        if entry.received.saturating_add(data.len() as u64) > entry.total_size {
            return Err("文件分块超出声明大小上限".to_string());
        }
        entry
            .writer
            .write_all(data)
            .map_err(|e| format!("写入文件失败: {e}"))?;
        entry.hasher.update(data);
        entry.received += data.len() as u64;

        let received = entry.received;
        if received >= entry.total_size {
            let mut done = self.active.remove(&transfer_id).unwrap();
            done.writer
                .flush()
                .map_err(|e| format!("刷新文件缓冲失败: {e}"))?;
            let file = done
                .writer
                .into_inner()
                .map_err(|e| format!("完成文件写入失败: {e}"))?;
            let _ = file.sync_all();
            drop(file);
            let actual: [u8; 32] = done.hasher.finalize().into();
            if actual == done.expected_sha256 {
                if let Err(e) = fs::rename(&done.part_path, &done.final_path) {
                    let _ = fs::remove_file(&done.part_path);
                    return Ok(ChunkApplyOutcome {
                        received_bytes: received,
                        completion: Some(TransferCompletion {
                            ok: false,
                            saved_path: String::new(),
                            message: format!("重命名文件失败: {e}"),
                        }),
                    });
                }
                let saved = done.final_path.to_string_lossy().into_owned();
                let secs = done.started_at.elapsed().as_secs_f64().max(0.001);
                let mbps = (done.total_size as f64 / (1024.0 * 1024.0)) / secs;
                return Ok(ChunkApplyOutcome {
                    received_bytes: received,
                    completion: Some(TransferCompletion {
                        ok: true,
                        saved_path: saved,
                        message: format!(
                            "已接收 {}（SHA-256 校验通过，{:.1} MB/s）",
                            done.file_name, mbps
                        ),
                    }),
                });
            } else {
                let _ = fs::remove_file(&done.part_path);
                return Ok(ChunkApplyOutcome {
                    received_bytes: received,
                    completion: Some(TransferCompletion {
                        ok: false,
                        saved_path: String::new(),
                        message: "SHA-256 完整性校验失败，文件已丢弃".into(),
                    }),
                });
            }
        }

        Ok(ChunkApplyOutcome {
            received_bytes: received,
            completion: None,
        })
    }

    pub fn on_cancel(&mut self, transfer_id: u64) {
        if let Some(inc) = self.active.remove(&transfer_id) {
            drop(inc.writer);
            let _ = fs::remove_file(&inc.part_path);
        }
    }
}

impl Drop for IncomingTransferManager {
    fn drop(&mut self) {
        for (_, inc) in self.active.drain() {
            drop(inc.writer);
            let _ = fs::remove_file(&inc.part_path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_blocks_path_traversal() {
        assert_eq!(sanitize_file_name("../../Windows/System32/cmd.exe"), "cmd.exe");
        assert_eq!(sanitize_file_name(r"C:\evil\..\report:2026?.pdf"), "report_2026_.pdf");
    }
}
