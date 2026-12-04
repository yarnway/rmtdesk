use std::fmt;
use std::str::FromStr;

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ProtoError;

/// Compact 9-digit numeric device identifier (`100 000 000`..=`999 999 999`)
/// deterministically derived from `SHA-256(Ed25519 pubkey)` for easy sharing and typing,
/// while full 256-bit Ed25519 signatures still authenticate every E2EE session handshake.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeviceId(pub u32);

impl DeviceId {
    pub const MIN: u32 = 100_000_000;
    pub const MAX: u32 = 999_999_999;

    pub fn from_public_key(pubkey: &[u8; 32]) -> Self {
        let hash = Sha256::digest(pubkey);
        let raw = u64::from_le_bytes(hash[..8].try_into().unwrap());
        let num = Self::MIN + (raw % 900_000_000) as u32;
        Self(num)
    }

    /// Returns the compact 9-digit string without spaces, e.g. `"482917305"`.
    pub fn to_compact(self) -> String {
        format!("{:09}", self.0)
    }

    /// Returns the human-friendly 3-3-3 grouped string, e.g. `"482 917 305"`.
    pub fn to_grouped(self) -> String {
        let s = self.to_compact();
        format!("{} {} {}", &s[0..3], &s[3..6], &s[6..9])
    }

    pub fn parse_flexible(input: &str) -> Result<Self, ProtoError> {
        let mut digits = 0;
        let mut num = 0;
        for ch in input.chars() {
            match ch {
                '0'..='9' if digits < 9 => {
                    num = num * 10 + (ch as u32 - '0' as u32);
                    digits += 1;
                }
                '-' | '_' => {}
                ch if ch.is_whitespace() => {}
                _ => return Err(ProtoError::InvalidDeviceId),
            }
        }
        if digits != 9 || !(Self::MIN..=Self::MAX).contains(&num) {
            return Err(ProtoError::InvalidDeviceId);
        }
        Ok(Self(num))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_compact())
    }
}

impl fmt::Debug for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceId({})", self.to_grouped())
    }
}

impl FromStr for DeviceId {
    type Err = ProtoError;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse_flexible(s)
    }
}

/// Persistent local device identity backed by an Ed25519 keypair.
pub struct DeviceIdentity {
    signing_key: SigningKey,
    device_id: DeviceId,
}

impl DeviceIdentity {
    pub fn generate() -> Self {
        let signing_key = SigningKey::generate(&mut OsRng);
        let pub_bytes = signing_key.verifying_key().to_bytes();
        let device_id = DeviceId::from_public_key(&pub_bytes);
        Self {
            signing_key,
            device_id,
        }
    }

    pub fn from_secret_bytes(secret: [u8; 32]) -> Self {
        let signing_key = SigningKey::from_bytes(&secret);
        let pub_bytes = signing_key.verifying_key().to_bytes();
        let device_id = DeviceId::from_public_key(&pub_bytes);
        Self {
            signing_key,
            device_id,
        }
    }

    pub fn to_secret_bytes(&self) -> [u8; 32] {
        self.signing_key.to_bytes()
    }

    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn public_key_hex(&self) -> String {
        let mut hex = String::with_capacity(64);
        for byte in self.public_key_bytes() {
            use std::fmt::Write as _;
            write!(hex, "{byte:02x}").expect("writing into String cannot fail");
        }
        hex
    }

    pub fn device_id(&self) -> DeviceId {
        self.device_id
    }

    pub fn sign(&self, message: &[u8]) -> [u8; 64] {
        self.signing_key.sign(message).to_bytes()
    }
}

pub fn verify_device_signature(
    expected_id: &DeviceId,
    public_key_bytes: &[u8; 32],
    message: &[u8],
    signature_bytes: &[u8; 64],
) -> Result<(), ProtoError> {
    let derived = DeviceId::from_public_key(public_key_bytes);
    if derived != *expected_id {
        return Err(ProtoError::DeviceIdMismatch);
    }
    let verifying_key = decode_device_public_key(public_key_bytes)?;
    let sig = Signature::from_bytes(signature_bytes);
    verifying_key
        .verify_strict(message, &sig)
        .map_err(|_| ProtoError::InvalidSignature)
}

/// Checks that an enrollment key can authenticate an Ed25519 device.
pub fn validate_device_public_key(public_key: &[u8; 32]) -> Result<(), ProtoError> {
    decode_device_public_key(public_key).map(drop)
}

fn decode_device_public_key(public_key: &[u8; 32]) -> Result<VerifyingKey, ProtoError> {
    let key = VerifyingKey::from_bytes(public_key).map_err(|_| ProtoError::InvalidPublicKey)?;
    if key.is_weak() {
        return Err(ProtoError::InvalidPublicKey);
    }
    Ok(key)
}
