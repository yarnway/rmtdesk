use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, oneshot, watch, Mutex};
use tracing::{debug, info};

use rmtdesk_ffi::input::InputInjector;
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{InviteManager, ReconnectGrant};
use rmtdesk_proto::session::{
    InputEvent, MonitorInfo, QualityPreset, SessionMsg, ALL_MONITORS_INDEX,
};
use rmtdesk_proto::signaling::{ActiveTransportKind, OsKind};

use crate::abr::AbrController;
use crate::file_transfer::{
    default_receive_dir, AsyncIncomingTransfers, ChunkApplyOutcome, TransferCompletion,
};
use crate::heartbeat::HOST_IDLE_TIMEOUT;
use crate::signaling_client::IncomingPairInfo;
use crate::NetError;

use super::clipboard::ClipboardSync;
use super::display::{
    enumerate_source_monitors, normalize_monitor_index, resolve_monitor_rect, AudioSource,
    CaptureSource,
};
use super::handshake::{host_handshake_and_auth, HostAuthSuccess};
use super::host_media::{CaptureThreadCmd, HostMediaWorkers, InputGuard};
use super::local_video_quality;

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

pub struct HostSessionConfig {
    pub capture_source: CaptureSource,
    pub audio_source: AudioSource,
    pub file_receive_dir: watch::Receiver<PathBuf>,
    pub auto_clipboard: bool,
    /// When false, rejects incoming FileOffer requests from the controlling peer.
    pub allow_file_transfer: bool,
    pub live_file_permission: Option<watch::Receiver<bool>>,
    /// When true, skips interactive consent dialog (used for unattended password or automated tests)
    pub auto_accept: bool,
    pub auto_accept_allow_control: bool,
    pub auto_accept_allow_audio: bool,
    /// When false, records incoming InputEvents via HostEvent::InputReceived without injecting into real OS
    pub inject_os_input: bool,
}

impl Default for HostSessionConfig {
    fn default() -> Self {
        Self {
            capture_source: CaptureSource::Native,
            audio_source: AudioSource::NativeLoopback,
            file_receive_dir: watch::channel(default_receive_dir()).1,
            auto_clipboard: true,
            allow_file_transfer: true,
            live_file_permission: None,
            auto_accept: false,
            auto_accept_allow_control: true,
            auto_accept_allow_audio: true,
            inject_os_input: true,
        }
    }
}

fn file_transfer_denial(enabled: bool, allow_control: bool) -> Option<&'static str> {
    if !enabled {
        Some("被控端已关闭文件互传权限")
    } else if !allow_control {
        Some("当前为仅观看模式，不允许文件传输")
    } else {
        None
    }
}

