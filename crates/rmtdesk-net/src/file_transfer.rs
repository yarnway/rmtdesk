use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

pub const FILE_CHUNK_SIZE: usize = 48 * 1024; // 48 KiB per chunk (friendly to interactive video latency)
pub const MAX_TRANSFER_FILE_SIZE: u64 = 2 * 1024 * 1024 * 1024; // 2 GiB safety limit
const MAX_ACTIVE_TRANSFERS: usize = 8;
const STALE_TRANSFER_TIMEOUT: Duration = Duration::from_secs(120);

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
    if let Some(profile) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        return PathBuf::from(profile).join("Downloads").join("RMTDesk");
    }
    std::env::temp_dir().join("RMTDesk-Files")
}

fn is_windows_reserved_stem(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Sanitizes remote file name to prevent any path traversal or Windows device-name attacks.
pub fn sanitize_file_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("received_file.bin");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            other => other,
        })
        .collect();
    let mut trimmed = cleaned
        .trim_matches(|c: char| c.is_whitespace() || c == '.')
        .to_string();
    if trimmed.is_empty() {
        return "received_file.bin".to_string();
    }
    // Leave room for the collision suffix on filesystems with a byte limit per name.
    const MAX_NAME_BYTES: usize = 180;
    if trimmed.len() > MAX_NAME_BYTES {
        let p = Path::new(&trimmed);
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("");
        let ext_part = if !ext.is_empty() && ext.len() <= 16 {
            format!(".{ext}")
        } else {
            String::new()
        };
        let mut stem_end = MAX_NAME_BYTES - ext_part.len();
        while !trimmed.is_char_boundary(stem_end) {
            stem_end -= 1;
        }
        let stem = &trimmed[..stem_end];
        trimmed = format!(
            "{}{}",
            stem.trim_end_matches(|c: char| c.is_whitespace() || c == '.'),
            ext_part
        );
    }
    let first_component = trimmed
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches(' ');
    if is_windows_reserved_stem(first_component) {
        trimmed = format!("_{trimmed}");
    }
    if trimmed.is_empty() {
        "received_file.bin".to_string()
    } else {
        trimmed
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

pub(crate) async fn prepare_file_sha256(path: &Path) -> std::io::Result<(u64, [u8; 32])> {
    use tokio::io::AsyncReadExt;

    let mut file = tokio::fs::File::open(path).await?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    let mut total = 0u64;
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            return Ok((total, hasher.finalize().into()));
        }
        total += count as u64;
        if total > MAX_TRANSFER_FILE_SIZE {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        hasher.update(&buffer[..count]);
    }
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
    receive_dir: PathBuf,
    writer: BufWriter<tempfile::NamedTempFile>,
    total_size: u64,
    received: u64,
    expected_sha256: [u8; 32],
    hasher: Sha256,
    started_at: Instant,
}

#[derive(Default)]
pub struct IncomingTransferManager {
    active: HashMap<u64, IncomingFile>,
}

