use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use rand::RngCore;
use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tracing::{debug, info, warn};

use rmtdesk_ffi::audio::{
    AudioCapturer, AudioPlayer, AUDIO_CHANNELS, AUDIO_FRAME_SAMPLES_PER_CH, AUDIO_SAMPLE_RATE,
};
use rmtdesk_ffi::capture::DesktopCapturer;
use rmtdesk_ffi::codec::{H264Decoder, H264Encoder};
use rmtdesk_ffi::input::InputInjector;
use rmtdesk_ffi::platform::{
    clipboard_get_text, clipboard_sequence, clipboard_set_text, computer_name, enum_monitors,
    virtual_screen_rect,
};
use rmtdesk_ffi::FfiError;
use rmtdesk_proto::audio::{decode_stereo_adpcm, encode_stereo_adpcm, is_silent_pcm};
use rmtdesk_proto::crypto::{build_handshake_transcript, EphemeralKeyPair, SessionCipher};
use rmtdesk_proto::identity::{verify_device_signature, DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{AuthGrantKind, InviteManager, ReconnectGrant};
use rmtdesk_proto::now_ms;
use rmtdesk_proto::session::{
    HandshakeMsg, InputEvent, MonitorInfo, NetworkFeedback, QualityPreset, SessionMsg, VideoCodec,
    ALL_MONITORS_INDEX,
};
use rmtdesk_proto::signaling::{ActiveTransportKind, OsKind, TransportPreference};

use crate::abr::AbrController;
use crate::file_transfer::{
    compute_file_sha256, default_receive_dir, ChunkApplyOutcome, FileTransferProgress,
    IncomingTransferManager, TransferCompletion, TransferStatus, FILE_CHUNK_SIZE,
};
use crate::signaling_client::{prepare_udp_endpoints, IncomingPairInfo, SignalingClient};
use crate::transport::{
    establish_peer_link, EncryptedTransport, PeerLinkParams, TransportSender,
};
use crate::NetError;

#[derive(Debug, Clone, Copy)]
pub enum CaptureSource {
    /// Capture real OS monitor via DXGI/GDI (Windows) or ScreenCaptureKit/CGDisplay (macOS)
    Native,
    /// Single animated synthetic desktop surface for automated E2E CI testing without interactive display
    Synthetic { width: u32, height: u32 },
    /// Dual-display synthetic desktop (Primary 1920x1080 + Secondary 1280x720) for multi-monitor E2E tests
    SyntheticDual,
}

fn enumerate_source_monitors(source: CaptureSource) -> Vec<MonitorInfo> {
    match source {
        CaptureSource::Native => {
            let m = enum_monitors();
            if m.is_empty() {
                vec![MonitorInfo {
                    index: 0,
                    name: "Primary Display".into(),
                    left: 0,
                    top: 0,
                    width: 1280,
                    height: 720,
                    is_primary: true,
                }]
            } else {
                m
            }
        }
        CaptureSource::Synthetic { width, height } => vec![MonitorInfo {
            index: 0,
            name: "Synthetic-Display".into(),
            left: 0,
            top: 0,
            width,
            height,
            is_primary: true,
        }],
        CaptureSource::SyntheticDual => vec![
            MonitorInfo {
                index: 0,
                name: "Primary-1080p".into(),
                left: 0,
                top: 0,
                width: 1920,
                height: 1080,
                is_primary: true,
            },
            MonitorInfo {
                index: 1,
                name: "Secondary-720p".into(),
                left: 1920,
                top: 0,
                width: 1280,
                height: 720,
                is_primary: false,
            },
        ],
    }
}

fn resolve_monitor_rect(
    source: CaptureSource,
    monitors: &[MonitorInfo],
    active_monitor: u32,
) -> MonitorInfo {
    if active_monitor == ALL_MONITORS_INDEX {
        if matches!(source, CaptureSource::Native) {
            return virtual_screen_rect();
        }
        let min_l = monitors.iter().map(|m| m.left).min().unwrap_or(0);
        let min_t = monitors.iter().map(|m| m.top).min().unwrap_or(0);
        let max_r = monitors
            .iter()
            .map(|m| m.left + m.width as i32)
            .max()
            .unwrap_or(1920);
        let max_b = monitors
            .iter()
            .map(|m| m.top + m.height as i32)
            .max()
            .unwrap_or(1080);
        return MonitorInfo {
            index: ALL_MONITORS_INDEX,
            name: "全部屏幕（全景联合视图）".into(),
            left: min_l,
            top: min_t,
            width: (max_r - min_l).max(64) as u32,
            height: (max_b - min_t).max(64) as u32,
            is_primary: false,
        };
    }
    monitors
        .get(active_monitor as usize)
        .or_else(|| monitors.first())
        .cloned()
        .unwrap_or_else(virtual_screen_rect)
}

fn normalize_monitor_index(idx: u32, monitors: &[MonitorInfo]) -> u32 {
    if idx == ALL_MONITORS_INDEX {
        if monitors.len() > 1 {
            ALL_MONITORS_INDEX
        } else {
            0
        }
    } else if (idx as usize) < monitors.len() {
        idx
    } else {
        0
    }
}

#[derive(Debug, Clone, Copy)]
pub enum AudioSource {
    /// Capture real Windows WASAPI loopback system sound
    NativeLoopback,
    /// Generate a 440 Hz stereo test tone for automated E2E audio verification
    SyntheticTone,
    Disabled,
}

/* ==================== HOST SESSION ==================== */

#[derive(Debug)]
pub struct HostConsentRequest {
    pub from_device_id: DeviceId,
    pub peer_os: OsKind,
    pub requested_quality: QualityPreset,
    pub monitors: Vec<MonitorInfo>,
    pub transport: ActiveTransportKind,
    pub decision_tx: oneshot::Sender<HostConsentDecision>,
}

#[derive(Debug, Clone)]
pub struct HostConsentDecision {
    pub approved: bool,
    pub allow_control: bool,
    pub allow_audio: bool,
    pub monitor_index: u32,
}

#[derive(Debug, Clone)]
pub struct HostSessionStats {
    pub viewer_id: DeviceId,
    pub transport: ActiveTransportKind,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub bitrate_mbps: f32,
    pub allow_control: bool,
    pub allow_audio: bool,
    pub encoder_hardware: bool,
    pub encoder_name: String,
    pub active_monitor: u32,
    pub monitors: Vec<MonitorInfo>,
}

#[derive(Debug)]
pub enum HostEvent {
    IncomingConsent(HostConsentRequest),
    SharingStarted(HostSessionStats),
    StatsUpdated(HostSessionStats),
    InputReceived(InputEvent),
    FileReceived { path: String, message: String },
    Ended(String),
}

pub enum HostControlCmd {
    SetAllowControl(bool),
    SetAllowAudio(bool),
    SwitchMonitor(u32),
    Stop(String),
}

enum CaptureThreadCmd {
    SetQuality(QualityPreset),
    SetBitrate(u32),
    SwitchMonitor(u32),
    ForceKeyframe,
    Stop,
}

pub struct HostSessionConfig {
    pub capture_source: CaptureSource,
    pub audio_source: AudioSource,
    pub file_receive_dir: watch::Receiver<PathBuf>,
    pub auto_clipboard: bool,
    /// When false, rejects incoming FileOffer requests from the controlling peer.
    pub allow_file_transfer: bool,
    /// When true, skips interactive consent dialog (used for unattended password or automated tests)
    pub auto_accept: bool,
    pub auto_accept_allow_control: bool,
    pub auto_accept_allow_audio: bool,
    /// When false, records incoming InputEvents via HostEvent::InputReceived without injecting into real OS
    pub inject_os_input: bool,
}

pub fn local_video_quality(quality: QualityPreset) -> QualityPreset {
    // The Windows 7 Media Foundation H.264 decoder only supports up to 1080p.
    if cfg!(target_vendor = "win7") && !matches!(quality, QualityPreset::Balanced | QualityPreset::Fast) {
        QualityPreset::Balanced
    } else {
        quality
    }
}

impl Default for HostSessionConfig {
    fn default() -> Self {
        Self {
            capture_source: CaptureSource::Native,
            audio_source: AudioSource::NativeLoopback,
            file_receive_dir: watch::channel(default_receive_dir()).1,
            auto_clipboard: true,
            allow_file_transfer: true,
            auto_accept: false,
            auto_accept_allow_control: true,
            auto_accept_allow_audio: true,
            inject_os_input: true,
        }
    }
}

pub async fn run_host_session(
    identity: Arc<DeviceIdentity>,
    invites: Arc<Mutex<InviteManager>>,
    pair: IncomingPairInfo,
    config: HostSessionConfig,
    event_tx: mpsc::Sender<HostEvent>,
    mut ctrl_rx: mpsc::Receiver<HostControlCmd>,
) -> Result<(), NetError> {
    let (udp_sock, _local_eps, _pub) = prepare_udp_endpoints(pair.server_udp).await?;
    let mut raw_link = establish_peer_link(PeerLinkParams {
        session_id: pair.session_id,
        is_host: true,
        pref: pair.transport_pref,
        local_udp_socket: udp_sock,
        peer_endpoints: &pair.peer_endpoints,
        server_tcp: pair.server_tcp,
        server_udp: pair.server_udp,
    })
    .await?;

    // 1. Cryptographic E2E Handshake (Ed25519 identity proof + X25519 ECDH)
    let client_hello = raw_link.recv_handshake().await?;
    let (target_id, viewer_ephemeral_pk, viewer_nonce) = match client_hello {
        HandshakeMsg::ClientHello {
            target_device_id,
            viewer_ephemeral_pk,
            viewer_nonce,
        } => (target_device_id, viewer_ephemeral_pk, viewer_nonce),
        _ => return Err(NetError::Rejected("无效的握手消息".into())),
    };

    if target_id != identity.device_id() {
        return Err(NetError::Rejected("设备 ID 不匹配".into()));
    }

    let host_eph = EphemeralKeyPair::generate();
    let transcript = build_handshake_transcript(
        &target_id,
        &viewer_ephemeral_pk,
        &host_eph.public,
        &viewer_nonce,
        &host_eph.nonce,
    );
    let sig = identity.sign(&transcript);

    raw_link
        .send_handshake(&HandshakeMsg::ServerHello {
            host_ed25519_pk: identity.public_key_bytes(),
            host_ephemeral_pk: host_eph.public,
            host_nonce: host_eph.nonce,
            signature: sig.to_vec(),
        })
        .await?;

    let shared = host_eph.diffie_hellman(&viewer_ephemeral_pk);
    let cipher = SessionCipher::derive(&shared, &viewer_nonce, &host_eph.nonce, true);
    let EncryptedTransport {
        kind: transport_kind,
        sender,
        mut receiver,
    } = raw_link.upgrade_encrypted(cipher);

    // 2. Receive encrypted verification code / unattended password / seamless reconnect token
    let auth_msg = tokio::time::timeout(Duration::from_secs(15), receiver.recv())
        .await
        .map_err(|_| NetError::Timeout)??;
    let (submitted_code, requested_quality, reconnect_token_in) = match auth_msg {
        SessionMsg::AuthSubmit {
            code,
            quality,
            reconnect_token,
            ..
        } => (code, local_video_quality(quality), reconnect_token),
        _ => {
            let _ = sender
                .send_control(&SessionMsg::AuthRejected {
                    reason: "鉴权协议错误".into(),
                })
                .await;
            return Err(NetError::Rejected("鉴权协议错误".into()));
        }
    };

    let (grant_kind, reconnect_grant): (AuthGrantKind, Option<ReconnectGrant>) = {
        let mut inv = invites.lock().await;
        if let Some(ref tok) = reconnect_token_in {
            if let Some(rg) = inv.verify_reconnect_token(tok) {
                info!("seamless reconnect token verified, resuming session immediately");
                (AuthGrantKind::ReconnectToken, Some(rg))
            } else {
                let reason = "重连会话已过期，请重新输入验证码连接".to_string();
                let _ = sender
                    .send_control(&SessionMsg::AuthRejected {
                        reason: reason.clone(),
                    })
                    .await;
                return Err(NetError::Rejected(reason));
            }
        } else {
            match inv.verify_and_consume(&submitted_code) {
                Ok(kind) => (kind, None),
                Err(e) => {
                    let reason = e.to_string();
                    let _ = sender
                        .send_control(&SessionMsg::AuthRejected {
                            reason: reason.clone(),
                        })
                        .await;
                    let _ = event_tx
                        .send(HostEvent::Ended(format!("已拒绝连接：{reason}")))
                        .await;
                    return Err(NetError::Rejected(reason));
                }
            }
        }
    };

    let mut monitors = enumerate_source_monitors(config.capture_source);

    if grant_kind != AuthGrantKind::ReconnectToken {
        sender
            .send_control(&SessionMsg::AuthWaiting {
                monitors: monitors.clone(),
                host_name: computer_name(),
                host_os: OsKind::current(),
            })
            .await?;
    }

    // 3. Host Consent (skip on seamless reconnect, unattended password, or auto_accept)
    let decision = if let Some(rg) = reconnect_grant {
        HostConsentDecision {
            approved: true,
            allow_control: rg.allow_control,
            allow_audio: rg.allow_audio,
            monitor_index: rg.monitor_index,
        }
    } else if config.auto_accept || grant_kind.should_auto_accept() {
        HostConsentDecision {
            approved: true,
            allow_control: config.auto_accept_allow_control,
            allow_audio: config.auto_accept_allow_audio,
            monitor_index: ALL_MONITORS_INDEX,
        }
    } else {
        let (d_tx, d_rx) = oneshot::channel();
        let _ = event_tx
            .send(HostEvent::IncomingConsent(HostConsentRequest {
                from_device_id: pair.from_device_id,
                peer_os: pair.peer_os,
                requested_quality,
                monitors: monitors.clone(),
                transport: transport_kind,
                decision_tx: d_tx,
            }))
            .await;

        tokio::select! {
            res = tokio::time::timeout(Duration::from_secs(120), d_rx) => {
                match res {
                    Ok(Ok(d)) => d,
                    _ => HostConsentDecision { approved: false, allow_control: false, allow_audio: false, monitor_index: 0 },
                }
            }
            cmd = ctrl_rx.recv() => {
                let reason = match cmd {
                    Some(HostControlCmd::Stop(r)) => r,
                    _ => "本机已取消共享".into(),
                };
                let _ = sender.send_control(&SessionMsg::Bye { reason: reason.clone() }).await;
                let _ = event_tx.send(HostEvent::Ended(reason)).await;
                return Ok(());
            }
            msg = receiver.recv() => {
                let reason = match msg {
                    Ok(SessionMsg::Bye { reason }) => reason,
                    _ => "对方已取消连接".into(),
                };
                let _ = event_tx.send(HostEvent::Ended(reason)).await;
                return Ok(());
            }
        }
    };

    if !decision.approved {
        let _ = sender
            .send_control(&SessionMsg::AuthRejected {
                reason: "被控方已拒绝共享请求".into(),
            })
            .await;
        let _ = event_tx
            .send(HostEvent::Ended("已拒绝远程共享请求".into()))
            .await;
        return Ok(());
    }

    let mut active_monitor = normalize_monitor_index(decision.monitor_index, &monitors);
    let mut allow_control = decision.allow_control;
    let allow_audio = Arc::new(AtomicBool::new(
        decision.allow_audio && !matches!(config.audio_source, AudioSource::Disabled),
    ));

    // Issue ephemeral reconnect token for mid-session seamless failover!
    let reconnect_token = {
        let mut inv = invites.lock().await;
        inv.issue_reconnect_token(ReconnectGrant {
            allow_control,
            allow_audio: allow_audio.load(Ordering::Relaxed),
            monitor_index: active_monitor,
        })
    };

    let mut input_injector = if config.inject_os_input {
        let mut inj = InputInjector::new()?;
        let active_rect = resolve_monitor_rect(config.capture_source, &monitors, active_monitor);
        inj.set_monitor(&active_rect);
        inj.set_enabled(allow_control);
        Some(inj)
    } else {
        None
    };

    // 4. Spawn dedicated OS video capture + H.264 encode thread
    let (cap_cmd_tx, cap_cmd_rx) = std::sync::mpsc::channel::<CaptureThreadCmd>();
    let (frame_tx, mut frame_rx) = mpsc::channel::<(SessionMsg, u32, u32, bool)>(4);
    let stop_flag = Arc::new(AtomicBool::new(false));
    let stop_flag_v = Arc::clone(&stop_flag);
    let cap_source = config.capture_source;
    let init_monitor = active_monitor;
    let init_quality = requested_quality;

    let (enc_info_tx, enc_info_rx) = oneshot::channel::<(bool, String)>();
    let capture_thread = std::thread::Builder::new()
        .name("rmtdesk-host-capture".into())
        .spawn(move || {
            host_capture_encode_thread(
                cap_source,
                init_monitor,
                init_quality,
                cap_cmd_rx,
                frame_tx,
                stop_flag_v,
                Some(enc_info_tx),
            );
        })
        .map_err(NetError::Io)?;

    let (encoder_hardware, encoder_name) = enc_info_rx
        .await
        .unwrap_or((false, "H.264 Encoder".to_string()));

    // 5. Spawn dedicated OS WASAPI loopback audio capture thread
    let (audio_tx, mut audio_rx) = mpsc::channel::<SessionMsg>(16);
    let stop_flag_a = Arc::clone(&stop_flag);
    let allow_audio_t = Arc::clone(&allow_audio);
    let audio_source = config.audio_source;
    let audio_thread = std::thread::Builder::new()
        .name("rmtdesk-host-audio".into())
        .spawn(move || {
            host_audio_capture_thread(audio_source, allow_audio_t, audio_tx, stop_flag_a);
        })
        .map_err(NetError::Io)?;

    sender
        .send_control(&SessionMsg::SessionStarted {
            allow_control,
            allow_audio: allow_audio.load(Ordering::Relaxed),
            monitor_index: active_monitor,
            monitors: monitors.clone(),
            quality: requested_quality,
            host_os: OsKind::current(),
            encoder_hardware,
            encoder_name: encoder_name.clone(),
            reconnect_token,
        })
        .await?;

    let mut abr = AbrController::new(requested_quality);
    let initial_rect = resolve_monitor_rect(config.capture_source, &monitors, active_monitor);
    let mut stats = HostSessionStats {
        viewer_id: pair.from_device_id,
        transport: transport_kind,
        width: initial_rect.width,
        height: initial_rect.height,
        fps: 0.0,
        bitrate_mbps: abr.current_bitrate() as f32 / 1_000_000.0,
        allow_control,
        allow_audio: allow_audio.load(Ordering::Relaxed),
        encoder_hardware,
        encoder_name,
        active_monitor,
        monitors: monitors.clone(),
    };
    let _ = event_tx.send(HostEvent::SharingStarted(stats.clone())).await;

    let mut file_rx_mgr = IncomingTransferManager::default();
    let mut last_clip_seq = clipboard_sequence();
    let mut last_remote_clip = String::new();

    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0u64;
    let mut stats_tick = tokio::time::interval(Duration::from_secs(1));
    let mut clip_tick = tokio::time::interval(Duration::from_millis(600));
    let mut explicit_end = false;
    let mut end_reason = "会话已结束".to_string();

    loop {
        tokio::select! {
            Some((video_msg, w, h, _is_key)) = frame_rx.recv() => {
                if let SessionMsg::VideoFrame { ref data, .. } = video_msg {
                    bytes_in_window += data.len() as u64;
                    frames_in_window += 1;
                    stats.width = w;
                    stats.height = h;
                }
                if let Err(e) = sender.send_video(&video_msg, abr.fec_group_size()).await {
                    end_reason = format!("发送视频流中断：{e}");
                    break;
                }
            }
            Some(audio_msg) = audio_rx.recv() => {
                // Audio travels on fast media plane (no HoL blocking on UDP!)
                let _ = sender.send_video(&audio_msg, 2).await;
            }
            _ = clip_tick.tick() => {
                if config.auto_clipboard && allow_control && config.inject_os_input {
                    let seq = clipboard_sequence();
                    if seq != last_clip_seq {
                        last_clip_seq = seq;
                        if let Ok(text) = clipboard_get_text() {
                            if !text.is_empty() && text.len() <= 64 * 1024 && text != last_remote_clip {
                                last_remote_clip = text.clone();
                                let _ = sender.send_control(&SessionMsg::ClipboardText(text)).await;
                            }
                        }
                    }
                }
            }
            _ = stats_tick.tick() => {
                stats.fps = frames_in_window as f32;
                stats.bitrate_mbps = (bytes_in_window as f32 * 8.0) / 1_000_000.0;
                stats.allow_control = allow_control;
                stats.allow_audio = allow_audio.load(Ordering::Relaxed);
                stats.active_monitor = active_monitor;
                stats.monitors = monitors.clone();
                frames_in_window = 0;
                bytes_in_window = 0;
                let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
            }
            cmd = ctrl_rx.recv() => {
                match cmd {
                    Some(HostControlCmd::SetAllowControl(en)) => {
                        allow_control = en;
                        if let Some(ref mut inj) = input_injector {
                            inj.set_enabled(en);
                        }
                    }
                    Some(HostControlCmd::SetAllowAudio(en)) => {
                        allow_audio.store(en, Ordering::Relaxed);
                    }
                    Some(HostControlCmd::SwitchMonitor(idx)) => {
                        monitors = enumerate_source_monitors(config.capture_source);
                        let target = normalize_monitor_index(idx, &monitors);
                        active_monitor = target;
                        if let Some(ref mut inj) = input_injector {
                            let rect = resolve_monitor_rect(config.capture_source, &monitors, target);
                            inj.set_monitor(&rect);
                        }
                        let _ = cap_cmd_tx.send(CaptureThreadCmd::SwitchMonitor(target));
                        stats.active_monitor = target;
                        stats.monitors = monitors.clone();
                        let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
                        let _ = sender.send_control(&SessionMsg::MonitorSwitched {
                            monitor_index: target,
                            monitors: monitors.clone(),
                        }).await;
                    }
                    Some(HostControlCmd::Stop(reason)) => {
                        explicit_end = true;
                        end_reason = reason.clone();
                        let _ = sender.send_control(&SessionMsg::Bye { reason }).await;
                        break;
                    }
                    None => {
                        explicit_end = true;
                        break;
                    }
                }
            }
            incoming = receiver.recv() => {
                match incoming {
                    Ok(SessionMsg::Input(ev)) => {
                        if allow_control {
                            if let Some(ref mut inj) = input_injector {
                                let _ = inj.apply(&ev);
                            }
                            let _ = event_tx.try_send(HostEvent::InputReceived(ev));
                        }
                    }
                    Ok(SessionMsg::SetAudioEnabled(en)) => {
                        if decision.allow_audio {
                            allow_audio.store(en, Ordering::Relaxed);
                        }
                    }
                    Ok(SessionMsg::RequestKeyframe) => {
                        let _ = cap_cmd_tx.send(CaptureThreadCmd::ForceKeyframe);
                    }
                    Ok(SessionMsg::NetworkFeedback(fb)) => {
                        let act = abr.on_feedback(fb);
                        if let Some(new_tier) = act.new_tier {
                            info!(
                                ?new_tier,
                                loss = fb.loss_permille,
                                rtt = fb.rtt_ms,
                                "Auto quality stepping resolution/FPS tier"
                            );
                            let _ = cap_cmd_tx.send(CaptureThreadCmd::SetQuality(new_tier));
                        }
                        if let Some(new_br) = act.new_bitrate {
                            debug!(new_br, loss = fb.loss_permille, rtt = fb.rtt_ms, "ABR adjusting encoder bitrate");
                            let _ = cap_cmd_tx.send(CaptureThreadCmd::SetBitrate(new_br));
                        }
                    }
                    Ok(SessionMsg::SetQuality(q)) => {
                        let q = local_video_quality(q);
                        let (eff_tier, new_br) = abr.set_preset(q);
                        let _ = cap_cmd_tx.send(CaptureThreadCmd::SetQuality(eff_tier));
                        let _ = cap_cmd_tx.send(CaptureThreadCmd::SetBitrate(new_br));
                        let _ = sender.send_control(&SessionMsg::QualityApplied { quality: q, ok: true }).await;
                    }
                    Ok(SessionMsg::SwitchMonitor(idx)) => {
                        monitors = enumerate_source_monitors(config.capture_source);
                        let target = normalize_monitor_index(idx, &monitors);
                        active_monitor = target;
                        if let Some(ref mut inj) = input_injector {
                            let rect = resolve_monitor_rect(config.capture_source, &monitors, target);
                            inj.set_monitor(&rect);
                        }
                        let _ = cap_cmd_tx.send(CaptureThreadCmd::SwitchMonitor(target));
                        stats.active_monitor = target;
                        stats.monitors = monitors.clone();
                        let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
                        let _ = sender.send_control(&SessionMsg::MonitorSwitched {
                            monitor_index: target,
                            monitors: monitors.clone(),
                        }).await;
                    }
                    Ok(SessionMsg::RefreshMonitors) => {
                        monitors = enumerate_source_monitors(config.capture_source);
                        let target = normalize_monitor_index(active_monitor, &monitors);
                        if target != active_monitor {
                            active_monitor = target;
                            let _ = cap_cmd_tx.send(CaptureThreadCmd::SwitchMonitor(target));
                        }
                        if let Some(ref mut inj) = input_injector {
                            let rect = resolve_monitor_rect(config.capture_source, &monitors, active_monitor);
                            inj.set_monitor(&rect);
                        }
                        stats.active_monitor = active_monitor;
                        stats.monitors = monitors.clone();
                        let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
                        let _ = sender.send_control(&SessionMsg::MonitorSwitched {
                            monitor_index: active_monitor,
                            monitors: monitors.clone(),
                        }).await;
                    }
                    Ok(SessionMsg::ClipboardText(text)) => {
                        if allow_control && config.inject_os_input && text != last_remote_clip {
                            last_remote_clip = text.clone();
                            let _ = clipboard_set_text(&text);
                            last_clip_seq = clipboard_sequence();
                        }
                    }
                    Ok(SessionMsg::FileOffer { transfer_id, file_name, total_size, sha256 }) => {
                        if !config.allow_file_transfer {
                            let _ = sender.send_control(&SessionMsg::FileAccept {
                                transfer_id,
                                accepted: false,
                                reason: "被控端已关闭文件互传权限".into(),
                            }).await;
                        } else if !allow_control {
                            let _ = sender.send_control(&SessionMsg::FileAccept {
                                transfer_id,
                                accepted: false,
                                reason: "当前为仅观看模式，不允许文件传输".into(),
                            }).await;
                        } else {
                            let receive_dir = config.file_receive_dir.borrow().clone();
                            match file_rx_mgr.on_offer(receive_dir, transfer_id, &file_name, total_size, sha256) {
                                Ok(()) => {
                                    let _ = sender.send_control(&SessionMsg::FileAccept {
                                        transfer_id,
                                        accepted: true,
                                        reason: String::new(),
                                    }).await;
                                }
                                Err(reason) => {
                                    let _ = sender.send_control(&SessionMsg::FileAccept {
                                        transfer_id,
                                        accepted: false,
                                        reason,
                                    }).await;
                                }
                            }
                        }
                    }
                    Ok(SessionMsg::FileChunk { transfer_id, offset, data }) => {
                        match file_rx_mgr.on_chunk(transfer_id, offset, &data) {
                            Ok(ChunkApplyOutcome {
                                received_bytes,
                                completion: None,
                            }) => {
                                let _ = sender.send_control(&SessionMsg::FileAck {
                                    transfer_id,
                                    received_bytes,
                                }).await;
                            }
                            Ok(ChunkApplyOutcome {
                                received_bytes,
                                completion: Some(TransferCompletion { ok, saved_path, message }),
                            }) => {
                                let _ = sender.send_control(&SessionMsg::FileAck {
                                    transfer_id,
                                    received_bytes,
                                }).await;
                                let _ = sender.send_control(&SessionMsg::FileComplete {
                                    transfer_id,
                                    ok,
                                    saved_path: saved_path.clone(),
                                    message: message.clone(),
                                }).await;
                                if ok {
                                    let _ = event_tx.try_send(HostEvent::FileReceived {
                                        path: saved_path,
                                        message,
                                    });
                                }
                            }
                            Err(err_msg) => {
                                file_rx_mgr.on_cancel(transfer_id);
                                let _ = sender.send_control(&SessionMsg::FileComplete {
                                    transfer_id,
                                    ok: false,
                                    saved_path: String::new(),
                                    message: err_msg,
                                }).await;
                            }
                        }
                    }
                    Ok(SessionMsg::FileCancel { transfer_id }) => {
                        file_rx_mgr.on_cancel(transfer_id);
                    }
                    Ok(SessionMsg::Ping(ts)) => {
                        let _ = sender.send_control(&SessionMsg::Pong(ts)).await;
                    }
                    Ok(SessionMsg::Bye { reason }) => {
                        explicit_end = true;
                        end_reason = if reason.is_empty() { "控制端已断开连接".into() } else { reason };
                        break;
                    }
                    Ok(_) => {}
                    Err(e) => {
                        end_reason = format!("远端连接波动断开：{e}");
                        break;
                    }
                }
            }
        }
    }

    // Safety cleanup: always release all pressed keys & mouse buttons immediately!
    if let Some(ref mut inj) = input_injector {
        inj.set_enabled(false);
    }
    if explicit_end {
        invites.lock().await.clear_reconnect_token();
    } else {
        invites.lock().await.extend_reconnect_window();
    }
    stop_flag.store(true, Ordering::Relaxed);
    let _ = cap_cmd_tx.send(CaptureThreadCmd::Stop);
    let _ = capture_thread.join();
    let _ = audio_thread.join();
    let _ = event_tx.send(HostEvent::Ended(end_reason)).await;
    Ok(())
}

fn host_audio_capture_thread(
    source: AudioSource,
    allow_audio: Arc<AtomicBool>,
    audio_tx: mpsc::Sender<SessionMsg>,
    stop_flag: Arc<AtomicBool>,
) {
    if matches!(source, AudioSource::Disabled) {
        return;
    }
    let mut capturer = match source {
        AudioSource::NativeLoopback => AudioCapturer::new().ok(),
        _ => None,
    };
    let mut pcm_buf = vec![0i16; AUDIO_FRAME_SAMPLES_PER_CH * AUDIO_CHANNELS];
    let mut seq = 1u32;
    let mut phase = 0u64;

    while !stop_flag.load(Ordering::Relaxed) {
        if !allow_audio.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(40));
            continue;
        }
        let got_frames = match source {
            AudioSource::NativeLoopback => {
                if let Some(ref mut cap) = capturer {
                    match cap.read_frames(&mut pcm_buf) {
                        Ok(n) if n > 0 => n,
                        Err(FfiError::AccessLost) => {
                            capturer = AudioCapturer::new().ok();
                            std::thread::sleep(Duration::from_millis(20));
                            0
                        }
                        _ => {
                            std::thread::sleep(Duration::from_millis(10));
                            0
                        }
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(200));
                    capturer = AudioCapturer::new().ok();
                    0
                }
            }
            AudioSource::SyntheticTone => {
                for i in 0..AUDIO_FRAME_SAMPLES_PER_CH {
                    let t = (phase + i as u64) as f32 / AUDIO_SAMPLE_RATE as f32;
                    let s = (f32::sin(2.0 * std::f32::consts::PI * 440.0 * t) * 8_000.0) as i16;
                    pcm_buf[i * 2] = s;
                    pcm_buf[i * 2 + 1] = s;
                }
                phase += AUDIO_FRAME_SAMPLES_PER_CH as u64;
                std::thread::sleep(Duration::from_millis(20));
                AUDIO_FRAME_SAMPLES_PER_CH
            }
            AudioSource::Disabled => return,
        };

        if got_frames > 0 {
            let slice = &pcm_buf[..got_frames * AUDIO_CHANNELS];
            if !is_silent_pcm(slice) {
                let adpcm = encode_stereo_adpcm(slice);
                let msg = SessionMsg::AudioFrame {
                    seq,
                    sample_rate: AUDIO_SAMPLE_RATE,
                    channels: AUDIO_CHANNELS as u8,
                    frame_count: got_frames as u16,
                    adpcm_data: adpcm,
                };
                seq = seq.wrapping_add(1);
                let _ = audio_tx.try_send(msg);
            }
        }
    }
}

