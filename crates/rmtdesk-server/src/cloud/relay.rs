use std::sync::Arc;

use rmtdesk_proto::signaling::{ServerToClient, SignalingErrorCode};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;
use tracing::debug;

use super::registry::RelayRendezvous;
use super::{
    close_tls, pair_error, relay_streams, wait_shutdown, write_signal_msg, CloudState, CloudStream,
    ConnectionLimit,
};

pub(super) struct RelaySocket {
    pub(super) stream: CloudStream,
    pub(super) limit: ConnectionLimit,
}

pub(super) async fn serve_relay(
    state: Arc<CloudState>,
    mut socket: RelaySocket,
    session_id: u64,
    ticket: [u8; 32],
    mut stop: watch::Receiver<bool>,
) {
    let rendezvous = state
        .registry
        .lock()
        .await
        .redeem_ticket(session_id, &ticket);
    match rendezvous {
        Some(RelayRendezvous::Join(waiting, lease)) => {
            socket.limit.verified();
            if let Err((mut abandoned, lease)) = waiting.send((socket, lease)) {
                close_tls(&mut abandoned.stream).await;
                state.registry.lock().await.end_relay(session_id, &lease);
            }
        }
        Some(RelayRendezvous::Wait(peer, expires)) => {
            socket.limit.verified();
            let mut early_data = [0u8; 1];
            let other = tokio::select! {
                biased;
                _ = wait_shutdown(&mut stop) => None,
                result = peer => result.ok(),
                _ = tokio::time::sleep_until(expires) => None,
                _ = socket.stream.read(&mut early_data) => None,
            };
            if let Some((mut other, mut lease)) = other {
                forward_relay(
                    &mut socket.stream,
                    &mut other.stream,
                    session_id,
                    stop,
                    &mut lease.revoked,
                )
                .await;
                state.registry.lock().await.end_relay(session_id, &lease);
            } else {
                state.registry.lock().await.remove_abandoned(session_id);
                close_tls(&mut socket.stream).await;
            }
        }
        None => {
            let _ = write_signal_msg(
                &mut socket.stream,
                &pair_error(
                    session_id,
                    SignalingErrorCode::Unauthorized,
                    "云端中继授权无效或已过期",
                ),
            )
            .await;
            close_tls(&mut socket.stream).await;
        }
    }
}

async fn forward_relay(
    first: &mut CloudStream,
    second: &mut CloudStream,
    session_id: u64,
    mut stop: watch::Receiver<bool>,
    revoked: &mut watch::Receiver<bool>,
) {
    let transfer_stop = stop.clone();
    tokio::select! {
        biased;
        _ = wait_shutdown(&mut stop) => {}
        _ = wait_shutdown(revoked) => {
            debug!(session_id, "cloud relay authorization revoked");
        }
        _ = async {
            let ready = ServerToClient::RelayReady { session_id };
            let written = tokio::try_join!(
                write_signal_msg(first, &ready),
                write_signal_msg(second, &ready)
            );
            if written.is_ok() {
                debug!(session_id, "starting authorized cloud TCP relay");
                relay_streams(first, second, transfer_stop).await;
            }
        } => {}
    }
    tokio::join!(close_tls(first), close_tls(second));
}
