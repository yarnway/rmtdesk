use std::path::PathBuf;
use std::time::{Duration, Instant};

use rand::RngCore;
use tokio::io::AsyncReadExt;
use tokio::sync::{oneshot, watch};

use rmtdesk_proto::session::SessionMsg;

use crate::file_transfer::{
    prepare_file_sha256, FileTransferProgress, TransferStatus, FILE_CHUNK_SIZE,
};
use crate::transport::TransportSender;

pub(super) struct PreparedUpload {
    pub path: PathBuf,
    pub file_name: String,
    pub size_and_hash: std::io::Result<(u64, [u8; 32])>,
}

pub(super) struct ActiveUpload {
    pub transfer_id: u64,
    pub file_name: String,
    pub total_size: u64,
    pub acked_bytes: u64,
    pub started_at: Instant,
    pub accept_tx: Option<oneshot::Sender<Result<(), String>>>,
    pub ack_tx: watch::Sender<u64>,
    completion_tx: oneshot::Sender<()>,
    pub task: tokio::task::JoinHandle<()>,
}

#[derive(Default)]
pub(super) struct UploadCoordinator {
    pub pending: Option<tokio::task::JoinHandle<PreparedUpload>>,
    pub active: Option<ActiveUpload>,
}

impl UploadCoordinator {
    pub(super) async fn queue_file(
        &mut self,
        path: PathBuf,
        sender: &TransportSender,
        transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    ) {
        if let Some(task) = self.pending.take() {
            task.abort();
        }
        if let Some(prev) = self.active.take() {
            prev.task.abort();
            let _ = prev.task.await;
            // An in-flight frame finishes before FileCancel, so the receiver can
            // release its temporary file without disrupting the session stream.
            let _ = sender
                .send_control(&SessionMsg::FileCancel {
                    transfer_id: prev.transfer_id,
                })
                .await;
            finish_interrupted(transfer_tx, prev.transfer_id, TransferStatus::Cancelled);
        }
        self.pending = Some(tokio::spawn(async move {
            let file_name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file.bin")
                .to_owned();
            let size_and_hash = prepare_file_sha256(&path).await;
            PreparedUpload {
                path,
                file_name,
                size_and_hash,
            }
        }));
    }

    pub(super) async fn start_prepared(
        &mut self,
        file: PreparedUpload,
        sender: &TransportSender,
        transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    ) {
        self.active = start_file_upload_offer(file, sender, transfer_tx).await;
    }

    pub(super) fn on_accept(&mut self, transfer_id: u64, accepted: bool, reason: String) {
        if let Some(ref mut up) = self.active {
            if up.transfer_id == transfer_id {
                if let Some(tx) = up.accept_tx.take() {
                    let _ = tx.send(if accepted { Ok(()) } else { Err(reason) });
                }
            }
        }
    }

    pub(super) fn on_ack(
        &mut self,
        transfer_id: u64,
        received_bytes: u64,
        transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    ) {
        if let Some(ref mut up) = self.active {
            if up.transfer_id == transfer_id
                && received_bytes > up.acked_bytes
                && received_bytes <= up.total_size
            {
                up.acked_bytes = received_bytes;
                let _ = up.ack_tx.send(received_bytes);
                let secs = up.started_at.elapsed().as_secs_f32().max(0.05);
                let speed_mbps = (received_bytes as f32 / (1024.0 * 1024.0)) / secs;
                transfer_tx.send_if_modified(|current| {
                    let Some(progress) = current.as_mut().filter(|progress| {
                        progress.transfer_id == transfer_id
                            && matches!(progress.status, TransferStatus::Transferring)
                    }) else {
                        return false;
                    };
                    progress.transferred_bytes = received_bytes;
                    progress.speed_mbps = speed_mbps;
                    true
                });
            }
        }
    }

    pub(super) fn on_complete(
        &mut self,
        transfer_id: u64,
        ok: bool,
        saved_path: String,
        message: String,
        transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    ) {
        if let Some(up) = self.active.take_if(|u| u.transfer_id == transfer_id) {
            if ok {
                let _ = up.completion_tx.send(());
            } else {
                up.task.abort();
            }
            let secs = up.started_at.elapsed().as_secs_f32().max(0.05);
            let speed_mbps = (up.total_size as f32 / (1024.0 * 1024.0)) / secs;
            let _ = transfer_tx.send(Some(FileTransferProgress {
                transfer_id,
                file_name: up.file_name,
                is_upload: true,
                transferred_bytes: if ok { up.total_size } else { up.acked_bytes },
                total_bytes: up.total_size,
                speed_mbps,
                status: if ok {
                    TransferStatus::Completed(if saved_path.is_empty() {
                        message
                    } else {
                        format!("{message} -> {saved_path}")
                    })
                } else {
                    TransferStatus::Failed(message)
                },
            }));
        }
    }