fn host_capture_encode_thread(
    source: CaptureSource,
    mut monitor_index: u32,
    preset: QualityPreset,
    cmd_rx: std::sync::mpsc::Receiver<CaptureThreadCmd>,
    frame_tx: mpsc::Sender<(SessionMsg, u32, u32, bool)>,
    stop_flag: Arc<AtomicBool>,
    mut enc_info_notify: Option<oneshot::Sender<(bool, String)>>,
) {
    let mut capturer = match source {
        CaptureSource::Native => DesktopCapturer::new(monitor_index).ok().inspect(|c| {
            let (cw, ch) = c.dimensions();
            info!(monitor_index, backend = ?c.backend(), cw, ch, "native desktop capturer ready");
        }),
        CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => None,
    };

    let synthetic_dims = |mon_idx: u32| -> (u32, u32) {
        match source {
            CaptureSource::Synthetic { width, height } => (width, height),
            CaptureSource::SyntheticDual => {
                let mons = enumerate_source_monitors(source);
                let rect = resolve_monitor_rect(source, &mons, mon_idx);
                (rect.width, rect.height)
            }
            CaptureSource::Native => (1280, 720),
        }
    };

    let (mut src_w, mut src_h) = match source {
        CaptureSource::Native => capturer
            .as_ref()
            .map(DesktopCapturer::dimensions)
            .unwrap_or((1280, 720)),
        CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => {
            synthetic_dims(monitor_index)
        }
    };

    let mut preset = preset.initial_tier();
    let (mut enc_w, mut enc_h) = preset.fit_dimensions(src_w, src_h);
    let mut encoder = match H264Encoder::new(enc_w, enc_h, preset.max_fps(), preset.bitrate_bps()) {
        Ok(e) => {
            info!(
                enc_w,
                enc_h,
                hw = e.is_hardware(),
                name = %e.name(),
                "H.264 encoder initialized"
            );
            Some(e)
        }
        Err(e) => {
            warn!(enc_w, enc_h, "H.264 encoder creation failed: {e}");
            None
        }
    };

    if let Some(tx) = enc_info_notify.take() {
        let info = encoder
            .as_ref()
            .map(|e| (e.is_hardware(), e.name()))
            .unwrap_or((false, "H.264 MFT".into()));
        let _ = tx.send(info);
    }

    let mut synthetic_buf = match source {
        CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => {
            vec![0u8; (src_w * src_h * 4) as usize]
        }
        CaptureSource::Native => Vec::new(),
    };

    let start = Instant::now();
    let mut seq = 1u32;
    let mut force_key = true;
    let mut synth_tick = 0u32;
    let mut last_key_time = Instant::now();

    while !stop_flag.load(Ordering::Relaxed) {
        let frame_start = Instant::now();

        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                CaptureThreadCmd::Stop => return,
                CaptureThreadCmd::ForceKeyframe => {
                    force_key = true;
                }
                CaptureThreadCmd::SetBitrate(br) => {
                    if let Some(ref mut enc) = encoder {
                        let _ = enc.set_bitrate(br);
                    }
                }
                CaptureThreadCmd::SetQuality(q) => {
                    preset = q.initial_tier();
                    let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                    enc_w = nw;
                    enc_h = nh;
                    encoder = H264Encoder::new(enc_w, enc_h, preset.max_fps(), preset.bitrate_bps()).ok();
                    force_key = true;
                }
                CaptureThreadCmd::SwitchMonitor(idx) => {
                    monitor_index = idx;
                    match source {
                        CaptureSource::Native => {
                            capturer = DesktopCapturer::new(monitor_index).ok();
                            if let Some(ref c) = capturer {
                                let (cw, ch) = c.dimensions();
                                src_w = cw;
                                src_h = ch;
                                let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                                enc_w = nw;
                                enc_h = nh;
                                encoder = H264Encoder::new(
                                    enc_w,
                                    enc_h,
                                    preset.max_fps(),
                                    preset.bitrate_bps(),
                                )
                                .ok();
                                force_key = true;
                            }
                        }
                        CaptureSource::SyntheticDual => {
                            let (nw_src, nh_src) = synthetic_dims(monitor_index);
                            src_w = nw_src;
                            src_h = nh_src;
                            synthetic_buf.resize((src_w * src_h * 4) as usize, 0);
                            synth_tick = 0;
                            let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                            enc_w = nw;
                            enc_h = nh;
                            encoder = H264Encoder::new(
                                enc_w,
                                enc_h,
                                preset.max_fps(),
                                preset.bitrate_bps(),
                            )
                            .ok();
                            force_key = true;
                        }
                        CaptureSource::Synthetic { .. } => {}
                    }
                }
            }
        }

        if last_key_time.elapsed() >= Duration::from_secs(4) {
            force_key = true;
        }

        let target_interval = Duration::from_millis((1000 / preset.max_fps().max(1)) as u64);
        let ts_100ns = (start.elapsed().as_nanos() / 100) as i64;

        let encoded_opt: Option<(Vec<u8>, bool)> = match source {
            CaptureSource::Native => {
                if let Some(ref mut cap) = capturer {
                    match cap.capture_frame(target_interval.as_millis() as u32) {
                        Ok(frame) => {
                            if frame.width != src_w || frame.height != src_h {
                                src_w = frame.width;
                                src_h = frame.height;
                                let (nw, nh) = preset.fit_dimensions(src_w, src_h);
                                enc_w = nw;
                                enc_h = nh;
                                encoder = H264Encoder::new(
                                    enc_w,
                                    enc_h,
                                    preset.max_fps(),
                                    preset.bitrate_bps(),
                                )
                                .ok();
                                force_key = true;
                            }
                            if let Some(ref mut enc) = encoder {
                                match enc.encode_bgra(
                                    frame.bgra,
                                    frame.width,
                                    frame.height,
                                    frame.stride,
                                    ts_100ns,
                                    force_key,
                                ) {
                                    Ok(out) => Some((out.data.to_vec(), out.is_keyframe)),
                                    Err(FfiError::NeedMoreInput) => None,
                                    Err(e) => {
                                        warn!("H.264 encode error: {e}");
                                        None
                                    }
                                }
                            } else {
                                None
                            }
                        }
                        Err(FfiError::NoFrame) => None,
                        Err(FfiError::AccessLost) | Err(FfiError::Platform(_)) => {
                            std::thread::sleep(Duration::from_millis(120));
                            None
                        }
                        Err(_) => None,
                    }
                } else {
                    std::thread::sleep(Duration::from_millis(120));
                    capturer = DesktopCapturer::new(monitor_index).ok();
                    None
                }
            }
            CaptureSource::Synthetic { .. } | CaptureSource::SyntheticDual => {
                draw_synthetic_frame(&mut synthetic_buf, src_w, src_h, synth_tick);
                synth_tick = synth_tick.wrapping_add(1);
                if let Some(ref mut enc) = encoder {
                    match enc.encode_bgra(
                        &synthetic_buf,
                        src_w,
                        src_h,
                        src_w * 4,
                        ts_100ns,
                        force_key,
                    ) {
                        Ok(out) => Some((out.data.to_vec(), out.is_keyframe)),
                        Err(FfiError::NeedMoreInput) => None,
                        Err(e) => {
                            warn!("Synthetic H.264 encode error: {e}");
                            None
                        }
                    }
                } else {
                    None
                }
            }
        };

        if let Some((data, is_keyframe)) = encoded_opt {
            if is_keyframe {
                force_key = false;
                last_key_time = Instant::now();
            }
            let msg = SessionMsg::VideoFrame {
                seq,
                timestamp_ms: now_ms(),
                is_keyframe,
                codec: VideoCodec::H264AnnexB,
                width: enc_w as u16,
                height: enc_h as u16,
                data,
            };
            seq = seq.wrapping_add(1);
            if is_keyframe {
                if frame_tx.blocking_send((msg, enc_w, enc_h, true)).is_err() {
                    return;
                }
            } else {
                let _ = frame_tx.try_send((msg, enc_w, enc_h, false));
            }
        }

        let elapsed = frame_start.elapsed();
        if elapsed < target_interval {
            std::thread::sleep(target_interval - elapsed);
        }
    }
}

