use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};

use crate::identity::DeviceId;
use crate::ProtoError;

const HANDSHAKE_DOMAIN: &[u8] = b"rmtdesk-e2e-v1";
const KEY_INFO_VIEWER_TO_HOST: &[u8] = b"rmtdesk-key-v2h-v1";
const KEY_INFO_HOST_TO_VIEWER: &[u8] = b"rmtdesk-key-h2v-v1";

pub struct EphemeralKeyPair {
    secret: StaticSecret,
    pub public: [u8; 32],
    pub nonce: [u8; 32],
}

impl EphemeralKeyPair {
    pub fn generate() -> Self {
        let secret = StaticSecret::random_from_rng(OsRng);
        let public = X25519PublicKey::from(&secret).to_bytes();
        let mut nonce = [0u8; 32];
        OsRng.fill_bytes(&mut nonce);
        Self {
            secret,
            public,
            nonce,
        }
    }

    pub fn diffie_hellman(&self, peer_public: &[u8; 32]) -> [u8; 32] {
        let peer = X25519PublicKey::from(*peer_public);
        self.secret.diffie_hellman(&peer).to_bytes()
    }
}

/// Builds the exact transcript signed by the Host's persistent Ed25519 key.
pub fn build_handshake_transcript(
    target_device_id: &DeviceId,
    viewer_ephemeral_pk: &[u8; 32],
    host_ephemeral_pk: &[u8; 32],
    viewer_nonce: &[u8; 32],
    host_nonce: &[u8; 32],
) -> Vec<u8> {
    let mut buf = Vec::with_capacity(HANDSHAKE_DOMAIN.len() + 4 + 32 * 4);
    buf.extend_from_slice(HANDSHAKE_DOMAIN);
    buf.extend_from_slice(&target_device_id.0.to_le_bytes());
    buf.extend_from_slice(viewer_ephemeral_pk);
    buf.extend_from_slice(host_ephemeral_pk);
    buf.extend_from_slice(viewer_nonce);
    buf.extend_from_slice(host_nonce);
    buf
}

/// 64-packet sliding window anti-replay filter (supports out-of-order UDP datagrams safely).
#[derive(Default)]
struct ReplayWindow {
    highest: u64,
    initialized: bool,
    bitmap: u64,
}

impl ReplayWindow {
    fn check_and_mark(&mut self, seq: u64) -> bool {
        if !self.initialized {
            self.initialized = true;
            self.highest = seq;
            self.bitmap = 1;
            return true;
        }
        if seq > self.highest {
            let shift = seq - self.highest;
            if shift >= 64 {
                self.bitmap = 1;
            } else {
                self.bitmap = (self.bitmap << shift) | 1;
            }
            self.highest = seq;
            true
        } else {
            let diff = self.highest - seq;
            if diff >= 64 {
                return false;
            }
            let mask = 1u64 << diff;
            if (self.bitmap & mask) != 0 {
                return false;
            }
            self.bitmap |= mask;
            true
        }
    }
}

/// Authenticated directional ChaCha20-Poly1305 session cipher with anti-replay protection.
pub struct SessionCipher {
    tx: ChaCha20Poly1305,
    rx: ChaCha20Poly1305,
    tx_dir: u8,
    rx_dir: u8,
    tx_seq: u64,
    rx_window: ReplayWindow,
}

impl SessionCipher {
    pub fn derive(
        shared_secret: &[u8; 32],
        viewer_nonce: &[u8; 32],
        host_nonce: &[u8; 32],
        is_host: bool,
    ) -> Self {
        let mut salt = [0u8; 64];
        salt[..32].copy_from_slice(viewer_nonce);
        salt[32..].copy_from_slice(host_nonce);

        let hk = Hkdf::<Sha256>::new(Some(&salt), shared_secret);
        let mut v2h = [0u8; 32];
        let mut h2v = [0u8; 32];
        hk.expand(KEY_INFO_VIEWER_TO_HOST, &mut v2h)
            .expect("32-byte key expand");
        hk.expand(KEY_INFO_HOST_TO_VIEWER, &mut h2v)
            .expect("32-byte key expand");

        let (tx_key, rx_key, tx_dir, rx_dir) = if is_host {
            (h2v, v2h, 0x02u8, 0x01u8)
        } else {
            (v2h, h2v, 0x01u8, 0x02u8)
        };

        Self {
            tx: ChaCha20Poly1305::new(Key::from_slice(&tx_key)),
            rx: ChaCha20Poly1305::new(Key::from_slice(&rx_key)),
            tx_dir,
            rx_dir,
            tx_seq: 1,
            rx_window: ReplayWindow::default(),
        }
    }

    fn make_nonce(dir: u8, seq: u64) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[0] = dir;
        n[4..12].copy_from_slice(&seq.to_le_bytes());
        n
    }

    /// Encrypts plaintext into `[seq: u64 LE][ciphertext + 16-byte Poly1305 tag]`.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, ProtoError> {
        let seq = self.tx_seq;
        self.tx_seq = self.tx_seq.checked_add(1).ok_or(ProtoError::EncryptError)?;
        let nonce_bytes = Self::make_nonce(self.tx_dir, seq);
        let ct = self
            .tx
            .encrypt(Nonce::from_slice(&nonce_bytes), plaintext)
            .map_err(|_| ProtoError::EncryptError)?;
        let mut out = Vec::with_capacity(8 + ct.len());
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(&ct);
        Ok(out)
    }

    /// Decrypts `[seq: u64 LE][ciphertext + tag]` and enforces anti-replay protection.
    pub fn open(&mut self, packet: &[u8]) -> Result<Vec<u8>, ProtoError> {
        if packet.len() < 8 + 16 {
            return Err(ProtoError::DecryptError);
        }
        let mut seq_bytes = [0u8; 8];
        seq_bytes.copy_from_slice(&packet[..8]);
        let seq = u64::from_le_bytes(seq_bytes);

        let nonce_bytes = Self::make_nonce(self.rx_dir, seq);
        let pt = self
            .rx
            .decrypt(Nonce::from_slice(&nonce_bytes), &packet[8..])
            .map_err(|_| ProtoError::DecryptError)?;

        // Update replay window ONLY after Poly1305 authentication succeeds!
        if !self.rx_window.check_and_mark(seq) {
            return Err(ProtoError::ReplayDetected(seq));
        }
        Ok(pt)
    }
}
