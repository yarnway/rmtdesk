use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::i18n::Language;
use rmtdesk_ffi::platform::{local_appdata_dir, secret_protect, secret_unprotect};
use rmtdesk_net::proxy::ProxyMode;
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{CodeVerificationKind, ConnectAuthMode};
use rmtdesk_proto::session::ALL_MONITORS_INDEX;
use rmtdesk_proto::signaling::{OsKind, TransportPreference, DEFAULT_SERVER_PORT};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MacKeyMapping {
    /// Swap Ctrl <-> Command when controlling across Windows and macOS (recommended for copy/paste muscle memory).
    #[default]
    SwapCtrlCmd,
    /// Map Windows key -> Command and keep Ctrl -> Control.
    WinAsCmd,
    /// Do not remap modifier keys across OSes.
    None,
}

impl MacKeyMapping {
    pub const ALL: [Self; 3] = [Self::SwapCtrlCmd, Self::WinAsCmd, Self::None];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl From<ThemeMode> for egui::ThemePreference {
    fn from(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::System => Self::System,
            ThemeMode::Light => Self::Light,
            ThemeMode::Dark => Self::Dark,
        }
    }
}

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
    #[serde(default = "default_true")]
    pub embedded_server_enabled: bool,
    #[serde(default = "default_port")]
    pub embedded_server_port: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    embedded_server_token: Option<String>,
    #[serde(default)]
    pub transport_pref: TransportPreference,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default = "default_true")]
    pub cross_os_shortcut_swap: bool,
    #[serde(default = "default_true")]
    pub auto_clipboard: bool,
    #[serde(default = "default_true")]
    pub share_audio_default: bool,
    #[serde(default = "default_all_monitors")]
    pub default_host_monitor: u32,
    #[serde(default = "default_true")]
    pub close_to_tray: bool,
    #[serde(default)]
    pub autostart_enabled: bool,
    #[serde(default)]
    pub prevent_sleep: bool,
    #[serde(default = "default_true")]
    pub allow_remote_assist: bool,
    #[serde(default, alias = "remote_auth_mode")]
    pub connect_auth_mode: ConnectAuthMode,
    #[serde(default)]
    pub code_verification_kind: CodeVerificationKind,
    #[serde(default = "default_true")]
    pub allow_file_transfer: bool,
    #[serde(default = "default_true")]
    pub enable_remote_hotkeys: bool,
    #[serde(default = "default_true")]
    pub pass_system_shortcuts: bool,
    #[serde(default)]
    pub mac_key_mapping: MacKeyMapping,
    #[serde(default)]
    pub default_view_only: bool,
    #[serde(default = "default_true")]
    pub dark_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_mode: Option<ThemeMode>,
    #[serde(default)]
    pub language: Language,
    #[serde(default, alias = "unattended_enabled")]
    pub permanent_code_enabled: bool,
    #[serde(default = "default_true")]
    pub permanent_code_auto_accept: bool,
    #[serde(default, alias = "unattended_secret_blob")]
    pub permanent_code_blob: Option<Vec<u8>>,
    #[serde(default = "default_win_w")]
    pub window_width: f32,
    #[serde(default = "default_win_h")]
    pub window_height: f32,
    #[serde(default)]
    pub recent_devices: Vec<SavedDevice>,
    #[serde(default)]
    pub file_receive_dir: Option<PathBuf>,
}

fn default_true() -> bool {
    true
}

fn default_all_monitors() -> u32 {
    ALL_MONITORS_INDEX
}

fn default_port() -> u16 {
    DEFAULT_SERVER_PORT
}

fn default_win_w() -> f32 {
    1040.0
}

fn default_win_h() -> f32 {
    660.0
}

