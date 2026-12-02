pub mod abr;
pub mod fec;
pub mod file_transfer;
pub mod session_mgr;
pub mod signaling_client;
pub mod transport;
pub mod udp_channel;

use thiserror::Error;
use rmtdesk_ffi::FfiError;
use rmtdesk_proto::ProtoError;

#[derive(Debug, Error)]
pub enum NetError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Proto(#[from] ProtoError),
    #[error("native HAL error: {0}")]
    Ffi(#[from] FfiError),
    #[error("connection timed out")]
    Timeout,
    #[error("peer rejected connection: {0}")]
    Rejected(String),
    #[error("signaling error: {0}")]
    Signaling(String),
    #[error("session closed: {0}")]
    Closed(String),
}
