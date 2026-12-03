pub mod audio;
pub mod crypto;
pub mod identity;
pub mod invite;
pub mod session;
pub mod signaling;

use std::time::{SystemTime, UNIX_EPOCH};

use bincode::Options;
use thiserror::Error;

pub const MAX_FRAME_LEN: usize = 8 * 1024 * 1024; // 8 MiB max single wire message

/// Deserializes a bincode payload (fixint encoding) with strict byte-size and trailing-byte bounds.
pub fn deserialize_bounded<T: serde::de::DeserializeOwned>(
    bytes: &[u8],
    limit: usize,
) -> Result<T, ProtoError> {
    if bytes.len() > limit {
        return Err(ProtoError::FrameTooLarge(bytes.len()));
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .reject_trailing_bytes()
        .with_limit(limit as u64)
        .deserialize(bytes)
        .map_err(ProtoError::from)
}

/// Current Unix epoch timestamp in milliseconds.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserialize_bounded_roundtrip_and_limits() {
        let msg = vec![1u8, 2, 3, 4];
        let encoded = bincode::serialize(&msg).unwrap();
        let decoded: Vec<u8> = deserialize_bounded(&encoded, 64).unwrap();
        assert_eq!(decoded, msg);

        // Trailing bytes must be rejected
        let mut with_trailing = encoded.clone();
        with_trailing.push(0x99);
        assert!(deserialize_bounded::<Vec<u8>>(&with_trailing, 64).is_err());

        // Crafted u64::MAX Vec length prefix must fail safely without OOM
        let crafted = u64::MAX.to_le_bytes();
        assert!(deserialize_bounded::<Vec<u8>>(&crafted, 256).is_err());
    }
}
