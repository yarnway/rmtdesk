use std::fs::File;
use std::io::{self, BufReader};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rmtdesk_proto::signaling::{CLOUD_ALPN, CLOUD_SERVER_PORT};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio_rustls::{
    client::TlsStream,
    rustls::{self, pki_types::ServerName},
    TlsConnector,
};

use crate::proxy::{authority_host, connect_signaling, ProxyMode};
use crate::NetError;

pub(crate) type StreamRead = Box<dyn AsyncRead + Unpin + Send>;
pub(crate) type StreamWrite = Box<dyn AsyncWrite + Unpin + Send>;

pub(crate) fn split_tcp(stream: TcpStream) -> (StreamRead, StreamWrite) {
    let (reader, writer) = stream.into_split();
    (Box::new(reader), Box::new(writer))
}

pub(crate) fn split_tls(stream: TlsStream<TcpStream>) -> (StreamRead, StreamWrite) {
    let (reader, writer) = tokio::io::split(stream);
    (Box::new(reader), Box::new(writer))
}

pub fn is_cloud_address(address: &str) -> bool {
    address.trim().starts_with("tls://")
}

/// Parses a TLS endpoint with an optional port. Paths, credentials and queries are rejected.
pub fn normalize_cloud_address(address: &str) -> Option<String> {
    let authority = address.trim().strip_prefix("tls://")?;
    if authority.is_empty() || authority.len() > 260 {
        return None;
    }
    let bare = authority
        .strip_prefix('[')
        .and_then(|h| h.strip_suffix(']'))
        .unwrap_or(authority);
    let authority = if let Ok(socket) = authority.parse::<SocketAddr>() {
        socket.to_string()
    } else if let Ok(ip) = bare.parse::<IpAddr>() {
        SocketAddr::new(ip, CLOUD_SERVER_PORT).to_string()
    } else if !authority.contains(':') {
        format!("{authority}:{CLOUD_SERVER_PORT}")
    } else {
        authority.to_owned()
    };
    let name = authority_host(&authority).ok()?;
    ServerName::try_from(name).ok()?;
    Some(format!("tls://{}", authority.to_ascii_lowercase()))
}

#[derive(Clone)]
pub struct CloudRelay {
    pub(crate) address: String,
    pub(crate) proxy: ProxyMode,
    pub(crate) ticket: [u8; 32],
}

impl std::fmt::Debug for CloudRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CloudRelay")
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

pub(crate) async fn connect_cloud(
    address: &str,
    proxy: ProxyMode,
) -> Result<(TlsStream<TcpStream>, SocketAddr), NetError> {
    let normalized = normalize_cloud_address(address)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid cloud TLS address"))?;
    let authority = &normalized["tls://".len()..];
    let name = ServerName::try_from(authority_host(authority)?.to_owned())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let connector = cloud_tls_connector().map_err(NetError::CloudTls)?;
    let (socket, _) = connect_signaling(authority, proxy).await?;
    let remote = socket.peer_addr()?;
    socket.set_nodelay(true)?;
    let stream = tokio::time::timeout(Duration::from_secs(8), connector.connect(name, socket))
        .await
        .map_err(|_| NetError::Timeout)?
        .map_err(NetError::CloudTls)?;
    if stream.get_ref().1.alpn_protocol() != Some(CLOUD_ALPN) {
        return Err(NetError::CloudTls(io::Error::new(
            io::ErrorKind::InvalidData,
            "TLS endpoint does not offer the RMTDesk cloud protocol",
        )));
    }
    Ok((stream, remote))
}

fn cloud_tls_connector() -> io::Result<TlsConnector> {
    static CONNECTOR: OnceLock<Result<TlsConnector, String>> = OnceLock::new();
    CONNECTOR
        .get_or_init(|| build_connector().map_err(|err| err.to_string()))
        .as_ref()
        .cloned()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err.clone()))
}

fn build_connector() -> io::Result<TlsConnector> {
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // An administrator may launch the client with a private CA file. Platform validation remains enabled.
    if let Some(path) = std::env::var_os("RMTDESK_CLOUD_CA_FILE") {
        let mut reader = BufReader::new(File::open(path)?);
        let mut count = 0;
        for cert in rustls_pemfile::certs(&mut reader) {
            roots
                .add(cert?)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
            count += 1;
        }
        if count == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "cloud CA file contains no certificates",
            ));
        }
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![CLOUD_ALPN.to_vec()];
    Ok(TlsConnector::from(Arc::new(config)))
}

#[cfg(test)]
mod tests {
    use super::normalize_cloud_address;

    #[test]
    fn validates_cloud_authority_and_sets_the_default_port() {
        assert_eq!(
            normalize_cloud_address("tls://RMT.Example.test").as_deref(),
            Some("tls://rmt.example.test:443")
        );
        assert_eq!(
            normalize_cloud_address("tls://[2001:db8::1]").as_deref(),
            Some("tls://[2001:db8::1]:443")
        );
        for bad in [
            "https://example.com",
            "tls://",
            "tls://x:0",
            "tls://x:443/path",
            "tls://user@x",
        ] {
            assert_eq!(normalize_cloud_address(bad), None);
        }
    }
}
