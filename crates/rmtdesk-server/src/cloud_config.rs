use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rmtdesk_proto::identity::{validate_device_public_key, DeviceId};
use rmtdesk_proto::signaling::CLOUD_ALPN;
use serde::Deserialize;
use tokio_rustls::rustls;
use tokio_rustls::TlsAcceptor;

use super::MAX_DEVICES;

#[derive(Debug, Clone)]
pub struct CloudConfig {
    pub bind: SocketAddr,
    pub certificate: PathBuf,
    pub private_key: PathBuf,
    pub allowlist: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDevice {
    public_key: String,
    group: String,
    can_connect: bool,
    can_share: bool,
}

pub(super) struct DevicePolicy {
    pub(super) key: [u8; 32],
    pub(super) group: String,
    pub(super) can_connect: bool,
    pub(super) can_share: bool,
}

impl CloudConfig {
    pub fn validate(&self) -> io::Result<usize> {
        let (devices, _) = self.load()?;
        Ok(devices.len())
    }

    pub(super) fn load(&self) -> io::Result<(HashMap<DeviceId, DevicePolicy>, TlsAcceptor)> {
        let devices = self.load_policy()?;
        let certs = rustls_pemfile::certs(&mut BufReader::new(File::open(&self.certificate)?))
            .collect::<Result<Vec<_>, _>>()?;
        let key = rustls_pemfile::private_key(&mut BufReader::new(File::open(&self.private_key)?))?
            .ok_or_else(|| invalid("No TLS private key in the configured PEM file"))?;
        let mut tls = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(invalid)?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(invalid)?;
        tls.alpn_protocols = vec![CLOUD_ALPN.to_vec()];
        Ok((devices, TlsAcceptor::from(Arc::new(tls))))
    }

    pub(super) fn load_policy(&self) -> io::Result<HashMap<DeviceId, DevicePolicy>> {
        load_policy(&self.allowlist)
    }
}

fn invalid(reason: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason.to_string())
}

fn load_policy(path: &Path) -> io::Result<HashMap<DeviceId, DevicePolicy>> {
    const MAX_ALLOWLIST_BYTES: u64 = 2 * 1024 * 1024;
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() {
        return Err(invalid("Allowlist must be a regular file"));
    }
    if metadata.len() > MAX_ALLOWLIST_BYTES {
        return Err(invalid("Allowlist exceeds 2 MiB"));
    }
    let mut json = Vec::new();
    File::open(path)?
        .take(MAX_ALLOWLIST_BYTES + 1)
        .read_to_end(&mut json)?;
    if json.len() as u64 > MAX_ALLOWLIST_BYTES {
        return Err(invalid("Allowlist exceeds 2 MiB"));
    }
    let entries = serde_json::from_slice(&json).map_err(invalid)?;
    validate_entries(entries)
}

fn validate_entries(entries: Vec<RawDevice>) -> io::Result<HashMap<DeviceId, DevicePolicy>> {
    if entries.len() > MAX_DEVICES {
        return Err(invalid(format!(
            "Allowlist supports up to {MAX_DEVICES} devices"
        )));
    }
    let mut devices = HashMap::with_capacity(entries.len());
    for (index, entry) in entries.into_iter().enumerate() {
        let index = index + 1;
        if entry.public_key.len() != 64 || !entry.public_key.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid(format!(
                "Allowlist entry {index}: expected a 64-digit public key"
            )));
        }
        let mut key = [0; 32];
        for (i, byte) in key.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&entry.public_key[i * 2..i * 2 + 2], 16).map_err(invalid)?;
        }
        validate_device_public_key(&key)
            .map_err(|error| invalid(format!("Allowlist entry {index}: {error}")))?;
        let id = DeviceId::from_public_key(&key);
        if devices.contains_key(&id) {
            return Err(invalid(format!(
                "Duplicate device ID {id} in the allowlist"
            )));
        }
        if entry.group.is_empty()
            || entry.group.len() > 64
            || !entry
                .group
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !(entry.can_connect || entry.can_share)
        {
            return Err(invalid(format!(
                "Allowlist entry {index}: invalid group or permissions"
            )));
        }
        devices.insert(
            id,
            DevicePolicy {
                key,
                group: entry.group,
                can_connect: entry.can_connect,
                can_share: entry.can_share,
            },
        );
    }
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmtdesk_proto::identity::DeviceIdentity;

    #[test]
    fn allowlist_rejects_duplicate_id_and_empty_permissions() {
        let id = DeviceIdentity::generate();
        let entry = || RawDevice {
            public_key: id.public_key_hex(),
            group: "lab".into(),
            can_connect: true,
            can_share: false,
        };
        assert!(validate_entries(vec![entry(), entry()]).is_err());
        let mut disabled = entry();
        disabled.can_connect = false;
        assert!(validate_entries(vec![disabled]).is_err());
        assert!(validate_entries(vec![entry()])
            .unwrap()
            .contains_key(&id.device_id()));
    }

    #[test]
    fn allowlist_rejects_keys_that_cannot_authenticate_devices() {
        let weak_key = format!("01{}", "00".repeat(31));
        let error = validate_entries(vec![RawDevice {
            public_key: weak_key,
            group: "lab".into(),
            can_connect: true,
            can_share: false,
        }])
        .err()
        .expect("the identity point must be rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("invalid public key"));
    }
}
