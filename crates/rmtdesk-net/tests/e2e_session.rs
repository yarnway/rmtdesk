use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{mpsc, watch, Mutex};
use rmtdesk_net::file_transfer::{compute_file_sha256, TransferStatus};
use rmtdesk_net::session_mgr::{
    run_host_session, start_viewer_session, start_viewer_session_with_audio, AudioSource, CaptureSource, HostControlCmd, HostEvent,
    HostSessionConfig, ViewerAudioOptions, ViewerCmd, ViewerPhase,
};
use rmtdesk_net::signaling_client::{SignalingClient, SignalingStatus};
use rmtdesk_proto::identity::DeviceIdentity;
use rmtdesk_proto::invite::InviteManager;
use rmtdesk_proto::session::{InputEvent, QualityPreset, ShortcutKind};
use rmtdesk_proto::signaling::{ActiveTransportKind, TransportPreference};
use rmtdesk_server::{start_server, ServerConfig};

async fn wait_online(sig: &SignalingClient) {
    let mut rx = sig.subscribe_status();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(*rx.borrow(), SignalingStatus::Online { .. }) {
                return;
            }
            rx.changed().await.unwrap();
        }
    })
    .await
    .expect("signaling client should come online");
}

#[tokio::test]
async fn e2e_direct_p2p_hw_h264_audio_file_transfer_and_seamless_reconnect() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("info")
        .with_test_writer()
        .try_init();

    let mut server = start_server(ServerConfig {
        tcp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        udp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        auth_token: Some("test-secret".into()),
    })
    .await
    .expect("start server");
    let server_addr = server.tcp_addr.to_string();

    let host_id = Arc::new(DeviceIdentity::generate());
    let viewer_id = Arc::new(DeviceIdentity::generate());

    let (host_sig, mut host_incoming) = SignalingClient::connect(
        server_addr.clone(),
        Some("test-secret".into()),
        host_id.device_id(),
    );
    let (viewer_sig, _viewer_incoming) = SignalingClient::connect(
        server_addr.clone(),
        Some("test-secret".into()),
        viewer_id.device_id(),
    );
    let viewer_sig = Arc::new(viewer_sig);

    wait_online(&host_sig).await;
    wait_online(&viewer_sig).await;

    let invites = Arc::new(Mutex::new(InviteManager::new()));
    let valid_code = {
        let mut mgr = invites.lock().await;
        mgr.generate().code.clone()
    };

    let recv_dir = std::env::temp_dir().join(format!(
        "rmtdesk_e2e_recv_{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&recv_dir);
    std::fs::create_dir_all(&recv_dir).unwrap();

    // Spawn Host dispatcher
    let host_id_c = Arc::clone(&host_id);
    let invites_c = Arc::clone(&invites);
    let (receive_folder, recv_dir_c) = watch::channel(recv_dir.clone());
    let (host_ev_tx, mut host_ev_rx) = mpsc::channel::<HostEvent>(128);
    tokio::spawn(async move {
        let mut keep_ctrl_txs = Vec::new();
        while let Some(pair) = host_incoming.recv().await {
            let id = Arc::clone(&host_id_c);
            let inv = Arc::clone(&invites_c);
            let ev_tx = host_ev_tx.clone();
            let rdir = recv_dir_c.clone();
            let (ctrl_tx, ctrl_rx) = mpsc::channel::<HostControlCmd>(16);
            keep_ctrl_txs.push(ctrl_tx);
            tokio::spawn(async move {
                let _ = run_host_session(
                    id,
                    inv,
                    pair,
                    HostSessionConfig {
                        capture_source: CaptureSource::Synthetic {
                            width: 1280,
                            height: 720,
                        },
                        audio_source: AudioSource::SyntheticTone,
                        file_receive_dir: rdir,
                        auto_clipboard: false,
                        allow_file_transfer: true,
                        live_file_permission: None,
                        auto_accept: true,
                        auto_accept_allow_control: true,
                        auto_accept_allow_audio: true,
                        inject_os_input: false,
                    },
                    ev_tx,
                    ctrl_rx,
                )
                .await;
            });
        }
    });

    // 1. Wrong verification code MUST be rejected
    let wrong_code = if valid_code == "00000000" {
        "00000001".to_string()
    } else {
        "00000000".to_string()
    };
    let mut bad_viewer = start_viewer_session(
        Arc::clone(&viewer_sig),
        host_id.device_id(),
        wrong_code,
        QualityPreset::Balanced,
        TransportPreference::AutoDirectFirst,
        false,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let ViewerPhase::Ended(msg) = bad_viewer.phase_rx.borrow().clone() {
                assert!(
                    msg.contains("错误") || msg.contains("拒绝"),
                    "unexpected reject msg: {msg}"
                );
                return;
            }
            bad_viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("wrong code should be rejected promptly");

    // 2. Valid Device ID + 8-digit code -> Direct UDP P2P + NVIDIA HW H.264 + Audio + Input + File Transfer
    let mut viewer = start_viewer_session_with_audio(
        Arc::clone(&viewer_sig),
        host_id.device_id(),
        valid_code.clone(),
        QualityPreset::Balanced,
        TransportPreference::AutoDirectFirst,
        ViewerAudioOptions { play_to_os: false, enabled: false },
    );

    let initial_stats = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                return st;
            }
            if let ViewerPhase::Ended(err) = viewer.phase_rx.borrow().clone() {
                panic!("viewer ended unexpectedly: {err}");
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("viewer should enter Streaming phase");
    assert_eq!(initial_stats.transport, ActiveTransportKind::DirectUdpP2p);
    assert!(initial_stats.allow_control);
    assert!(initial_stats.allow_audio);
    println!(
        "E2E active encoder: '{}' (hardware={})",
        initial_stats.encoder_name, initial_stats.encoder_hardware
    );

    // Wait for real HW H.264 decoded RGBA frame
    let first_frame = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(f) = viewer.frame_rx.borrow().clone() {
                return f;
            }
            viewer.frame_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("viewer must receive decoded H.264 RGBA frame");
    assert_eq!(first_frame.width, 1280);
    assert_eq!(first_frame.height, 720);

    // Give the synthetic audio source time to send packets if the host started it.
    tokio::time::sleep(Duration::from_millis(650)).await;
    let ViewerPhase::Streaming(muted_stats) = viewer.phase_rx.borrow().clone() else {
        panic!("expected video to remain active with audio muted");
    };
    assert_eq!(muted_stats.audio_packets_received, 0);
    viewer.set_audio_enabled(true);

    // Verify stereo ADPCM audio packets arrive concurrently with video
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                if st.audio_packets_received >= 3 {
                    return;
                }
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("viewer should receive stereo ADPCM audio packets");

    // Verify SHA-256 bit-exact 512 KiB file transfer WHILE video & audio are streaming!
    let custom_dir = recv_dir.join("接收 文件");
    receive_folder.send_replace(custom_dir.clone());
    let src_file = recv_dir.join("upload_sample_512k.bin");
    let sample_bytes: Vec<u8> = (0..512 * 1024).map(|i| ((i * 73 + 19) % 251) as u8).collect();
    std::fs::write(&src_file, &sample_bytes).unwrap();
    let (_, expected_hash) = compute_file_sha256(&src_file).unwrap();

    viewer
        .cmd_tx
        .send(ViewerCmd::SendFile(src_file.clone()))
        .await
        .unwrap();

    let done_transfer = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Some(prog) = viewer.transfer_rx.borrow().clone() {
                if matches!(prog.status, TransferStatus::Completed(_)) {
                    return prog;
                }
                if let TransferStatus::Failed(e) = prog.status {
                    panic!("file transfer failed: {e}");
                }
            }
            viewer.transfer_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("file transfer should complete with SHA-256 match");
    assert_eq!(done_transfer.transferred_bytes, sample_bytes.len() as u64);

    // Relay keyboard + relative mouse + shortcut events and assert Host receives them
    viewer
        .cmd_tx
        .send(ViewerCmd::SendInput(InputEvent::Key {
            vk: 0x41,
            extended: false,
            pressed: true,
        }))
        .await
        .unwrap();
    viewer
        .cmd_tx
        .send(ViewerCmd::SendInput(InputEvent::MouseMoveRelative {
            dx: 12,
            dy: -8,
        }))
        .await
        .unwrap();
    viewer
        .cmd_tx
        .send(ViewerCmd::SendInput(InputEvent::Shortcut(ShortcutKind::WinD)))
        .await
        .unwrap();

    let mut saw_key = false;
    let mut saw_rel = false;
    let mut saw_shortcut = false;
    let mut saw_file_path: Option<String> = None;
    tokio::time::timeout(Duration::from_secs(5), async {
        while let Some(ev) = host_ev_rx.recv().await {
            match ev {
                HostEvent::InputReceived(inp) => match inp {
                    InputEvent::Key { vk: 0x41, pressed: true, .. } => saw_key = true,
                    InputEvent::MouseMoveRelative { dx: 12, dy: -8 } => saw_rel = true,
                    InputEvent::Shortcut(ShortcutKind::WinD) => saw_shortcut = true,
                    _ => {}
                },
                HostEvent::FileReceived { path, .. } => {
                    saw_file_path = Some(path);
                }
                _ => {}
            }
            if saw_key && saw_rel && saw_shortcut && saw_file_path.is_some() {
                return;
            }
        }
    })
    .await
    .expect("host must receive all input events and verified file");

    let saved_path = saw_file_path.unwrap();
    assert!(std::path::Path::new(&saved_path).starts_with(custom_dir));
    let (_, actual_hash) = compute_file_sha256(std::path::Path::new(&saved_path)).unwrap();
    assert_eq!(actual_hash, expected_hash, "received file SHA-256 must match source");

    // 3. Mid-session unexpected link drop -> verify SEAMLESS AUTO-RECONNECT without re-entering code!
    let prev_seq = viewer.frame_rx.borrow().as_ref().map(|f| f.seq).unwrap_or(0);
    viewer.cmd_tx.send(ViewerCmd::SimulateLinkDrop).await.unwrap();

    let resumed_stats = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                if st.reconnect_count >= 1 {
                    return st;
                }
            }
            if let ViewerPhase::Ended(err) = viewer.phase_rx.borrow().clone() {
                panic!("seamless reconnect failed: {err}");
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("viewer must seamlessly auto-reconnect after link drop");
    assert_eq!(resumed_stats.reconnect_count, 1);

    // Verify fresh video frames decode after reconnect
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(f) = viewer.frame_rx.borrow().clone() {
                if f.seq != prev_seq {
                    return;
                }
            }
            viewer.frame_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("video must resume decoding after seamless reconnect");

    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ViewerPhase::Streaming(stats) = viewer.phase_rx.borrow().clone() {
                if stats.reconnect_count == 1 && stats.audio_packets_received >= 3 {
                    return;
                }
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("audio opt-in should survive automatic reconnect");

    // Live quality switch to Fast
    viewer
        .cmd_tx
        .send(ViewerCmd::SetQuality(QualityPreset::Fast))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                if st.quality == QualityPreset::Fast {
                    return;
                }
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("live quality switch should apply");

    // Clean disconnect (must revoke reconnect token & consumed one-time code)
    viewer.cmd_tx.send(ViewerCmd::Disconnect).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if matches!(*viewer.phase_rx.borrow(), ViewerPhase::Ended(_)) {
                return;
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("viewer should disconnect cleanly");

    // Reusing the consumed one-time code MUST fail
    let mut replay_viewer = start_viewer_session(
        Arc::clone(&viewer_sig),
        host_id.device_id(),
        valid_code,
        QualityPreset::Fast,
        TransportPreference::AutoDirectFirst,
        false,
    );
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if matches!(*replay_viewer.phase_rx.borrow(), ViewerPhase::Ended(_)) {
                return;
            }
            replay_viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("consumed one-time code must be rejected");

    let _ = std::fs::remove_dir_all(&recv_dir);
    host_sig.shutdown();
    viewer_sig.shutdown();
    server.shutdown();
}

#[tokio::test]
async fn e2e_udp_relay_and_tcp_relay_tiers_and_unattended_password() {
    let mut server = start_server(ServerConfig {
        tcp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        udp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        auth_token: None,
    })
    .await
    .expect("start server");
    let server_addr = server.tcp_addr.to_string();

    let host_id = Arc::new(DeviceIdentity::generate());
    let viewer_id = Arc::new(DeviceIdentity::generate());
    let (host_sig, mut host_incoming) =
        SignalingClient::connect(server_addr.clone(), None, host_id.device_id());
    let (viewer_sig, _vi) =
        SignalingClient::connect(server_addr.clone(), None, viewer_id.device_id());
    let viewer_sig = Arc::new(viewer_sig);

    wait_online(&host_sig).await;
    wait_online(&viewer_sig).await;

    let invites = Arc::new(Mutex::new(InviteManager::new()));
    {
        let mut mgr = invites.lock().await;
        mgr.set_auth_policy(
            rmtdesk_proto::invite::ConnectAuthMode::CodeOnly,
            rmtdesk_proto::invite::CodeVerificationKind::CustomOnly,
        );
        mgr.set_permanent_code(Some("MyWorkPC#2026".into()));
    }

    let host_id_c = Arc::clone(&host_id);
    let invites_c = Arc::clone(&invites);
    let transfer_fixture = tempfile::tempdir().unwrap();
    let receive_dir = transfer_fixture.path().join("received");
    let host_receive_dir = receive_dir.clone();
    let (file_permission, file_permission_rx) = watch::channel(true);
    tokio::spawn(async move {
        let mut keep_ctrl_txs = Vec::new();
        while let Some(pair) = host_incoming.recv().await {
            let id = Arc::clone(&host_id_c);
            let inv = Arc::clone(&invites_c);
            let receive_dir = host_receive_dir.clone();
            let live_file_permission = Some(file_permission_rx.clone());
            let (ev_tx, _ev_rx) = mpsc::channel::<HostEvent>(16);
            let (ctrl_tx, ctrl_rx) = mpsc::channel::<HostControlCmd>(16);
            keep_ctrl_txs.push(ctrl_tx);
            tokio::spawn(async move {
                let _ = run_host_session(
                    id,
                    inv,
                    pair,
                    HostSessionConfig {
                        capture_source: CaptureSource::Synthetic {
                            width: 640,
                            height: 360,
                        },
                        audio_source: AudioSource::Disabled,
                        file_receive_dir: watch::channel(receive_dir).1,
                        auto_clipboard: false,
                        allow_file_transfer: true,
                        live_file_permission,
                        auto_accept: false,
                        auto_accept_allow_control: true,
                        auto_accept_allow_audio: false,
                        inject_os_input: false,
                    },
                    ev_tx,
                    ctrl_rx,
                )
                .await;
            });
        }
    });

    for (pref, expected_kind) in [
        (TransportPreference::UdpRelayFirst, ActiveTransportKind::UdpRelay),
        (TransportPreference::TcpRelayOnly, ActiveTransportKind::TcpRelay),
    ] {
        let mut viewer = start_viewer_session(
            Arc::clone(&viewer_sig),
            host_id.device_id(),
            "MyWorkPC#2026".into(),
            QualityPreset::Fast,
            pref,
            false,
        );

        let st = tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                    return st;
                }
                if let ViewerPhase::Ended(err) = viewer.phase_rx.borrow().clone() {
                    panic!("tier {expected_kind:?} failed: {err}");
                }
                viewer.phase_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("viewer should stream over relay");
        assert_eq!(st.transport, expected_kind);

        let frame = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(f) = viewer.frame_rx.borrow().clone() {
                    return f;
                }
                viewer.frame_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("should decode H.264 frame over relay");
        assert_eq!(frame.width, 640);
        assert_eq!(frame.height, 360);

        if expected_kind == ActiveTransportKind::TcpRelay {
            let first = transfer_fixture.path().join("interrupted.bin");
            std::fs::File::create(&first)
                .unwrap()
                .set_len(32 * 1024 * 1024)
                .unwrap();
            viewer.cmd_tx.send(ViewerCmd::SendFile(first)).await.unwrap();
            tokio::time::timeout(Duration::from_secs(12), async {
                viewer.transfer_rx.wait_for(|p| {
                    p.as_ref().is_some_and(|p| {
                        p.file_name == "interrupted.bin"
                            && p.transferred_bytes > 0
                            && matches!(p.status, TransferStatus::Transferring)
                    })
                }).await.unwrap()
            }).await.expect("first TCP transfer should begin");

            let second = transfer_fixture.path().join("replacement.bin");
            let contents = vec![42; 65_536];
            std::fs::write(&second, &contents).unwrap();
            viewer.cmd_tx.send(ViewerCmd::SendFile(second)).await.unwrap();
            tokio::time::timeout(Duration::from_secs(12), async {
                viewer.transfer_rx.wait_for(|p| {
                    p.as_ref().is_some_and(|p| {
                        p.file_name == "replacement.bin"
                            && matches!(p.status, TransferStatus::Completed(_))
                    })
                }).await.unwrap()
            }).await.expect("replacement file should complete over the same TCP session");
            assert_eq!(std::fs::read(receive_dir.join("replacement.bin")).unwrap(), contents);
            assert_eq!(std::fs::read_dir(&receive_dir).unwrap().count(), 1);
            assert!(matches!(*viewer.phase_rx.borrow(), ViewerPhase::Streaming(_)));

            file_permission.send_replace(false);
            let denied = transfer_fixture.path().join("denied.bin");
            std::fs::write(&denied, b"local transfer fixture").unwrap();
            viewer.cmd_tx.send(ViewerCmd::SendFile(denied)).await.unwrap();
            tokio::time::timeout(Duration::from_secs(10), viewer.transfer_rx.wait_for(|progress| {
                progress.as_ref().is_some_and(|p| {
                    p.file_name == "denied.bin" && matches!(p.status, TransferStatus::Failed(_))
                })
            })).await.expect("revoked file permission should reject a new upload").unwrap();
            assert!(!receive_dir.join("denied.bin").exists());
            assert!(matches!(*viewer.phase_rx.borrow(), ViewerPhase::Streaming(_)));

        }

        viewer.cmd_tx.send(ViewerCmd::Disconnect).await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    host_sig.shutdown();
    viewer_sig.shutdown();
    server.shutdown();
}

#[tokio::test]
async fn e2e_multi_monitor_switch_all_displays_and_refresh() {
    let mut server = start_server(ServerConfig {
        tcp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        udp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
        auth_token: None,
    })
    .await
    .expect("start local server");

    let host_id = Arc::new(DeviceIdentity::generate());
    let viewer_id = Arc::new(DeviceIdentity::generate());
    let server_addr = server.tcp_addr.to_string();

    let (host_sig, mut host_incoming) =
        SignalingClient::connect(server_addr.clone(), None, host_id.device_id());
    let (viewer_sig, _vi) = SignalingClient::connect(server_addr, None, viewer_id.device_id());
    let viewer_sig = Arc::new(viewer_sig);

    wait_online(&host_sig).await;
    wait_online(&viewer_sig).await;

    let invites = Arc::new(Mutex::new(InviteManager::new()));
    let code = invites.lock().await.generate().code.clone();

    let host_id_c = Arc::clone(&host_id);
    let invites_c = Arc::clone(&invites);
    let (host_controls, mut controls) = mpsc::channel(4);
    tokio::spawn(async move {
        while let Some(pair) = host_incoming.recv().await {
            let id = Arc::clone(&host_id_c);
            let inv = Arc::clone(&invites_c);
            let (ev_tx, _ev_rx) = mpsc::channel::<HostEvent>(32);
            let (ctrl_tx, ctrl_rx) = mpsc::channel::<HostControlCmd>(16);
            host_controls.send(ctrl_tx).await.unwrap();
            tokio::spawn(async move {
                let _ = run_host_session(
                    id,
                    inv,
                    pair,
                    HostSessionConfig {
                        capture_source: CaptureSource::SyntheticDual,
                        audio_source: AudioSource::Disabled,
                        file_receive_dir: watch::channel(std::env::temp_dir()).1,
                        auto_clipboard: false,
                        allow_file_transfer: true,
                        live_file_permission: None,
                        auto_accept: true,
                        auto_accept_allow_control: true,
                        auto_accept_allow_audio: false,
                        inject_os_input: false,
                    },
                    ev_tx,
                    ctrl_rx,
                )
                .await;
            });
        }
    });

    let mut viewer = start_viewer_session(
        Arc::clone(&viewer_sig),
        host_id.device_id(),
        code,
        QualityPreset::Balanced,
        TransportPreference::AutoDirectFirst,
        false,
    );

    // 1. Multi-monitor host defaults to Panoramic All-Displays (3200x1080 -> fitted 1920x648)
    let st0 = tokio::time::timeout(Duration::from_secs(12), async {
        loop {
            if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                return st;
            }
            viewer.phase_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("viewer streaming");
    assert_eq!(st0.monitors.len(), 2);
    assert_eq!(
        st0.active_monitor,
        rmtdesk_proto::session::ALL_MONITORS_INDEX
    );

    // Wait for initial panoramic frame (1920x648)
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(f) = viewer.frame_rx.borrow().clone() {
                if f.width == 1920 && f.height < 720 {
                    return;
                }
            }
            viewer.frame_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("initial panoramic all-displays frame");

    // 2. Switch to Monitor 0 (1920x1080)
    viewer.cmd_tx.send(ViewerCmd::SwitchMonitor(0)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(f) = viewer.frame_rx.borrow().clone() {
                if f.width == 1920 && f.height == 1080 {
                    return;
                }
            }
            viewer.frame_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("switched monitor 0 frame (1920x1080)");

    // 3. Switch to Monitor 1 (1280x720)
    viewer.cmd_tx.send(ViewerCmd::SwitchMonitor(1)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(f) = viewer.frame_rx.borrow().clone() {
                if f.width == 1280 && f.height == 720 {
                    return;
                }
            }
            viewer.frame_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("switched monitor 1 frame (1280x720)");

    // 4. Switch back to Panoramic All-Displays (3200x1080 -> fitted under 1920x1080 = 1920x648)
    viewer
        .cmd_tx
        .send(ViewerCmd::SwitchMonitor(rmtdesk_proto::session::ALL_MONITORS_INDEX))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(f) = viewer.frame_rx.borrow().clone() {
                if f.width == 1920 && f.height < 720 {
                    return;
                }
            }
            viewer.frame_rx.changed().await.unwrap();
        }
    })
    .await
    .expect("panoramic all-displays frame");

    // 5. RefreshMonitors keeps panoramic state & returns both displays
    viewer.cmd_tx.send(ViewerCmd::RefreshMonitors).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
        assert_eq!(st.active_monitor, rmtdesk_proto::session::ALL_MONITORS_INDEX);
        assert_eq!(st.monitors.len(), 2);
    } else {
        panic!("expected active streaming phase");
    }

    // When the host limits sharing to a specific display, remote commands and reconnect
    // must not restore the all-displays grant.
    let host_control = controls.recv().await.unwrap();
    host_control.send(HostControlCmd::SwitchMonitor(1)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), viewer.phase_rx.wait_for(|phase| {
        matches!(phase, ViewerPhase::Streaming(stats) if stats.active_monitor == 1 && stats.monitors.len() == 1)
    })).await.expect("scope narrowing was not announced").unwrap();

    viewer.cmd_tx.send(ViewerCmd::SwitchMonitor(0)).await.unwrap();
    viewer.cmd_tx.send(ViewerCmd::RefreshMonitors).await.unwrap();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(matches!(
        &*viewer.phase_rx.borrow(),
        ViewerPhase::Streaming(stats) if stats.active_monitor == 1 && stats.monitors.len() == 1
    ));
    viewer.cmd_tx.send(ViewerCmd::SimulateLinkDrop).await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), viewer.phase_rx.wait_for(|phase| {
        matches!(phase, ViewerPhase::Streaming(stats) if stats.reconnect_count > 0 && stats.active_monitor == 1 && stats.monitors.len() == 1)
    })).await.expect("reconnect lost the single-screen grant").unwrap();

    viewer.cmd_tx.send(ViewerCmd::Disconnect).await.unwrap();
    tokio::time::sleep(Duration::from_millis(120)).await;
    host_sig.shutdown();
    viewer_sig.shutdown();
    server.shutdown();
}
