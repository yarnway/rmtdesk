use serde::{Deserialize, Serialize};

use crate::identity::DeviceId;
use crate::signaling::OsKind;

/// Special monitor index representing the combined panoramic virtual desktop across all displays.
pub const ALL_MONITORS_INDEX: u32 = u32::MAX;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum QualityPreset {
    #[default]
    Auto, // Dynamically adjusts resolution, FPS & bitrate by live RTT/loss (720p30 <-> 1080p60 <-> 1440p60)
    Fast,     // 1280x720 @ 30fps, 2.5 Mbps
    Balanced, // 1920x1080 @ 60fps, 12 Mbps
    Detail,   // 2560x1440 @ 60fps, 24 Mbps
    Ultra,    // 3840x2160 @ 60fps, 45 Mbps
}

impl QualityPreset {
    pub const ALL: [QualityPreset; 5] = [
        QualityPreset::Auto,
        QualityPreset::Balanced,
        QualityPreset::Detail,
        QualityPreset::Ultra,
        QualityPreset::Fast,
    ];

    /// Concrete initial encoding tier when starting a session (`Auto` starts at 1080p60 `Balanced`).
    pub fn initial_tier(self) -> QualityPreset {
        match self {
            QualityPreset::Auto => QualityPreset::Balanced,
            other => other,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            QualityPreset::Auto => "自动 · 随网络智能调节",
            QualityPreset::Balanced => "高清 · 1080p / 60 fps",
            QualityPreset::Detail => "超清 · 1440p / 60 fps",
            QualityPreset::Ultra => "原画 · 4K / 60 fps",
            QualityPreset::Fast => "流畅 · 720p / 30 fps",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            QualityPreset::Auto => "自动",
            QualityPreset::Fast => "720p",
            QualityPreset::Balanced => "1080p",
            QualityPreset::Detail => "2K",
            QualityPreset::Ultra => "4K",
        }
    }

    pub fn max_width(self) -> u32 {
        match self.initial_tier() {
            QualityPreset::Fast => 1280,
            QualityPreset::Balanced => 1920,
            QualityPreset::Detail => 2560,
            QualityPreset::Ultra => 3840,
            QualityPreset::Auto => 1920,
        }
    }

    pub fn max_height(self) -> u32 {
        match self.initial_tier() {
            QualityPreset::Fast => 720,
            QualityPreset::Balanced => 1080,
            QualityPreset::Detail => 1440,
            QualityPreset::Ultra => 2160,
            QualityPreset::Auto => 1080,
        }
    }

    pub fn max_fps(self) -> u32 {
        match self.initial_tier() {
            QualityPreset::Fast => 30,
            QualityPreset::Balanced
            | QualityPreset::Detail
            | QualityPreset::Ultra
            | QualityPreset::Auto => 60,
        }
    }

    pub fn bitrate_bps(self) -> u32 {
        match self.initial_tier() {
            QualityPreset::Fast => 2_500_000,
            QualityPreset::Balanced => 12_000_000,
            QualityPreset::Detail => 24_000_000,
            QualityPreset::Ultra => 45_000_000,
            QualityPreset::Auto => 12_000_000,
        }
    }

    pub fn min_abr_bitrate_bps(self) -> u32 {
        match self.initial_tier() {
            QualityPreset::Fast => 600_000,
            QualityPreset::Balanced => 1_500_000,
            QualityPreset::Detail => 3_000_000,
            QualityPreset::Ultra => 6_000_000,
            QualityPreset::Auto => 1_500_000,
        }
    }

