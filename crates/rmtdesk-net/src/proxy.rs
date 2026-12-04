use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyMode {
    #[default]
    Direct,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpTunnel {
    endpoint: String,
    authority: String,
}

impl HttpTunnel {
    pub async fn connect(&self) -> io::Result<TcpStream> {
        tokio::time::timeout(Duration::from_secs(10), async {
            let mut stream = connect_direct(&self.endpoint).await?;
            let request = format!("CONNECT {0} HTTP/1.1\r\nHost: {0}\r\n\r\n", self.authority);
            stream.write_all(request.as_bytes()).await?;
            read_connect_response(&stream).await?;
            Ok(stream)
        })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "proxy tunnel connect timed out"))?
    }
}

pub(crate) async fn connect_signaling(
    server: &str,
    mode: ProxyMode,
) -> io::Result<(TcpStream, Option<HttpTunnel>)> {
    if mode == ProxyMode::System && !is_loopback_server(server) {
        authority_host(server)?;
        // PAC/DHCP discovery can outlive a connection attempt. Keep at most one
        // native resolver running while the signaling loop retries.
        static RESOLVER: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let permit = RESOLVER.acquire().await.map_err(io::Error::other)?;
        let authority = server.to_owned();
        let endpoint = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            rmtdesk_ffi::http::system_http_proxy(&format!("https://{authority}/"))
        })
        .await
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
        if let Some(endpoint) = endpoint {
            let tunnel = HttpTunnel {
                endpoint: proxy_endpoint(&endpoint)?,
                authority: server.to_owned(),
            };
            return Ok((tunnel.connect().await?, Some(tunnel)));
        }
    }
    Ok((connect_direct(server).await?, None))
}

pub fn is_loopback_server(server: &str) -> bool {
    authority_host(server).is_ok_and(|host| {
        host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
    })
}

pub(crate) fn authority_host(authority: &str) -> io::Result<&str> {
    let (host, _) = authority
        .rsplit_once(':')
        .filter(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p != 0))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "expected a host and port"))?;
    let bare = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    let valid = if let Some(ip) = bare {
        ip.parse::<std::net::Ipv6Addr>().is_ok()
    } else {
        host.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid server host",
        ));
    }
    Ok(bare.unwrap_or(host))
}

fn proxy_endpoint(endpoint: &str) -> io::Result<String> {
    let host_port = endpoint.strip_prefix("http://").unwrap_or(endpoint);
    if authority_host(host_port).is_ok() {
        return Ok(host_port.to_owned());
    }
    let with_default_port = format!("{host_port}:80");
    authority_host(&with_default_port)?;
    Ok(with_default_port)
}

pub(crate) async fn connect_direct(server: &str) -> io::Result<TcpStream> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut addresses: Vec<SocketAddr> = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::net::lookup_host(server),
    )
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??
    .collect();
    // Prefer IPv4 for legacy deployments, while allowing alternate DNS records and IPv6.
    addresses.sort_by_key(|address| address.is_ipv6());
    addresses.dedup();
    let mut last_error = io::Error::from(io::ErrorKind::AddrNotAvailable);
    for address in addresses {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            last_error = io::ErrorKind::TimedOut.into();
            break;
        }
        let step_timeout = remaining.min(Duration::from_secs(2));
        match tokio::time::timeout(step_timeout, TcpStream::connect(address)).await {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => last_error = error,
            Err(_) => last_error = io::ErrorKind::TimedOut.into(),
        }
    }
    Err(last_error)
}

