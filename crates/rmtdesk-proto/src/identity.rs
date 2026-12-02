use std::fmt;
use std::str::FromStr;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::ProtoError;

/// Cryptographically bound 80-bit device identifier derived from SHA-256(Ed25519 pubkey)[0..10].
/// Displayed as 20 lowercase hex characters grouped in blocks of 4: `a1b2 c3d4 e5f6 7890 abcd`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DeviceId(pub [u8; 10]);

impl DeviceId {
    pub fn from_public_key(pubkey: &[u8; 32]) -> Self {
        let hash = Sha256::digest(pubkey);
        let mut bytes = [0u8; 10];
        bytes.copy_from_slice(&hash[..10]);
        Self(bytes)
    }

    pub fn to_hex(&self) -> String {
        let mut s = String::with_capacity(20);
        for b in self.0 {
            use fmt::Write;
            let _ = write!(&mut s, "{:02x}", b);
        }
        s
    }

    pub fn to_grouped(&self) -> String {
        let hex = self.to_hex();
        format!(
            "{} {} {} {} {}",
            &hex[0..4],
            &hex[4..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20]
        )
    }

    pub fn parse_flexible(input: &str) -> Result<Self, ProtoError> {
        let clean: String = input
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '-')
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if clean.len() != 20 {
            return Err(ProtoError::InvalidDeviceId);
        }
        let mut out = [0u8; 10];
        for i in 0..10 {
            out[i] = u8::from_str_radix(&clean[i * 2..i * 2 + 2], 16)
                .map_err(|_| ProtoError::InvalidDeviceId)?;
        }
        Ok(Self(out))
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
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
    let verifying_key =
        VerifyingKey::from_bytes(public_key_bytes).map_err(|_| ProtoError::InvalidPublicKey)?;
    let sig = Signature::from_bytes(signature_bytes);
    verifying_key
        .verify(message, &sig)
        .map_err(|_| ProtoError::InvalidSignature)
}