    pub fn fit_dimensions(self, src_w: u32, src_h: u32) -> (u32, u32) {
        if src_w == 0 || src_h == 0 {
            return (1280, 720);
        }
        let max_w = self.max_width() as f64;
        let max_h = self.max_height() as f64;
        let scale = (max_w / src_w as f64).min(max_h / src_h as f64).min(1.0);
        let w = (((src_w as f64 * scale).round() as u32) & !1).max(64);
        let h = (((src_h as f64 * scale).round() as u32) & !1).max(64);
        (w, h)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: u32,
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VideoCodec {
    H264AnnexB,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MouseMode {
    Absolute,
    Relative,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ShortcutKind {
    Escape,
    AltTab,
    WinD,
    CtrlShiftEsc,
    LockScreen,
    FileExplorer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum InputEvent {
    MouseMove {
        nx: f32,
        ny: f32,
    },
    MouseMoveRelative {
        dx: i32,
        dy: i32,
    },
    MouseButton {
        button: u8,
        pressed: bool,
        nx: f32,
        ny: f32,
    },
    MouseWheel {
        delta_x: i32,
        delta_y: i32,
        nx: f32,
        ny: f32,
    },
    Key {
        vk: u16,
        extended: bool,
        pressed: bool,
    },
    Shortcut(ShortcutKind),
    ReleaseAll,
}

/// Real-time receiver telemetry sent every 500ms to drive host Adaptive Bitrate (ABR).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct NetworkFeedback {
    pub rtt_ms: u32,
    pub loss_permille: u16, // 0..1000 (e.g. 25 = 2.5% packet loss)
    pub recv_fps: f32,
    /// Time from entering the receiver's decode queue to producing the frame, or zero if unsampled.
    pub decode_ms: f32,
}

/// Unencrypted initial key exchange & cryptographic device identity proof.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HandshakeMsg {
    ClientHello {
        target_device_id: DeviceId,
        viewer_ephemeral_pk: [u8; 32],
        viewer_nonce: [u8; 32],
    },
    ServerHello {
        host_ed25519_pk: [u8; 32],
        host_ephemeral_pk: [u8; 32],
        host_nonce: [u8; 32],
        signature: Vec<u8>,
    },
}

/// AEAD-encrypted peer-to-peer session messages.
#[derive(Clone, Serialize, Deserialize)]
pub enum SessionMsg {
    AuthSubmit {
        code: String,
        quality: QualityPreset,
        viewer_os: OsKind,
        reconnect_token: Option<[u8; 32]>,
    },
    AuthWaiting {
        monitors: Vec<MonitorInfo>,
        host_name: String,
        host_os: OsKind,
    },
    AuthRejected {
        reason: String,
    },
    SessionStarted {
        allow_control: bool,
        allow_audio: bool,
        monitor_index: u32,
        monitors: Vec<MonitorInfo>,
        quality: QualityPreset,
        host_os: OsKind,
        encoder_hardware: bool,
        encoder_name: String,
        reconnect_token: [u8; 32],
    },
    VideoFrame {
        seq: u32,
        timestamp_ms: u64,
        is_keyframe: bool,
        codec: VideoCodec,
        width: u16,
        height: u16,
        data: Vec<u8>,
    },
    AudioFrame {
        seq: u32,
        sample_rate: u32,
        channels: u8,
        frame_count: u16,
        adpcm_data: Vec<u8>,
    },
    SetAudioEnabled(bool),
    RequestKeyframe,
    NetworkFeedback(NetworkFeedback),
    Input(InputEvent),
    SetQuality(QualityPreset),
    QualityApplied {
        quality: QualityPreset,
        ok: bool,
    },
    SwitchMonitor(u32),
    RefreshMonitors,
    MonitorSwitched {
        monitor_index: u32,
        monitors: Vec<MonitorInfo>,
    },
    ClipboardText(String),
    FileOffer {
        transfer_id: u64,
        file_name: String,
        total_size: u64,
        sha256: [u8; 32],
    },
    FileAccept {
        transfer_id: u64,
        accepted: bool,
        reason: String,
    },
    FileChunk {
        transfer_id: u64,
        offset: u64,
        data: Vec<u8>,
    },
    FileAck {
        transfer_id: u64,
        received_bytes: u64,
    },
    FileComplete {
        transfer_id: u64,
        ok: bool,
        saved_path: String,
        message: String,
    },
    FileCancel {
        transfer_id: u64,
    },
    Ping(u64),
    Pong(u64),
    Bye {
        reason: String,
    },
}

// Session messages may carry credentials, keystrokes or private media.
impl std::fmt::Debug for SessionMsg {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::AuthSubmit { .. } => "AuthSubmit",
            Self::AuthWaiting { .. } => "AuthWaiting",
            Self::AuthRejected { .. } => "AuthRejected",
            Self::SessionStarted { .. } => "SessionStarted",
            Self::VideoFrame { .. } => "VideoFrame",
            Self::AudioFrame { .. } => "AudioFrame",
            Self::SetAudioEnabled(..) => "SetAudioEnabled",
            Self::RequestKeyframe => "RequestKeyframe",
            Self::NetworkFeedback(..) => "NetworkFeedback",
            Self::Input(..) => "Input",
            Self::SetQuality(..) => "SetQuality",
            Self::QualityApplied { .. } => "QualityApplied",
            Self::SwitchMonitor(..) => "SwitchMonitor",
            Self::RefreshMonitors => "RefreshMonitors",
            Self::MonitorSwitched { .. } => "MonitorSwitched",
            Self::ClipboardText(..) => "ClipboardText",
            Self::FileOffer { .. } => "FileOffer",
            Self::FileAccept { .. } => "FileAccept",
            Self::FileChunk { .. } => "FileChunk",
            Self::FileAck { .. } => "FileAck",
            Self::FileComplete { .. } => "FileComplete",
            Self::FileCancel { .. } => "FileCancel",
            Self::Ping(..) => "Ping",
            Self::Pong(..) => "Pong",
            Self::Bye { .. } => "Bye",
        })
    }
}