async fn read_connect_response(stream: &TcpStream) -> io::Result<()> {
    // Peek so bytes belonging to the tunneled protocol remain in the stream.
    const MAX_RESPONSE: usize = 8192;
    let mut response = [0; MAX_RESPONSE];
    let mut received = 0;
    loop {
        let available = stream.peek(&mut response[received..]).await?;
        if available == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let peek_end = received + available;
        let header_end = response[..peek_end]
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .map(|pos| pos + 4);
        let consume_to = header_end.unwrap_or(peek_end);
        while received < consume_to {
            stream.readable().await?;
            match stream.try_read(&mut response[received..consume_to]) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(bytes) => received += bytes,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => return Err(error),
            }
        }
        if header_end.is_some() {
            break;
        }
        if received == MAX_RESPONSE {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "proxy response too large",
            ));
        }
    }
    let status = response[..received]
        .split(|&byte| byte == b'\r')
        .next()
        .and_then(|line| std::str::from_utf8(line).ok())
        .and_then(|line| {
            let mut fields = line.split_ascii_whitespace();
            let version = fields.next()?;
            if !matches!(version, "HTTP/1.0" | "HTTP/1.1") {
                return None;
            }
            fields.next()?.parse::<u16>().ok()
        });
    match status {
        Some(200..=299) => Ok(()),
        Some(code) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("HTTP proxy rejected CONNECT ({code})"),
        )),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid HTTP proxy response",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{establish_peer_link, PeerLinkParams};
    use rmtdesk_proto::identity::DeviceIdentity;
    use rmtdesk_proto::session::HandshakeMsg;
    use rmtdesk_proto::signaling::{ActiveTransportKind, TransportPreference};
    use rmtdesk_server::{start_server, ServerConfig};
    use std::sync::Arc;
    use tokio::io::AsyncReadExt;
    use tokio::net::{TcpListener, UdpSocket};

    #[tokio::test]
    async fn connect_preserves_data_after_fragmented_proxy_response() {
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = proxy.local_addr().unwrap().to_string();
        let authority = String::from("example.test:21116");
        let server = tokio::spawn(async move {
            let (mut socket, _) = proxy.accept().await.unwrap();
            let expected =
                b"CONNECT example.test:21116 HTTP/1.1\r\nHost: example.test:21116\r\n\r\n";
            let mut request = vec![0; expected.len()];
            socket.read_exact(&mut request).await.unwrap();
            assert_eq!(&request, expected);
            socket.write_all(b"HTTP/1.1 200 OK\r\n\r").await.unwrap();
            tokio::task::yield_now().await;
            socket.write_all(b"\nsignaling").await.unwrap();
        });
        let mut stream = HttpTunnel {
            endpoint,
            authority,
        }
        .connect()
        .await
        .unwrap();
        let mut received = [0; 9];
        stream.read_exact(&mut received).await.unwrap();
        assert_eq!(&received, b"signaling");
        server.await.unwrap();
    }

    #[test]
    fn invalid_proxy_authorities_are_rejected() {
        assert!(authority_host("server\r\nX-Injected: value:21116").is_err());
        assert!(proxy_endpoint("socks5://proxy.example:1080").is_err());
        assert_eq!(proxy_endpoint("proxy.example").unwrap(), "proxy.example:80");
        assert_eq!(authority_host("[::1]:21116").unwrap(), "::1");
    }

    #[tokio::test]
    async fn relay_tunnels_through_http_proxy() {
        let bind = "127.0.0.1:0".parse().unwrap();
        let mut server = start_server(ServerConfig {
            tcp_bind: bind,
            udp_bind: bind,
            auth_token: None,
        })
        .await
        .unwrap();
        let target = server.tcp_addr;

        let host_id = DeviceIdentity::generate().device_id();
        let viewer_id = DeviceIdentity::generate().device_id();
        let (host_sig, mut host_in) =
            crate::signaling_client::SignalingClient::connect(target.to_string(), None, host_id);
        let (viewer_sig, _viewer_in) =
            crate::signaling_client::SignalingClient::connect(target.to_string(), None, viewer_id);
        for sig in [&host_sig, &viewer_sig] {
            let mut rx = sig.subscribe_status();
            while !matches!(*rx.borrow(), crate::signaling_client::SignalingStatus::Online { .. }) {
                rx.changed().await.unwrap();
            }
        }
        let grant = viewer_sig
            .request_pair(host_id, Vec::new(), TransportPreference::TcpRelayOnly)
            .await
            .unwrap();
        let incoming = host_in.recv().await.unwrap();

        let proxy = TcpListener::bind(bind).await.unwrap();
        let proxy_addr = proxy.local_addr().unwrap();
        let tunnel = HttpTunnel {
            endpoint: proxy_addr.to_string(),
            authority: target.to_string(),
        };
        let proxy_task = tokio::spawn(async move {
            let (mut client, _) = proxy.accept().await.unwrap();
            let expected = format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
            let mut request = vec![0; expected.len()];
            client.read_exact(&mut request).await.unwrap();
            assert_eq!(request, expected.as_bytes());
            let mut upstream = TcpStream::connect(target).await.unwrap();
            client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        });
        let host = PeerLinkParams {
            session_id: incoming.session_id,
            is_host: true,
            pref: TransportPreference::TcpRelayOnly,
            local_udp_socket: Arc::new(UdpSocket::bind(bind).await.unwrap()),
            peer_endpoints: &[],
            server_tcp: target,
            server_udp: server.udp_addr,
            tunnel: Some(&tunnel),
        };
        let viewer = PeerLinkParams {
            session_id: grant.session_id,
            is_host: false,
            local_udp_socket: Arc::new(UdpSocket::bind(bind).await.unwrap()),
            tunnel: None,
            ..host
        };
        tokio::time::timeout(Duration::from_secs(5), async {
            let (mut host, mut viewer) =
                tokio::try_join!(establish_peer_link(host), establish_peer_link(viewer)).unwrap();
            assert_eq!(host.kind, ActiveTransportKind::TcpRelay);
            assert_eq!(viewer.kind, ActiveTransportKind::TcpRelay);
            let id = DeviceIdentity::generate().device_id();
            viewer
                .send_handshake(&HandshakeMsg::ClientHello {
                    target_device_id: id,
                    viewer_ephemeral_pk: [3; 32],
                    viewer_nonce: [7; 32],
                })
                .await
                .unwrap();
            match host.recv_handshake().await.unwrap() {
                HandshakeMsg::ClientHello {
                    target_device_id, ..
                } => assert_eq!(target_device_id, id),
                _ => panic!("the relay should forward the viewer handshake through the tunnel"),
            }
        })
        .await
        .expect("both peers should connect through the relay");
        tokio::time::timeout(Duration::from_secs(2), proxy_task)
            .await
            .unwrap()
            .unwrap();
        host_sig.shutdown();
        viewer_sig.shutdown();
        server.shutdown();
    }
}