    pub(super) async fn shutdown(
        &mut self,
        transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    ) {
        if let Some(up) = self.active.take() {
            up.task.abort();
            let _ = up.task.await;
            finish_interrupted(
                transfer_tx,
                up.transfer_id,
                TransferStatus::Failed("连接中断，文件未传完".into()),
            );
        }
        if let Some(task) = self.pending.take() {
            task.abort();
        }
    }
}

fn finish_interrupted(
    transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    transfer_id: u64,
    status: TransferStatus,
) {
    transfer_tx.send_if_modified(|progress| {
        if let Some(progress) = progress.as_mut().filter(|p| {
            p.transfer_id == transfer_id && matches!(p.status, TransferStatus::Transferring)
        }) {
            progress.status = status;
            true
        } else {
            false
        }
    });
}

async fn await_save_confirmation(
    completion: oneshot::Receiver<()>,
    deadline: Duration,
    transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
    transfer_id: u64,
) -> bool {
    if tokio::time::timeout(deadline, completion).await.is_ok() {
        return false;
    }
    finish_interrupted(
        transfer_tx,
        transfer_id,
        TransferStatus::Failed("等待远端保存确认超时".into()),
    );
    true
}

fn emit_failed(
    tx_prog: &watch::Sender<Option<FileTransferProgress>>,
    transfer_id: u64,
    file_name: String,
    transferred_bytes: u64,
    total_bytes: u64,
    reason: impl Into<String>,
) {
    let _ = tx_prog.send(Some(FileTransferProgress {
        transfer_id,
        file_name,
        is_upload: true,
        transferred_bytes,
        total_bytes,
        speed_mbps: 0.0,
        status: TransferStatus::Failed(reason.into()),
    }));
}