fn draw_synthetic_frame(bgra: &mut [u8], w: u32, h: u32, tick: u32) {
    let w_usize = w as usize;
    let h_usize = h as usize;
    let stride = w_usize * 4;
    let bar_w = 120usize.min(w_usize);
    let bar_x = ((tick * 16) % (w.saturating_sub(120).max(1))) as usize;

    // Initialize static checkerboard + header once on tick 0; subsequent ticks only repaint the 64px moving bar band.
    if tick == 0 {
        for y in 0..h_usize {
            let row = &mut bgra[y * stride..(y + 1) * stride];
            if y < 96 {
                row.as_chunks_mut::<4>().0.fill([55, 45, 25, 255]);
            } else {
                let tile_y = y / 64;
                for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    let v = if ((x / 64) + tile_y) % 2 == 0 { 242 } else { 228 };
                    *px = [v, v, v - 4, 255];
                }
            }
        }
    }

    let y_end = 80usize.min(h_usize);
    for y in 16usize.min(y_end)..y_end {
        let row = &mut bgra[y * stride..(y + 1) * stride];
        row.as_chunks_mut::<4>().0.fill([55, 45, 25, 255]);
        let bx_end = (bar_x + bar_w).min(w_usize);
        row[bar_x * 4..bx_end * 4]
            .as_chunks_mut::<4>()
            .0
            .fill([220, 238, 90, 255]);
    }
}

