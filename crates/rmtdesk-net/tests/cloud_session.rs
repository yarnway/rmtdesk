use std::{fs, path::Path, sync::Arc, time::Duration};

use rcgen::{generate_simple_self_signed, CertifiedKey};
use rmtdesk_net::session_mgr::{
    run_host_session, start_viewer_session, AudioSource, CaptureSource, HostEvent,
    HostSessionConfig, ViewerCmd, ViewerHandle, ViewerPhase, ViewerStats,
};
use rmtdesk_net::signaling_client::{SignalingClient, SignalingStatus};
use rmtdesk_net::NetError;
use rmtdesk_proto::identity::DeviceIdentity;
use rmtdesk_proto::invite::InviteManager;
use rmtdesk_proto::session::{InputEvent, QualityPreset};
use rmtdesk_proto::signaling::{ActiveTransportKind, TransportPreference};
use rmtdesk_server::cloud::{start_cloud_server, CloudConfig};
use serde_json::json;
use tokio::sync::{mpsc, watch, Mutex};

fn config_for(dir: &Path, viewer: &DeviceIdentity, host: &DeviceIdentity) -> CloudConfig {
    let certificate = dir.join("cert.pem");
    let private_key = dir.join("key.pem");
    let allowlist = dir.join("devices.json");
    let CertifiedKey { cert, key_pair } =
        generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    fs::write(&certificate, cert.pem()).unwrap();
    fs::write(&private_key, key_pair.serialize_pem()).unwrap();
    fs::write(&allowlist, json!([
        {"public_key": viewer.public_key_hex(), "group": "qa", "can_connect": true, "can_share": false},
        {"public_key": host.public_key_hex(), "group": "qa", "can_connect": false, "can_share": true},
    ]).to_string()).unwrap();
    CloudConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        certificate,
        private_key,
        allowlist,
    }
}

async fn wait_online(client: &SignalingClient) {
    client
        .subscribe_status()
        .wait_for(|status| matches!(status, SignalingStatus::Online { cloud: true, .. }))
        .await
        .unwrap();
}

async fn streaming(
    viewer: &mut ViewerHandle,
    predicate: impl Fn(&ViewerStats) -> bool,
) -> ViewerStats {
    loop {
        let phase = viewer.phase_rx.borrow_and_update().clone();
        match phase {
            ViewerPhase::Streaming(stats) if predicate(&stats) => return stats,
            ViewerPhase::Ended(reason) => panic!("viewer exited: {reason}"),
            ViewerPhase::PeerOffline => panic!("registered peer unexpectedly offline"),
            _ => {}
        }
        viewer.phase_rx.changed().await.unwrap();
    }
}

