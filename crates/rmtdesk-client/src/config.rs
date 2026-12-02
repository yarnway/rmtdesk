use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rmtdesk_ffi::platform::{local_appdata_dir, secret_protect, secret_unprotect};
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{CodeVerificationKind, ConnectAuthMode};
use rmtdesk_proto::session::{QualityPreset, ALL_MONITORS_INDEX};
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

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::SwapCtrlCmd => "Ctrl ↔ Command 互换（推荐）",
            Self::WinAsCmd => "Win 映射为 Command（Ctrl 保持 Control）",
            Self::None => "原样透传（不映射）",
        }
    }

    pub fn desc_zh(self) -> &'static str {
        match self {
            Self::SwapCtrlCmd => "远控 macOS 时使用 Ctrl+C/V 即可触发 ⌘C/⌘V，更贴合 Windows 习惯",
            Self::WinAsCmd => {
                "保留 macOS 原生修饰键区分，Win 键对应 ⌘ Command、Ctrl 对应 ⌃ Control"
            }
            Self::None => "直接发送原始虚拟键码，适合已自配键位映射工具的进阶用户",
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
    #[serde(default)]
    pub default_quality: QualityPreset,
    #[serde(default)]
    pub transport_pref: TransportPreference,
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
    pub clipboard_invite_detect: bool,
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
        Self {
            server_addr: format!("127.0.0.1:{DEFAULT_SERVER_PORT}"),
            server_token: String::new(),
            embedded_server_enabled: true,
            embedded_server_port: DEFAULT_SERVER_PORT,
            default_quality: QualityPreset::Auto,
            transport_pref: TransportPreference::AutoDirectFirst,
            cross_os_shortcut_swap: true,
            auto_clipboard: true,
            share_audio_default: true,
            default_host_monitor: ALL_MONITORS_INDEX,
            close_to_tray: true,
            autostart_enabled: false,
            prevent_sleep: false,
            clipboard_invite_detect: true,
            allow_remote_assist: true,
            connect_auth_mode: ConnectAuthMode::CodeOnly,
            code_verification_kind: CodeVerificationKind::Both,
            allow_file_transfer: true,
            enable_remote_hotkeys: true,
            pass_system_shortcuts: true,
            mac_key_mapping: MacKeyMapping::SwapCtrlCmd,
            default_view_only: false,
            dark_mode: true,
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

    pub fn load(data_dir: &Path) -> Self {
        let path = data_dir.join("config.json");
        if let Ok(text) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<Self>(&text) {
                // Drop legacy 20-char hex recent IDs that cannot parse as 9-digit short IDs
                cfg.recent_devices
                    .retain(|d| DeviceId::parse_flexible(&d.device_id).is_ok());
                cfg.sort_recent_devices();
                return cfg;
            }
        }
        Self::default()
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

    pub fn load_permanent_code(&self) -> Option<String> {
        if !self.permanent_code_enabled {
            return None;
        }
        let blob = self.permanent_code_blob.as_ref()?;
        let plain = secret_unprotect(blob).ok()?;
        String::from_utf8(plain)
            .ok()
            .filter(|s| (6..=32).contains(&s.len()))
    }

    pub fn set_permanent_code(&mut self, code: Option<&str>) -> Result<(), rmtdesk_ffi::FfiError> {
        match code.map(str::trim) {
            Some(pwd) => {
                if !(6..=32).contains(&pwd.len()) {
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
