use std::fs;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use rcgen::{generate_simple_self_signed, CertifiedKey};
use rmtdesk_proto::identity::{DeviceId, DeviceIdentity};
use rmtdesk_proto::signaling::{
    cloud_registration_transcript, ClientToServer, OsKind, ServerToClient, SignalingErrorCode,
    TransportPreference, CLOUD_ALPN,
};
use rmtdesk_server::cloud::{start_cloud_server, CloudConfig, RunningCloudServer};
use rmtdesk_server::{read_signal_msg, write_signal_msg};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::{
    client::TlsStream,
    rustls::{self, pki_types::ServerName, RootCertStore},
    TlsConnector,
};

type ClientStream = TlsStream<TcpStream>;

async fn connect(connector: &TlsConnector, addr: SocketAddr) -> ClientStream {
    connector
        .connect(
            ServerName::try_from("localhost").unwrap(),
            TcpStream::connect(addr).await.unwrap(),
        )
        .await
        .unwrap()
}

async fn register(
    connector: &TlsConnector,
    addr: SocketAddr,
    identity: &DeviceIdentity,
    signer: &DeviceIdentity,
    probe_only: bool,
) -> (ClientStream, ServerToClient) {
    let mut stream = connect(connector, addr).await;
    let key = identity.public_key_bytes();
    write_signal_msg(
        &mut stream,
        &ClientToServer::CloudRegister {
            public_key: key,
            os: OsKind::current(),
            probe_only,
        },
    )
    .await
    .unwrap();
    let ServerToClient::CloudChallenge { nonce } = read_signal_msg(&mut stream).await.unwrap()
    else {
        panic!("expected a cloud authentication challenge")
    };
    let signature = signer.sign(&cloud_registration_transcript(&key, &nonce, probe_only));
    write_signal_msg(
        &mut stream,
        &ClientToServer::CloudProof {
            signature: signature.to_vec(),
        },
    )
    .await
    .unwrap();
    let response = read_signal_msg(&mut stream).await.unwrap();
    (stream, response)
}

async fn pair(viewer: &mut ClientStream, session_id: u64, target: DeviceId) -> ServerToClient {
    write_signal_msg(
        viewer,
        &ClientToServer::PairRequest {
            session_id,
            target_device_id: target,
            viewer_endpoints: Vec::new(),
            transport_pref: TransportPreference::AutoDirectFirst,
        },
    )
    .await
    .unwrap();
    read_signal_msg(viewer).await.unwrap()
}

async fn bind(stream: &mut ClientStream, session_id: u64, ticket: [u8; 32]) {
    write_signal_msg(
        stream,
        &ClientToServer::CloudRelayBind { session_id, ticket },
    )
    .await
    .unwrap();
}

async fn fixture(policy: serde_json::Value) -> (RunningCloudServer, TlsConnector) {
    let dir = tempfile::tempdir().unwrap();
    fixture_at(dir.path(), policy).await
}

async fn fixture_at(
    dir: &std::path::Path,
    policy: serde_json::Value,
) -> (RunningCloudServer, TlsConnector) {
    let certificate = dir.join("test-cert.pem");
    let private_key = dir.join("test-key.pem");
    let allowlist = dir.join("devices.json");
    let CertifiedKey { cert, key_pair } =
        generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    fs::write(&certificate, cert.pem()).unwrap();
    fs::write(&private_key, key_pair.serialize_pem()).unwrap();
    fs::write(&allowlist, policy.to_string()).unwrap();
    let server = start_cloud_server(CloudConfig {
        bind: "127.0.0.1:0".parse().unwrap(),
        certificate,
        private_key,
        allowlist,
    })
    .await
    .unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(cert.der().clone()).unwrap();
    let mut tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_root_certificates(roots)
    .with_no_client_auth();
    tls.alpn_protocols = vec![CLOUD_ALPN.to_vec()];
    (server, TlsConnector::from(Arc::new(tls)))
}

fn policy_entry(
    identity: &DeviceIdentity,
    group: &str,
    connect: bool,
    share: bool,
) -> serde_json::Value {
    json!({ "public_key": identity.public_key_hex(), "group": group, "can_connect": connect, "can_share": share })
}

