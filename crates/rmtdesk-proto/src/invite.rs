use std::time::{Duration, Instant};

use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::identity::DeviceId;

pub const INVITE_TTL: Duration = Duration::from_secs(300); // 5 minutes
pub const RECONNECT_TOKEN_TTL: Duration = Duration::from_secs(60);
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub const RATE_LIMIT_MAX_FAILURES: usize = 5;
const CLOUD_MAX_FAILURES: usize = 20;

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

/// Primary connection authentication mode selectable in Security settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ConnectAuthMode {
    /// Default: connect directly upon valid verification code without extra manual popup.
    #[default]
    #[serde(alias = "TemporaryCode", alias = "CustomCode")]
    CodeOnly,
    /// No code required; always pops up manual confirmation dialog on this device.
    ManualConfirmOnly,
    /// Requires valid verification code AND manual confirmation on this device.
    CodeAndManualConfirm,
}

impl ConnectAuthMode {
    pub const ALL: [Self; 3] = [
        Self::CodeOnly,
        Self::ManualConfirmOnly,
        Self::CodeAndManualConfirm,
    ];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::CodeOnly => "验证码连接",
            Self::ManualConfirmOnly => "本机手动确认",
            Self::CodeAndManualConfirm => "验证码+本机确认",
        }
    }

    pub fn desc_zh(self) -> &'static str {
        match self {
            Self::CodeOnly => "输入有效验证码即可连接",
            Self::ManualConfirmOnly => "收到请求后在本机同意",
            Self::CodeAndManualConfirm => "先验证验证码，再由本机同意",
        }
    }

    pub fn uses_code(self) -> bool {
        matches!(self, Self::CodeOnly | Self::CodeAndManualConfirm)
    }
}

/// Which verification code types are accepted when `ConnectAuthMode::uses_code()` is true.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CodeVerificationKind {
    /// Only accept the rolling 8-digit temporary code.
    TemporaryOnly,
    /// Only accept the user-defined permanent custom code.
    CustomOnly,
    /// Default: accept both temporary code and custom permanent code.
    #[default]
    Both,
}

