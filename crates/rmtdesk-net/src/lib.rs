pub mod abr;
pub mod cloud;
pub mod fec;
pub mod file_transfer;
mod heartbeat;
pub mod proxy;
pub mod session_mgr;
pub mod signaling_client;
mod tcp_framing;
pub mod transport;
pub mod udp_channel;
mod viewer_media;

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
    #[error("云服务拒绝设备注册")]
    CloudUnauthorized,
    #[error("{0}")]
    CloudPairForbidden(String),
    #[error("云服务 TLS 连接校验失败: {0}")]
    CloudTls(std::io::Error),
    #[error("未找到在线设备")]
    PeerOffline,
    #[error("session closed: {0}")]
    Closed(String),
}