impl IncomingTransferManager {
    pub fn on_offer(
        &mut self,
        receive_dir: PathBuf,
        transfer_id: u64,
        raw_name: &str,
        total_size: u64,
        sha256: [u8; 32],
    ) -> Result<(), String> {
        if total_size > MAX_TRANSFER_FILE_SIZE {
            return Err("文件超过单文件 2 GiB 传输上限".into());
        }
        self.active
            .retain(|_, f| f.started_at.elapsed() < STALE_TRANSFER_TIMEOUT);
        if self.active.contains_key(&transfer_id) {
            return Err("传输已存在".into());
        }
        if self.active.len() >= MAX_ACTIVE_TRANSFERS {
            return Err("同时接收的文件数量已达上限".into());
        }
        fs::create_dir_all(&receive_dir).map_err(|e| format!("无法访问接收目录: {e}"))?;
        let safe_name = sanitize_file_name(raw_name);
        let file = tempfile::Builder::new()
            .prefix(".rmtdesk-")
            .suffix(".part")
            .tempfile_in(&receive_dir)
            .map_err(|e| format!("无法在接收目录创建文件: {e}"))?;

        self.active.insert(
            transfer_id,
            IncomingFile {
                file_name: safe_name,
                receive_dir,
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
        entry.started_at = Instant::now();

        let received = entry.received;
        if received >= entry.total_size {
            let mut done = self.active.remove(&transfer_id).unwrap();
            done.writer
                .flush()
                .map_err(|e| format!("刷新文件缓冲失败: {e}"))?;
            let mut file = done
                .writer
                .into_inner()
                .map_err(|e| format!("完成文件写入失败: {e}"))?;
            file.as_file()
                .sync_all()
                .map_err(|e| format!("保存文件失败: {e}"))?;
            let actual: [u8; 32] = done.hasher.finalize().into();
            if actual == done.expected_sha256 {
                let mut saved_final: Option<PathBuf> = None;
                for _attempt in 0..64 {
                    let candidate = unique_dest_path(&done.receive_dir, &done.file_name);
                    match file.persist_noclobber(&candidate) {
                        Ok(_) => {
                            saved_final = Some(candidate);
                            break;
                        }
                        Err(err) if err.error.kind() == std::io::ErrorKind::AlreadyExists => {
                            file = err.file;
                        }
                        Err(err) => {
                            return Ok(ChunkApplyOutcome {
                                received_bytes: received,
                                completion: Some(TransferCompletion {
                                    ok: false,
                                    saved_path: String::new(),
                                    message: format!("保存接收文件失败: {err}"),
                                }),
                            });
                        }
                    }
                }
                let Some(final_path) = saved_final else {
                    return Ok(ChunkApplyOutcome {
                        received_bytes: received,
                        completion: Some(TransferCompletion {
                            ok: false,
                            saved_path: String::new(),
                            message: "保存接收文件失败: 目标文件名冲突".into(),
                        }),
                    });
                };
                let saved = final_path.to_string_lossy().into_owned();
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
        self.active.remove(&transfer_id);
    }
}

/// Async-friendly wrapper that offloads blocking file creation, fsync, and atomic rename to Tokio's blocking pool.
#[derive(Clone, Default)]
pub struct AsyncIncomingTransfers {
    inner: Arc<Mutex<IncomingTransferManager>>,
}

impl AsyncIncomingTransfers {
    pub async fn on_offer(
        &self,
        receive_dir: PathBuf,
        transfer_id: u64,
        raw_name: String,
        total_size: u64,
        sha256: [u8; 32],
    ) -> Result<(), String> {
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let mut mgr = inner
                .lock()
                .map_err(|_| "文件接收管理器不可用".to_string())?;
            mgr.on_offer(receive_dir, transfer_id, &raw_name, total_size, sha256)
        })
        .await
        .map_err(|e| format!("文件接收任务失败: {e}"))?
    }

    pub async fn on_chunk(
        &self,
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<ChunkApplyOutcome, String> {
        let inner = Arc::clone(&self.inner);
        tokio::task::spawn_blocking(move || {
            let mut mgr = inner
                .lock()
                .map_err(|_| "文件接收管理器不可用".to_string())?;
            mgr.on_chunk(transfer_id, offset, &data)
        })
        .await
        .map_err(|e| format!("文件写入任务失败: {e}"))?
    }

    pub async fn on_cancel(&self, transfer_id: u64) {
        let inner = Arc::clone(&self.inner);
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut mgr) = inner.lock() {
                mgr.on_cancel(transfer_id);
            }
        })
        .await;
    }

    pub async fn cancel_all(&self) {
        let inner = Arc::clone(&self.inner);
        let _ = tokio::task::spawn_blocking(move || {
            if let Ok(mut manager) = inner.lock() {
                manager.active.clear();
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_blocks_path_traversal() {
        assert_eq!(
            sanitize_file_name("../../Windows/System32/cmd.exe"),
            "cmd.exe"
        );
        assert_eq!(
            sanitize_file_name(r"C:\evil\..\report:2026?.pdf"),
            "report_2026_.pdf"
        );
        assert_eq!(sanitize_file_name("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_file_name("con .archive.txt"), "_con .archive.txt");
        assert_eq!(sanitize_file_name("a ."), "a");
    }

    #[test]
    fn long_unicode_names_fit_a_filesystem_component_and_preserve_extension() {
        let name = sanitize_file_name(&format!("{}.pdf", "档".repeat(100)));
        assert!(name.len() <= 180);
        assert!(name.ends_with(".pdf"));
    }

    #[test]
    fn concurrent_transfers_keep_distinct_files_and_their_original_folder() {
        let directory = tempfile::tempdir().unwrap();
        let other = directory.path().join("接收 文件");
        let mut transfers = IncomingTransferManager::default();
        let digest = Sha256::digest(b"test").into();

        for (id, folder) in [(1, directory.path()), (2, directory.path()), (3, &other)] {
            transfers
                .on_offer(folder.to_owned(), id, "report.txt", 4, digest)
                .unwrap();
        }
        for id in [3, 1, 2] {
            let result = transfers.on_chunk(id, 0, b"test").unwrap();
            assert!(result.completion.unwrap().ok);
        }
        for path in [
            directory.path().join("report.txt"),
            directory.path().join("report (1).txt"),
            other.join("report.txt"),
        ] {
            assert_eq!(fs::read(path).unwrap(), b"test");
        }
    }

    #[tokio::test]
    async fn revoking_file_access_discards_partial_files() {
        let directory = tempfile::tempdir().unwrap();
        let transfers = AsyncIncomingTransfers::default();
        let digest = Sha256::digest(b"test").into();
        transfers
            .on_offer(
                directory.path().to_owned(),
                1,
                "report.txt".into(),
                4,
                digest,
            )
            .await
            .unwrap();
        transfers.on_chunk(1, 0, b"te".to_vec()).await.unwrap();
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 1);
        transfers.cancel_all().await;
        assert!(transfers.on_chunk(1, 2, b"st".to_vec()).await.is_err());
        assert_eq!(fs::read_dir(directory.path()).unwrap().count(), 0);
    }
}