#[tokio::test]
async fn allowlist_reload_revokes_only_affected_tickets_and_live_relays() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let dir = tempfile::tempdir().unwrap();
        let allowlist = dir.path().join("devices.json");
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let carol = DeviceIdentity::generate();
        let dan = DeviceIdentity::generate();
        let alice_entry = policy_entry(&alice, "team-a", true, false);
        let bob_entry = policy_entry(&bob, "team-a", false, true);
        let carol_entry = policy_entry(&carol, "team-b", true, false);
        let dan_entry = policy_entry(&dan, "team-b", false, true);
        let (mut server, connector) = fixture_at(
            dir.path(),
            json!([alice_entry, bob_entry, carol_entry, dan_entry,]),
        )
        .await;
        let addr = server.tcp_addr;
        let (mut alice_signal, _) = register(&connector, addr, &alice, &alice, false).await;
        let (mut bob_signal, _) = register(&connector, addr, &bob, &bob, false).await;
        let (mut carol_signal, _) = register(&connector, addr, &carol, &carol, false).await;
        let (mut dan_signal, _) = register(&connector, addr, &dan, &dan, false).await;
        let (mut alice_relay, mut bob_relay) = open_relay(
            &connector,
            addr,
            1,
            &mut alice_signal,
            &mut bob_signal,
            bob.device_id(),
        )
        .await;
        let (mut carol_relay, mut dan_relay) = open_relay(
            &connector,
            addr,
            2,
            &mut carol_signal,
            &mut dan_signal,
            dan.device_id(),
        )
        .await;

        fs::write(&allowlist, b"malformed policy").unwrap();
        assert!(server.reload_allowlist().await.is_err());
        alice_relay.write_all(b"a").await.unwrap();
        alice_relay.flush().await.unwrap();
        assert_eq!(&read_byte(&mut bob_relay).await, b"a");

        tokio::time::sleep(Duration::from_millis(220)).await;
        let ServerToClient::CloudPairReady {
            ticket: pending_ticket,
            ..
        } = pair(&mut alice_signal, 3, bob.device_id()).await
        else {
            panic!("invalid reload changed the running grants");
        };
        let _: ServerToClient = read_signal_msg(&mut bob_signal).await.unwrap();

        fs::write(
            &allowlist,
            json!([
                alice_entry,
                policy_entry(&bob, "team-a", true, false),
                carol_entry,
                dan_entry,
            ])
            .to_string(),
        )
        .unwrap();
        assert_eq!(server.reload_allowlist().await.unwrap(), 4);
        assert_eq!(alice_relay.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(bob_relay.read(&mut [0]).await.unwrap(), 0);

        let mut stale = connect(&connector, addr).await;
        bind(&mut stale, 3, pending_ticket).await;
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut stale)
                .await
                .unwrap(),
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));
        write_signal_msg(&mut bob_signal, &ClientToServer::Ping { ts_ms: 5 })
            .await
            .unwrap();
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut bob_signal)
                .await
                .unwrap(),
            ServerToClient::Pong { ts_ms: 5 }
        ));
        carol_relay.write_all(b"b").await.unwrap();
        carol_relay.flush().await.unwrap();
        assert_eq!(&read_byte(&mut dan_relay).await, b"b");

        fs::write(&allowlist, b"[]").unwrap();
        assert_eq!(server.reload_allowlist().await.unwrap(), 0);
        assert_eq!(bob_signal.read(&mut [0]).await.unwrap(), 0);
        assert_eq!(carol_relay.read(&mut [0]).await.unwrap(), 0);
        let (_, reply) = register(&connector, addr, &carol, &carol, true).await;
        assert!(matches!(
            reply,
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));
    })
    .await
    .expect("allowlist reload or selective revocation stalled");
}

async fn read_byte(stream: &mut ClientStream) -> [u8; 1] {
    let mut byte = [0];
    stream.read_exact(&mut byte).await.unwrap();
    byte
}