impl Default for AppConfig {
    fn default() -> Self {
        let cloud = option_env!("RMTDESK_DEFAULT_CLOUD_SERVER")
            .and_then(rmtdesk_net::cloud::normalize_cloud_address);
        let embedded_server_enabled = cloud.is_none();
        Self {
            server_addr: cloud.unwrap_or_else(|| format!("127.0.0.1:{DEFAULT_SERVER_PORT}")),
            server_token: String::new(),
            embedded_server_enabled,
            embedded_server_port: DEFAULT_SERVER_PORT,
            embedded_server_token: None,
            transport_pref: TransportPreference::AutoDirectFirst,
            proxy_mode: ProxyMode::Direct,
            cross_os_shortcut_swap: true,
            auto_clipboard: true,
            share_audio_default: true,
            default_host_monitor: ALL_MONITORS_INDEX,
            close_to_tray: true,
            autostart_enabled: false,
            prevent_sleep: false,
            allow_remote_assist: true,
            connect_auth_mode: ConnectAuthMode::CodeOnly,
            code_verification_kind: CodeVerificationKind::Both,
            allow_file_transfer: true,
            enable_remote_hotkeys: true,
            pass_system_shortcuts: true,
            mac_key_mapping: MacKeyMapping::SwapCtrlCmd,
            default_view_only: false,
            dark_mode: true,
            theme_mode: Some(ThemeMode::System),
            language: Language::default(),
            permanent_code_enabled: false,
            permanent_code_auto_accept: true,
            permanent_code_blob: None,
            window_width: default_win_w(),
            window_height: default_win_h(),
            recent_devices: Vec::new(),
            file_receive_dir: None,
        }
    }
}

impl AppConfig {
    pub fn appearance(&self) -> ThemeMode {
        self.theme_mode.unwrap_or(if self.dark_mode {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        })
    }

    pub fn set_appearance(&mut self, mode: ThemeMode) {
        self.theme_mode = Some(mode);
        // Preserve the preference if this profile is opened by an older client.
        match mode {
            ThemeMode::Dark => self.dark_mode = true,
            ThemeMode::Light => self.dark_mode = false,
            ThemeMode::System => {}
        }
    }

    fn embedded_server_address(&self) -> String {
        format!("127.0.0.1:{}", self.embedded_server_port)
    }

    pub fn uses_embedded_server(&self) -> bool {
        self.embedded_server_enabled && self.server_addr == self.embedded_server_address()
    }

    pub fn use_embedded_server(&mut self) {
        if !self.uses_embedded_server() {
            self.server_token = self.embedded_server_token.take().unwrap_or_default();
        }
        self.embedded_server_enabled = true;
        self.server_addr = self.embedded_server_address();
    }

    pub fn use_shared_server(&mut self, address: String, token: String) {
        if self.uses_embedded_server() {
            self.embedded_server_token =
                (!self.server_token.is_empty()).then(|| std::mem::take(&mut self.server_token));
        }
        self.embedded_server_enabled = false;
        self.server_addr = address;
        self.server_token = token;
    }

    pub fn clamped_window_size(&self) -> [f32; 2] {
        let w = if self.window_width.is_finite() {
            self.window_width.clamp(460.0, 3840.0)
        } else {
            default_win_w()
        };
        let h = if self.window_height.is_finite() {
            self.window_height.clamp(360.0, 2160.0)
        } else {
            default_win_h()
        };
        [w, h]
    }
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

    #[cfg(test)]
    pub fn load(data_dir: &Path) -> Self {
        Self::load_with_status(data_dir).0
    }

