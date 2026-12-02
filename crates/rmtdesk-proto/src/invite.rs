use std::time::{Duration, Instant};

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::identity::DeviceId;

pub const INVITE_TTL: Duration = Duration::from_secs(300); // 5 minutes
pub const RECONNECT_TOKEN_TTL: Duration = Duration::from_secs(60);
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub const RATE_LIMIT_MAX_FAILURES: usize = 5;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InviteError {
    #[error("对方已关闭「允许他人远程协助」")]
    RemoteAssistDisabled,
    #[error("当前未开启远程协助或验证码已失效")]
    NoActiveInvitation,
    #[error("验证码已过期，请被控方重新生成")]
    Expired,
    #[error("尝试过于频繁，请稍后再试")]
    RateLimited,
    #[error("验证码或访问密码错误")]
    WrongCode,
}

/// Security policy controlling how remote peers authenticate to this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum RemoteAuthMode {
    /// Requires a valid temporary or custom code AND interactive local manual approval.
    #[default]
    CodeAndManualConfirm,
    /// Allows connection requests without a pre-shared code, ALWAYS requiring manual approval.
    ManualConfirmOnly,
    /// Only accepts the rolling 8-digit temporary code (single-use).
    TemporaryCode,
    /// Only accepts the user-defined permanent custom code (supports unattended auto-accept).
    CustomCode,
}