impl CodeVerificationKind {
    pub const ALL: [Self; 3] = [Self::Both, Self::TemporaryOnly, Self::CustomOnly];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::TemporaryOnly => "仅使用临时验证码",
            Self::CustomOnly => "仅使用自定义验证码",
            Self::Both => "同时使用两种验证码",
        }
    }

    pub fn allows_temporary(self) -> bool {
        matches!(self, Self::TemporaryOnly | Self::Both)
    }

    pub fn allows_custom(self) -> bool {
        matches!(self, Self::CustomOnly | Self::Both)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthGrantKind {
    OneTimeCode { auto_accept: bool },
    ManualConfirmOnly,
    PermanentCode { auto_accept: bool },
    ReconnectToken,
}

impl AuthGrantKind {
    pub fn should_auto_accept(self) -> bool {
        match self {
            Self::OneTimeCode { auto_accept } | Self::PermanentCode { auto_accept } => auto_accept,
            Self::ManualConfirmOnly => false,
            Self::ReconnectToken => true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReconnectGrant {
    pub allow_control: bool,
    pub allow_audio: bool,
    pub monitor_index: u32,
    /// `None` permits viewer-side display switching. A specific display is host-only.
    pub restricted_display: Option<u32>,
}

struct StoredReconnectToken {
    token: [u8; 32],
    peer: DeviceId,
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
        self.remaining_secs_at(Instant::now())
    }

    fn remaining_secs_at(&self, now: Instant) -> u64 {
        let remaining = self.expires_at.saturating_duration_since(now);
        remaining
            .as_secs()
            .saturating_add(u64::from(remaining.subsec_nanos() != 0))
    }
}

#[cfg(test)]
#[test]
fn countdown_reaches_zero_only_when_an_invitation_expires() {
    let invite = Invitation::generate(Duration::from_secs(300));
    assert_eq!(invite.remaining_secs_at(invite.created_at), 300);
    assert_eq!(
        invite.remaining_secs_at(invite.expires_at - Duration::from_millis(1)),
        1
    );
    assert_eq!(invite.remaining_secs_at(invite.expires_at), 0);
    assert_eq!(
        invite.remaining_secs_at(invite.expires_at + Duration::from_secs(1)),
        0
    );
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
    let (id_part, code) = rest.rsplit_once(char::is_whitespace)?;
    let code_chars = code.chars().count();
    if !(6..=32).contains(&code_chars) || code.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let id = DeviceId::parse_flexible(id_part).ok()?;
    Some((id, code.to_string()))
}

fn constant_time_secret_eq(expected: &[u8], actual: &[u8]) -> bool {
    let expected_hash: [u8; 32] = Sha256::digest(expected).into();
    let actual_hash: [u8; 32] = Sha256::digest(actual).into();
    bool::from(expected_hash.ct_eq(&actual_hash))
}

/// Host-side authenticator enforcing remote assist toggle, connection auth mode, code kind, and rate limiting.
pub struct InviteManager {
    allow_remote_assist: bool,
    auth_mode: ConnectAuthMode,
    code_kind: CodeVerificationKind,
    active: Option<Invitation>,
    permanent_code: Option<String>,
    reconnect_token: Option<StoredReconnectToken>,
    authorization_revision: u64,
    failures: Vec<(Option<DeviceId>, Instant)>,
}

impl Default for InviteManager {
    fn default() -> Self {
        Self {
            allow_remote_assist: true,
            auth_mode: ConnectAuthMode::CodeOnly,
            code_kind: CodeVerificationKind::Both,
            active: None,
            permanent_code: None,
            reconnect_token: None,
            authorization_revision: 0,
            failures: Vec::new(),
        }
    }
}

impl InviteManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_allow_remote_assist(&mut self, allow: bool) {
        if self.allow_remote_assist != allow {
            self.invalidate_authorization();
        }
        self.allow_remote_assist = allow;
    }

    pub fn allow_remote_assist(&self) -> bool {
        self.allow_remote_assist
    }

    pub fn set_auth_policy(&mut self, mode: ConnectAuthMode, code_kind: CodeVerificationKind) {
        if self.auth_mode != mode || self.code_kind != code_kind {
            self.invalidate_authorization();
        }
        self.auth_mode = mode;
        self.code_kind = code_kind;
    }

    pub fn authorization_revision(&self) -> u64 {
        self.authorization_revision
    }

    fn invalidate_authorization(&mut self) {
        self.authorization_revision = self.authorization_revision.wrapping_add(1);
        self.reconnect_token = None;
    }

    pub fn auth_mode(&self) -> ConnectAuthMode {
        self.auth_mode
    }

    pub fn code_kind(&self) -> CodeVerificationKind {
        self.code_kind
    }

    pub fn generate(&mut self) -> &Invitation {
        self.active = Some(Invitation::generate(INVITE_TTL));
        self.active.as_ref().unwrap()
    }

    pub fn revoke(&mut self) {
        self.active = None;
    }

    pub fn issue_reconnect_token(&mut self, peer: DeviceId, grant: ReconnectGrant) -> [u8; 32] {
        let mut token = [0u8; 32];
        OsRng.fill_bytes(&mut token);
        self.reconnect_token = Some(StoredReconnectToken {
            token,
            peer,
            grant,
            expires_at: Instant::now() + RECONNECT_TOKEN_TTL,
        });
        token
    }

    pub fn clear_reconnect_token(&mut self) {
        self.reconnect_token = None;
    }

    /// Clears the stored reconnect token only if it matches `token`.
    pub fn clear_reconnect_token_if(&mut self, token: &[u8; 32]) {
        if let Some(ref rt) = self.reconnect_token {
            if bool::from(rt.token.ct_eq(token)) {
                self.reconnect_token = None;
            }
        }
    }

    /// Refreshes the active reconnect token's TTL during an ongoing session if it matches `token`.
    pub fn refresh_reconnect_token(&mut self, token: &[u8; 32]) {
        if let Some(ref mut rt) = self.reconnect_token {
            if bool::from(rt.token.ct_eq(token)) {
                rt.expires_at = Instant::now() + RECONNECT_TOKEN_TTL;
            }
        }
    }

    /// Refreshes the active reconnect token's TTL when a session drops unexpectedly.
    pub fn extend_reconnect_window(&mut self, grant: ReconnectGrant) {
        if let Some(ref mut rt) = self.reconnect_token {
            rt.grant = grant;
            rt.expires_at = Instant::now() + RECONNECT_TOKEN_TTL;
        }
    }

    /// Refreshes the stored reconnect token only if it matches `token`.
    pub fn extend_reconnect_window_if(&mut self, token: &[u8; 32], grant: ReconnectGrant) {
        if let Some(ref mut rt) = self.reconnect_token {
            if bool::from(rt.token.ct_eq(token)) {
                rt.grant = grant;
                rt.expires_at = Instant::now() + RECONNECT_TOKEN_TTL;
            }
        }
    }

    pub fn verify_reconnect_token(
        &mut self,
        peer: DeviceId,
        submitted: &[u8; 32],
    ) -> Option<ReconnectGrant> {
        if !self.allow_remote_assist {
            return None;
        }
        let stored = self.reconnect_token.as_mut()?;
        if Instant::now() >= stored.expires_at {
            self.reconnect_token = None;
            return None;
        }
        if stored.peer != peer || !bool::from(stored.token.ct_eq(submitted)) {
            return None;
        }
        stored.expires_at = Instant::now() + RECONNECT_TOKEN_TTL;
        Some(stored.grant.clone())
    }

    pub fn active(&mut self) -> Option<&Invitation> {
        if self.active.as_ref().is_some_and(Invitation::is_expired) {
            self.active = None;
        }
        self.active.as_ref()
    }

    /// Sets or clears the user-defined permanent verification code (6..=32 chars).
    pub fn set_permanent_code(&mut self, code: Option<String>) {
        let code = code.and_then(|p| {
            let trimmed = p.trim().to_string();
            let char_count = trimmed.chars().count();
            if (6..=32).contains(&char_count)
                && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
            {
                Some(trimmed)
            } else {
                None
            }
        });
        if self.permanent_code != code {
            self.invalidate_authorization();
            self.permanent_code = code;
        }
    }

    pub fn permanent_code(&self) -> Option<&str> {
        self.permanent_code.as_deref()
    }

    fn prune_failures(&mut self) {
        let now = Instant::now();
        self.failures
            .retain(|(_, t)| now.saturating_duration_since(*t) < RATE_LIMIT_WINDOW);
    }

    /// Constant-time authentication enforcing `allow_remote_assist`, `auth_mode`, and `code_kind`.
    pub fn verify_and_consume(
        &mut self,
        submitted_code: &str,
    ) -> Result<AuthGrantKind, InviteError> {
        self.verify_and_consume_from(submitted_code, None)
    }

    /// Supply a device ID only when the cloud signaling service proved ownership of its key.
    pub fn verify_and_consume_from(
        &mut self,
        submitted_code: &str,
        verified_cloud_peer: Option<DeviceId>,
    ) -> Result<AuthGrantKind, InviteError> {
        if !self.allow_remote_assist {
            return Err(InviteError::RemoteAssistDisabled);
        }

        if self.auth_mode == ConnectAuthMode::ManualConfirmOnly {
            return Ok(AuthGrantKind::ManualConfirmOnly);
        }

        self.prune_failures();
        let peer_failures = self
            .failures
            .iter()
            .filter(|(peer, _)| *peer == verified_cloud_peer)
            .count();
        let cloud_rate_limited = verified_cloud_peer.is_some()
            && self
                .failures
                .iter()
                .filter(|(peer, _)| peer.is_some())
                .count()
                >= CLOUD_MAX_FAILURES;
        if peer_failures >= RATE_LIMIT_MAX_FAILURES || cloud_rate_limited {
            return Err(InviteError::RateLimited);
        }

        let auto_accept = self.auth_mode == ConnectAuthMode::CodeOnly;
        let actual = submitted_code.trim().as_bytes();
        let mut had_expired = false;

        let check_temp = self.code_kind.allows_temporary();
        let check_perm = self.code_kind.allows_custom();

        if check_temp {
            if let Some(inv) = self.active.as_ref() {
                if inv.is_expired() {
                    self.active = None;
                    had_expired = true;
                } else {
                    let expected = inv.code.as_bytes();
                    if constant_time_secret_eq(expected, actual) {
                        self.active = None;
                        return Ok(AuthGrantKind::OneTimeCode { auto_accept });
                    }
                }
            }
        }

        if check_perm {
            if let Some(ref pwd) = self.permanent_code {
                let expected = pwd.as_bytes();
                if constant_time_secret_eq(expected, actual) {
                    return Ok(AuthGrantKind::PermanentCode { auto_accept });
                }
            }
        }

        self.failures.push((verified_cloud_peer, Instant::now()));
        let no_available_secret = (!check_temp || self.active.is_none())
            && (!check_perm || self.permanent_code.is_none());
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_approval_revision_changes_only_when_access_policy_changes() {
        let mut invites = InviteManager::new();
        let original = invites.authorization_revision();
        invites.generate();
        invites.set_allow_remote_assist(true);
        assert_eq!(invites.authorization_revision(), original);

        invites.set_allow_remote_assist(false);
        invites.set_allow_remote_assist(true);
        assert_ne!(invites.authorization_revision(), original);
        let current = invites.authorization_revision();
        invites.set_permanent_code(Some("test-code".into()));
        assert_ne!(invites.authorization_revision(), current);
    }

    #[test]
    fn cloud_pin_failures_are_scoped_and_do_not_block_reconnect() {
        let mut invites = InviteManager::new();
        let viewer = DeviceId(100_000_001);
        let other = DeviceId(100_000_002);
        invites.set_permanent_code(Some("correct-code".into()));
        let token = invites.issue_reconnect_token(
            viewer,
            ReconnectGrant {
                allow_control: true,
                allow_audio: false,
                monitor_index: 0,
                restricted_display: None,
            },
        );

        for _ in 0..RATE_LIMIT_MAX_FAILURES {
            assert_eq!(
                invites.verify_and_consume_from("incorrect", Some(viewer)),
                Err(InviteError::WrongCode)
            );
        }
        assert_eq!(
            invites.verify_and_consume_from("correct-code", Some(viewer)),
            Err(InviteError::RateLimited)
        );
        assert!(invites
            .verify_and_consume_from("correct-code", Some(other))
            .is_ok());
        assert!(invites.verify_reconnect_token(other, &token).is_none());
        assert!(invites.verify_reconnect_token(viewer, &token).is_some());

        let additional_viewers = (0..3).map(|offset| DeviceId(100_001_000 + offset));
        for device in additional_viewers {
            for _ in 0..RATE_LIMIT_MAX_FAILURES {
                assert_eq!(
                    invites.verify_and_consume_from("incorrect", Some(device)),
                    Err(InviteError::WrongCode)
                );
            }
        }
        assert_eq!(
            invites.verify_and_consume_from("correct-code", Some(other)),
            Err(InviteError::RateLimited)
        );
        assert!(invites.verify_and_consume("correct-code").is_ok());
        invites.set_permanent_code(Some("new-code".into()));
        assert!(invites.verify_reconnect_token(viewer, &token).is_none());
    }
}