    pub fn load_with_status(data_dir: &Path) -> (Self, Option<PathBuf>) {
        let path = data_dir.join("config.json");
        if !path.exists() {
            return (Self::default(), None);
        }
        match fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<Self>(&text) {
                Ok(mut cfg) => {
                    // Drop legacy 20-char hex recent IDs that cannot parse as 9-digit short IDs
                    cfg.recent_devices
                        .retain(|d| DeviceId::parse_flexible(&d.device_id).is_ok());
                    cfg.sort_recent_devices();
                    return (cfg, None);
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "corrupt config.json; backing up");
                }
            },
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "unreadable config.json; backing up");
            }
        }

        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup = data_dir.join(format!("config.json.corrupt-{ts}"));
        if let Err(error) = fs::rename(&path, &backup) {
            tracing::warn!(%error, path = %path.display(), "failed to back up corrupt config.json");
            return (Self::default(), None);
        }
        (Self::default(), Some(backup))
    }

    pub fn save(&self, data_dir: &Path) {
        if let Err(error) = self.try_save(data_dir) {
            tracing::warn!(%error, "failed to save app settings");
        }
    }

    pub fn try_save(&self, data_dir: &Path) -> io::Result<()> {
        fs::create_dir_all(data_dir)?;
        let mut pending = tempfile::NamedTempFile::new_in(data_dir)?;
        serde_json::to_writer_pretty(pending.as_file_mut(), self)?;
        pending.as_file().sync_all()?;
        pending.persist(data_dir.join("config.json"))?;
        Ok(())
    }

    pub fn remove_recent_device(&mut self, data_dir: &Path, device_id: &str) -> io::Result<()> {
        let mut updated = self.clone();
        updated
            .recent_devices
            .retain(|device| device.device_id != device_id);
        updated.try_save(data_dir)?;
        self.recent_devices = updated.recent_devices;
        Ok(())
    }

    pub fn load_permanent_code(&self) -> Option<String> {
        if !self.permanent_code_enabled {
            return None;
        }
        let blob = self.permanent_code_blob.as_ref()?;
        let plain = secret_unprotect(blob).ok()?;
        String::from_utf8(plain).ok().filter(|s| is_valid_code(s))
    }

    pub fn set_permanent_code(&mut self, code: Option<&str>) -> Result<(), rmtdesk_ffi::FfiError> {
        match code.map(str::trim) {
            Some(pwd) => {
                if !is_valid_code(pwd) {
                    return Err(rmtdesk_ffi::FfiError::InvalidArg);
                }
                self.permanent_code_blob = Some(secret_protect(pwd.as_bytes())?);
                self.permanent_code_enabled = true;
            }
            None => {
                self.permanent_code_enabled = false;
                self.permanent_code_blob = None;
            }
        }
        Ok(())
    }

    pub fn record_recent_device(&mut self, id: DeviceId, alias_hint: &str, os: OsKind) {
        let compact = id.to_compact();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        if let Some(existing) = self
            .recent_devices
            .iter_mut()
            .find(|d| DeviceId::parse_flexible(&d.device_id).ok() == Some(id))
        {
            existing.last_connected_unix = now;
            existing.os = os;
            if existing.alias.is_empty() && !alias_hint.is_empty() {
                existing.alias = alias_hint.to_string();
            }
        } else {
            self.recent_devices.push(SavedDevice {
                device_id: compact,
                alias: alias_hint.to_string(),
                os,
                last_connected_unix: now,
                pinned: false,
            });
        }
        self.sort_recent_devices();
        self.recent_devices.truncate(24);
    }

    pub fn sort_recent_devices(&mut self) {
        self.recent_devices
            .sort_by_key(|d| std::cmp::Reverse((d.pinned, d.last_connected_unix)));
    }
}

pub(crate) fn is_valid_code(s: &str) -> bool {
    let mut count = 0usize;
    for ch in s.chars() {
        if ch.is_whitespace() || ch.is_control() {
            return false;
        }
        count += 1;
        if count > 32 {
            return false;
        }
    }
    count >= 6
}