/* ==================== VIEWER SESSION (WITH SEAMLESS AUTO-RECONNECT, AUDIO & FILE TRANSFER) ==================== */

#[derive(Clone)]
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Arc<Vec<u8>>,
    pub seq: u32,
    pub decode_ms: f32,
}

#[derive(Debug, Clone)]
pub struct ViewerStats {
    pub target_id: DeviceId,
    pub host_name: String,
    pub host_os: OsKind,
    pub transport: ActiveTransportKind,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub bitrate_mbps: f32,
    pub rtt_ms: u32,
    pub loss_percent: f32,
    pub fec_recovered: u64,
    pub decode_ms: f32,
    pub encoder_hardware: bool,
    pub encoder_name: String,
    pub allow_control: bool,
    pub allow_audio: bool,
    pub audio_packets_received: u64,
    pub monitors: Vec<MonitorInfo>,
    pub active_monitor: u32,
    pub quality: QualityPreset,
    pub reconnect_count: u32,
}

#[derive(Debug, Clone)]
pub enum ViewerPhase {
    Connecting(String),
    WaitingHostConsent { host_name: String, host_os: OsKind },
    Streaming(ViewerStats),
    Reconnecting { attempt: u32, reason: String },
    Ended(String),
}

pub enum ViewerCmd {
    SendInput(InputEvent),
    SetQuality(QualityPreset),
    SwitchMonitor(u32),
    RefreshMonitors,
    SetAudio { muted: bool, volume: f32 },
    SetAutoClipboard(bool),
    SendClipboard(String),
    SendFile(PathBuf),
    RequestKeyframe,
    /// Triggers an artificial transport drop to verify seamless mid-session auto-recovery in tests.
    SimulateLinkDrop,
    Disconnect,
}