async fn open_relay(
    connector: &TlsConnector,
    addr: SocketAddr,
    session_id: u64,
    viewer_signal: &mut ClientStream,
    host_signal: &mut ClientStream,
    target: DeviceId,
) -> (ClientStream, ClientStream) {
    let ServerToClient::CloudPairReady {
        ticket: viewer_ticket,
        ..
    } = pair(viewer_signal, session_id, target).await
    else {
        panic!("pair should be authorized");
    };
    let ServerToClient::CloudIncomingPair {
        ticket: host_ticket,
        ..
    } = read_signal_msg(host_signal).await.unwrap()
    else {
        panic!("host was not notified");
    };
    let mut viewer_relay = connect(connector, addr).await;
    let mut host_relay = connect(connector, addr).await;
    bind(&mut viewer_relay, session_id, viewer_ticket).await;
    bind(&mut host_relay, session_id, host_ticket).await;
    for relay in [&mut viewer_relay, &mut host_relay] {
        assert!(
            matches!(read_signal_msg::<_, ServerToClient>(relay).await.unwrap(), ServerToClient::RelayReady { session_id: id } if id == session_id)
        );
    }
    (viewer_relay, host_relay)
}

#[tokio::test]
async fn cloud_relay_requires_tls_device_proof_group_permission_and_one_time_tickets() {
    tokio::time::timeout(Duration::from_secs(12), async {
        let alice = DeviceIdentity::generate();
        let bob = DeviceIdentity::generate();
        let other_group = DeviceIdentity::generate();
        let unlisted = DeviceIdentity::generate();
        let (mut server, connector) = fixture(json!([
            policy_entry(&alice, "team-a", true, false),
            policy_entry(&bob, "team-a", false, true),
            policy_entry(&other_group, "team-b", true, true),
        ]))
        .await;
        let addr = server.tcp_addr;

        assert!(connector
            .connect(
                ServerName::try_from("wrong.example").unwrap(),
                TcpStream::connect(addr).await.unwrap()
            )
            .await
            .is_err());

        for (identity, signer) in [(&alice, &unlisted), (&unlisted, &unlisted)] {
            let (_, reply) = register(&connector, addr, identity, signer, false).await;
            assert!(matches!(
                reply,
                ServerToClient::PairError {
                    code: SignalingErrorCode::Unauthorized,
                    ..
                }
            ));
        }

        let (mut alice_socket, alice_ready) =
            register(&connector, addr, &alice, &alice, false).await;
        let (mut bob_socket, bob_ready) = register(&connector, addr, &bob, &bob, false).await;
        let (_other_socket, other_ready) =
            register(&connector, addr, &other_group, &other_group, false).await;
        assert!(matches!(alice_ready, ServerToClient::CloudRegistered));
        assert!(matches!(bob_ready, ServerToClient::CloudRegistered));
        assert!(matches!(other_ready, ServerToClient::CloudRegistered));

        let (_, probe) = register(&connector, addr, &alice, &alice, true).await;
        assert!(matches!(probe, ServerToClient::CloudRegistered));
        // A successful probe leaves Alice's live registration available.
        assert!(matches!(
            pair(&mut alice_socket, 9, other_group.device_id()).await,
            ServerToClient::PairError {
                code: SignalingErrorCode::PeerOffline,
                ..
            }
        ));
        assert!(matches!(
            pair(&mut bob_socket, 10, alice.device_id()).await,
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));
        tokio::time::sleep(Duration::from_millis(220)).await;

        let ServerToClient::CloudPairReady {
            ticket: viewer_ticket,
            ..
        } = pair(&mut alice_socket, 42, bob.device_id()).await
        else {
            panic!("pair should be authorized")
        };
        let ServerToClient::CloudIncomingPair {
            ticket: host_ticket,
            ..
        } = read_signal_msg(&mut bob_socket).await.unwrap()
        else {
            panic!("host was not notified")
        };
        assert_ne!(viewer_ticket, host_ticket);

        let mut invalid = connect(&connector, addr).await;
        bind(&mut invalid, 42, [0; 32]).await;
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut invalid)
                .await
                .unwrap(),
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));

        let mut viewer_relay = connect(&connector, addr).await;
        bind(&mut viewer_relay, 42, viewer_ticket).await;
        let mut host_relay = connect(&connector, addr).await;
        bind(&mut host_relay, 42, host_ticket).await;
        for relay in [&mut viewer_relay, &mut host_relay] {
            assert!(matches!(
                read_signal_msg::<_, ServerToClient>(relay).await.unwrap(),
                ServerToClient::RelayReady { session_id: 42 }
            ));
        }

        let mut reused = connect(&connector, addr).await;
        bind(&mut reused, 42, viewer_ticket).await;
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut reused)
                .await
                .unwrap(),
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));
        // Relay the application byte stream without parsing it.
        viewer_relay.write_all(b"frame").await.unwrap();
        viewer_relay.flush().await.unwrap();
        let mut payload = [0; 5];
        host_relay.read_exact(&mut payload).await.unwrap();
        assert_eq!(&payload, b"frame");
        server.shutdown();
        server.wait().await.unwrap();
        let mut eof = [0; 1];
        for stream in [
            &mut viewer_relay,
            &mut host_relay,
            &mut alice_socket,
            &mut bob_socket,
        ] {
            assert_eq!(
                stream.read(&mut eof).await.unwrap(),
                0,
                "TLS close_notify missing"
            );
        }
        assert!(TcpStream::connect(addr).await.is_err());
    })
    .await
    .expect("cloud integration test timed out");
}

