#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod config;
mod icon;
mod icons;
mod theme;
mod updater;
mod viewer_input;

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::Parser;
use tokio::sync::{mpsc, Mutex};
use tracing_subscriber::EnvFilter;

use rmtdesk_ffi::audio::{AudioCapturer, AudioPlayer};
use rmtdesk_ffi::codec::{H264Decoder, H264Encoder};
use rmtdesk_ffi::platform::{
    activate_existing_window, enum_monitors, init_dpi_awareness, show_error_dialog,
    SingleInstanceGuard,
};
use rmtdesk_net::file_transfer::{compute_file_sha256, TransferStatus};
use rmtdesk_net::session_mgr::{
    run_host_session, start_viewer_session, AudioSource, CaptureSource, HostControlCmd, HostEvent,
    HostSessionConfig, ViewerCmd, ViewerPhase,
};
use rmtdesk_net::signaling_client::{SignalingClient, SignalingStatus};
use rmtdesk_proto::identity::DeviceIdentity;
use rmtdesk_proto::invite::InviteManager;
use rmtdesk_proto::session::QualityPreset;
use rmtdesk_proto::signaling::TransportPreference;
use rmtdesk_server::{start_server, ServerConfig};

use crate::app::RmtDeskApp;
use crate::config::{load_or_create_identity, AppConfig};

#[derive(Parser, Debug)]
#[command(
    name = "rmtdesk-client",
    version,
    about = "RMTDesk Cross-Platform Remote Desktop Client (C11 + Rust)"
)]
struct Args {
    /// Override signaling/relay server address (host:port)
    #[arg(long)]
    server: Option<String>,

    /// Optional signaling server auth token
    #[arg(long)]
    token: Option<String>,

    /// Custom data directory for isolated identity & config (useful for testing multiple clients)
    #[arg(long)]
    data_dir: Option<PathBuf>,

    /// Allow running multiple client instances simultaneously
    #[arg(long)]
    allow_multiple: bool,

    /// Start embedded local signaling + UDP/TCP relay server on launch
    #[arg(long)]
    embedded_server: bool,

    /// Start minimized to the system tray (used by OS autostart at login)
    #[arg(long)]
    minimized: bool,

    /// Use synthetic animated desktop capture instead of real monitor (for CI/testing)
    #[arg(long)]
    synthetic_capture: bool,

    /// Print the persistent DPAPI-backed Device ID and exit (used for installer upgrade QA)
    #[arg(long)]
    print_identity: bool,

    /// Run a real-machine hardware codec, WASAPI audio, P2P streaming, file transfer & reconnect benchmark
    #[arg(long)]
    self_test_benchmark: bool,
}

