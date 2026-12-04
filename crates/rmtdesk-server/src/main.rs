use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Args as ClapArgs, Parser, Subcommand};
use rmtdesk_proto::signaling::DEFAULT_SERVER_PORT;
use rmtdesk_server::cloud::{start_cloud_server, CloudConfig};
use rmtdesk_server::{start_server, ServerConfig};
use tracing_subscriber::EnvFilter;

#[derive(Parser)]
#[command(
    name = "rmtdesk-server",
    version,
    about = "RMTDesk Signaling, NAT Introducer & Zero-Knowledge Relay Server"
)]
struct Args {
    #[command(subcommand)]
    command: Option<CloudCommand>,

    /// TCP bind address for signaling and encrypted relay
    #[arg(long, default_value_t = format!("0.0.0.0:{}", DEFAULT_SERVER_PORT))]
    tcp_bind: String,

    /// UDP bind address for NAT public endpoint reflection
    #[arg(long, default_value_t = format!("0.0.0.0:{}", DEFAULT_SERVER_PORT))]
    udp_bind: String,

    /// Optional shared auth token required by connecting clients
    #[arg(long)]
    token: Option<String>,
}

#[derive(Subcommand)]
enum CloudCommand {
    /// Serve TLS signaling and authorized TCP relay traffic.
    ServeCloud(CloudArgs),
    /// Verify the cloud allowlist and TLS files, without listening.
    CheckCloud(CloudArgs),
}

#[derive(ClapArgs)]
struct CloudArgs {
    #[arg(long, default_value = "0.0.0.0:443")]
    bind: SocketAddr,
    /// TLS certificate chain in PEM format.
    #[arg(long)]
    tls_cert: PathBuf,
    /// Matching PEM private key.
    #[arg(long)]
    tls_key: PathBuf,
    /// JSON array of authorized device keys, groups and roles.
    #[arg(long)]
    allowlist: PathBuf,
}

impl From<CloudArgs> for CloudConfig {
    fn from(args: CloudArgs) -> Self {
        Self {
            bind: args.bind,
            certificate: args.tls_cert,
            private_key: args.tls_key,
            allowlist: args.allowlist,
        }
    }
}

async fn shutdown_signal() -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = signal(SignalKind::terminate())?;
        tokio::select! {
            result = tokio::signal::ctrl_c() => result,
            _ = terminate.recv() => Ok(()),
        }
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await
}

async fn serve_cloud(config: CloudConfig) -> std::io::Result<()> {
    #[cfg(unix)]
    let mut reload = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup())?;
    let mut service = start_cloud_server(config).await?;
    println!("RMTDesk cloud listening on TLS/TCP {}", service.tcp_addr);
    let stop = shutdown_signal();
    tokio::pin!(stop);
    loop {
        #[cfg(not(unix))]
        let reload = std::future::pending::<()>();
        #[cfg(unix)]
        let reload = reload.recv();
        tokio::select! {
            result = service.wait() => return result,
            result = &mut stop => {
                result?;
                service.shutdown();
                return service.wait().await;
            }
            _ = reload => {
                match service.reload_allowlist().await {
                    Ok(devices) => tracing::info!(devices, "cloud allowlist reloaded"),
                    Err(error) => tracing::warn!(%error, "cloud allowlist reload failed, prior policy remains active"),
                }
            }
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    match args.command {
        Some(CloudCommand::ServeCloud(cloud)) => {
            serve_cloud(cloud.into()).await?;
            return Ok(());
        }
        Some(CloudCommand::CheckCloud(cloud)) => {
            let config = CloudConfig::from(cloud);
            println!(
                "Cloud configuration valid for {} device(s)",
                config.validate()?
            );
            return Ok(());
        }
        None => {}
    }
    let tcp_bind: SocketAddr = args.tcp_bind.parse()?;
    let udp_bind: SocketAddr = args.udp_bind.parse()?;

    let mut running = start_server(ServerConfig {
        tcp_bind,
        udp_bind,
        auth_token: args.token,
    })
    .await?;

    println!(
        "RMTDesk Server listening on TCP {} / UDP {}",
        running.tcp_addr, running.udp_addr
    );
    println!("Press Ctrl+C to stop.");

    shutdown_signal().await?;
    running.shutdown();
    Ok(())
}