pub struct ViewerHandle {
    pub cmd_tx: mpsc::Sender<ViewerCmd>,
    pub phase_rx: watch::Receiver<ViewerPhase>,
    pub frame_rx: watch::Receiver<Option<DecodedVideoFrame>>,
    pub transfer_rx: watch::Receiver<Option<FileTransferProgress>>,
}

struct ActiveUpload {
    transfer_id: u64,
    file_name: String,
    total_size: u64,
    acked_bytes: u64,
    started_at: Instant,
    accept_tx: Option<oneshot::Sender<Result<(), String>>>,
    ack_tx: mpsc::Sender<u64>,
    cancel_flag: Arc<AtomicBool>,
}

pub fn start_viewer_session(
    signaling: Arc<SignalingClient>,
    target_id: DeviceId,
    code: String,
    quality: QualityPreset,
    transport_pref: TransportPreference,
    play_audio_to_os: bool,
) -> ViewerHandle {
    let quality = local_video_quality(quality);
    let (cmd_tx, cmd_rx) = mpsc::channel::<ViewerCmd>(256);
    let (phase_tx, phase_rx) = watch::channel(ViewerPhase::Connecting("正在查找远端设备…".into()));
    let (frame_tx, frame_rx) = watch::channel::<Option<DecodedVideoFrame>>(None);
    let (transfer_tx, transfer_rx) = watch::channel::<Option<FileTransferProgress>>(None);

    tokio::spawn(async move {
        let ctx = ViewerSessionCtx {
            signaling,
            target_id,
            play_audio_to_os,
            audio_muted: Arc::new(AtomicBool::new(false)),
            audio_vol_bits: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            auto_clipboard: Arc::new(AtomicBool::new(true)),
            phase_tx,
            frame_tx,
            transfer_tx,
        };
        run_viewer_with_auto_reconnect(ctx, code, quality, transport_pref, cmd_rx).await;
    });

    ViewerHandle {
        cmd_tx,
        phase_rx,
        frame_rx,
        transfer_rx,
    }
}

struct ViewerSessionCtx {
    signaling: Arc<SignalingClient>,
    target_id: DeviceId,
    play_audio_to_os: bool,
    audio_muted: Arc<AtomicBool>,
    audio_vol_bits: Arc<AtomicU32>,
    auto_clipboard: Arc<AtomicBool>,
    phase_tx: watch::Sender<ViewerPhase>,
    frame_tx: watch::Sender<Option<DecodedVideoFrame>>,
    transfer_tx: watch::Sender<Option<FileTransferProgress>>,
}

struct ViewerAttemptParams {
    code: String,
    reconnect_token_in: Option<[u8; 32]>,
    quality: QualityPreset,
    transport_pref: TransportPreference,
    host_name: String,
    reconnect_count: u32,
}

enum AttemptOutcome {
    UserOrPeerEnded(String),
    UnexpectedDrop {
        reason: String,
        reconnect_token: [u8; 32],
        quality: QualityPreset,
        host_name: String,
    },
    FatalError(String),
}

