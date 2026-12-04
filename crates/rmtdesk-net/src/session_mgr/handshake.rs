use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, Mutex};
use tracing::info;
use zeroize::{Zeroize, Zeroizing};

use rmtdesk_ffi::platform::computer_name;
use rmtdesk_proto::crypto::{build_handshake_transcript, EphemeralKeyPair, SessionCipher};
use rmtdesk_proto::identity::{verify_device_signature, DeviceId, DeviceIdentity};
use rmtdesk_proto::invite::{AuthGrantKind, InviteError, InviteManager, ReconnectGrant};
use rmtdesk_proto::session::{HandshakeMsg, MonitorInfo, QualityPreset, SessionMsg};
use rmtdesk_proto::signaling::{ActiveTransportKind, OsKind, TransportPreference};

use crate::signaling_client::{prepare_session_udp, IncomingPairInfo, SignalingClient};
use crate::transport::{
    establish_cloud_peer_link, establish_peer_link, EncryptedTransport, PeerLinkParams,
};
use crate::NetError;

use super::display::enumerate_source_monitors;
use super::host::HostEvent;
use super::local_video_quality;
use super::viewer::{
    cancellable, notify_peer_disconnected, AttemptOutcome, ViewerAttemptParams, ViewerCmd,
    ViewerCommands, ViewerConnectStage, ViewerPhase,
};

pub(super) struct HostAuthSuccess {
    pub transport_kind: ActiveTransportKind,
    pub sender: crate::transport::TransportSender,
    pub receiver: crate::transport::TransportReceiver,
    pub grant_kind: AuthGrantKind,
    pub reconnect_grant: Option<ReconnectGrant>,
    pub requested_quality: QualityPreset,
    pub monitors: Vec<MonitorInfo>,
    pub authorization_revision: u64,
}

pub(super) async fn host_handshake_and_auth(
    identity: &Arc<DeviceIdentity>,
    invites: &Arc<Mutex<InviteManager>>,
    pair: &IncomingPairInfo,
    capture_source: super::display::CaptureSource,
    event_tx: &mpsc::Sender<HostEvent>,
) -> Result<HostAuthSuccess, NetError> {
    let mut raw_link = if let Some(relay) = &pair.cloud_relay {
        establish_cloud_peer_link(pair.session_id, relay).await?
    } else {
        let (udp_sock, _, _) = prepare_session_udp(pair.server_udp, pair.transport_pref).await?;
        establish_peer_link(PeerLinkParams {
            session_id: pair.session_id,
            is_host: true,
            pref: pair.transport_pref,
            local_udp_socket: udp_sock,
            peer_endpoints: &pair.peer_endpoints,
            server_tcp: pair.server_tcp,
            tunnel: pair.tunnel.as_ref(),
            server_udp: pair.server_udp,
        })
        .await?
    };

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
    let shared = Zeroizing::new(host_eph.diffie_hellman(&viewer_ephemeral_pk)?);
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

    let cipher = SessionCipher::derive(&shared, &viewer_nonce, &host_eph.nonce, true);
    drop(shared);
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
        } => (
            Zeroizing::new(code),
            local_video_quality(quality),
            reconnect_token,
        ),
        _ => {
            let _ = sender
                .send_control(&SessionMsg::AuthRejected {
                    reason: "鉴权协议错误".into(),
                })
                .await;
            return Err(NetError::Rejected("鉴权协议错误".into()));
        }
    };

    // Keep the invites lock strictly synchronous and drop it before any network/channel .await!
    let authorization_revision;
    let auth_result: Result<(AuthGrantKind, Option<ReconnectGrant>), (String, bool)> = {
        let mut inv = invites.lock().await;
        authorization_revision = inv.authorization_revision();
        if let Some(ref tok) = reconnect_token_in {
            if let Some(rg) = inv.verify_reconnect_token(pair.from_device_id, tok) {
                info!("seamless reconnect token verified, resuming session immediately");
                Ok((AuthGrantKind::ReconnectToken, Some(rg)))
            } else {
                Err(("重连会话已过期，请重新输入验证码连接".to_string(), false))
            }
        } else {
            let verified_cloud_peer = pair.cloud_relay.as_ref().map(|_| pair.from_device_id);
            match inv.verify_and_consume_from(&submitted_code, verified_cloud_peer) {
                Ok(kind) => Ok((kind, None)),
                Err(e) => Err((e.to_string(), e != InviteError::RateLimited)),
            }
        }
    };
    drop(submitted_code);

    let (grant_kind, reconnect_grant) = match auth_result {
        Ok(ok) => ok,
        Err((reason, notify_host)) => {
            let _ = sender
                .send_control(&SessionMsg::AuthRejected {
                    reason: reason.clone(),
                })
                .await;
            if notify_host {
                let _ = event_tx
                    .send(HostEvent::Ended(format!("已拒绝连接：{reason}")))
                    .await;
            }
            return Err(NetError::Rejected(reason));
        }
    };

    let monitors = enumerate_source_monitors(capture_source);

    if grant_kind != AuthGrantKind::ReconnectToken {
        sender
            .send_control(&SessionMsg::AuthWaiting {
                monitors: Vec::new(),
                host_name: computer_name(),
                host_os: OsKind::current(),
            })
            .await?;
    }

    Ok(HostAuthSuccess {
        transport_kind,
        sender,
        receiver,
        grant_kind,
        reconnect_grant,
        requested_quality,
        monitors,
        authorization_revision,
    })
}

