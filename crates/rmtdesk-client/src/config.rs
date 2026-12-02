use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use rmtdesk_ffi::platform::{local_appdata_dir, secret_protect, secret_unprotect};
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::session::QualityPreset;
use rmtdesk_proto::signaling::{OsKind, TransportPreference, DEFAULT_SERVER_PORT};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedDevice {
    pub device_id: String,
    pub alias: String,
    pub os: OsKind,
    pub last_connected_unix: u64,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub server_addr: String,
    pub server_token: String,
    pub embedded_server_enabled: bool,
    pub embedded_server_port: u16,
    pub default_quality: QualityPreset,
    pub transport_pref: TransportPreference,
    pub cross_os_shortcut_swap: bool,
    #[serde(default = "default_true")]
    pub auto_clipboard: bool,
    #[serde(default = "default_true")]
    pub share_audio_default: bool,
    #[serde(default)]
    pub default_host_monitor: u32,
    pub dark_mode: bool,
    pub unattended_enabled: bool,
    pub unattended_secret_blob: Option<Vec<u8>>,
    pub recent_devices: Vec<SavedDevice>,
}

fn default_true() -> bool {
    true
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            server_addr: format!("127.0.0.1:{DEFAULT_SERVER_PORT}"),
            server_token: String::new(),
            embedded_server_enabled: false,
            embedded_server_port: DEFAULT_SERVER_PORT,
            default_quality: QualityPreset::Balanced,
            transport_pref: TransportPreference::AutoDirectFirst,
            cross_os_shortcut_swap: true,
            auto_clipboard: true,
            share_audio_default: true,
            default_host_monitor: 0,
            dark_mode: true,
            unattended_enabled: false,
            unattended_secret_blob: None,
            recent_devices: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn default_data_dir() -> PathBuf {
        let base = local_appdata_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("RMTDesk");
        let data_dir = base.join("data");
        // Seamless migration from v0.5.0 where identity.bin/config.json lived beside executables in RMTDesk\
        let _ = fs::create_dir_all(&data_dir);
        for fname in ["identity.bin", "config.json"] {
            let legacy = base.join(fname);
            let target = data_dir.join(fname);
            if legacy.is_file() && !target.exists() && fs::copy(&legacy, &target).is_ok() {
                let _ = fs::remove_file(&legacy);
            }
        }
        data_dir
    }

    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("config.json");
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<Self>(&text) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self, data_dir: &Path) {
        let _ = fs::create_dir_all(data_dir);
        let path = data_dir.join("config.json");
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, text);
        }
    }

    pub fn load_unattended_password(&self) -> Option<String> {
        if !self.unattended_enabled {
            return None;
        }
        let blob = self.unattended_secret_blob.as_ref()?;
        let plain = secret_unprotect(blob).ok()?;
        String::from_utf8(plain).ok().filter(|s| s.len() >= 6)
    }

    pub fn set_unattended_password(&mut self, password: Option<&str>) {
        match password.map(str::trim).filter(|s| s.len() >= 6) {
            Some(pwd) => {
                if let Ok(blob) = secret_protect(pwd.as_bytes()) {
                    self.unattended_secret_blob = Some(blob);
                    self.unattended_enabled = true;
                }
            }
            None => {
                self.unattended_enabled = false;
                self.unattended_secret_blob = None;
            }
        }
    }

    pub fn record_recent_device(&mut self, id: DeviceId, alias_hint: &str, os: OsKind) {
        let hex = id.to_hex();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Some(existing) = self.recent_devices.iter_mut().find(|d| d.device_id == hex) {
            existing.last_connected_unix = now;
            existing.os = os;
            if existing.alias.is_empty() && !alias_hint.is_empty() {
                existing.alias = alias_hint.to_string();
            }
        } else {
            self.recent_devices.push(SavedDevice {
                device_id: hex,
                alias: alias_hint.to_string(),
                os,
                last_connected_unix: now,
                pinned: false,
            });
        }
        self.recent_devices.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.last_connected_unix.cmp(&a.last_connected_unix))
        });
        if self.recent_devices.len() > 24 {
            self.recent_devices.truncate(24);
        }
    }
}

/// Loads or creates the persistent Ed25519 device identity protected by Windows DPAPI / macOS Keychain.
pub fn load_or_create_identity(data_dir: &Path) -> DeviceIdentity {
    let _ = fs::create_dir_all(data_dir);
    let path = data_dir.join("identity.bin");
    if let Ok(blob) = fs::read(&path) {
        if let Ok(plain) = secret_unprotect(&blob) {
            if plain.len() == 32 {
                let mut key = [0u8; 32];
                key.copy_from_slice(&plain);
                return DeviceIdentity::from_secret_bytes(key);
            }
        }
    }

    let id = DeviceIdentity::generate();
    let secret = id.to_secret_bytes();
    if let Ok(protected) = secret_protect(&secret) {
        let _ = fs::write(path, protected);
    }
    id
}