async fn run_viewer_with_auto_reconnect(
    ctx: ViewerSessionCtx,
    initial_code: String,
    mut quality: QualityPreset,
    initial_pref: TransportPreference,
    mut cmd_rx: mpsc::Receiver<ViewerCmd>,
) {
    let mut reconnect_token: Option<[u8; 32]> = None;
    let mut reconnect_count = 0u32;
    let mut saved_host_name = "远程主机".to_string();

    loop {
        let pref = match reconnect_count {
            0 => initial_pref,
            1 => TransportPreference::AutoDirectFirst,
            2 => TransportPreference::UdpRelayFirst,
            _ => TransportPreference::TcpRelayOnly,
        };

        let attempt = ViewerAttemptParams {
            code: if reconnect_token.is_some() {
                String::new()
            } else {
                initial_code.clone()
            },
            reconnect_token_in: reconnect_token,
            quality,
            transport_pref: pref,
            host_name: saved_host_name.clone(),
            reconnect_count,
        };

        let outcome = run_viewer_single_attempt(&ctx, attempt, &mut cmd_rx).await;

        match outcome {
            AttemptOutcome::UserOrPeerEnded(msg) | AttemptOutcome::FatalError(msg) => {
                let _ = ctx.phase_tx.send(ViewerPhase::Ended(msg));
                return;
            }
            AttemptOutcome::UnexpectedDrop {
                reason,
                reconnect_token: tok,
                quality: last_q,
                host_name,
            } => {
                reconnect_count += 1;
                if reconnect_count > 4 {
                    let _ = ctx.phase_tx.send(ViewerPhase::Ended(format!(
                        "网络中断且多次自动重连失败：{reason}"
                    )));
                    return;
                }
                reconnect_token = Some(tok);
                quality = last_q;
                saved_host_name = host_name;
                let _ = ctx.phase_tx.send(ViewerPhase::Reconnecting {
                    attempt: reconnect_count,
                    reason: reason.clone(),
                });
                info!(
                    attempt = reconnect_count,
                    %reason,
                    "transport dropped unexpectedly; attempting seamless reconnect"
                );
                // Short backoff while checking if user cancelled
                let sleep = tokio::time::sleep(Duration::from_millis(600));
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        _ = &mut sleep => break,
                        cmd = cmd_rx.recv() => {
                            if matches!(cmd, Some(ViewerCmd::Disconnect) | None) {
                                let _ = ctx.phase_tx.send(ViewerPhase::Ended("已取消重连".into()));
                                return;
                            }
                        }
                    }
                }
            }
        }
    }
}

async fn cancellable<F: std::future::Future>(
    fut: F,
    cmd_rx: &mut mpsc::Receiver<ViewerCmd>,
) -> Option<F::Output> {
    tokio::pin!(fut);
    loop {
        tokio::select! {
            out = &mut fut => return Some(out),
            cmd = cmd_rx.recv() => {
                if matches!(cmd, Some(ViewerCmd::Disconnect) | None) {
                    return None;
                }
            }
        }
    }
}

