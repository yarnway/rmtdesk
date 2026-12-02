pub mod audio;
pub mod crypto;
pub mod identity;
pub mod invite;
pub mod session;
pub mod signaling;

use thiserror::Error;

pub const PROTOCOL_VERSION: u16 = 1;
pub const MAX_FRAME_LEN: usize = 8 * 1024 * 1024; // 8 MiB max single wire message

#[derive(Debug, Error)]
pub enum ProtoError {
    #[error("invalid device id format")]
    InvalidDeviceId,
    #[error("invalid public key")]
    InvalidPublicKey,
    #[error("device id does not match public key")]
    DeviceIdMismatch,
    #[error("signature verification failed")]
    InvalidSignature,
    #[error("encryption failed")]
    EncryptError,
    #[error("decryption or authentication failed")]
    DecryptError,
    #[error("replayed or out-of-window sequence number: {0}")]
    ReplayDetected(u64),
    #[error("frame too large: {0} bytes")]
    FrameTooLarge(usize),
    #[error("serialization error: {0}")]
    Codec(#[from] bincode::Error),
}