fn visible_monitors(monitors: &[MonitorInfo], restricted_to: Option<u32>) -> Vec<MonitorInfo> {
    monitors
        .iter()
        .filter(|m| restricted_to.is_none_or(|index| m.index == index))
        .cloned()
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn apply_monitor_switch(
    capture_source: CaptureSource,
    target_idx: u32,
    restricted_to: Option<u32>,
    monitors: &mut Vec<MonitorInfo>,
    active_monitor: &mut u32,
    input_injector: &mut InputGuard,
    cap_cmd_tx: &std::sync::mpsc::Sender<CaptureThreadCmd>,
    stats: &mut HostSessionStats,
    event_tx: &mpsc::Sender<HostEvent>,
) -> Option<SessionMsg> {
    let current = enumerate_source_monitors(capture_source);
    if target_idx != ALL_MONITORS_INDEX && !current.iter().any(|m| m.index == target_idx) {
        return None;
    }
    *monitors = current;
    let target = normalize_monitor_index(target_idx, monitors);
    *active_monitor = target;
    let rect = resolve_monitor_rect(capture_source, monitors, target);
    input_injector.set_monitor(&rect);
    let _ = cap_cmd_tx.send(CaptureThreadCmd::SwitchMonitor(target));
    stats.active_monitor = target;
    stats.monitors = monitors.clone();
    let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
    Some(SessionMsg::MonitorSwitched {
        monitor_index: target,
        monitors: visible_monitors(monitors, restricted_to),
    })
}

pub async fn run_host_session(
    identity: Arc<DeviceIdentity>,
    invites: Arc<Mutex<InviteManager>>,
    pair: IncomingPairInfo,
    config: HostSessionConfig,
    event_tx: mpsc::Sender<HostEvent>,
    mut ctrl_rx: mpsc::Receiver<HostControlCmd>,
) -> Result<(), NetError> {
    let HostAuthSuccess {
        transport_kind,
        sender,
        mut receiver,
        grant_kind,
        reconnect_grant,
        requested_quality,
        mut monitors,
        authorization_revision,
    } = host_handshake_and_auth(&identity, &invites, &pair, config.capture_source, &event_tx)
        .await?;

    // 3. Host Consent (skip on seamless reconnect, unattended password, or auto_accept)
    let reconnect_scope = reconnect_grant
        .as_ref()
        .map(|grant| grant.restricted_display);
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

    let mut restricted_display = reconnect_scope.unwrap_or(
        (decision.monitor_index != ALL_MONITORS_INDEX).then_some(decision.monitor_index),
    );
    if let Some(index) = restricted_display {
        if !monitors.iter().any(|monitor| monitor.index == index) {
            let reason = "获准共享的屏幕已不可用";
            let _ = sender
                .send_control(&SessionMsg::AuthRejected {
                    reason: reason.into(),
                })
                .await;
            let _ = event_tx.send(HostEvent::Ended(reason.into())).await;
            return Ok(());
        }
    }
    let mut active_monitor = normalize_monitor_index(
        restricted_display.unwrap_or(decision.monitor_index),
        &monitors,
    );
    let mut allow_control = decision.allow_control;
    let audio_available = !matches!(config.audio_source, AudioSource::Disabled);
    let mut allow_audio = decision.allow_audio && audio_available;
    let mut audio_requested = None;
    let audio_streaming = Arc::new(AtomicBool::new(false));

    let mut input_injector = InputGuard(if config.inject_os_input {
        let mut inj = InputInjector::new()?;
        let active_rect = resolve_monitor_rect(config.capture_source, &monitors, active_monitor);
        inj.set_monitor(&active_rect);
        inj.set_enabled(allow_control);
        Some(inj)
    } else {
        None
    });

    let (workers, mut frame_rx, mut audio_rx, encoder_hardware, encoder_name) =
        HostMediaWorkers::start(
            config.capture_source,
            active_monitor,
            requested_quality,
            config.audio_source,
            Arc::clone(&audio_streaming),
        )
        .await?;

    let reconnect_token = {
        let mut inv = invites.lock().await;
        (authorization_revision == inv.authorization_revision()).then(|| {
            inv.issue_reconnect_token(
                pair.from_device_id,
                ReconnectGrant {
                    allow_control,
                    allow_audio,
                    monitor_index: active_monitor,
                    restricted_display,
                },
            )
        })
    };
    let Some(reconnect_token) = reconnect_token else {
        let reason = "本机授权已变更，请重新发起连接";
        let _ = sender
            .send_control(&SessionMsg::AuthRejected {
                reason: reason.into(),
            })
            .await;
        drop(input_injector);
        workers.shutdown().await;
        let _ = event_tx.send(HostEvent::Ended(reason.into())).await;
        return Ok(());
    };

    if let Err(e) = sender
        .send_control(&SessionMsg::SessionStarted {
            allow_control,
            allow_audio,
            monitor_index: active_monitor,
            monitors: visible_monitors(&monitors, restricted_display),
            quality: requested_quality,
            host_os: OsKind::current(),
            encoder_hardware,
            encoder_name: encoder_name.clone(),
            reconnect_token,
        })
        .await
    {
        invites
            .lock()
            .await
            .clear_reconnect_token_if(&reconnect_token);
        drop(input_injector);
        workers.shutdown().await;
        return Err(e);
    }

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
        allow_audio,
        encoder_hardware,
        encoder_name,
        active_monitor,
        monitors: monitors.clone(),
    };
    let _ = event_tx
        .send(HostEvent::SharingStarted(stats.clone()))
        .await;

    let file_rx_mgr = AsyncIncomingTransfers::default();
    let mut observes_file_permission = config.live_file_permission.is_some();
    let mut file_permission = config
        .live_file_permission
        .unwrap_or_else(|| watch::channel(config.allow_file_transfer).1);
    let mut clipboard = ClipboardSync::new();

    let mut frames_in_window = 0u32;
    let mut bytes_in_window = 0u64;
    let mut stats_tick = tokio::time::interval(Duration::from_secs(1));
    let mut clip_tick = tokio::time::interval(Duration::from_millis(600));
    let mut token_refresh_tick = tokio::time::interval(Duration::from_secs(15));
    stats_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    clip_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    token_refresh_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut explicit_end = false;
    let mut end_reason = "会话已结束".to_string();
    let idle = tokio::time::sleep(HOST_IDLE_TIMEOUT);
    tokio::pin!(idle);

    loop {
        let mut grant_changed = false;
        let mut permission_update = None;
        tokio::select! {
            _ = &mut idle => {
                end_reason = "长时间未收到远端响应".into();
                break;
            }
            _ = token_refresh_tick.tick() => {
                invites.lock().await.refresh_reconnect_token(&reconnect_token);
            }
            frame_item = frame_rx.recv() => {
                let Some((video_msg, w, h, _is_key)) = frame_item else {
                    end_reason = "屏幕采集线程已退出".into();
                    break;
                };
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
                if audio_streaming.load(Ordering::Relaxed) {
                    let _ = sender.send_video(&audio_msg, 2).await;
                }
            }
            _ = clip_tick.tick() => {
                if config.auto_clipboard && allow_control && config.inject_os_input {
                    clipboard.sync_local_if_changed(&sender).await;
                }
            }
            _ = stats_tick.tick() => {
                stats.fps = frames_in_window as f32;
                stats.bitrate_mbps = (bytes_in_window as f32 * 8.0) / 1_000_000.0;
                stats.allow_control = allow_control;
                stats.allow_audio = allow_audio;
                stats.active_monitor = active_monitor;
                stats.monitors = monitors.clone();
                frames_in_window = 0;
                bytes_in_window = 0;
                let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
            }
            changed = file_permission.changed(), if observes_file_permission => {
                observes_file_permission = changed.is_ok();
                if observes_file_permission {
                    file_rx_mgr.cancel_all().await;
                }
            }
            cmd = ctrl_rx.recv() => {
                match cmd {
                    Some(HostControlCmd::SetAllowControl(en)) => {
                        grant_changed = allow_control != en;
                        allow_control = en;
                        input_injector.set_enabled(en);
                        if !en {
                            file_rx_mgr.cancel_all().await;
                        }
                    }
                    Some(HostControlCmd::SetAllowAudio(en)) => {
                        let next = en && audio_available;
                        grant_changed = allow_audio != next;
                        allow_audio = next;
                        audio_streaming.store(allow_audio && audio_requested == Some(true), Ordering::Relaxed);
                        if !allow_audio {
                            while audio_rx.try_recv().is_ok() {}
                        }
                        permission_update = Some(SessionMsg::SetAudioEnabled(allow_audio));
                        stats.allow_audio = allow_audio;
                        let _ = event_tx.try_send(HostEvent::StatsUpdated(stats.clone()));
                    }
                    Some(HostControlCmd::SwitchMonitor(idx)) => {
                        let new_scope = (idx != ALL_MONITORS_INDEX).then_some(idx);
                        permission_update = apply_monitor_switch(
                            config.capture_source,
                            idx,
                            new_scope,
                            &mut monitors,
                            &mut active_monitor,
                            &mut input_injector,
                            &workers.cap_cmd_tx,
                            &mut stats,
                            &event_tx,
                        );
                        if permission_update.is_some() {
                            restricted_display = new_scope;
                            grant_changed = true;
                        }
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
                if incoming.is_ok() {
                    idle.as_mut().reset(tokio::time::Instant::now() + HOST_IDLE_TIMEOUT);
                }
                match incoming {
                    Ok(SessionMsg::Input(ev)) => {
                        if allow_control {
                            input_injector.apply(&ev);
                            let _ = event_tx.try_send(HostEvent::InputReceived(ev));
                        }
                    }
                    Ok(SessionMsg::SetAudioEnabled(en)) => {
                        audio_requested = Some(en);
                        audio_streaming.store(allow_audio && en, Ordering::Relaxed);
                        if !en {
                            while audio_rx.try_recv().is_ok() {}
                        }
                    }
                    Ok(SessionMsg::RequestKeyframe) => {
                        let _ = workers.cap_cmd_tx.send(CaptureThreadCmd::ForceKeyframe);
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
                            let _ = workers.cap_cmd_tx.send(CaptureThreadCmd::SetQuality {
                                tier: new_tier,
                                bitrate: abr.current_bitrate(),
                            });
                        } else if let Some(new_br) = act.new_bitrate {
                            debug!(new_br, loss = fb.loss_permille, rtt = fb.rtt_ms, "ABR adjusting encoder bitrate");
                            let _ = workers.cap_cmd_tx.send(CaptureThreadCmd::SetBitrate(new_br));
                        }
                    }
                    Ok(SessionMsg::SetQuality(q)) => {
                        let q = local_video_quality(q);
                        let (eff_tier, new_br) = abr.set_preset(q);
                        let _ = workers.cap_cmd_tx.send(CaptureThreadCmd::SetQuality {
                            tier: eff_tier,
                            bitrate: new_br,
                        });
                        let _ = sender.send_control(&SessionMsg::QualityApplied { quality: q, ok: true }).await;
                    }
                    Ok(SessionMsg::SwitchMonitor(idx)) if restricted_display.is_none() => {
                        permission_update = apply_monitor_switch(
                            config.capture_source,
                            idx,
                            None,
                            &mut monitors,
                            &mut active_monitor,
                            &mut input_injector,
                            &workers.cap_cmd_tx,
                            &mut stats,
                            &event_tx,
                        );
                        grant_changed = permission_update.is_some();
                    }
                    Ok(SessionMsg::RefreshMonitors) if restricted_display.is_none() => {
                        permission_update = apply_monitor_switch(
                            config.capture_source,
                            active_monitor,
                            None,
                            &mut monitors,
                            &mut active_monitor,
                            &mut input_injector,
                            &workers.cap_cmd_tx,
                            &mut stats,
                            &event_tx,
                        );
                        grant_changed = permission_update.is_some();
                    }
                    Ok(SessionMsg::ClipboardText(text)) => {
                        if allow_control && config.inject_os_input {
                            clipboard.apply_remote(text).await;
                        }
                    }
                    Ok(SessionMsg::FileOffer { transfer_id, file_name, total_size, sha256 }) => {
                        if file_permission.has_changed().unwrap_or(false) {
                            file_permission.borrow_and_update();
                            file_rx_mgr.cancel_all().await;
                        }
                        let denied = file_transfer_denial(*file_permission.borrow(), allow_control);
                        if let Some(reason) = denied {
                            let _ = sender.send_control(&SessionMsg::FileAccept {
                                transfer_id,
                                accepted: false,
                                reason: reason.into(),
                            }).await;
                        } else {
                            let receive_dir = config.file_receive_dir.borrow().clone();
                            match file_rx_mgr.on_offer(receive_dir, transfer_id, file_name, total_size, sha256).await {
                                Ok(()) => {
                                    let _ = sender.send_control(&SessionMsg::FileAccept {
                                        transfer_id,
                                        accepted: true,
                                        reason: String::new(),
                                    }).await;
                                }
                                Err(reason) => {
                                    debug!(%reason, "cannot accept incoming file");
                                    let _ = sender.send_control(&SessionMsg::FileAccept {
                                        transfer_id,
                                        accepted: false,
                                        reason: "被控端无法接收文件".into(),
                                    }).await;
                                }
                            }
                        }
                    }
                    Ok(SessionMsg::FileChunk { transfer_id, offset, data }) => {
                        if file_permission.has_changed().unwrap_or(false) {
                            file_permission.borrow_and_update();
                            file_rx_mgr.cancel_all().await;
                        }
                        let denied = file_transfer_denial(*file_permission.borrow(), allow_control);
                        if let Some(reason) = denied {
                            file_rx_mgr.on_cancel(transfer_id).await;
                            let _ = sender.send_control(&SessionMsg::FileComplete {
                                transfer_id, ok: false, saved_path: String::new(), message: reason.into(),
                            }).await;
                            continue;
                        }
                        match file_rx_mgr.on_chunk(transfer_id, offset, data).await {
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
                                    saved_path: String::new(),
                                    message: if ok { "远端已保存文件" } else { "被控端无法保存或校验文件" }.into(),
                                }).await;
                                if ok {
                                    let _ = event_tx.try_send(HostEvent::FileReceived {
                                        path: saved_path,
                                        message,
                                    });
                                }
                            }
                            Err(err_msg) => {
                                debug!(%err_msg, "cannot receive file chunk");
                                file_rx_mgr.on_cancel(transfer_id).await;
                                let _ = sender.send_control(&SessionMsg::FileComplete {
                                    transfer_id,
                                    ok: false,
                                    saved_path: String::new(),
                                    message: "被控端无法接收文件".into(),
                                }).await;
                            }
                        }
                    }
                    Ok(SessionMsg::FileCancel { transfer_id }) => {
                        file_rx_mgr.on_cancel(transfer_id).await;
                    }
                    Ok(SessionMsg::Ping(ts)) => {
                        if audio_requested.is_none() {
                            audio_requested = Some(true);
                            audio_streaming.store(allow_audio, Ordering::Relaxed);
                        }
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
        if grant_changed {
            invites.lock().await.extend_reconnect_window_if(
                &reconnect_token,
                ReconnectGrant {
                    allow_control,
                    allow_audio,
                    monitor_index: active_monitor,
                    restricted_display,
                },
            );
        }
        if let Some(message) = permission_update {
            let _ = sender.send_control(&message).await;
        }
    }

    drop(input_injector);
    if explicit_end {
        invites
            .lock()
            .await
            .clear_reconnect_token_if(&reconnect_token);
    } else {
        invites.lock().await.extend_reconnect_window_if(
            &reconnect_token,
            ReconnectGrant {
                allow_control,
                allow_audio,
                monitor_index: active_monitor,
                restricted_display,
            },
        );
    }
    drop(frame_rx);
    drop(audio_rx);
    workers.shutdown().await;
    info!(reason = %end_reason, "host session ended");
    let _ = event_tx.send(HostEvent::Ended(end_reason)).await;
    Ok(())
}
