use std::time::{Duration, Instant};

use rand::rngs::OsRng;
use rand::RngCore;
use subtle::ConstantTimeEq;
use thiserror::Error;

use crate::identity::DeviceId;

pub const INVITE_TTL: Duration = Duration::from_secs(300); // 5 minutes
pub const RECONNECT_TOKEN_TTL: Duration = Duration::from_secs(60);
pub const RATE_LIMIT_WINDOW: Duration = Duration::from_secs(60);
pub const RATE_LIMIT_MAX_FAILURES: usize = 5;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum InviteError {
    #[error("当前未开启远程协助或验证码已失效")]
    NoActiveInvitation,
    #[error("验证码已过期，请被控方重新生成")]
    Expired,
    #[error("尝试过于频繁，请稍后再试")]
    RateLimited,
    #[error("验证码或访问密码错误")]
    WrongCode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthGrantKind {
    OneTimeCode,
    UnattendedPassword,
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

/// Formats full copyable invite string compatible with RMTDesk convention: `RMTDesk <20-hex-id> <8-digit-code>`.
pub fn format_invite_text(device_id: &DeviceId, code: &str) -> String {
    format!("RMTDesk {} {}", device_id.to_hex(), code)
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

/// Host-side authenticator supporting BOTH 8-digit one-time verification code
/// and optional unattended access password (disabled by default), with shared rate limiting.
#[derive(Default)]
pub struct InviteManager {
    active: Option<Invitation>,
    unattended_password: Option<String>,
    reconnect_token: Option<StoredReconnectToken>,
    failures: Vec<Instant>,
}

impl InviteManager {
    pub fn new() -> Self {
        Self::default()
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
            // Rotate TTL on successful resume so subsequent hops also stay protected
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

    pub fn set_unattended_password(&mut self, password: Option<String>) {
        self.unattended_password = password.and_then(|p| {
            let trimmed = p.trim().to_string();
            if trimmed.len() >= 6 {
                Some(trimmed)
            } else {
                None
            }
        });
    }

    pub fn has_unattended_password(&self) -> bool {
        self.unattended_password.is_some()
    }

    pub fn can_accept_any(&mut self) -> bool {
        self.active().is_some() || self.unattended_password.is_some()
    }

    pub fn is_rate_limited(&mut self) -> bool {
        self.prune_failures();
        self.failures.len() >= RATE_LIMIT_MAX_FAILURES
    }

    fn prune_failures(&mut self) {
        let now = Instant::now();
        self.failures
            .retain(|t| now.saturating_duration_since(*t) < RATE_LIMIT_WINDOW);
    }

    /// Constant-time check against active 8-digit code (consumed immediately) or optional unattended password.
    pub fn verify_and_consume(&mut self, submitted_code: &str) -> Result<AuthGrantKind, InviteError> {
        self.prune_failures();
        if self.failures.len() >= RATE_LIMIT_MAX_FAILURES {
            return Err(InviteError::RateLimited);
        }

        let actual = submitted_code.trim().as_bytes();
        let mut had_expired = false;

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

        if let Some(ref pwd) = self.unattended_password {
            let expected = pwd.as_bytes();
            if expected.len() == actual.len() && bool::from(expected.ct_eq(actual)) {
                return Ok(AuthGrantKind::UnattendedPassword);
            }
        }

        self.failures.push(Instant::now());
        if self.active.is_none() && self.unattended_password.is_none() {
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