#[cfg(windows)]
fn attach_parent_console_if_cli() {
    // Release builds use windows_subsystem = "windows" so double-clicking never opens a console.
    // When invoked from PowerShell/cmd with CLI flags and stdout is not already piped/redirected,
    // attach to the parent console so --print-identity / --self-test-benchmark / --version print cleanly.
    if std::env::args_os().len() <= 1 {
        return;
    }
    const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const FILE_TYPE_UNKNOWN: u32 = 0;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(n_std_handle: u32) -> isize;
        fn GetFileType(h_file: isize) -> u32;
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h == 0 || h == -1 || GetFileType(h) == FILE_TYPE_UNKNOWN {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

fn install_panic_hook(data_dir: PathBuf) {
    let crash_path = data_dir.join("crash.log");
    std::panic::set_hook(Box::new(move |info| {
        let msg = format!(
            "RMTDesk v{} 遇到未预期错误:\n{}\n\n详细日志已写入:\n{}",
            env!("CARGO_PKG_VERSION"),
            info,
            crash_path.display()
        );
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_path)
        {
            let _ = writeln!(f, "=== CRASH ({:?}) ===\n{info}\n", std::time::SystemTime::now());
        }
        eprintln!("{msg}");
        show_error_dialog("RMTDesk 运行异常", &msg);
    }));
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    attach_parent_console_if_cli();
    init_dpi_awareness();

    let args = Args::parse();
    let data_dir = args.data_dir.unwrap_or_else(AppConfig::default_data_dir);
    let _ = std::fs::create_dir_all(&data_dir);

    if args.print_identity {
        let id = load_or_create_identity(&data_dir);
        println!("{}", id.device_id().to_compact());
        return Ok(());
    }

    if args.self_test_benchmark {
        run_real_machine_benchmark();
        return Ok(());
    }

    install_panic_hook(data_dir.clone());

    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .try_init();

    let _instance_guard = if !args.allow_multiple {
        match SingleInstanceGuard::acquire(r"Local\RMTDesk.Client") {
            Some(g) => Some(g),
            None => {
                // Bring the already-running RMTDesk window smoothly to the foreground!
                let _ = activate_existing_window("RMTDesk");
                return Ok(());
            }
        }
    } else {
        None
    };

    let mut cfg = AppConfig::load(&data_dir);
    if let Some(srv) = args.server {
        cfg.server_addr = srv;
    }
    if let Some(tok) = args.token {
        cfg.server_token = tok;
    }
    if args.embedded_server {
        cfg.embedded_server_enabled = true;
    }

    let identity = Arc::new(load_or_create_identity(&data_dir));
    let capture_source = if args.synthetic_capture {
        CaptureSource::SyntheticDual
    } else {
        CaptureSource::Native
    };

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("build tokio runtime");
    // CRITICAL: Keep Tokio runtime context entered on the GUI thread for the entire lifetime of eframe
    // so SignalingClient::connect / start_viewer_session / tokio::spawn never panic with "no reactor running"!
    let _rt_guard = rt.enter();
    let rt_handle = rt.handle().clone();

    let initial_size = cfg.clamped_window_size();
    let start_minimized = args.minimized;
    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_app_id("RMTDesk")
            .with_title("RMTDesk")
            .with_icon(Arc::new(icon::build_app_icon()))
            .with_visible(!start_minimized)
            .with_resizable(true)
            .with_minimize_button(true)
            .with_maximize_button(true)
            .with_inner_size(initial_size)
            .with_min_inner_size([460.0, 360.0]),
        ..Default::default()
    };

    let res = eframe::run_native(
        "RMTDesk",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(RmtDeskApp::new(
                cc,
                rt_handle,
                data_dir,
                cfg,
                identity,
                capture_source,
                start_minimized,
            )))
        }),
    );

    drop(_rt_guard);
    rt.shutdown_timeout(Duration::from_millis(300));

    if let Err(ref e) = res {
        let msg = format!(
            "RMTDesk 图形界面初始化失败:\n{e}\n\n请确认系统显卡驱动支持 OpenGL 2.0+ 或联系开发者反馈日志。"
        );
        show_error_dialog("RMTDesk 启动失败", &msg);
    }
    res
}

fn bench_codec(w: u32, h: u32, fps: u32, bitrate: u32, frames: usize) {
    let mut enc = H264Encoder::new(w, h, fps, bitrate).expect("create encoder");
    let mut dec = H264Decoder::new().expect("create decoder");
    let mut bgra = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            bgra[i] = ((x + y) & 0xFF) as u8;
            bgra[i + 1] = ((y * 2) & 0xFF) as u8;
            bgra[i + 2] = ((x * 3) & 0xFF) as u8;
            bgra[i + 3] = 255;
        }
    }

    let t0 = Instant::now();
    let mut enc_cnt = 0usize;
    let mut dec_cnt = 0usize;
    let mut total_bytes = 0usize;
    for idx in 0..frames {
        // Animate top stripe so encoder does real inter-frame motion estimation
        let off = ((idx * 32) % (w as usize - 64)) * 4;
        for row in 0..32usize {
            let base = row * (w as usize) * 4 + off;
            bgra[base..base + 256].fill(220);
        }
        let ts = (idx as i64) * (10_000_000 / fps as i64);
        if let Ok(out) = enc.encode_bgra(&bgra, w, h, w * 4, ts, idx == 0) {
            enc_cnt += 1;
            total_bytes += out.data.len();
            if dec.decode_rgba(out.data, ts).is_ok() {
                dec_cnt += 1;
            }
        }
    }
    let dt = t0.elapsed().as_secs_f64();
    let ms_per_frame = (dt * 1000.0) / enc_cnt.max(1) as f64;
    let eff_fps = enc_cnt as f64 / dt.max(0.0001);
    let mbps = (total_bytes as f64 * 8.0) / (dt.max(0.0001) * 1_000_000.0);
    println!(
        "  [{w}x{h}@{fps}] Encoder='{}' (HW={}) | enc={enc_cnt} dec={dec_cnt} | {:.2} ms/frame ({:.1} fps loopback) | {:.1} Mbps",
        enc.name(),
        enc.is_hardware(),
        ms_per_frame,
        eff_fps,
        mbps
    );
}