#[tokio::test]
async fn abandoned_relay_releases_pair_and_denies_its_old_ticket() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let viewer = DeviceIdentity::generate();
        let host = DeviceIdentity::generate();
        let (server, connector) = fixture(json!([
            policy_entry(&viewer, "team-a", true, false),
            policy_entry(&host, "team-a", false, true),
        ]))
        .await;
        let addr = server.tcp_addr;
        let (mut viewer_socket, _) = register(&connector, addr, &viewer, &viewer, false).await;
        let (mut host_socket, _) = register(&connector, addr, &host, &host, false).await;
        let ServerToClient::CloudPairReady { ticket, .. } =
            pair(&mut viewer_socket, 1, host.device_id()).await
        else {
            panic!("pair should be authorized");
        };
        let ServerToClient::CloudIncomingPair {
            ticket: old_host_ticket,
            ..
        } = read_signal_msg(&mut host_socket).await.unwrap()
        else {
            panic!("host was not notified");
        };
        let mut abandoned = connect(&connector, addr).await;
        bind(&mut abandoned, 1, ticket).await;
        abandoned.shutdown().await.unwrap();
        assert_eq!(abandoned.read(&mut [0]).await.unwrap(), 0);

        let mut old_relay = connect(&connector, addr).await;
        bind(&mut old_relay, 1, old_host_ticket).await;
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut old_relay)
                .await
                .unwrap(),
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));

        tokio::time::sleep(Duration::from_millis(220)).await;
        assert!(matches!(
            pair(&mut viewer_socket, 1, host.device_id()).await,
            ServerToClient::CloudPairReady { .. }
        ));
    })
    .await
    .expect("abandoned relay was not reclaimed promptly");
}

#[tokio::test]
async fn slow_handshakes_are_bounded_and_do_not_block_registered_devices() {
    tokio::time::timeout(Duration::from_secs(8), async {
        let device = DeviceIdentity::generate();
        let (mut server, connector) =
            fixture(json!([policy_entry(&device, "team-a", true, true)])).await;
        let addr = server.tcp_addr;
        let (mut client, _) = register(&connector, addr, &device, &device, false).await;
        let mut stalled = Vec::new();
        for _ in 0..17 {
            stalled.push(TcpStream::connect(addr).await.unwrap());
        }
        // TCP connects and listener admission may be observed in a different order.
        // Find the socket refused by the 16-slot limit instead of assuming its index.
        let refused = tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                if let Some(index) = stalled.iter().position(|stream| {
                    let mut byte = [0];
                    match stream.try_read(&mut byte) {
                        Ok(0) => true,
                        Ok(_) => panic!("unexpected data before the TLS handshake"),
                        Err(error) => !matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ),
                    }
                }) {
                    break index;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the cloud listener did not refuse an excess handshake");
        drop(stalled.swap_remove(refused));

        write_signal_msg(&mut client, &ClientToServer::Ping { ts_ms: 123 })
            .await
            .unwrap();
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut client)
                .await
                .unwrap(),
            ServerToClient::Pong { ts_ms: 123 }
        ));
        let mut released = stalled.pop().unwrap();
        released.shutdown().await.unwrap();
        let _ = released.read(&mut [0]).await;
        let (_, reply) = register(&connector, addr, &device, &device, true).await;
        assert!(matches!(reply, ServerToClient::CloudRegistered));

        server.shutdown();
        server.wait().await.unwrap();
        for mut stream in stalled {
            let read = stream.read(&mut [0]).await;
            assert!(matches!(read, Ok(0)) || read.is_err());
        }
    })
    .await
    .expect("a stalled handshake delayed the cloud service");
}