async fn start_file_upload_offer(
    file: PreparedUpload,
    sender: &TransportSender,
    transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
) -> Option<ActiveUpload> {
    let PreparedUpload {
        path,
        file_name,
        size_and_hash,
    } = file;
    let transfer_id = rand::rngs::OsRng.next_u64().max(1);
    let (total_size, sha256) = match size_and_hash {
        Ok(v) => v,
        Err(error) => {
            let reason = if error.kind() == std::io::ErrorKind::FileTooLarge {
                "文件超过单文件 2 GiB 传输上限"
            } else {
                "无法读取本地文件"
            };
            emit_failed(transfer_tx, transfer_id, file_name, 0, 0, reason);
            return None;
        }
    };

    let _ = transfer_tx.send(Some(FileTransferProgress {
        transfer_id,
        file_name: file_name.clone(),
        is_upload: true,
        transferred_bytes: 0,
        total_bytes: total_size,
        speed_mbps: 0.0,
        status: TransferStatus::Transferring,
    }));

    if sender
        .send_control(&SessionMsg::FileOffer {
            transfer_id,
            file_name: file_name.clone(),
            total_size,
            sha256,
        })
        .await
        .is_err()
    {
        emit_failed(
            transfer_tx,
            transfer_id,
            file_name,
            0,
            total_size,
            "发送文件请求失败",
        );
        return None;
    }

    let (accept_tx, accept_rx) = oneshot::channel::<Result<(), String>>();
    let (ack_tx, mut ack_rx) = watch::channel::<u64>(0);
    let (completion_tx, completion_rx) = oneshot::channel();

    let sender_c = sender.clone();
    let tx_prog = transfer_tx.clone();
    let fname_c = file_name.clone();

    let task = tokio::spawn(async move {
        match tokio::time::timeout(Duration::from_secs(15), accept_rx).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(reason))) => {
                emit_failed(&tx_prog, transfer_id, fname_c, 0, total_size, reason);
                return;
            }
            _ => {
                let _ = sender_c
                    .send_control(&SessionMsg::FileCancel { transfer_id })
                    .await;
                emit_failed(
                    &tx_prog,
                    transfer_id,
                    fname_c,
                    0,
                    total_size,
                    "等待接收确认超时",
                );
                return;
            }
        }

        let mut file = match tokio::fs::File::open(&path).await {
            Ok(f) => f,
            Err(_) => {
                let _ = sender_c
                    .send_control(&SessionMsg::FileCancel { transfer_id })
                    .await;
                emit_failed(
                    &tx_prog,
                    transfer_id,
                    fname_c,
                    0,
                    total_size,
                    "无法打开本地文件",
                );
                return;
            }
        };
        if total_size == 0 {
            if sender_c
                .send_control(&SessionMsg::FileChunk {
                    transfer_id,
                    offset: 0,
                    data: Vec::new(),
                })
                .await
                .is_err()
            {
                emit_failed(&tx_prog, transfer_id, fname_c, 0, 0, "发送文件失败");
                return;
            }
        }
        let mut buf = vec![0u8; FILE_CHUNK_SIZE.min(total_size as usize)];
        let mut offset = 0u64;
        let max_in_flight = (FILE_CHUNK_SIZE * 4) as u64;

        while offset < total_size {
            let mut acked = *ack_rx.borrow_and_update();
            // Windowed flow control: never let bulk file transfer starve 60fps video/input
            while offset.saturating_sub(acked) >= max_in_flight {
                match tokio::time::timeout(Duration::from_secs(15), ack_rx.changed()).await {
                    Ok(Ok(())) => acked = *ack_rx.borrow_and_update(),
                    _ => {
                        let _ = sender_c
                            .send_control(&SessionMsg::FileCancel { transfer_id })
                            .await;
                        emit_failed(
                            &tx_prog,
                            transfer_id,
                            fname_c,
                            offset,
                            total_size,
                            "文件传输确认超时",
                        );
                        return;
                    }
                }
            }

            let max_read = ((total_size - offset) as usize).min(buf.len());
            let n = match file.read(&mut buf[..max_read]).await {
                Ok(n) => n,
                Err(_) => {
                    let _ = sender_c
                        .send_control(&SessionMsg::FileCancel { transfer_id })
                        .await;
                    emit_failed(
                        &tx_prog,
                        transfer_id,
                        fname_c,
                        offset,
                        total_size,
                        "读取本地文件失败",
                    );
                    return;
                }
            };
            if n == 0 {
                let _ = sender_c
                    .send_control(&SessionMsg::FileCancel { transfer_id })
                    .await;
                emit_failed(
                    &tx_prog,
                    transfer_id,
                    fname_c,
                    offset,
                    total_size,
                    "文件在传输过程中被修改",
                );
                return;
            }
            let chunk = buf[..n].to_vec();
            if sender_c
                .send_control(&SessionMsg::FileChunk {
                    transfer_id,
                    offset,
                    data: chunk,
                })
                .await
                .is_err()
            {
                emit_failed(
                    &tx_prog,
                    transfer_id,
                    fname_c,
                    offset,
                    total_size,
                    "发送文件数据中断",
                );
                return;
            }
            offset += n as u64;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }

        if await_save_confirmation(
            completion_rx,
            Duration::from_secs(30),
            &tx_prog,
            transfer_id,
        )
        .await
        {
            let _ = sender_c
                .send_control(&SessionMsg::FileCancel { transfer_id })
                .await;
        }
    });

    Some(ActiveUpload {
        transfer_id,
        file_name,
        total_size,
        acked_bytes: 0,
        started_at: Instant::now(),
        accept_tx: Some(accept_tx),
        ack_tx,
        completion_tx,
        task,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn missing_save_receipt_times_out_and_late_ack_keeps_failure() {
        let transfer_id = 17;
        let (transfer_tx, progress) = watch::channel(Some(FileTransferProgress {
            transfer_id,
            file_name: "example.txt".into(),
            is_upload: true,
            transferred_bytes: 0,
            total_bytes: 32,
            speed_mbps: 0.0,
            status: TransferStatus::Transferring,
        }));
        let (completion_tx, completion_rx) = oneshot::channel();
        let mut uploads = UploadCoordinator {
            pending: None,
            active: Some(ActiveUpload {
                transfer_id,
                file_name: "example.txt".into(),
                total_size: 32,
                acked_bytes: 0,
                started_at: Instant::now(),
                accept_tx: None,
                ack_tx: watch::channel(0).0,
                completion_tx,
                task: tokio::spawn(async {}),
            }),
        };

        assert!(
            await_save_confirmation(
                completion_rx,
                Duration::from_millis(5),
                &transfer_tx,
                transfer_id,
            )
            .await
        );
        uploads.on_ack(transfer_id, 32, &transfer_tx);
        assert!(matches!(
            progress.borrow().as_ref().unwrap().status,
            TransferStatus::Failed(_)
        ));
    }
}