impl RemoteAuthMode {
    pub const ALL: [Self; 4] = [
        Self::CodeAndManualConfirm,
        Self::ManualConfirmOnly,
        Self::TemporaryCode,
        Self::CustomCode,
    ];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::CodeAndManualConfirm => "验证码 + 本机手动确认",
            Self::ManualConfirmOnly => "仅本机手动确认",
            Self::TemporaryCode => "仅临时验证码",
            Self::CustomCode => "自定义永久验证码",
        }
    }

    pub fn desc_zh(self) -> &'static str {
        match self {
            Self::CodeAndManualConfirm => "验证有效验证码后，仍需在本机弹窗手动点击同意",
            Self::ManualConfirmOnly => "对方输入设备 ID 即可发起请求，需本机弹窗手动同意",
            Self::TemporaryCode => "仅允许使用 8 位动态临时验证码，单次连接后自动刷新",
            Self::CustomCode => "仅允许使用自定义固定验证码，可配合免确认实现无人值守",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthGrantKind {
    OneTimeCode,
    ManualConfirmOnly,
    PermanentCode { auto_accept: bool },
    ReconnectToken,
}

#[derive(Debug, Clone)]
pub struct ReconnectGrant {
    pub allow_control: bool,
    pub allow_audio: bool,
    pub monitor_index: u32,
}

struct StoredReconnectToken {
    token: [u8; 32],
    grant: ReconnectGrant,
    expires_at: Instant,
}

#[derive(Clone, Debug)]
pub struct Invitation {
    pub code: String,
    pub created_at: Instant,
    pub expires_at: Instant,
}

impl Invitation {
    pub fn generate(ttl: Duration) -> Self {
        let code = generate_8_digit_code();
        let now = Instant::now();
        Self {
            code,
            created_at: now,
            expires_at: now + ttl,
        }
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }

    pub fn remaining_secs(&self) -> u64 {
        self.expires_at
            .saturating_duration_since(Instant::now())
            .as_secs()
    }
}

/// Unbiased 8-digit decimal CSPRNG code (`00000000`..=`99999999`).
pub fn generate_8_digit_code() -> String {
    const LIMIT: u32 = 4_200_000_000;
    loop {
        let v = OsRng.next_u32();
        if v < LIMIT {
            return format!("{:08}", v % 100_000_000);
        }
    }
}

/// Formats full copyable invite string: `RMTDesk <9-digit-id> <code>`.
pub fn format_invite_text(device_id: &DeviceId, code: &str) -> String {
    format!("RMTDesk {} {}", device_id.to_grouped(), code)
}

/// Parses a pasted invite string (`RMTDesk <id> <code>`, tolerant of spaces/dashes in ID).
pub fn parse_invite_text(text: &str) -> Option<(DeviceId, String)> {
    let trimmed = text.trim();
    let rest = trimmed
        .strip_prefix("RMTDesk")
        .or_else(|| trimmed.strip_prefix("rmtdesk"))
        .or_else(|| trimmed.strip_prefix("RMTDESK"))?
        .trim();
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.len() < 2 {
        return None;
    }
    let code = *tokens.last()?;
    if code.len() < 6 || code.len() > 32 {
        return None;
    }
    let id_part = tokens[..tokens.len() - 1].join("");
    let id = DeviceId::parse_flexible(&id_part).ok()?;
    Some((id, code.to_string()))
}

/// Host-side authenticator enforcing remote assist toggle, 4 auth modes, and shared rate limiting.
pub struct InviteManager {
    allow_remote_assist: bool,
    auth_mode: RemoteAuthMode,
    active: Option<Invitation>,
    permanent_code: Option<String>,
    permanent_auto_accept: bool,
    reconnect_token: Option<StoredReconnectToken>,
    failures: Vec<Instant>,
}

impl Default for InviteManager {
    fn default() -> Self {
        Self {
            allow_remote_assist: true,
            auth_mode: RemoteAuthMode::CodeAndManualConfirm,
            active: None,
            permanent_code: None,
            permanent_auto_accept: false,
            reconnect_token: None,
            failures: Vec::new(),
        }
    }
}

impl InviteManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_allow_remote_assist(&mut self, allow: bool) {
        self.allow_remote_assist = allow;
    }

    pub fn allow_remote_assist(&self) -> bool {
        self.allow_remote_assist
    }

    pub fn set_auth_mode(&mut self, mode: RemoteAuthMode) {
        self.auth_mode = mode;
    }

    pub fn auth_mode(&self) -> RemoteAuthMode {
        self.auth_mode
    }

    pub fn generate(&mut self) -> &Invitation {
        self.active = Some(Invitation::generate(INVITE_TTL));
        self.active.as_ref().unwrap()
    }

    pub fn revoke(&mut self) {
        self.active = None;
    }

    pub fn issue_reconnect_token(&mut self, grant: ReconnectGrant) -> [u8; 32] {
        let mut token = [0u8; 32];
        OsRng.fill_bytes(&mut token);
        self.reconnect_token = Some(StoredReconnectToken {
            token,
            grant,
            expires_at: Instant::now() + RECONNECT_TOKEN_TTL,
        });
        token
    }

    pub fn clear_reconnect_token(&mut self) {
        self.reconnect_token = None;
    }

    /// Refreshes the active reconnect token's TTL when a session drops unexpectedly.
    pub fn extend_reconnect_window(&mut self) {
        if let Some(ref mut rt) = self.reconnect_token {
            rt.expires_at = Instant::now() + RECONNECT_TOKEN_TTL;
        }
    }

    pub fn verify_reconnect_token(&mut self, submitted: &[u8; 32]) -> Option<ReconnectGrant> {
        let stored = self.reconnect_token.as_ref()?;
        if Instant::now() >= stored.expires_at {
            self.reconnect_token = None;
            return None;
        }
        if bool::from(stored.token.ct_eq(submitted)) {
            let grant = stored.grant.clone();
            if let Some(ref mut rt) = self.reconnect_token {
                rt.expires_at = Instant::now() + RECONNECT_TOKEN_TTL;
            }
            Some(grant)
        } else {
            None
        }
    }

    pub fn active(&mut self) -> Option<&Invitation> {
        if self.active.as_ref().is_some_and(Invitation::is_expired) {
            self.active = None;
        }
        self.active.as_ref()
    }

    /// Sets or clears the user-defined permanent verification code (6..=32 chars).
    pub fn set_permanent_code(&mut self, code: Option<String>, auto_accept: bool) {
        self.permanent_code = code.and_then(|p| {
            let trimmed = p.trim().to_string();
            if (6..=32).contains(&trimmed.len()) {
                Some(trimmed)
            } else {
                None
            }
        });
        self.permanent_auto_accept = self.permanent_code.is_some() && auto_accept;
    }

    pub fn permanent_code(&self) -> Option<&str> {
        self.permanent_code.as_deref()
    }

    fn prune_failures(&mut self) {
        let now = Instant::now();
        self.failures
            .retain(|t| now.saturating_duration_since(*t) < RATE_LIMIT_WINDOW);
    }

    /// Constant-time authentication enforcing `allow_remote_assist` and `auth_mode`.
    pub fn verify_and_consume(&mut self, submitted_code: &str) -> Result<AuthGrantKind, InviteError> {
        if !self.allow_remote_assist {
            return Err(InviteError::RemoteAssistDisabled);
        }

        self.prune_failures();
        if self.failures.len() >= RATE_LIMIT_MAX_FAILURES {
            return Err(InviteError::RateLimited);
        }

        if self.auth_mode == RemoteAuthMode::ManualConfirmOnly {
            return Ok(AuthGrantKind::ManualConfirmOnly);
        }

        let actual = submitted_code.trim().as_bytes();
        let mut had_expired = false;

        let check_temp = matches!(
            self.auth_mode,
            RemoteAuthMode::CodeAndManualConfirm | RemoteAuthMode::TemporaryCode
        );
        let check_perm = matches!(
            self.auth_mode,
            RemoteAuthMode::CodeAndManualConfirm | RemoteAuthMode::CustomCode
        );

        if check_temp {
            if let Some(inv) = self.active.as_ref() {
                if inv.is_expired() {
                    self.active = None;
                    had_expired = true;
                } else {
                    let expected = inv.code.as_bytes();
                    if expected.len() == actual.len() && bool::from(expected.ct_eq(actual)) {
                        self.active = None;
                        return Ok(AuthGrantKind::OneTimeCode);
                    }
                }
            }
        }

        if check_perm {
            if let Some(ref pwd) = self.permanent_code {
                let expected = pwd.as_bytes();
                if expected.len() == actual.len() && bool::from(expected.ct_eq(actual)) {
                    let auto_accept = self.auth_mode == RemoteAuthMode::CustomCode
                        && self.permanent_auto_accept;
                    return Ok(AuthGrantKind::PermanentCode { auto_accept });
                }
            }
        }

        self.failures.push(Instant::now());
        let no_available_secret =
            (!check_temp || self.active.is_none()) && (!check_perm || self.permanent_code.is_none());
        if no_available_secret {
            if had_expired {
                Err(InviteError::Expired)
            } else {
                Err(InviteError::NoActiveInvitation)
            }
        } else {
            Err(InviteError::WrongCode)
        }
    }
}