#[tokio::test]
async fn active_relays_hold_quota_and_disconnect_releases_it() {
    const LIMIT: u64 = 8;
    const PAIR_INTERVAL: Duration = Duration::from_millis(220);
    tokio::time::timeout(Duration::from_secs(12), async {
        let viewer = DeviceIdentity::generate();
        let host = DeviceIdentity::generate();
        let (mut server, connector) = fixture(json!([
            policy_entry(&viewer, "team-a", true, false),
            policy_entry(&host, "team-a", false, true),
        ]))
        .await;
        let addr = server.tcp_addr;
        let (mut viewer_signal, _) = register(&connector, addr, &viewer, &viewer, false).await;
        let (mut host_signal, _) = register(&connector, addr, &host, &host, false).await;
        let mut relays = Vec::new();
        for id in 1..=LIMIT {
            relays.push(
                open_relay(
                    &connector,
                    addr,
                    id,
                    &mut viewer_signal,
                    &mut host_signal,
                    host.device_id(),
                )
                .await,
            );
            tokio::time::sleep(PAIR_INTERVAL).await;
        }
        assert!(matches!(
            pair(&mut viewer_signal, LIMIT + 1, host.device_id()).await,
            ServerToClient::PairError { code: SignalingErrorCode::InvalidTarget, message, .. }
                if message == "共用服务繁忙，请稍后重试"
        ));

        let (mut viewer_relay, mut host_relay) = relays.pop().unwrap();
        let (viewer_closed, host_closed) =
            tokio::join!(viewer_relay.shutdown(), host_relay.shutdown());
        viewer_closed.unwrap();
        host_closed.unwrap();
        drop((viewer_relay, host_relay));
        tokio::time::sleep(PAIR_INTERVAL).await;
        let new_relay = open_relay(
            &connector,
            addr,
            LIMIT,
            &mut viewer_signal,
            &mut host_signal,
            host.device_id(),
        )
        .await;
        drop((new_relay, relays));
        server.shutdown();
        server.wait().await.unwrap();
    })
    .await
    .expect("cloud relay quota test stalled");
}