/// Cross-OS modifier translation helper: maps Windows Ctrl <-> macOS Cmd when controlling across OSes.
pub fn map_cross_os_vk(vk: u16, local_os: OsKind, remote_os: OsKind, enable_swap: bool) -> u16 {
    if !enable_swap || local_os == remote_os {
        return vk;
    }
    match (local_os, remote_os) {
        (OsKind::MacOS, OsKind::Windows) | (OsKind::Windows, OsKind::MacOS) => match vk {
            0x5B => 0xA2,        // LWin/LCmd -> LCtrl
            0x5C => 0xA3,        // RWin/RCmd -> RCtrl
            0x11 | 0xA2 => 0x5B, // LCtrl -> LWin/LCmd
            0xA3 => 0x5C,        // RCtrl -> RWin/RCmd
            other => other,
        },
        _ => vk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::{build_handshake_transcript, EphemeralKeyPair, SessionCipher};
    use crate::identity::{verify_device_signature, DeviceIdentity};
    use crate::invite::{
        format_invite_text, parse_invite_text, AuthGrantKind, CodeVerificationKind,
        ConnectAuthMode, InviteError, InviteManager,
    };
    use crate::signaling::{unwrap_udp_relay, wrap_udp_relay};

    #[test]
    fn identity_sign_verify_and_id_binding() {
        let host = DeviceIdentity::generate();
        let id = host.device_id();
        let grouped = id.to_grouped();
        assert_eq!(DeviceId::parse_flexible(&grouped).unwrap(), id);

        let v_eph = EphemeralKeyPair::generate();
        let h_eph = EphemeralKeyPair::generate();
        let transcript = build_handshake_transcript(
            &id,
            &v_eph.public,
            &h_eph.public,
            &v_eph.nonce,
            &h_eph.nonce,
        );
        let sig = host.sign(&transcript);
        verify_device_signature(&id, &host.public_key_bytes(), &transcript, &sig).unwrap();

        let other = DeviceIdentity::generate();
        assert!(verify_device_signature(
            &other.device_id(),
            &host.public_key_bytes(),
            &transcript,
            &sig
        )
        .is_err());
    }

    #[test]
    fn session_cipher_encrypt_decrypt_and_replay() {
        let v = EphemeralKeyPair::generate();
        let h = EphemeralKeyPair::generate();
        let s1 = v.diffie_hellman(&h.public).unwrap();
        let s2 = h.diffie_hellman(&v.public).unwrap();
        assert_eq!(s1, s2);

        let mut viewer_cipher = SessionCipher::derive(&s1, &v.nonce, &h.nonce, false);
        let mut host_cipher = SessionCipher::derive(&s2, &v.nonce, &h.nonce, true);

        let p1 = viewer_cipher.seal(b"hello remote").unwrap();
        let p2 = viewer_cipher.seal(b"second packet").unwrap();
        assert_eq!(host_cipher.open(&p2).unwrap(), b"second packet");
        assert_eq!(host_cipher.open(&p1).unwrap(), b"hello remote");
        assert!(host_cipher.open(&p1).is_err());
    }

    #[test]
    fn invite_code_and_unattended_password_and_rate_limit() {
        let host = DeviceIdentity::generate();
        let mut mgr = InviteManager::new();
        let code = mgr.generate().code.clone();
        assert_eq!(code.len(), 8);

        let text = format_invite_text(&host.device_id(), &code);
        let (parsed_id, parsed_code) = parse_invite_text(&text).unwrap();
        assert_eq!(parsed_id, host.device_id());
        assert_eq!(parsed_code, code);

        let incorrect = if code == "00000000" {
            "00000001"
        } else {
            "00000000"
        };
        assert_eq!(
            mgr.verify_and_consume(incorrect),
            Err(InviteError::WrongCode)
        );
        assert_eq!(
            mgr.verify_and_consume(&code),
            Ok(AuthGrantKind::OneTimeCode { auto_accept: true })
        );
        assert_eq!(
            mgr.verify_and_consume(&code),
            Err(InviteError::NoActiveInvitation)
        );

        mgr.set_permanent_code(Some("Secret123!".into()));
        // Default policy: CodeOnly + Both -> connects directly with custom code
        assert_eq!(
            mgr.verify_and_consume("Secret123!"),
            Ok(AuthGrantKind::PermanentCode { auto_accept: true })
        );
        // TemporaryOnly rejects custom permanent code
        mgr.set_auth_policy(
            ConnectAuthMode::CodeOnly,
            CodeVerificationKind::TemporaryOnly,
        );
        assert_eq!(
            mgr.verify_and_consume("Secret123!"),
            Err(InviteError::NoActiveInvitation)
        );
        // CodeAndManualConfirm requires manual approval after verifying code
        mgr.set_auth_policy(
            ConnectAuthMode::CodeAndManualConfirm,
            CodeVerificationKind::CustomOnly,
        );
        assert_eq!(
            mgr.verify_and_consume("Secret123!"),
            Ok(AuthGrantKind::PermanentCode { auto_accept: false })
        );
        // ManualConfirmOnly accepts empty code for manual host confirmation
        mgr.set_auth_policy(
            ConnectAuthMode::ManualConfirmOnly,
            CodeVerificationKind::Both,
        );
        assert_eq!(
            mgr.verify_and_consume(""),
            Ok(AuthGrantKind::ManualConfirmOnly)
        );
        // Disabling remote assist rejects everything immediately
        mgr.set_allow_remote_assist(false);
        assert_eq!(
            mgr.verify_and_consume("Secret123!"),
            Err(InviteError::RemoteAssistDisabled)
        );
        mgr.set_allow_remote_assist(true);
        mgr.set_auth_policy(ConnectAuthMode::CodeOnly, CodeVerificationKind::CustomOnly);

        for _ in 0..3 {
            let _ = mgr.verify_and_consume("wrongpwd");
        }
        assert_eq!(
            mgr.verify_and_consume("Secret123!"),
            Err(InviteError::RateLimited)
        );
    }

    #[test]
    fn udp_relay_envelope_roundtrip_and_cross_os_vk() {
        let wrapped = wrap_udp_relay(0x1234_5678_9abc_def0, true, b"encrypted-datagram");
        let (sid, is_host, body) = unwrap_udp_relay(&wrapped).unwrap();
        assert_eq!(sid, 0x1234_5678_9abc_def0);
        assert!(is_host);
        assert_eq!(body, b"encrypted-datagram");

        assert_eq!(
            map_cross_os_vk(0x5B, OsKind::MacOS, OsKind::Windows, true),
            0xA2
        );
        assert_eq!(
            map_cross_os_vk(0xA2, OsKind::Windows, OsKind::MacOS, true),
            0x5B
        );
        assert_eq!(
            map_cross_os_vk(0x5B, OsKind::Windows, OsKind::Windows, true),
            0x5B
        );
    }

    #[test]
    fn reconnect_token_enforces_disable_policy_and_token_scoping() {
        use crate::invite::ReconnectGrant;
        let mut mgr = InviteManager::new();
        let peer = DeviceIdentity::generate().device_id();
        let other = DeviceIdentity::generate().device_id();
        let tok1 = mgr.issue_reconnect_token(
            peer,
            ReconnectGrant {
                allow_control: true,
                allow_audio: true,
                monitor_index: 0,
                restricted_display: None,
            },
        );
        assert!(mgr.verify_reconnect_token(peer, &tok1).is_some());
        assert!(mgr.verify_reconnect_token(other, &tok1).is_none());

        // Scoped clear with a wrong token must NOT clear tok1
        let wrong_tok = [0xAAu8; 32];
        mgr.clear_reconnect_token_if(&wrong_tok);
        assert!(mgr.verify_reconnect_token(peer, &tok1).is_some());

        // Scoped clear with tok1 clears it
        mgr.clear_reconnect_token_if(&tok1);
        assert!(mgr.verify_reconnect_token(peer, &tok1).is_none());

        // Disabling remote assist revokes active reconnect token
        let tok2 = mgr.issue_reconnect_token(
            peer,
            ReconnectGrant {
                allow_control: false,
                allow_audio: false,
                monitor_index: 0,
                restricted_display: None,
            },
        );
        mgr.set_allow_remote_assist(false);
        assert!(mgr.verify_reconnect_token(peer, &tok2).is_none());
        mgr.set_allow_remote_assist(true);
        assert!(mgr.verify_reconnect_token(peer, &tok2).is_none());

        // Switching to ManualConfirmOnly revokes active reconnect token
        let tok3 = mgr.issue_reconnect_token(
            peer,
            ReconnectGrant {
                allow_control: true,
                allow_audio: false,
                monitor_index: 0,
                restricted_display: None,
            },
        );
        mgr.set_auth_policy(
            ConnectAuthMode::ManualConfirmOnly,
            CodeVerificationKind::Both,
        );
        assert!(mgr.verify_reconnect_token(peer, &tok3).is_none());
    }
}