async fn run_viewer_single_attempt(
    ctx: &ViewerSessionCtx,
    params: ViewerAttemptParams,
    cmd_rx: &mut mpsc::Receiver<ViewerCmd>,
) -> AttemptOutcome {
    let ViewerAttemptParams {
        code,
        reconnect_token_in,
        mut quality,
        transport_pref,
        mut host_name,
        reconnect_count,
    } = params;
    let signaling = &ctx.signaling;
    let target_id = ctx.target_id;
    let play_audio_to_os = ctx.play_audio_to_os;
    let audio_muted = &ctx.audio_muted;
    let audio_vol_bits = &ctx.audio_vol_bits;
    let auto_clipboard = &ctx.auto_clipboard;
    let phase_tx = &ctx.phase_tx;
    let frame_tx = &ctx.frame_tx;
    let transfer_tx = &ctx.transfer_tx;
    let (server_tcp, server_udp) = match signaling.status() {
        crate::signaling_client::SignalingStatus::Online {
            server_tcp,
            server_udp,
            ..
        } => (server_tcp, server_udp),
        _ => {
            if let Some(tok) = reconnect_token_in {
                return AttemptOutcome::UnexpectedDrop {
                    reason: "信令尚未恢复".into(),
                    reconnect_token: tok,
                    quality,
                    host_name,
                };
            }
            return AttemptOutcome::FatalError(
                "尚未连接信令服务器，请检查网络与服务器配置".into(),
            );
        }
    };

    let (udp_sock, local_eps, _pub) = match cancellable(prepare_udp_endpoints(server_udp), cmd_rx).await {
        Some(Ok(v)) => v,
        Some(Err(e)) => return AttemptOutcome::FatalError(e.to_string()),
        None => return AttemptOutcome::UserOrPeerEnded("已取消连接".into()),
    };

    if reconnect_token_in.is_none() {
        let _ = phase_tx.send(ViewerPhase::Connecting("正在与信令服务协商连接路径…".into()));
    }
    let grant = match cancellable(
        signaling.request_pair(target_id, local_eps, transport_pref),
        cmd_rx,
    )
    .await
    {
        Some(Ok(g)) => g,
        None => return AttemptOutcome::UserOrPeerEnded("已取消连接".into()),
        Some(Err(e)) => {
            if let Some(tok) = reconnect_token_in {
                return AttemptOutcome::UnexpectedDrop {
                    reason: e.to_string(),
                    reconnect_token: tok,
                    quality,
                    host_name,
                };
            }
            return AttemptOutcome::FatalError(e.to_string());
        }
    };

    if reconnect_token_in.is_none() {
        let _ = phase_tx.send(ViewerPhase::Connecting(
            "正在建立加密传输通道（P2P 直连探测中）…".into(),
        ));
    }
    let mut raw_link = match cancellable(
        establish_peer_link(PeerLinkParams {
            session_id: grant.session_id,
            is_host: false,
            pref: grant.transport_pref,
            local_udp_socket: udp_sock,
            peer_endpoints: &grant.peer_endpoints,
            server_tcp,
            server_udp,
        }),
        cmd_rx,
    )
    .await
    {
        Some(Ok(l)) => l,
        None => return AttemptOutcome::UserOrPeerEnded("已取消连接".into()),
        Some(Err(e)) => {
            if let Some(tok) = reconnect_token_in {
                return AttemptOutcome::UnexpectedDrop {
                    reason: e.to_string(),
                    reconnect_token: tok,
                    quality,
                    host_name,
                };
            }
            return AttemptOutcome::FatalError(e.to_string());
        }
    };

    // 1. E2E Handshake
    let viewer_eph = EphemeralKeyPair::generate();
    if let Err(e) = raw_link
        .send_handshake(&HandshakeMsg::ClientHello {
            target_device_id: target_id,
            viewer_ephemeral_pk: viewer_eph.public,
            viewer_nonce: viewer_eph.nonce,
        })
        .await
    {
        return AttemptOutcome::FatalError(e.to_string());
    }

    let server_hello = match cancellable(raw_link.recv_handshake(), cmd_rx).await {
        Some(Ok(h)) => h,
        None => return AttemptOutcome::UserOrPeerEnded("已取消连接".into()),
        Some(Err(e)) => {
            if let Some(tok) = reconnect_token_in {
                return AttemptOutcome::UnexpectedDrop {
                    reason: e.to_string(),
                    reconnect_token: tok,
                    quality,
                    host_name,
                };
            }
            return AttemptOutcome::FatalError(e.to_string());
        }
    };
    let (host_pk, host_eph_pk, host_nonce, sig_vec) = match server_hello {
        HandshakeMsg::ServerHello {
            host_ed25519_pk,
            host_ephemeral_pk,
            host_nonce,
            signature,
        } => (host_ed25519_pk, host_ephemeral_pk, host_nonce, signature),
        _ => return AttemptOutcome::FatalError("对端握手响应无效".into()),
    };

    let Ok(sig): Result<[u8; 64], _> = sig_vec.try_into() else {
        return AttemptOutcome::FatalError("设备身份签名格式错误".into());
    };
    let transcript = build_handshake_transcript(
        &target_id,
        &viewer_eph.public,
        &host_eph_pk,
        &viewer_eph.nonce,
        &host_nonce,
    );
    if verify_device_signature(&target_id, &host_pk, &transcript, &sig).is_err() {
        return AttemptOutcome::FatalError("对方设备身份校验失败，可能存在中间人风险".into());
    }

    let shared = viewer_eph.diffie_hellman(&host_eph_pk);
    let cipher = SessionCipher::derive(&shared, &viewer_eph.nonce, &host_nonce, false);
    let EncryptedTransport {
        kind: transport_kind,
        sender,
        mut receiver,
    } = raw_link.upgrade_encrypted(cipher);

    // 2. Submit encrypted auth (verification code OR seamless reconnect token)
    if let Err(e) = sender
        .send_control(&SessionMsg::AuthSubmit {
            code,
            quality,
            viewer_os: OsKind::current(),
            reconnect_token: reconnect_token_in,
        })
        .await
    {
        return AttemptOutcome::FatalError(e.to_string());
    }

    let host_os;
    let monitors;
    let allow_control;
    let allow_audio;
    let active_monitor;
    let encoder_hardware;
    let encoder_name;
    let active_reconnect_token;

    loop {
        let msg = tokio::select! {
            cmd = cmd_rx.recv() => {
                if matches!(cmd, Some(ViewerCmd::Disconnect) | None) {
                    let _ = sender.send_control(&SessionMsg::Bye { reason: "控制端已取消连接".into() }).await;
                    return AttemptOutcome::UserOrPeerEnded("已取消连接".into());
                }
                continue;
            }
            res = tokio::time::timeout(Duration::from_secs(125), receiver.recv()) => {
                match res {
                    Ok(Ok(m)) => m,
                    Ok(Err(e)) => {
                        if let Some(tok) = reconnect_token_in {
                            return AttemptOutcome::UnexpectedDrop {
                                reason: e.to_string(),
                                reconnect_token: tok,
                                quality,
                                host_name,
                            };
                        }
                        return AttemptOutcome::FatalError(e.to_string());
                    }
                    Err(_) => return AttemptOutcome::FatalError("等待对方响应超时".into()),
                }
            }
        };

        match msg {
            SessionMsg::AuthRejected { reason } => {
                return AttemptOutcome::FatalError(reason);
            }
            SessionMsg::AuthWaiting {
                host_name: name,
                host_os: os,
                ..
            } => {
                host_name = name;
                let _ = phase_tx.send(ViewerPhase::WaitingHostConsent {
                    host_name: host_name.clone(),
                    host_os: os,
                });
            }
            SessionMsg::SessionStarted {
                allow_control: ac,
                allow_audio: aa,
                monitor_index,
                monitors: m,
                quality: q,
                host_os: os,
                encoder_hardware: hw,
                encoder_name: enc_name,
                reconnect_token: rtok,
            } => {
                allow_control = ac;
                allow_audio = aa;
                active_monitor = monitor_index;
                monitors = m;
                quality = q;
                host_os = os;
                encoder_hardware = hw;
                encoder_name = enc_name;
                active_reconnect_token = rtok;
                break;
            }
            SessionMsg::Bye { reason } => {
                return AttemptOutcome::UserOrPeerEnded(reason);
            }
            _ => {}
        }
    }

    // 3. Dedicated OS H.264 decoder thread
    let (dec_in_tx, dec_in_rx) = std::sync::mpsc::sync_channel::<(u32, u64, Vec<u8>)>(4);
    let dec_frame_tx = frame_tx.clone();
    let decode_thread = std::thread::Builder::new()
        .name("rmtdesk-viewer-decode".into())
        .spawn(move || {
            let mut decoder = match H264Decoder::new() {
                Ok(d) => d,
                Err(e) => {
                    warn!("failed to create H.264 decoder: {e}");
                    return;
                }
            };
            while let Ok((seq, ts_ms, data)) = dec_in_rx.recv() {
                let t0 = Instant::now();
                let ts_100ns = (ts_ms as i64).saturating_mul(10_000);
                match decoder.decode_rgba(&data, ts_100ns) {
                    Ok(decoded) => {
                        if dec_frame_tx.receiver_count() > 0 {
                            let decode_ms = t0.elapsed().as_secs_f32() * 1000.0;
                            let _ = dec_frame_tx.send(Some(DecodedVideoFrame {
                                width: decoded.width,
                                height: decoded.height,
                                rgba: Arc::new(decoded.rgba.to_vec()),
                                seq,
                                decode_ms,
                            }));
                        }
                    }
                    Err(FfiError::NeedMoreInput) => {}
                    Err(e) => debug!(seq, "H.264 decode error: {e}"),
                }
            }
        })
        .expect("spawn decode thread");

    // 4. Dedicated OS WASAPI Audio Playback thread
    let (audio_play_tx, audio_play_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(8);
    let muted_c = Arc::clone(audio_muted);
    let vol_c = Arc::clone(audio_vol_bits);
    let audio_thread = std::thread::Builder::new()
        .name("rmtdesk-viewer-audio".into())
        .spawn(move || {
            let mut player = if play_audio_to_os {
                AudioPlayer::new().ok()
            } else {
                None
            };
            while let Ok(adpcm) = audio_play_rx.recv() {
                if muted_c.load(Ordering::Relaxed) {
                    continue;
                }
                let pcm = decode_stereo_adpcm(&adpcm);
                if !pcm.is_empty() {
                    if let Some(ref mut p) = player {
                        let vol = f32::from_bits(vol_c.load(Ordering::Relaxed));
                        if p.write_frames(&pcm, vol).is_err() {
                            player = AudioPlayer::new().ok();
                        }
                    }
                }
            }
        })
        .expect("spawn audio playback thread");

    let mut stats = ViewerStats {
        target_id,
        host_name: host_name.clone(),
        host_os,
        transport: transport_kind,
        width: monitors.get(active_monitor as usize).map(|m| m.width).unwrap_or(0),
        height: monitors.get(active_monitor as usize).map(|m| m.height).unwrap_or(0),
        fps: 0.0,
        bitrate_mbps: 0.0,
        rtt_ms: 0,
        loss_percent: 0.0,
        fec_recovered: 0,
        decode_ms: 0.0,
        encoder_hardware,
        encoder_name,
        allow_control,
        allow_audio,
        audio_packets_received: 0,
        monitors,
        active_monitor,
        quality,
        reconnect_count,
    };
    let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));

    let mut active_upload: Option<ActiveUpload> = None;
    let mut last_clip_seq = clipboard_sequence();
    let mut last_remote_clip = String::new();

    let mut ping_tick = tokio::time::interval(Duration::from_secs(1));
    let mut fb_tick = tokio::time::interval(Duration::from_millis(500));
    let mut clip_tick = tokio::time::interval(Duration::from_millis(600));
    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0u64;
    let mut expected_seq: Option<u32> = None;
    let mut decoder_needs_keyframe = false;
    let mut seq_gaps_in_window = 0u32;
    let mut last_fb_time = Instant::now();
    let mut last_pli_sent = Instant::now() - Duration::from_secs(5);

    let outcome = loop {
        tokio::select! {
            _ = ping_tick.tick() => {
                if let Err(e) = sender.send_control(&SessionMsg::Ping(now_ms())).await {
                    break AttemptOutcome::UnexpectedDrop {
                        reason: format!("心跳发送失败：{e}"),
                        reconnect_token: active_reconnect_token,
                        quality: stats.quality,
                        host_name: stats.host_name.clone(),
                    };
                }
            }
            _ = clip_tick.tick() => {
                if stats.allow_control && auto_clipboard.load(Ordering::Relaxed) && play_audio_to_os {
                    let seq = clipboard_sequence();
                    if seq != last_clip_seq {
                        last_clip_seq = seq;
                        if let Ok(text) = clipboard_get_text() {
                            if !text.is_empty() && text.len() <= 64 * 1024 && text != last_remote_clip {
                                last_remote_clip = text.clone();
                                let _ = sender.send_control(&SessionMsg::ClipboardText(text)).await;
                            }
                        }
                    }
                }
            }
            _ = fb_tick.tick() => {
                let dt = last_fb_time.elapsed().as_secs_f32().max(0.1);
                last_fb_time = Instant::now();
                let fps = frames_in_window as f32 / dt;
                let mbps = (bytes_in_window as f32 * 8.0) / (dt * 1_000_000.0);
                let total_expected = frames_in_window + seq_gaps_in_window;
                let loss_permille = seq_gaps_in_window
                    .saturating_mul(1000)
                    .checked_div(total_expected)
                    .map_or(0, |v| v.min(1000) as u16);
                frames_in_window = 0;
                bytes_in_window = 0;
                seq_gaps_in_window = 0;

                if let Some(udp_st) = receiver.udp_stats() {
                    stats.fec_recovered = udp_st.fec_recovered;
                }
                if let Some(ref f) = *frame_tx.borrow() {
                    stats.width = f.width;
                    stats.height = f.height;
                    stats.decode_ms = f.decode_ms;
                }
                stats.fps = fps;
                stats.bitrate_mbps = mbps;
                stats.loss_percent = loss_permille as f32 / 10.0;

                let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));
                let _ = sender.send_control(&SessionMsg::NetworkFeedback(NetworkFeedback {
                    rtt_ms: stats.rtt_ms,
                    loss_permille,
                    recv_fps: fps,
                    decode_ms: stats.decode_ms,
                })).await;
            }
            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(ViewerCmd::SendInput(ev)) => {
                        if stats.allow_control {
                            let _ = sender.send_control(&SessionMsg::Input(ev)).await;
                        }
                    }
                    Some(ViewerCmd::SetQuality(q)) => {
                        let q = local_video_quality(q);
                        let _ = sender.send_control(&SessionMsg::SetQuality(q)).await;
                    }
                    Some(ViewerCmd::SwitchMonitor(idx)) => {
                        let _ = sender.send_control(&SessionMsg::SwitchMonitor(idx)).await;
                    }
                    Some(ViewerCmd::RefreshMonitors) => {
                        let _ = sender.send_control(&SessionMsg::RefreshMonitors).await;
                    }
                    Some(ViewerCmd::SetAudio { muted, volume }) => {
                        audio_muted.store(muted, Ordering::Relaxed);
                        audio_vol_bits.store(volume.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
                        let _ = sender.send_control(&SessionMsg::SetAudioEnabled(!muted)).await;
                    }
                    Some(ViewerCmd::SetAutoClipboard(en)) => {
                        auto_clipboard.store(en, Ordering::Relaxed);
                    }
                    Some(ViewerCmd::SendClipboard(text)) => {
                        last_remote_clip = text.clone();
                        let _ = sender.send_control(&SessionMsg::ClipboardText(text)).await;
                    }
                    Some(ViewerCmd::SendFile(path)) => {
                        if let Some(prev) = active_upload.take() {
                            prev.cancel_flag.store(true, Ordering::Relaxed);
                        }
                        if let Some(upload) = start_file_upload_offer(path, &sender, transfer_tx).await {
                            active_upload = Some(upload);
                        }
                    }
                    Some(ViewerCmd::RequestKeyframe) => {
                        let _ = sender.send_control(&SessionMsg::RequestKeyframe).await;
                    }
                    Some(ViewerCmd::SimulateLinkDrop) => {
                        break AttemptOutcome::UnexpectedDrop {
                            reason: "模拟链路断开".into(),
                            reconnect_token: active_reconnect_token,
                            quality: stats.quality,
                            host_name: stats.host_name.clone(),
                        };
                    }
                    Some(ViewerCmd::Disconnect) | None => {
                        let _ = sender.send_control(&SessionMsg::Bye { reason: "控制端已结束会话".into() }).await;
                        break AttemptOutcome::UserOrPeerEnded("已结束远程会话".into());
                    }
                }
            }
            incoming = receiver.recv() => {
                match incoming {
                    Ok(SessionMsg::VideoFrame { seq, timestamp_ms, is_keyframe, width, height, data, .. }) => {
                        if let Some(expected) = expected_seq {
                            let gap = seq.wrapping_sub(expected);
                            if gap >= (1 << 31) {
                                continue; // Delayed UDP frame or duplicate.
                            }
                            seq_gaps_in_window = seq_gaps_in_window.saturating_add(gap);
                            decoder_needs_keyframe |= gap != 0;
                        }
                        expected_seq = Some(seq.wrapping_add(1));
                        frames_in_window += 1;
                        bytes_in_window += data.len() as u64;
                        stats.width = width as u32;
                        stats.height = height as u32;
                        let queued = (!decoder_needs_keyframe || is_keyframe)
                            && dec_in_tx.try_send((seq, timestamp_ms, data)).is_ok();
                        decoder_needs_keyframe = !queued;
                        if decoder_needs_keyframe && last_pli_sent.elapsed() > Duration::from_millis(400) {
                            last_pli_sent = Instant::now();
                            let _ = sender.send_control(&SessionMsg::RequestKeyframe).await;
                        }
                    }
                    Ok(SessionMsg::AudioFrame { adpcm_data, .. }) => {
                        stats.audio_packets_received += 1;
                        let _ = audio_play_tx.try_send(adpcm_data);
                    }
                    Ok(SessionMsg::Pong(sent_ts)) => {
                        stats.rtt_ms = now_ms().saturating_sub(sent_ts) as u32;
                    }
                    Ok(SessionMsg::QualityApplied { quality: q, .. }) => {
                        stats.quality = q;
                        let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));
                    }
                    Ok(SessionMsg::MonitorSwitched { monitor_index, monitors }) => {
                        stats.active_monitor = monitor_index;
                        stats.monitors = monitors;
                        let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));
                    }
                    Ok(SessionMsg::ClipboardText(text)) => {
                        if auto_clipboard.load(Ordering::Relaxed) && play_audio_to_os && text != last_remote_clip {
                            last_remote_clip = text.clone();
                            let _ = clipboard_set_text(&text);
                            last_clip_seq = clipboard_sequence();
                        }
                    }
                    Ok(SessionMsg::FileAccept { transfer_id, accepted, reason }) => {
                        if let Some(ref mut up) = active_upload {
                            if up.transfer_id == transfer_id {
                                if let Some(tx) = up.accept_tx.take() {
                                    let _ = tx.send(if accepted { Ok(()) } else { Err(reason) });
                                }
                            }
                        }
                    }
                    Ok(SessionMsg::FileAck { transfer_id, received_bytes }) => {
                        if let Some(ref mut up) = active_upload {
                            if up.transfer_id == transfer_id {
                                up.acked_bytes = received_bytes;
                                let _ = up.ack_tx.try_send(received_bytes);
                                let secs = up.started_at.elapsed().as_secs_f32().max(0.05);
                                let speed_mbps = (received_bytes as f32 / (1024.0 * 1024.0)) / secs;
                                let _ = transfer_tx.send(Some(FileTransferProgress {
                                    transfer_id,
                                    file_name: up.file_name.clone(),
                                    is_upload: true,
                                    transferred_bytes: received_bytes,
                                    total_bytes: up.total_size,
                                    speed_mbps,
                                    status: TransferStatus::Transferring,
                                }));
                            }
                        }
                    }
                    Ok(SessionMsg::FileComplete { transfer_id, ok, saved_path, message }) => {
                        if let Some(up) = active_upload.take() {
                            if up.transfer_id == transfer_id {
                                let secs = up.started_at.elapsed().as_secs_f32().max(0.05);
                                let speed_mbps = (up.total_size as f32 / (1024.0 * 1024.0)) / secs;
                                let _ = transfer_tx.send(Some(FileTransferProgress {
                                    transfer_id,
                                    file_name: up.file_name,
                                    is_upload: true,
                                    transferred_bytes: if ok { up.total_size } else { up.acked_bytes },
                                    total_bytes: up.total_size,
                                    speed_mbps,
                                    status: if ok {
                                        TransferStatus::Completed(format!("{message} -> {saved_path}"))
                                    } else {
                                        TransferStatus::Failed(message)
                                    },
                                }));
                            }
                        }
                    }
                    Ok(SessionMsg::Bye { reason }) => {
                        let msg = if reason.is_empty() { "被控方已结束共享".into() } else { reason };
                        break AttemptOutcome::UserOrPeerEnded(msg);
                    }
                    Ok(_) => {}
                    Err(e) => {
                        break AttemptOutcome::UnexpectedDrop {
                            reason: format!("远程连接中断：{e}"),
                            reconnect_token: active_reconnect_token,
                            quality: stats.quality,
                            host_name: stats.host_name.clone(),
                        };
                    }
                }
            }
        }
    };

    if let Some(up) = active_upload.take() {
        up.cancel_flag.store(true, Ordering::Relaxed);
    }
    drop(dec_in_tx);
    drop(audio_play_tx);
    let _ = decode_thread.join();
    let _ = audio_thread.join();
    outcome
}

