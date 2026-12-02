use std::net::SocketAddr;

use clap::Parser;
use tracing_subscriber::EnvFilter;
use rmtdesk_proto::signaling::DEFAULT_SERVER_PORT;
use rmtdesk_server::{start_server, ServerConfig};

#[derive(Parser, Debug)]
#[command(
    name = "rmtdesk-server",
    version,
    about = "RMTDesk Signaling, NAT Introducer & Zero-Knowledge Relay Server"
)]
struct Args {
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")))
        .init();

    let args = Args::parse();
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

    tokio::signal::ctrl_c().await?;
    running.shutdown();
    Ok(())
}