/// Loads or creates the persistent Ed25519 device identity protected by Windows DPAPI / macOS Keychain.
pub fn load_or_create_identity(data_dir: &Path) -> DeviceIdentity {
    use std::io::Write;

    if let Err(error) = fs::create_dir_all(data_dir) {
        tracing::warn!(%error, dir = %data_dir.display(), "failed to create data directory");
    }
    let path = data_dir.join("identity.bin");
    if path.exists() {
        let mut decoded_key = None;
        match fs::read(&path) {
            Ok(blob) => match secret_unprotect(&blob) {
                Ok(plain) if plain.len() == 32 => {
                    let mut key = [0u8; 32];
                    key.copy_from_slice(&plain);
                    decoded_key = Some(key);
                }
                Ok(_) => {
                    tracing::warn!(path = %path.display(), "invalid identity.bin payload length")
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "failed to unprotect identity.bin")
                }
            },
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "failed to read identity.bin")
            }
        }
        if let Some(key) = decoded_key {
            return DeviceIdentity::from_secret_bytes(key);
        }
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let backup = data_dir.join(format!("identity.bin.corrupt-{ts}"));
        if let Err(error) = fs::rename(&path, &backup) {
            tracing::warn!(%error, path = %path.display(), "failed to back up corrupt identity.bin");
        }
    }

    let id = DeviceIdentity::generate();
    let secret = id.to_secret_bytes();
    match secret_protect(&secret) {
        Ok(protected) => {
            let write_res: io::Result<()> = (|| {
                let mut pending = tempfile::NamedTempFile::new_in(data_dir)?;
                pending.write_all(&protected)?;
                pending.as_file().sync_all()?;
                pending.persist(&path).map_err(|e| e.error)?;
                Ok(())
            })();
            if let Err(error) = write_res {
                tracing::warn!(%error, path = %path.display(), "failed to persist identity.bin");
            }
        }
        Err(error) => {
            tracing::warn!(%error, "failed to protect generated device identity");
        }
    }
    id
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removing_one_recent_device_survives_restart() {
        let data = tempfile::tempdir().unwrap();
        let mut config = AppConfig::default();
        config.record_recent_device(DeviceId(123_456_789), "测试 A", OsKind::Windows);
        config.record_recent_device(DeviceId(987_654_321), "测试 B", OsKind::Windows);
        config.try_save(data.path()).unwrap();
        config
            .remove_recent_device(data.path(), "123456789")
            .unwrap();

        let saved = AppConfig::load(data.path());
        assert_eq!(saved.recent_devices.len(), 1);
        assert_eq!(saved.recent_devices[0].device_id, "987654321");
    }

    #[test]
    fn old_settings_default_to_chinese_and_english_survives_reload() {
        let data = tempfile::tempdir().unwrap();
        fs::write(
            data.path().join("config.json"),
            r#"{"server_addr":"127.0.0.1:21116","server_token":"","dark_mode":false}"#,
        )
        .unwrap();

        let mut config = AppConfig::load(data.path());
        assert_eq!(config.language, Language::Chinese);
        assert_eq!(config.proxy_mode, ProxyMode::Direct);
        config.language = Language::English;
        config.proxy_mode = ProxyMode::System;
        config.try_save(data.path()).unwrap();

        let saved = AppConfig::load(data.path());
        assert_eq!(saved.language, Language::English);
        assert_eq!(saved.proxy_mode, ProxyMode::System);
        assert!(!saved.dark_mode);
    }

    #[test]
    fn theme_modes_resolve_legacy_profiles_and_keep_the_old_client_preference() {
        let old = r#"{"server_addr":"127.0.0.1:21116","server_token":"","dark_mode":false}"#;
        let mut config: AppConfig = serde_json::from_str(old).unwrap();
        assert_eq!(config.appearance(), ThemeMode::Light);
        config.set_appearance(ThemeMode::Dark);
        assert!(config.dark_mode);
        config.set_appearance(ThemeMode::System);
        assert!(config.dark_mode);
        let round_trip: AppConfig =
            serde_json::from_str(&serde_json::to_string(&config).unwrap()).unwrap();
        assert_eq!(round_trip.appearance(), ThemeMode::System);
        assert_eq!(AppConfig::default().appearance(), ThemeMode::System);
    }

    #[test]
    fn shared_service_selection_preserves_local_credentials_separately() {
        let data = tempfile::tempdir().unwrap();
        let mut config = AppConfig::default();
        config.use_embedded_server();
        config.server_token = "local-test-token".into();
        config.use_shared_server(
            "server.example.test:21116".into(),
            "shared-test-token".into(),
        );
        config.try_save(data.path()).unwrap();

        let mut restored = AppConfig::load(data.path());
        assert!(!restored.uses_embedded_server());
        assert_eq!(restored.server_addr, "server.example.test:21116");
        assert_eq!(restored.server_token, "shared-test-token");
        restored.use_embedded_server();
        assert!(restored.uses_embedded_server());
        assert_eq!(restored.server_token, "local-test-token");
    }

    #[test]
    fn corrupt_config_is_backed_up_and_defaults_restored() {
        let data = tempfile::tempdir().unwrap();
        let cfg_path = data.path().join("config.json");
        fs::write(&cfg_path, "{not json").unwrap();

        let (cfg, backup) = AppConfig::load_with_status(data.path());
        let backup_path = backup.expect("corrupt config should be backed up");
        assert!(backup_path.is_file());
        assert!(!cfg_path.exists());
        assert_eq!(cfg.embedded_server_port, DEFAULT_SERVER_PORT);
    }

    #[test]
    fn code_validation_counts_chars() {
        assert!(is_valid_code("密码密码密码"));
        assert!(!is_valid_code("12345"));
        assert!(!is_valid_code("abc def12"));
        let too_long: String = "a".repeat(33);
        assert!(!is_valid_code(&too_long));
    }
}
