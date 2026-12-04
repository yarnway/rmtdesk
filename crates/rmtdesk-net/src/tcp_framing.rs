use std::{io::IoSlice, time::Duration};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::Instant;

use crate::NetError;

pub struct TcpFrameReader<R> {
    reader: R,
    header: [u8; 4],
    header_read: usize,
    payload: Vec<u8>,
    payload_read: usize,
    max_frame_len: usize,
}

impl<R: AsyncRead + Unpin> TcpFrameReader<R> {
    pub(crate) fn new(reader: R, max_frame_len: usize) -> Self {
        Self {
            reader,
            header: [0; 4],
            header_read: 0,
            payload: Vec::new(),
            payload_read: 0,
            max_frame_len,
        }
    }

    // The session selects between incoming frames, local commands and timers. Keep
    // progress in the reader so cancelling a pending recv does not lose bytes.
    pub(crate) async fn recv(&mut self) -> Result<Vec<u8>, NetError> {
        while self.header_read < self.header.len() {
            self.header_read +=
                read_some(&mut self.reader, &mut self.header[self.header_read..]).await?;
        }
        if self.payload.is_empty() {
            let len = u32::from_be_bytes(self.header) as usize;
            if len == 0 || len > self.max_frame_len {
                return Err(NetError::Proto(rmtdesk_proto::ProtoError::FrameTooLarge(
                    len,
                )));
            }
            self.payload.resize(len, 0);
        }
        while self.payload_read < self.payload.len() {
            self.payload_read +=
                read_some(&mut self.reader, &mut self.payload[self.payload_read..]).await?;
        }
        self.header_read = 0;
        self.payload_read = 0;
        Ok(std::mem::take(&mut self.payload))
    }
}

async fn read_some(
    reader: &mut (impl AsyncRead + Unpin),
    buffer: &mut [u8],
) -> std::io::Result<usize> {
    let read = reader.read(buffer).await?;
    if read == 0 {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(read)
}

pub(crate) struct TcpFrameWriter<W> {
    writer: W,
    max_frame_len: usize,
    write_timeout: Duration,
    pending: Option<PendingFrame>,
    failed: bool,
}

struct PendingFrame {
    header: [u8; 4],
    payload: Vec<u8>,
    written: usize,
    deadline: Instant,
}

impl<W: AsyncWrite + Unpin> TcpFrameWriter<W> {
    pub(crate) fn new(writer: W, max_frame_len: usize, write_timeout: Duration) -> Self {
        Self {
            writer,
            max_frame_len,
            write_timeout,
            pending: None,
            failed: false,
        }
    }

    pub(crate) async fn send(&mut self, payload: Vec<u8>) -> Result<(), NetError> {
        if payload.is_empty() || payload.len() > self.max_frame_len {
            return Err(rmtdesk_proto::ProtoError::FrameTooLarge(payload.len()).into());
        }
        self.flush_pending().await?;
        self.pending = Some(PendingFrame {
            header: (payload.len() as u32).to_be_bytes(),
            payload,
            written: 0,
            deadline: Instant::now() + self.write_timeout,
        });
        self.flush_pending().await
    }

    async fn flush_pending(&mut self) -> Result<(), NetError> {
        if self.failed {
            return Err(NetError::Closed("TCP stream write failed".into()));
        }
        let Some(frame) = &mut self.pending else {
            return Ok(());
        };
        // The writer owns the frame and its offset across cancellation, including partial headers.
        let result = tokio::time::timeout_at(frame.deadline, async {
            let header_len = frame.header.len();
            while frame.written < header_len + frame.payload.len() {
                let bytes = if frame.written < header_len && self.writer.is_write_vectored() {
                    let slices = [
                        IoSlice::new(&frame.header[frame.written..]),
                        IoSlice::new(&frame.payload),
                    ];
                    self.writer.write_vectored(&slices).await?
                } else if frame.written < header_len {
                    self.writer.write(&frame.header[frame.written..]).await?
                } else {
                    self.writer
                        .write(&frame.payload[frame.written - header_len..])
                        .await?
                };
                if bytes == 0 {
                    return Err(std::io::ErrorKind::WriteZero.into());
                }
                frame.written += bytes;
            }
            self.writer.flush().await
        })
        .await;
        self.pending = None;
        let error = match result {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(error)) => error.into(),
            Err(_) => NetError::Timeout,
        };
        self.failed = true;
        let _ = tokio::time::timeout(Duration::from_secs(2), self.writer.shutdown()).await;
        Err(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn keeps_partial_header_and_payload_after_cancellation() {
        let (mut writer, stream) = tokio::io::duplex(32);
        let mut reader = TcpFrameReader::new(stream, 32);
        let deadline = Duration::from_millis(5);
        writer.write_all(&[0, 0]).await.unwrap();
        assert!(tokio::time::timeout(deadline, reader.recv()).await.is_err());
        writer.write_all(&[0, 3, b'a']).await.unwrap();
        assert!(tokio::time::timeout(deadline, reader.recv()).await.is_err());
        writer.write_all(b"bc\x00\x00\x00\x01d").await.unwrap();
        assert_eq!(reader.recv().await.unwrap(), b"abc");
        assert_eq!(reader.recv().await.unwrap(), b"d");
    }

    #[tokio::test]
    async fn cancelled_write_finishes_its_frame_before_the_next_one() {
        for capacity in [2, 6] {
            let (stream, peer) = tokio::io::duplex(capacity);
            let mut writer = TcpFrameWriter::new(stream, 64, Duration::from_secs(1));
            let mut reader = TcpFrameReader::new(peer, 64);
            let cancelled = tokio::time::timeout(
                Duration::from_millis(10),
                writer.send(b"first frame".to_vec()),
            )
            .await;
            assert!(cancelled.is_err());
            let (sent, received) = tokio::join!(writer.send(b"next".to_vec()), async {
                assert_eq!(reader.recv().await.unwrap(), b"first frame");
                reader.recv().await.unwrap()
            });
            sent.unwrap();
            assert_eq!(received, b"next");
        }
    }
}