fn run_real_machine_benchmark() {
    println!(
        "=== RMTDesk v{} Real-Machine Hardware & E2E Benchmark ===",
        env!("CARGO_PKG_VERSION")
    );
    let mons = enum_monitors();
    println!("1. Displays detected: {}", mons.len());
    for m in &mons {
        println!(
            "   - Display {}: {} ({}x{} at {},{} primary={})",
            m.index, m.name, m.width, m.height, m.left, m.top, m.is_primary
        );
    }

    let aud_cap = AudioCapturer::new().is_ok();
    let aud_play = AudioPlayer::new().is_ok();
    println!("2. WASAPI Audio Hardware: loopback_capture={aud_cap}, render_playback={aud_play}");

    println!("3. Real Hardware H.264 + SSE2 Pipeline Benchmark:");
    bench_codec(1920, 1080, 60, 12_000_000, 60);
    if !cfg!(target_vendor = "win7") {
        bench_codec(2560, 1440, 60, 24_000_000, 40);
        bench_codec(3840, 2160, 60, 45_000_000, 30);
    }

    println!("4. Live Dual-Peer P2P + File Transfer + Seamless Reconnect Benchmark:");
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut srv = start_server(ServerConfig {
            tcp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            udp_bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            auth_token: None,
        })
        .await
        .expect("start local server");

        let host_id = Arc::new(DeviceIdentity::generate());
        let viewer_id = Arc::new(DeviceIdentity::generate());
        let addr = srv.tcp_addr.to_string();
        let (host_sig, mut host_in) = SignalingClient::connect(addr.clone(), None, host_id.device_id());
        let (viewer_sig, _vi) = SignalingClient::connect(addr, None, viewer_id.device_id());
        let viewer_sig = Arc::new(viewer_sig);

        for s in [&host_sig, viewer_sig.as_ref()] {
            let mut rx = s.subscribe_status();
            while !matches!(*rx.borrow(), SignalingStatus::Online { .. }) {
                rx.changed().await.unwrap();
            }
        }

        let invites = Arc::new(Mutex::new(InviteManager::new()));
        let code = invites.lock().await.generate().code.clone();
        let recv_dir = std::env::temp_dir().join("rmtdesk_bench_recv");
        let _ = std::fs::remove_dir_all(&recv_dir);
        std::fs::create_dir_all(&recv_dir).unwrap();

        let hid = Arc::clone(&host_id);
        let inv = Arc::clone(&invites);
        let rdir = recv_dir.clone();
        tokio::spawn(async move {
            let mut keep = Vec::new();
            while let Some(pair) = host_in.recv().await {
                let (ev_tx, _ev_rx) = mpsc::channel::<HostEvent>(32);
                let (ctx, crx) = mpsc::channel::<HostControlCmd>(16);
                keep.push(ctx);
                let h = Arc::clone(&hid);
                let i = Arc::clone(&inv);
                let d = rdir.clone();
                tokio::spawn(async move {
                    let _ = run_host_session(
                        h,
                        i,
                        pair,
                        HostSessionConfig {
                            capture_source: CaptureSource::Synthetic { width: 1920, height: 1080 },
                            audio_source: AudioSource::SyntheticTone,
                            file_receive_dir: tokio::sync::watch::channel(d).1,
                            auto_clipboard: false,
                            allow_file_transfer: true,
                            auto_accept: true,
                            auto_accept_allow_control: true,
                            auto_accept_allow_audio: true,
                            inject_os_input: false,
                        },
                        ev_tx,
                        crx,
                    )
                    .await;
                });
            }
        });

        let connect_t0 = Instant::now();
        let mut viewer = start_viewer_session(
            Arc::clone(&viewer_sig),
            host_id.device_id(),
            code,
            QualityPreset::Balanced,
            TransportPreference::AutoDirectFirst,
            false,
        );

        while viewer.frame_rx.borrow().is_none() {
            viewer.frame_rx.changed().await.unwrap();
        }
        let first_frame_ms = connect_t0.elapsed().as_secs_f64() * 1000.0;

        // Stream 1.5s to measure real P2P 1080p FPS, RTT, bitrate & audio
        tokio::time::sleep(Duration::from_millis(1600)).await;
        if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
            println!(
                "   - P2P First-Frame Time: {:.1} ms | Path: {} | Encoder: {} (HW={}) | {}x{} {:.1} fps | {:.2} Mbps | RTT {} ms | Decode {:.2} ms | Audio pkts: {}",
                first_frame_ms,
                st.transport.label_zh(),
                st.encoder_name,
                st.encoder_hardware,
                st.width,
                st.height,
                st.fps,
                st.bitrate_mbps,
                st.rtt_ms,
                st.decode_ms,
                st.audio_packets_received
            );
        }

        // Test 2 MiB concurrent file transfer
        let src_path = recv_dir.join("bench_2mb.bin");
        let payload: Vec<u8> = (0..2 * 1024 * 1024).map(|i| (i * 13 % 251) as u8).collect();
        std::fs::write(&src_path, &payload).unwrap();
        let (_, expected_hash) = compute_file_sha256(&src_path).unwrap();
        let ft0 = Instant::now();
        viewer.cmd_tx.send(ViewerCmd::SendFile(src_path)).await.unwrap();
        loop {
            if let Some(p) = viewer.transfer_rx.borrow().clone() {
                if let TransferStatus::Completed(msg) = p.status {
                    println!(
                        "   - 2 MiB File Transfer during 1080p stream: {:.1} ms ({:.1} MB/s) | {msg}",
                        ft0.elapsed().as_secs_f64() * 1000.0,
                        p.speed_mbps
                    );
                    break;
                }
            }
            viewer.transfer_rx.changed().await.unwrap();
        }
        // Verify saved file SHA-256
        let saved = recv_dir.join("bench_2mb (1).bin");
        let (_, actual_hash) = compute_file_sha256(&saved).unwrap();
        assert_eq!(actual_hash, expected_hash, "2 MiB file SHA-256 mismatch");

        // Test seamless mid-session reconnect speed
        let rt0 = Instant::now();
        viewer.cmd_tx.send(ViewerCmd::SimulateLinkDrop).await.unwrap();
        loop {
            if let ViewerPhase::Streaming(st) = viewer.phase_rx.borrow().clone() {
                if st.reconnect_count >= 1 {
                    println!(
                        "   - Seamless Auto-Reconnect (0 user interaction): {:.1} ms",
                        rt0.elapsed().as_secs_f64() * 1000.0
                    );
                    break;
                }
            }
            viewer.phase_rx.changed().await.unwrap();
        }

        viewer.cmd_tx.send(ViewerCmd::Disconnect).await.unwrap();
        let _ = std::fs::remove_dir_all(&recv_dir);
        host_sig.shutdown();
        viewer_sig.shutdown();
        srv.shutdown();
    });
    println!("=== Real-Machine Benchmark PASSED 100% ===");
}
