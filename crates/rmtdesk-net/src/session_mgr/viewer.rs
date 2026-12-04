use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::{mpsc, watch};
use tracing::info;
use zeroize::Zeroizing;

use rmtdesk_proto::identity::DeviceId;
use rmtdesk_proto::session::{InputEvent, MonitorInfo, NetworkFeedback, QualityPreset, SessionMsg};
use rmtdesk_proto::signaling::{ActiveTransportKind, OsKind, TransportPreference};

use crate::file_transfer::FileTransferProgress;
use crate::heartbeat::SessionHeartbeat;
use crate::signaling_client::SignalingClient;
use crate::transport::TransportSender;
use crate::viewer_media::{DecodedVideoFrame, ViewerMedia};

use super::clipboard::ClipboardSync;
use super::handshake::{viewer_handshake_and_auth, ViewerSessionStart};
use super::local_video_quality;
use super::viewer_upload::UploadCoordinator;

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
    Connecting(ViewerConnectStage),
    WaitingHostConsent { host_name: String, host_os: OsKind },
    Streaming(ViewerStats),
    Reconnecting { attempt: u32, reason: String },
    PeerOffline,
    Ended(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewerConnectStage {
    Locating,
    Securing,
    Verifying,
}

pub enum ViewerCmd {
    SendInput(InputEvent),
    SetQuality(QualityPreset),
    SwitchMonitor(u32),
    RefreshMonitors,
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
    auto_clipboard: Arc<AtomicBool>,
    audio_requested: watch::Sender<bool>,
    audio_muted: Arc<AtomicBool>,
    audio_vol_bits: Arc<AtomicU32>,
    disconnect: watch::Sender<bool>,
}

impl ViewerHandle {
    /// Requests termination without queuing behind pointer, keyboard or file commands.
    pub fn disconnect(&self) {
        self.disconnect.send_replace(true);
    }

    pub fn set_audio_enabled(&self, enabled: bool) {
        self.audio_requested.send_if_modified(|on| {
            let changed = *on != enabled;
            *on = enabled;
            changed
        });
        if !enabled {
            self.audio_muted.store(true, Ordering::Relaxed);
        }
    }

    pub fn set_audio_volume(&self, volume: f32) {
        self.audio_vol_bits
            .store(volume.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
    }

    pub fn set_auto_clipboard(&self, enabled: bool) {
        self.auto_clipboard.store(enabled, Ordering::Relaxed);
    }
}

pub struct ViewerAudioOptions {
    pub play_to_os: bool,
    pub enabled: bool,
}

pub(super) struct ViewerCommands {
    queue: mpsc::Receiver<ViewerCmd>,
    disconnect: watch::Receiver<bool>,
}

impl ViewerCommands {
    pub(super) async fn recv(&mut self) -> Option<ViewerCmd> {
        tokio::select! {
            biased;
            _ = wait_for_disconnect(&mut self.disconnect) => Some(ViewerCmd::Disconnect),
            cmd = self.queue.recv() => cmd,
        }
    }
}

async fn wait_for_disconnect(disconnect: &mut watch::Receiver<bool>) {
    let _ = disconnect.wait_for(|&requested| requested).await;
}

pub(super) async fn notify_peer_disconnected(sender: &TransportSender, reason: &str) {
    let bye = SessionMsg::Bye {
        reason: reason.into(),
    };
    let _ = tokio::time::timeout(Duration::from_millis(750), sender.send_control(&bye)).await;
}

pub fn start_viewer_session(
    signaling: Arc<SignalingClient>,
    target_id: DeviceId,
    code: String,
    quality: QualityPreset,
    transport_pref: TransportPreference,
    play_audio_to_os: bool,
) -> ViewerHandle {
    start_viewer_session_with_audio(
        signaling,
        target_id,
        code,
        quality,
        transport_pref,
        ViewerAudioOptions {
            play_to_os: play_audio_to_os,
            enabled: true,
        },
    )
}

pub fn start_viewer_session_with_audio(
    signaling: Arc<SignalingClient>,
    target_id: DeviceId,
    code: String,
    quality: QualityPreset,
    transport_pref: TransportPreference,
    audio: ViewerAudioOptions,
) -> ViewerHandle {
    let quality = local_video_quality(quality);
    let (cmd_tx, cmd_rx) = mpsc::channel::<ViewerCmd>(256);
    let (disconnect, requested_disconnect) = watch::channel(false);
    let (phase_tx, phase_rx) =
        watch::channel(ViewerPhase::Connecting(ViewerConnectStage::Locating));
    let (frame_tx, frame_rx) = watch::channel::<Option<DecodedVideoFrame>>(None);
    let (transfer_tx, transfer_rx) = watch::channel::<Option<FileTransferProgress>>(None);
    let auto_clipboard = Arc::new(AtomicBool::new(true));
    let (audio_requested, requested_rx) = watch::channel(audio.enabled);
    let audio_muted = Arc::new(AtomicBool::new(true));
    let audio_vol_bits = Arc::new(AtomicU32::new(1.0f32.to_bits()));
    let ctx = ViewerSessionCtx {
        signaling,
        target_id,
        play_audio_to_os: audio.play_to_os,
        audio_muted: Arc::clone(&audio_muted),
        audio_vol_bits: Arc::clone(&audio_vol_bits),
        audio_requested: requested_rx,
        auto_clipboard: Arc::clone(&auto_clipboard),
        phase_tx,
        frame_tx,
        transfer_tx,
    };
    tokio::spawn(run_viewer_with_auto_reconnect(
        ctx,
        code,
        quality,
        transport_pref,
        ViewerCommands {
            queue: cmd_rx,
            disconnect: requested_disconnect,
        },
    ));

    ViewerHandle {
        cmd_tx,
        phase_rx,
        frame_rx,
        transfer_rx,
        auto_clipboard,
        audio_requested,
        audio_muted,
        audio_vol_bits,
        disconnect,
    }
}

struct ViewerSessionCtx {
    signaling: Arc<SignalingClient>,
    target_id: DeviceId,
    play_audio_to_os: bool,
    audio_muted: Arc<AtomicBool>,
    audio_vol_bits: Arc<AtomicU32>,
    audio_requested: watch::Receiver<bool>,
    auto_clipboard: Arc<AtomicBool>,
    phase_tx: watch::Sender<ViewerPhase>,
    frame_tx: watch::Sender<Option<DecodedVideoFrame>>,
    transfer_tx: watch::Sender<Option<FileTransferProgress>>,
}

pub(super) struct ViewerAttemptParams {
    pub code: Zeroizing<String>,
    pub reconnect_token_in: Option<[u8; 32]>,
    pub quality: QualityPreset,
    pub transport_pref: TransportPreference,
    pub host_name: String,
    pub reconnect_count: u32,
}

pub(super) enum AttemptOutcome {
    UserOrPeerEnded(String),
    PeerOffline,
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
    mut cmd_rx: ViewerCommands,
) {
    let mut initial_code = Zeroizing::new(initial_code);
    let mut reconnect_token: Option<[u8; 32]> = None;
    let mut reconnect_count = 0u32;
    let mut consecutive_retries = 0u32;
    let mut saved_host_name = "远程主机".to_string();

    loop {
        let pref = match (initial_pref, consecutive_retries) {
            (pref, 0 | 1) => pref,
            (TransportPreference::AutoDirectFirst, 2) => TransportPreference::UdpRelayFirst,
            _ => TransportPreference::TcpRelayOnly,
        };

        let attempt = ViewerAttemptParams {
            code: Zeroizing::new(std::mem::take(&mut *initial_code)),
            reconnect_token_in: reconnect_token,
            quality,
            transport_pref: pref,
            host_name: saved_host_name.clone(),
            reconnect_count,
        };

        let attempt_started = Instant::now();
        let outcome = run_viewer_single_attempt(&ctx, attempt, &mut cmd_rx).await;

        match outcome {
            AttemptOutcome::PeerOffline => {
                let _ = ctx.phase_tx.send(ViewerPhase::PeerOffline);
                return;
            }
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
                if matches!(*ctx.phase_tx.borrow(), ViewerPhase::Streaming(_))
                    && attempt_started.elapsed() >= Duration::from_secs(8)
                {
                    consecutive_retries = 0;
                }
                reconnect_count += 1;
                consecutive_retries += 1;
                if consecutive_retries > 4 {
                    let _ = ctx.phase_tx.send(ViewerPhase::Ended(format!(
                        "网络中断且多次自动重连失败：{reason}"
                    )));
                    return;
                }
                reconnect_token = Some(tok);
                quality = last_q;
                saved_host_name = host_name;
                let _ = ctx.phase_tx.send(ViewerPhase::Reconnecting {
                    attempt: consecutive_retries,
                    reason: reason.clone(),
                });
                info!(
                    attempt = consecutive_retries,
                    %reason,
                    "transport dropped unexpectedly; attempting seamless reconnect"
                );
                // Match signaling recovery without making every viewer retry at once.
                let backoff_ms = 600u64 * (1 << (consecutive_retries - 1).min(2));
                let jitter_ms = rand::random::<u64>() % 180;
                let sleep = tokio::time::sleep(Duration::from_millis(backoff_ms + jitter_ms));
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
                // Signaling detects a dead TCP connection independently of media.
                // Wait for that recovery without spending the media retry budget.
                let mut signaling = ctx.signaling.subscribe_status();
                let ready = tokio::time::timeout(
                    Duration::from_secs(24),
                    signaling.wait_for(|status| {
                        matches!(
                            status,
                            crate::signaling_client::SignalingStatus::Online { .. }
                        )
                    }),
                );
                match cancellable(ready, &mut cmd_rx).await {
                    Some(Ok(Ok(_))) => {}
                    Some(_) => {
                        let _ = ctx.phase_tx.send(ViewerPhase::Ended(
                            "网络中断且多次自动重连失败：远端设备暂时无法连接".into(),
                        ));
                        return;
                    }
                    None => {
                        let _ = ctx.phase_tx.send(ViewerPhase::Ended("已取消重连".into()));
                        return;
                    }
                };
            }
        }
    }
}

fn coalesce_motion(
    mut input: InputEvent,
    commands: &mut mpsc::Receiver<ViewerCmd>,
) -> (InputEvent, Option<ViewerCmd>) {
    if !matches!(
        input,
        InputEvent::MouseMove { .. } | InputEvent::MouseMoveRelative { .. }
    ) {
        return (input, None);
    }
    for _ in 0..32 {
        let Ok(next) = commands.try_recv() else { break };
        match (&mut input, next) {
            (
                previous @ InputEvent::MouseMove { .. },
                ViewerCmd::SendInput(sample @ InputEvent::MouseMove { .. }),
            ) => {
                *previous = sample;
            }
            (
                InputEvent::MouseMoveRelative { dx, dy },
                ViewerCmd::SendInput(InputEvent::MouseMoveRelative { dx: x, dy: y }),
            ) => {
                *dx = dx.saturating_add(x);
                *dy = dy.saturating_add(y);
            }
            (_, command) => return (input, Some(command)),
        }
    }
    (input, None)
}

pub(super) async fn cancellable<F: std::future::Future>(
    fut: F,
    cmd_rx: &mut ViewerCommands,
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
    mut params: ViewerAttemptParams,
    cmd_rx: &mut ViewerCommands,
) -> AttemptOutcome {
    let target_id = ctx.target_id;
    let play_audio_to_os = ctx.play_audio_to_os;
    let audio_muted = &ctx.audio_muted;
    let audio_vol_bits = &ctx.audio_vol_bits;
    let mut audio_requested = ctx.audio_requested.clone();
    audio_muted.store(true, Ordering::Relaxed);
    let auto_clipboard = &ctx.auto_clipboard;
    let phase_tx = &ctx.phase_tx;
    let frame_tx = &ctx.frame_tx;
    let transfer_tx = &ctx.transfer_tx;

    let ViewerSessionStart {
        transport_kind,
        sender,
        mut receiver,
        host_name,
        host_os,
        monitors,
        allow_control,
        allow_audio,
        active_monitor,
        quality,
        encoder_hardware,
        encoder_name,
        active_reconnect_token,
    } = match viewer_handshake_and_auth(&ctx.signaling, target_id, &mut params, phase_tx, cmd_rx)
        .await
    {
        Ok(started) => started,
        Err(outcome) => return outcome,
    };

    let initial_audio = *audio_requested.borrow_and_update();
    match cancellable(
        sender.send_control(&SessionMsg::SetAudioEnabled(initial_audio)),
        cmd_rx,
    )
    .await
    {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            return AttemptOutcome::UnexpectedDrop {
                reason: format!("连接中断：{error}"),
                reconnect_token: active_reconnect_token,
                quality,
                host_name,
            };
        }
        None => {
            notify_peer_disconnected(&sender, "控制端已取消连接").await;
            return AttemptOutcome::UserOrPeerEnded("已取消连接".into());
        }
    }
    audio_muted.store(!(initial_audio && allow_audio), Ordering::Relaxed);
    // The UI may retain the last texture, but it cannot receive input until fresh video arrives.
    frame_tx.send_replace(None);
    let audio_settings =
        play_audio_to_os.then(|| (Arc::clone(audio_muted), Arc::clone(audio_vol_bits)));
    let media =
        match cancellable(ViewerMedia::start(frame_tx.clone(), audio_settings), cmd_rx).await {
            Some(Ok(media)) => media,
            Some(Err(error)) => {
                return AttemptOutcome::FatalError(format!("无法启动远端画面解码：{error}"));
            }
            None => {
                notify_peer_disconnected(&sender, "控制端已取消连接").await;
                return AttemptOutcome::UserOrPeerEnded("已取消连接".into());
            }
        };

    let (width, height) = monitors
        .iter()
        .find(|monitor| monitor.index == active_monitor)
        .map(|monitor| (monitor.width, monitor.height))
        .unwrap_or_default();
    let mut stats = ViewerStats {
        target_id,
        host_name: host_name.clone(),
        host_os,
        transport: transport_kind,
        width,
        height,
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
        reconnect_count: params.reconnect_count,
    };
    let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));

    let mut uploads = UploadCoordinator::default();
    let mut clipboard = ClipboardSync::new();

    let mut ping_tick = tokio::time::interval(Duration::from_secs(1));
    let mut fb_tick = tokio::time::interval(Duration::from_millis(500));
    let mut clip_tick = tokio::time::interval(Duration::from_millis(600));
    ping_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    fb_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    clip_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0u64;
    let mut expected_seq: Option<u32> = None;
    let mut decoder_needs_keyframe = true;
    let mut seq_gaps_in_window = 0u32;
    let mut last_fb_time = Instant::now();
    let mut last_pli_sent: Option<Instant> = None;
    let mut heartbeat = SessionHeartbeat::new(Instant::now());
    let mut pending_command = None;
    let mut locally_disconnected = false;

    let outcome = loop {
        tokio::select! {
            result = async {
                match uploads.pending.as_mut() {
                    Some(task) => task.await,
                    None => std::future::pending().await,
                }
            } => {
                uploads.pending = None;
                if let Ok(file) = result {
                    uploads.start_prepared(file, &sender, transfer_tx).await;
                }
            }
            _ = ping_tick.tick() => {
                let now = Instant::now();
                if heartbeat.expired(now) {
                    break AttemptOutcome::UnexpectedDrop {
                        reason: "长时间未收到远端响应".into(),
                        reconnect_token: active_reconnect_token,
                        quality: stats.quality,
                        host_name: stats.host_name.clone(),
                    };
                }
                if let Err(e) = sender.send_control(&SessionMsg::Ping(heartbeat.ping(now))).await {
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
                    clipboard.sync_local_if_changed(&sender).await;
                }
            }
            _ = fb_tick.tick() => {
                decoder_needs_keyframe |= media.take_decode_error();
                if decoder_needs_keyframe
                    && last_pli_sent.is_none_or(|t| t.elapsed() >= Duration::from_millis(400))
                {
                    last_pli_sent = Some(Instant::now());
                    let _ = sender.send_control(&SessionMsg::RequestKeyframe).await;
                }
                let dt = last_fb_time.elapsed().as_secs_f32().max(0.1);
                last_fb_time = Instant::now();
                let wire_fps = frames_in_window as f32 / dt;
                let decoded_frames = media.take_decoded_frames();
                let mbps = (bytes_in_window as f32 * 8.0) / (dt * 1_000_000.0);
                let total_expected = frames_in_window.saturating_add(seq_gaps_in_window);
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
                let mut pipeline_ms = 0.0;
                if let Some(ref f) = *frame_tx.borrow() {
                    stats.width = f.width;
                    stats.height = f.height;
                    stats.decode_ms = f.decode_ms;
                    if decoded_frames > 0 {
                        pipeline_ms = f.pipeline_ms;
                    }
                }
                stats.fps = decoded_frames as f32 / dt;
                stats.bitrate_mbps = mbps;
                stats.loss_percent = loss_permille as f32 / 10.0;

                let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));
                let _ = sender.send_control(&SessionMsg::NetworkFeedback(NetworkFeedback {
                    rtt_ms: stats.rtt_ms,
                    loss_permille,
                    recv_fps: wire_fps,
                    decode_ms: pipeline_ms,
                })).await;
            }
            Ok(()) = audio_requested.changed() => {
                let requested = *audio_requested.borrow_and_update();
                if let Err(error) = sender.send_control(&SessionMsg::SetAudioEnabled(requested)).await {
                    break AttemptOutcome::UnexpectedDrop {
                        reason: format!("连接中断：{error}"),
                        reconnect_token: active_reconnect_token,
                        quality: stats.quality,
                        host_name: stats.host_name.clone(),
                    };
                }
                audio_muted.store(!(*audio_requested.borrow() && stats.allow_audio), Ordering::Relaxed);
            }
            cmd = async {
                if *cmd_rx.disconnect.borrow() || cmd_rx.disconnect.has_changed().is_err() {
                    return Some(ViewerCmd::Disconnect);
                }
                match pending_command.take() {
                    Some(cmd) => Some(cmd),
                    None => cmd_rx.recv().await,
                }
            } => {
                match cmd {
                    Some(ViewerCmd::SendInput(ev)) => {
                        let (ev, next) = coalesce_motion(ev, &mut cmd_rx.queue);
                        pending_command = next;
                        if stats.allow_control && (matches!(&ev, InputEvent::ReleaseAll) || frame_tx.borrow().is_some()) {
                            let input = SessionMsg::Input(ev);
                            let sent = tokio::select! {
                                biased;
                                _ = wait_for_disconnect(&mut cmd_rx.disconnect) => {
                                    locally_disconnected = true;
                                    break AttemptOutcome::UserOrPeerEnded("已结束远程会话".into());
                                }
                                sent = sender.send_control(&input) => sent,
                            };
                            if let Err(error) = sent {
                                break AttemptOutcome::UnexpectedDrop {
                                    reason: format!("连接中断：{error}"),
                                    reconnect_token: active_reconnect_token,
                                    quality: stats.quality,
                                    host_name: stats.host_name.clone(),
                                };
                            }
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
                    Some(ViewerCmd::SetAutoClipboard(en)) => {
                        auto_clipboard.store(en, Ordering::Relaxed);
                    }
                    Some(ViewerCmd::SendClipboard(text)) => {
                        clipboard.record_sent(text.clone());
                        let _ = sender.send_control(&SessionMsg::ClipboardText(text)).await;
                    }
                    Some(ViewerCmd::SendFile(path)) => {
                        uploads.queue_file(path, &sender, transfer_tx).await;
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
                        locally_disconnected = true;
                        break AttemptOutcome::UserOrPeerEnded("已结束远程会话".into());
                    }
                }
            }
            incoming = receiver.recv() => {
                match incoming {
                    Ok(SessionMsg::VideoFrame { seq, timestamp_ms, is_keyframe, data, .. }) => {
                        if let Some(expected) = expected_seq {
                            let gap = seq.wrapping_sub(expected);
                            if gap >= (1 << 31) {
                                continue; // Delayed UDP frame or duplicate.
                            }
                            seq_gaps_in_window = seq_gaps_in_window.saturating_add(gap);
                            decoder_needs_keyframe |= gap != 0;
                        }
                        expected_seq = Some(seq.wrapping_add(1));
                        decoder_needs_keyframe |= media.take_decode_error();
                        frames_in_window += 1;
                        bytes_in_window += data.len() as u64;
                        if !decoder_needs_keyframe || is_keyframe {
                            match media.queue_video(seq, timestamp_ms, data) {
                                Ok(queued) => decoder_needs_keyframe = !queued,
                                Err(error) => break AttemptOutcome::FatalError(format!("远端画面解码中断：{error}")),
                            }
                        }
                        if decoder_needs_keyframe
                            && last_pli_sent.is_none_or(|t| t.elapsed() > Duration::from_millis(400))
                        {
                            last_pli_sent = Some(Instant::now());
                            let _ = sender.send_control(&SessionMsg::RequestKeyframe).await;
                        }
                    }
                    Ok(SessionMsg::AudioFrame { adpcm_data, .. }) => {
                        stats.audio_packets_received += 1;
                        if !audio_muted.load(Ordering::Relaxed) {
                            media.queue_audio(adpcm_data);
                        }
                    }
                    Ok(SessionMsg::SetAudioEnabled(allowed)) => {
                        stats.allow_audio = allowed;
                        let requested = *audio_requested.borrow();
                        audio_muted.store(!(requested && allowed), Ordering::Relaxed);
                        let _ = phase_tx.send(ViewerPhase::Streaming(stats.clone()));
                    }
                    Ok(SessionMsg::Pong(sent_ts)) => {
                        if let Some(rtt) = heartbeat.acknowledge(sent_ts, Instant::now()) {
                            stats.rtt_ms = rtt;
                        }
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
                        if auto_clipboard.load(Ordering::Relaxed) && play_audio_to_os {
                            clipboard.apply_remote(text).await;
                        }
                    }
                    Ok(SessionMsg::FileAccept { transfer_id, accepted, reason }) => {
                        uploads.on_accept(transfer_id, accepted, reason);
                    }
                    Ok(SessionMsg::FileAck { transfer_id, received_bytes }) => {
                        uploads.on_ack(transfer_id, received_bytes, transfer_tx);
                    }
                    Ok(SessionMsg::FileComplete { transfer_id, ok, saved_path, message }) => {
                        uploads.on_complete(transfer_id, ok, saved_path, message, transfer_tx);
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

    audio_muted.store(true, Ordering::Relaxed);
    uploads.shutdown(transfer_tx).await;
    if locally_disconnected {
        notify_peer_disconnected(&sender, "控制端已结束会话").await;
    }
    drop(receiver);
    drop(sender);
    media.shutdown().await;
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn disconnect_takes_priority_over_a_full_user_command_queue() {
        let (send, queue) = mpsc::channel(1);
        let (stop, disconnect) = watch::channel(false);
        let mut commands = ViewerCommands { queue, disconnect };
        send.try_send(ViewerCmd::SendInput(InputEvent::ReleaseAll))
            .unwrap();
        assert!(send.try_send(ViewerCmd::Disconnect).is_err());

        stop.send_replace(true);
        assert!(matches!(commands.recv().await, Some(ViewerCmd::Disconnect)));
        assert!(matches!(
            commands.queue.try_recv(),
            Ok(ViewerCmd::SendInput(InputEvent::ReleaseAll)),
        ));
    }

    #[test]
    fn queued_pointer_moves_stop_at_the_next_reliable_input() {
        let (send, mut receive) = mpsc::channel(5);
        send.try_send(ViewerCmd::SendInput(InputEvent::MouseMoveRelative {
            dx: 4,
            dy: -2,
        }))
        .unwrap();
        send.try_send(ViewerCmd::SendInput(InputEvent::ReleaseAll))
            .unwrap();
        send.try_send(ViewerCmd::SendInput(InputEvent::MouseMoveRelative {
            dx: 10,
            dy: 10,
        }))
        .unwrap();
        let (motion, next) = coalesce_motion(
            InputEvent::MouseMoveRelative { dx: -1, dy: 3 },
            &mut receive,
        );
        assert!(matches!(
            motion,
            InputEvent::MouseMoveRelative { dx: 3, dy: 1 }
        ));
        assert!(matches!(
            next,
            Some(ViewerCmd::SendInput(InputEvent::ReleaseAll))
        ));
        assert!(matches!(
            receive.try_recv().unwrap(),
            ViewerCmd::SendInput(InputEvent::MouseMoveRelative { dx: 10, dy: 10 })
        ));
    }
}