#[tokio::test]
async fn renewed_registration_releases_pending_pair_but_keeps_active_relay() {
    const PAIR_INTERVAL: Duration = Duration::from_millis(220);
    tokio::time::timeout(Duration::from_secs(7), async {
        let viewer = DeviceIdentity::generate();
        let host = DeviceIdentity::generate();
        let (mut server, connector) = fixture(json!([
            policy_entry(&viewer, "team-a", true, false),
            policy_entry(&host, "team-a", false, true),
        ]))
        .await;
        let addr = server.tcp_addr;
        let (mut viewer_signal, _) = register(&connector, addr, &viewer, &viewer, false).await;
        let (mut old_host, _) = register(&connector, addr, &host, &host, false).await;
        let (mut viewer_relay, mut host_relay) = open_relay(
            &connector,
            addr,
            1,
            &mut viewer_signal,
            &mut old_host,
            host.device_id(),
        )
        .await;

        tokio::time::sleep(PAIR_INTERVAL).await;
        let ServerToClient::CloudPairReady { ticket, .. } =
            pair(&mut viewer_signal, 2, host.device_id()).await
        else {
            panic!("second pair should be authorized");
        };
        let _: ServerToClient = read_signal_msg(&mut old_host).await.unwrap();
        let (mut new_host, renewed) = register(&connector, addr, &host, &host, false).await;
        assert!(matches!(renewed, ServerToClient::CloudRegistered));

        let mut stale_relay = connect(&connector, addr).await;
        bind(&mut stale_relay, 2, ticket).await;
        assert!(matches!(
            read_signal_msg::<_, ServerToClient>(&mut stale_relay)
                .await
                .unwrap(),
            ServerToClient::PairError {
                code: SignalingErrorCode::Unauthorized,
                ..
            }
        ));
        viewer_relay.write_all(b"a").await.unwrap();
        viewer_relay.flush().await.unwrap();
        assert_eq!(&read_byte(&mut host_relay).await, b"a");

        tokio::time::sleep(PAIR_INTERVAL).await;
        let new_relay = open_relay(
            &connector,
            addr,
            2,
            &mut viewer_signal,
            &mut new_host,
            host.device_id(),
        )
        .await;
        drop((new_relay, viewer_relay, host_relay));
        server.shutdown();
        server.wait().await.unwrap();
    })
    .await
    .expect("renewing the signaling registration stalled");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_relays_deliver_bulk_data_in_both_directions() {
    const SESSIONS: u64 = 8;
    const BYTES_PER_DIRECTION: usize = 4 * 1024 * 1024;
    tokio::time::timeout(Duration::from_secs(20), async {
        let identities: Vec<_> = (0..SESSIONS)
            .map(|_| (DeviceIdentity::generate(), DeviceIdentity::generate()))
            .collect();
        let policy = identities.iter().flat_map(|(viewer, host)| [
            policy_entry(viewer, "team-a", true, false),
            policy_entry(host, "team-a", false, true),
        ]).collect();
        let (mut server, connector) = fixture(serde_json::Value::Array(policy)).await;
        let addr = server.tcp_addr;
        let mut sessions = tokio::task::JoinSet::new();
        let mut relays = Vec::new();
        for (index, (viewer, host)) in identities.iter().enumerate() {
            let session_id = index as u64 + 1;
            let (mut viewer_control, _) = register(&connector, addr, viewer, viewer, false).await;
            let (mut host_control, _) = register(&connector, addr, host, host, false).await;
            let ServerToClient::CloudPairReady { ticket: viewer_ticket, .. } = pair(&mut viewer_control, session_id, host.device_id()).await else {
                panic!("pair should be authorized");
            };
            let ServerToClient::CloudIncomingPair { ticket: host_ticket, .. } = read_signal_msg(&mut host_control).await.unwrap() else {
                panic!("host was not notified");
            };
            let (mut viewer_relay, mut host_relay) = tokio::join!(connect(&connector, addr), connect(&connector, addr));
            tokio::join!(bind(&mut viewer_relay, session_id, viewer_ticket), bind(&mut host_relay, session_id, host_ticket));
            for relay in [&mut viewer_relay, &mut host_relay] {
                assert!(matches!(read_signal_msg::<_, ServerToClient>(relay).await.unwrap(), ServerToClient::RelayReady {session_id: id} if id == session_id));
            }
            relays.push((viewer_relay, host_relay));
        }

        let started = std::time::Instant::now();
        for (index, (viewer, host)) in relays.into_iter().enumerate() {
            sessions.spawn(async move {
                let value = index as u8 * 2;
                tokio::join!(
                    exchange(viewer, BYTES_PER_DIRECTION, value, value + 1),
                    exchange(host, BYTES_PER_DIRECTION, value + 1, value),
                );
            });
        }
        while let Some(result) = sessions.join_next().await {
            result.unwrap();
        }
        println!("{SESSIONS} TLS relays delivered {} MiB (bidirectional) in {:?}", 2 * SESSIONS * BYTES_PER_DIRECTION as u64 / (1024 * 1024), started.elapsed());
        server.shutdown();
        server.wait().await.unwrap();
    }).await.expect("concurrent TLS relay transfer stalled");
}

async fn exchange(stream: ClientStream, bytes: usize, send: u8, receive: u8) {
    let (mut reader, mut writer) = tokio::io::split(stream);
    tokio::join!(
        async {
            writer.write_all(&vec![send; bytes]).await.unwrap();
            writer.flush().await.unwrap();
        },
        async {
            let mut received = vec![0; bytes];
            reader.read_exact(&mut received).await.unwrap();
            assert!(received.into_iter().all(|byte| byte == receive));
        },
    );
}