pub(super) struct ViewerSessionStart {
    pub transport_kind: ActiveTransportKind,
    pub sender: crate::transport::TransportSender,
    pub receiver: crate::transport::TransportReceiver,
    pub host_name: String,
    pub host_os: OsKind,
    pub monitors: Vec<MonitorInfo>,
    pub allow_control: bool,
    pub allow_audio: bool,
    pub active_monitor: u32,
    pub quality: QualityPreset,
    pub encoder_hardware: bool,
    pub encoder_name: String,
    pub active_reconnect_token: [u8; 32],
}

fn drop_or_fatal(
    reconnect_token_in: Option<[u8; 32]>,
    reason: String,
    quality: QualityPreset,
    host_name: String,
) -> AttemptOutcome {
    if let Some(tok) = reconnect_token_in {
        AttemptOutcome::UnexpectedDrop {
            reason,
            reconnect_token: tok,
            quality,
            host_name,
        }
    } else {
        AttemptOutcome::FatalError(reason)
    }
}

pub(super) async fn viewer_handshake_and_auth(
    signaling: &Arc<SignalingClient>,
    target_id: DeviceId,
    params: &mut ViewerAttemptParams,
    phase_tx: &tokio::sync::watch::Sender<ViewerPhase>,
    cmd_rx: &mut ViewerCommands,
) -> Result<ViewerSessionStart, AttemptOutcome> {
    let reconnect_token_in = params.reconnect_token_in;
    let mut quality = params.quality;
    let mut host_name = params.host_name.clone();

    let (server_udp, initial_tunnel, cloud) = match signaling.status() {
        crate::signaling_client::SignalingStatus::Online {
            tunnel,
            server_udp,
            cloud,
            ..
        } => (server_udp, tunnel, cloud),
        _ => {
            return Err(drop_or_fatal(
                reconnect_token_in,
                if reconnect_token_in.is_some() {
                    "信令尚未恢复".into()
                } else {
                    "尚未连接信令服务器，请检查网络与服务器配置".into()
                },
                quality,
                host_name,
            ));
        }
    };

    let transport_pref = if cloud || initial_tunnel.is_some() {
        TransportPreference::TcpRelayOnly
    } else {
        params.transport_pref
    };
    let (udp_sock, local_eps) = if cloud {
        (None, Vec::new())
    } else {
        match cancellable(prepare_session_udp(server_udp, transport_pref), cmd_rx).await {
            Some(Ok((socket, endpoints, _))) => (Some(socket), endpoints),
            Some(Err(e)) => {
                return Err(drop_or_fatal(
                    reconnect_token_in,
                    e.to_string(),
                    quality,
                    host_name,
                ))
            }
            None => return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into())),
        }
    };

    if reconnect_token_in.is_none() {
        let _ = phase_tx.send(ViewerPhase::Connecting(ViewerConnectStage::Locating));
    }
    let grant = match cancellable(
        signaling.request_pair(target_id, local_eps, transport_pref),
        cmd_rx,
    )
    .await
    {
        Some(Ok(g)) => g,
        None => return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into())),
        Some(Err(NetError::CloudPairForbidden(reason))) => {
            return Err(AttemptOutcome::FatalError(reason));
        }
        Some(Err(NetError::PeerOffline)) if reconnect_token_in.is_none() => {
            return Err(AttemptOutcome::PeerOffline);
        }
        Some(Err(e)) => {
            return Err(drop_or_fatal(
                reconnect_token_in,
                e.to_string(),
                quality,
                host_name,
            ))
        }
    };

    if reconnect_token_in.is_none() {
        let _ = phase_tx.send(ViewerPhase::Connecting(ViewerConnectStage::Securing));
    }
    let mut raw_link = match cancellable(
        async {
            if let Some(relay) = &grant.cloud_relay {
                return establish_cloud_peer_link(grant.session_id, relay).await;
            }
            let socket = udp_sock.ok_or_else(|| NetError::Signaling("云中继授权缺失".into()))?;
            establish_peer_link(PeerLinkParams {
                session_id: grant.session_id,
                is_host: false,
                pref: grant.transport_pref,
                local_udp_socket: socket,
                peer_endpoints: &grant.peer_endpoints,
                server_tcp: grant.server_tcp,
                tunnel: grant.tunnel.as_ref(),
                server_udp: grant.server_udp,
            })
            .await
        },
        cmd_rx,
    )
    .await
    {
        Some(Ok(l)) => l,
        None => return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into())),
        Some(Err(e)) => {
            return Err(drop_or_fatal(
                reconnect_token_in,
                e.to_string(),
                quality,
                host_name,
            ))
        }
    };

    // 1. E2E Handshake
    let viewer_eph = EphemeralKeyPair::generate();
    let hello = HandshakeMsg::ClientHello {
        target_device_id: target_id,
        viewer_ephemeral_pk: viewer_eph.public,
        viewer_nonce: viewer_eph.nonce,
    };
    match cancellable(raw_link.send_handshake(&hello), cmd_rx).await {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            return Err(drop_or_fatal(
                reconnect_token_in,
                e.to_string(),
                quality,
                host_name,
            ))
        }
        None => return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into())),
    }

    let server_hello = match cancellable(raw_link.recv_handshake(), cmd_rx).await {
        Some(Ok(h)) => h,
        None => return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into())),
        Some(Err(e)) => {
            return Err(drop_or_fatal(
                reconnect_token_in,
                e.to_string(),
                quality,
                host_name,
            ))
        }
    };
    let (host_pk, host_eph_pk, host_nonce, sig_vec) = match server_hello {
        HandshakeMsg::ServerHello {
            host_ed25519_pk,
            host_ephemeral_pk,
            host_nonce,
            signature,
        } => (host_ed25519_pk, host_ephemeral_pk, host_nonce, signature),
        _ => return Err(AttemptOutcome::FatalError("对端握手响应无效".into())),
    };

    let Ok(sig): Result<[u8; 64], _> = sig_vec.try_into() else {
        return Err(AttemptOutcome::FatalError("设备身份签名格式错误".into()));
    };
    let transcript = build_handshake_transcript(
        &target_id,
        &viewer_eph.public,
        &host_eph_pk,
        &viewer_eph.nonce,
        &host_nonce,
    );
    if verify_device_signature(&target_id, &host_pk, &transcript, &sig).is_err() {
        return Err(AttemptOutcome::FatalError(
            "对方设备身份校验失败，可能存在中间人风险".into(),
        ));
    }

    let Ok(shared) = viewer_eph.diffie_hellman(&host_eph_pk).map(Zeroizing::new) else {
        return Err(AttemptOutcome::FatalError(
            "密钥协商失败（无效的远端公钥）".into(),
        ));
    };
    let cipher = SessionCipher::derive(&shared, &viewer_eph.nonce, &host_nonce, false);
    drop(shared);
    let EncryptedTransport {
        kind: transport_kind,
        sender,
        mut receiver,
    } = raw_link.upgrade_encrypted(cipher);

    if reconnect_token_in.is_none() {
        let _ = phase_tx.send(ViewerPhase::Connecting(ViewerConnectStage::Verifying));
    }
    // 2. Submit encrypted auth (verification code OR seamless reconnect token)
    let mut auth = SessionMsg::AuthSubmit {
        code: std::mem::take(&mut *params.code),
        quality,
        viewer_os: OsKind::current(),
        reconnect_token: reconnect_token_in,
    };
    let sent = cancellable(sender.send_control(&auth), cmd_rx).await;
    if let SessionMsg::AuthSubmit {
        code,
        reconnect_token,
        ..
    } = &mut auth
    {
        code.zeroize();
        reconnect_token.zeroize();
    }
    match sent {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            return Err(drop_or_fatal(
                reconnect_token_in,
                e.to_string(),
                quality,
                host_name,
            ))
        }
        None => {
            notify_peer_disconnected(&sender, "控制端已取消连接").await;
            return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into()));
        }
    }

    // Extend the deadline only after a successful verification reaches the approval phase.
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(18);
    let mut received_approval_phase = false;

    loop {
        let msg = tokio::select! {
            cmd = cmd_rx.recv() => {
                if matches!(cmd, Some(ViewerCmd::Disconnect) | None) {
                    notify_peer_disconnected(&sender, "控制端已取消连接").await;
                    return Err(AttemptOutcome::UserOrPeerEnded("已取消连接".into()));
                }
                continue;
            }
            res = tokio::time::timeout_at(deadline, receiver.recv()) => {
                match res {
                    Ok(Ok(m)) => m,
                    Ok(Err(e)) => {
                        return Err(drop_or_fatal(reconnect_token_in, e.to_string(), quality, host_name));
                    }
                    Err(_) => {
                        return Err(drop_or_fatal(reconnect_token_in, "等待对方响应超时".into(), quality, host_name));
                    }
                }
            }
        };

        match msg {
            SessionMsg::AuthRejected { reason } => {
                return Err(AttemptOutcome::FatalError(reason));
            }
            SessionMsg::AuthWaiting {
                host_name: name,
                host_os: os,
                ..
            } => {
                host_name = name;
                if reconnect_token_in.is_none() && !received_approval_phase {
                    received_approval_phase = true;
                    deadline = tokio::time::Instant::now() + Duration::from_secs(125);
                    let _ = phase_tx.send(ViewerPhase::WaitingHostConsent {
                        host_name: host_name.clone(),
                        host_os: os,
                    });
                }
            }
            SessionMsg::SessionStarted {
                allow_control,
                allow_audio,
                monitor_index,
                monitors,
                quality: q,
                host_os,
                encoder_hardware,
                encoder_name,
                reconnect_token,
            } => {
                quality = q;
                return Ok(ViewerSessionStart {
                    transport_kind,
                    sender,
                    receiver,
                    host_name,
                    host_os,
                    monitors,
                    allow_control,
                    allow_audio,
                    active_monitor: monitor_index,
                    quality,
                    encoder_hardware,
                    encoder_name,
                    active_reconnect_token: reconnect_token,
                });
            }
            SessionMsg::Bye { reason } => {
                return Err(AttemptOutcome::UserOrPeerEnded(reason));
            }
            _ => {}
        }
    }
}