async fn local_input(
    events: &mut mpsc::Receiver<HostEvent>,
    expected: impl Fn(&InputEvent) -> bool,
) {
    while let Some(event) = events.recv().await {
        if matches!(event, HostEvent::InputReceived(input) if expected(&input)) {
            return;
        }
    }
    panic!("host did not receive the input event");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cloud_desktop_rejects_wrong_pin_then_recovers_video_and_input_after_restart() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info,rmtdesk_net::signaling_client=debug")
        .with_test_writer()
        .try_init();
    tokio::time::timeout(Duration::from_secs(40), async {
        let dir = tempfile::tempdir().unwrap();
        let viewer_id = Arc::new(DeviceIdentity::generate());
        let host_id = Arc::new(DeviceIdentity::generate());
        let mut config = config_for(dir.path(), &viewer_id, &host_id);
        // This integration test is the only test in its process and owns its TLS trust fixture.
        std::env::set_var("RMTDESK_CLOUD_CA_FILE", &config.certificate);
        let mut service = start_cloud_server(config.clone()).await.unwrap();
        config.bind = service.tcp_addr;
        let address = format!("tls://localhost:{}", config.bind.port());
        let (viewer, _) = SignalingClient::connect_with_identity(
            address.clone(),
            None,
            viewer_id.clone(),
            Default::default(),
        );
        let (host, mut incoming) = SignalingClient::connect_with_identity(
            address,
            None,
            host_id.clone(),
            Default::default(),
        );
        let viewer = Arc::new(viewer);
        wait_online(&viewer).await;
        wait_online(&host).await;
        tracing::info!("both cloud devices registered");
        assert!(matches!(
            host.request_pair(
                viewer_id.device_id(),
                Vec::new(),
                TransportPreference::TcpRelayOnly
            )
            .await,
            Err(NetError::CloudPairForbidden(_))
        ));

        let mut auth = InviteManager::new();
        let code = auth.generate().code.clone();
        let incorrect = if code == "00000000" {
            "00000001"
        } else {
            "00000000"
        };
        let invites = Arc::new(Mutex::new(auth));
        let (events_tx, mut events) = mpsc::channel(64);
        let (_folder_tx, receive) = watch::channel(dir.path().to_owned());
        let host_device = Arc::clone(&host_id);
        let dispatcher = tokio::spawn(async move {
            let mut sessions = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    pair = incoming.recv() => {
                        let Some(pair) = pair else { break };
                        let identity = Arc::clone(&host_device);
                        let invites = Arc::clone(&invites);
                        let events = events_tx.clone();
                        let receive = receive.clone();
                        sessions.spawn(async move {
                            let (_commands, control) = mpsc::channel(8);
                            let _ = run_host_session(identity, invites, pair, HostSessionConfig {
                                capture_source: CaptureSource::SyntheticDual,
                                audio_source: AudioSource::Disabled,
                                file_receive_dir: receive,
                                auto_clipboard: false,
                                allow_file_transfer: false,
                                live_file_permission: None,
                                auto_accept: true,
                                auto_accept_allow_control: true,
                                auto_accept_allow_audio: false,
                                inject_os_input: false,
                            }, events, control).await;
                        });
                    }
                    Some(result) = sessions.join_next() => result.unwrap(),
                }
            }
        });

        let mut rejected = start_viewer_session(
            Arc::clone(&viewer),
            host_id.device_id(),
            incorrect.into(),
            QualityPreset::Balanced,
            TransportPreference::AutoDirectFirst,
            false,
        );
        let outcome = rejected
            .phase_rx
            .wait_for(|phase| matches!(phase, ViewerPhase::Ended(_)))
            .await
            .unwrap()
            .clone();
        assert!(matches!(outcome, ViewerPhase::Ended(reason) if reason.contains("验证码")));
        tracing::info!("wrong verification code was rejected");
        tokio::time::sleep(Duration::from_millis(230)).await;

        let mut session = start_viewer_session(
            viewer,
            host_id.device_id(),
            code,
            QualityPreset::Balanced,
            TransportPreference::AutoDirectFirst,
            false,
        );
        let stats = streaming(&mut session, |_| true).await;
        assert_eq!(stats.transport, ActiveTransportKind::TcpRelay);
        assert!(stats.allow_control);
        session.frame_rx.wait_for(Option::is_some).await.unwrap();
        tracing::info!("first relayed frame decoded");
        session
            .cmd_tx
            .send(ViewerCmd::SendInput(InputEvent::MouseMove {
                nx: 0.5,
                ny: 0.5,
            }))
            .await
            .unwrap();
        local_input(&mut events, |event| {
            matches!(event, InputEvent::MouseMove { nx: 0.5, ny: 0.5 })
        })
        .await;
        session
            .cmd_tx
            .send(ViewerCmd::SwitchMonitor(1))
            .await
            .unwrap();
        streaming(&mut session, |stats| stats.active_monitor == 1).await;
        tracing::info!("monitor switch confirmed");

        service.shutdown();
        service.wait().await.unwrap();
        let mut restarted = start_cloud_server(config).await.unwrap();
        let resumed = streaming(&mut session, |stats| stats.reconnect_count > 0).await;
        tracing::info!("session reconnected after restart");
        assert_eq!(resumed.active_monitor, 1);
        session.frame_rx.wait_for(Option::is_some).await.unwrap();
        session
            .cmd_tx
            .send(ViewerCmd::SendInput(InputEvent::Key {
                vk: 0x41,
                extended: false,
                pressed: true,
            }))
            .await
            .unwrap();
        local_input(&mut events, |event| {
            matches!(
                event,
                InputEvent::Key {
                    vk: 0x41,
                    pressed: true,
                    ..
                }
            )
        })
        .await;
        session
            .cmd_tx
            .send(ViewerCmd::SendInput(InputEvent::ReleaseAll))
            .await
            .unwrap();
        local_input(&mut events, |event| matches!(event, InputEvent::ReleaseAll)).await;
        session.disconnect();
        session
            .phase_rx
            .wait_for(|phase| matches!(phase, ViewerPhase::Ended(_)))
            .await
            .unwrap();
        loop {
            let event = events.recv().await.expect("host events closed before disconnect");
            if matches!(event, HostEvent::Ended(reason) if reason == "控制端已结束会话") {
                break;
            }
        }
        dispatcher.abort();
        restarted.shutdown();
        restarted.wait().await.unwrap();
    })
    .await
    .expect("cloud desktop acceptance timed out");
}
