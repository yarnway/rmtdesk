use chacha20poly1305::aead::{Aead, AeadInPlace, KeyInit};
use chacha20poly1305::{ChaCha20Poly1305, Key, Nonce};
use hkdf::Hkdf;
use rand::rngs::OsRng;
use rand::RngCore;
use sha2::Sha256;
use x25519_dalek::{PublicKey as X25519PublicKey, StaticSecret};
use zeroize::Zeroizing;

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

    pub fn diffie_hellman(&self, peer_public: &[u8; 32]) -> Result<[u8; 32], ProtoError> {
        let peer = X25519PublicKey::from(*peer_public);
        let shared = self.secret.diffie_hellman(&peer);
        if !shared.was_contributory() {
            return Err(ProtoError::InvalidPublicKey);
        }
        Ok(shared.to_bytes())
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

const REPLAY_WINDOW_SIZE: usize = 8192;

/// A delayed reliable control message can arrive after hundreds of media messages.
/// Remember exact authenticated sequences so the larger window still rejects repeats.
struct ReplayWindow {
    highest: u64,
    seen: Box<[u64; REPLAY_WINDOW_SIZE]>,
}

impl Default for ReplayWindow {
    fn default() -> Self {
        Self {
            highest: 0,
            seen: Box::new([0; REPLAY_WINDOW_SIZE]),
        }
    }
}

impl ReplayWindow {
    fn accepts(&self, seq: u64) -> bool {
        seq != 0
            && self.highest.saturating_sub(seq) < REPLAY_WINDOW_SIZE as u64
            && self.seen[(seq % REPLAY_WINDOW_SIZE as u64) as usize] != seq
    }

    fn mark_authenticated(&mut self, seq: u64) {
        self.seen[(seq % REPLAY_WINDOW_SIZE as u64) as usize] = seq;
        self.highest = self.highest.max(seq);
    }
}

/// Directional ChaCha20-Poly1305 encryption half.
pub struct TxCipher {
    tx: ChaCha20Poly1305,
    tx_dir: u8,
    tx_seq: u64,
}

impl TxCipher {
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, ProtoError> {
        let seq = self.tx_seq;
        self.tx_seq = self.tx_seq.checked_add(1).ok_or(ProtoError::EncryptError)?;
        let nonce_bytes = SessionCipher::make_nonce(self.tx_dir, seq);
        let mut out = Vec::with_capacity(8 + plaintext.len() + 16);
        out.extend_from_slice(&seq.to_le_bytes());
        out.extend_from_slice(plaintext);
        let tag = self
            .tx
            .encrypt_in_place_detached(Nonce::from_slice(&nonce_bytes), b"", &mut out[8..])
            .map_err(|_| ProtoError::EncryptError)?;
        out.extend_from_slice(&tag);
        Ok(out)
    }
}

/// Directional ChaCha20-Poly1305 decryption & anti-replay half.
pub struct RxCipher {
    rx: ChaCha20Poly1305,
    rx_dir: u8,
    rx_window: ReplayWindow,
}

impl RxCipher {
    pub fn open(&mut self, packet: &[u8]) -> Result<Vec<u8>, ProtoError> {
        if packet.len() < 8 + 16 {
            return Err(ProtoError::DecryptError);
        }
        let mut seq_bytes = [0u8; 8];
        seq_bytes.copy_from_slice(&packet[..8]);
        let seq = u64::from_le_bytes(seq_bytes);

        if !self.rx_window.accepts(seq) {
            return Err(ProtoError::ReplayDetected(seq));
        }
        let nonce_bytes = SessionCipher::make_nonce(self.rx_dir, seq);
        let pt = self
            .rx
            .decrypt(Nonce::from_slice(&nonce_bytes), &packet[8..])
            .map_err(|_| ProtoError::DecryptError)?;

        // Update replay window ONLY after Poly1305 authentication succeeds!
        self.rx_window.mark_authenticated(seq);
        Ok(pt)
    }
}

/// Authenticated directional ChaCha20-Poly1305 session cipher with anti-replay protection.
pub struct SessionCipher {
    tx: TxCipher,
    rx: RxCipher,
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
        let mut v2h = Zeroizing::new([0u8; 32]);
        let mut h2v = Zeroizing::new([0u8; 32]);
        hk.expand(KEY_INFO_VIEWER_TO_HOST, &mut *v2h)
            .expect("32-byte key expand");
        hk.expand(KEY_INFO_HOST_TO_VIEWER, &mut *h2v)
            .expect("32-byte key expand");

        let (tx_key, rx_key, tx_dir, rx_dir) = if is_host {
            (&h2v, &v2h, 0x02u8, 0x01u8)
        } else {
            (&v2h, &h2v, 0x01u8, 0x02u8)
        };

        Self {
            tx: TxCipher {
                tx: ChaCha20Poly1305::new(Key::from_slice(&tx_key[..])),
                tx_dir,
                tx_seq: 1,
            },
            rx: RxCipher {
                rx: ChaCha20Poly1305::new(Key::from_slice(&rx_key[..])),
                rx_dir,
                rx_window: ReplayWindow::default(),
            },
        }
    }

    pub fn into_split(self) -> (TxCipher, RxCipher) {
        (self.tx, self.rx)
    }

    fn make_nonce(dir: u8, seq: u64) -> [u8; 12] {
        let mut n = [0u8; 12];
        n[0] = dir;
        n[4..12].copy_from_slice(&seq.to_le_bytes());
        n
    }

    /// Encrypts plaintext into `[seq: u64 LE][ciphertext + 16-byte Poly1305 tag]`.
    pub fn seal(&mut self, plaintext: &[u8]) -> Result<Vec<u8>, ProtoError> {
        self.tx.seal(plaintext)
    }

    /// Decrypts `[seq: u64 LE][ciphertext + tag]` and enforces anti-replay protection.
    pub fn open(&mut self, packet: &[u8]) -> Result<Vec<u8>, ProtoError> {
        self.rx.open(packet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_authenticated_control_is_delivered_once_after_media_burst() {
        let shared = [1u8; 32];
        let viewer_nonce = [2u8; 32];
        let host_nonce = [3u8; 32];
        let mut sender = SessionCipher::derive(&shared, &viewer_nonce, &host_nonce, true);
        let mut receiver = SessionCipher::derive(&shared, &viewer_nonce, &host_nonce, false);
        let delayed = sender.seal(b"heartbeat").unwrap();
        for _ in 0..300 {
            receiver.open(&sender.seal(b"media").unwrap()).unwrap();
        }
        assert_eq!(receiver.open(&delayed).unwrap(), b"heartbeat");
        assert!(matches!(
            receiver.open(&delayed),
            Err(ProtoError::ReplayDetected(1))
        ));
    }

    #[test]
    fn evicting_a_slot_does_not_accept_old_sequences() {
        let mut window = ReplayWindow::default();
        window.mark_authenticated(1);
        window.mark_authenticated(2);
        window.mark_authenticated(REPLAY_WINDOW_SIZE as u64 + 1);
        assert!(!window.accepts(1));
        assert!(!window.accepts(2));
        assert!(window.accepts(3));
    }

    #[test]
    fn seal_matches_existing_wire_format_and_failed_authentication_does_not_mark_sequence() {
        let mut host = SessionCipher::derive(&[1; 32], &[2; 32], &[3; 32], true);
        let mut viewer = SessionCipher::derive(&[1; 32], &[2; 32], &[3; 32], false);
        let expected = host
            .tx
            .tx
            .encrypt(
                Nonce::from_slice(&SessionCipher::make_nonce(2, 1)),
                b"remote frame".as_slice(),
            )
            .unwrap();
        let frame = host.seal(b"remote frame").unwrap();
        assert_eq!(&frame[..8], &1u64.to_le_bytes());
        assert_eq!(&frame[8..], expected);
        let mut corrupted = frame.clone();
        *corrupted.last_mut().unwrap() ^= 1;
        assert!(matches!(
            viewer.open(&corrupted),
            Err(ProtoError::DecryptError)
        ));
        assert_eq!(viewer.open(&frame).unwrap(), b"remote frame");
        assert!(matches!(
            viewer.open(&frame),
            Err(ProtoError::ReplayDetected(1))
        ));
    }

    #[test]
    fn rejects_non_contributory_low_order_x25519_key() {
        let eph = EphemeralKeyPair::generate();
        let all_zero = [0u8; 32];
        assert!(matches!(
            eph.diffie_hellman(&all_zero),
            Err(ProtoError::InvalidPublicKey)
        ));
    }
}