async fn start_file_upload_offer(
    path: PathBuf,
    sender: &TransportSender,
    transfer_tx: &watch::Sender<Option<FileTransferProgress>>,
) -> Option<ActiveUpload> {
    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.bin")
        .to_string();
    let path_hash = path.clone();
    let (total_size, sha256) = match tokio::task::spawn_blocking(move || compute_file_sha256(&path_hash)).await {
        Ok(Ok(v)) => v,
        _ => {
            let _ = transfer_tx.send(Some(FileTransferProgress {
                transfer_id: 0,
                file_name,
                is_upload: true,
                transferred_bytes: 0,
                total_bytes: 0,
                speed_mbps: 0.0,
                status: TransferStatus::Failed("无法读取本地文件".into()),
            }));
            return None;
        }
    };

    let transfer_id = rand::rngs::OsRng.next_u64().max(1);
    let _ = transfer_tx.send(Some(FileTransferProgress {
        transfer_id,
        file_name: file_name.clone(),
        is_upload: true,
        transferred_bytes: 0,
        total_bytes: total_size,
        speed_mbps: 0.0,
        status: TransferStatus::Transferring,
    }));

    if sender
        .send_control(&SessionMsg::FileOffer {
            transfer_id,
            file_name: file_name.clone(),
            total_size,
            sha256,
        })
        .await
        .is_err()
    {
        return None;
    }

    let (accept_tx, accept_rx) = oneshot::channel::<Result<(), String>>();
    let (ack_tx, mut ack_rx) = mpsc::channel::<u64>(64);
    let cancel_flag = Arc::new(AtomicBool::new(false));

    let sender_c = sender.clone();
    let cancel_c = Arc::clone(&cancel_flag);
    let path_c = path.clone();
    let tx_prog = transfer_tx.clone();
    let fname_c = file_name.clone();

    tokio::spawn(async move {
        match tokio::time::timeout(Duration::from_secs(15), accept_rx).await {
            Ok(Ok(Ok(()))) => {}
            Ok(Ok(Err(reason))) => {
                let _ = tx_prog.send(Some(FileTransferProgress {
                    transfer_id,
                    file_name: fname_c,
                    is_upload: true,
                    transferred_bytes: 0,
                    total_bytes: total_size,
                    speed_mbps: 0.0,
                    status: TransferStatus::Failed(reason),
                }));
                return;
            }
            _ => return,
        }

        let mut file = match File::open(&path_c) {
            Ok(f) => f,
            Err(_) => return,
        };
        if total_size == 0 {
            let _ = sender_c
                .send_control(&SessionMsg::FileChunk {
                    transfer_id,
                    offset: 0,
                    data: Vec::new(),
                })
                .await;
            return;
        }
        let mut buf = vec![0u8; FILE_CHUNK_SIZE];
        let mut offset = 0u64;
        let mut acked = 0u64;
        let max_in_flight = (FILE_CHUNK_SIZE * 4) as u64;

        loop {
            if cancel_c.load(Ordering::Relaxed) {
                let _ = sender_c
                    .send_control(&SessionMsg::FileCancel { transfer_id })
                    .await;
                return;
            }
            // Windowed flow control: never let bulk file transfer starve 60fps video/input
            while offset.saturating_sub(acked) >= max_in_flight {
                match tokio::time::timeout(Duration::from_secs(15), ack_rx.recv()).await {
                    Ok(Some(v)) => acked = v,
                    _ => return,
                }
            }
            while let Ok(v) = ack_rx.try_recv() {
                acked = v;
            }

            let n = match file.read(&mut buf) {
                Ok(n) => n,
                Err(_) => return,
            };
            if n == 0 {
                break;
            }
            let chunk = buf[..n].to_vec();
            if sender_c
                .send_control(&SessionMsg::FileChunk {
                    transfer_id,
                    offset,
                    data: chunk,
                })
                .await
                .is_err()
            {
                return;
            }
            offset += n as u64;
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    });

    Some(ActiveUpload {
        transfer_id,
        file_name,
        total_size,
        acked_bytes: 0,
        started_at: Instant::now(),
        accept_tx: Some(accept_tx),
        ack_tx,
        cancel_flag,
    })
}
