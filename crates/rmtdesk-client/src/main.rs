#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod benchmark;
mod config;
mod connection_form;
mod i18n;
mod icon;
mod icons;
mod theme;
mod updater;
mod viewer_input;

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use clap::Parser;
use tracing_subscriber::{
    fmt::{
        format::Writer,
        time::{FormatTime, SystemTime as UtcLogClock},
    },
    EnvFilter,
};

use rmtdesk_ffi::platform::{
    activate_existing_window, init_dpi_awareness, show_error_dialog, SingleInstanceGuard,
};
use rmtdesk_net::session_mgr::CaptureSource;

use crate::app::RmtDeskApp;
use crate::config::{load_or_create_identity, AppConfig};
use crate::i18n::{text, Language};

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

    /// Print the device's public Ed25519 key for cloud enrollment.
    #[arg(long)]
    print_device_public_key: bool,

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

fn rotate_log_if_over(path: &Path, old_path: &Path, max_bytes: u64) {
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.len() > max_bytes {
            let _ = std::fs::remove_file(old_path);
            let _ = std::fs::rename(path, old_path);
        }
    }
}

fn init_logging(data_dir: &Path) {
    let log_path = data_dir.join("rmtdesk.log");
    let old_path = data_dir.join("rmtdesk.log.old");
    rotate_log_if_over(&log_path, &old_path, 2 * 1024 * 1024);

    let make_filter =
        || EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    match std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        Ok(file) => {
            if tracing_subscriber::fmt()
                .with_env_filter(make_filter())
                .with_ansi(false)
                .with_writer(std::sync::Mutex::new(file))
                .try_init()
                .is_err()
            {
                let _ = tracing_subscriber::fmt()
                    .with_env_filter(make_filter())
                    .try_init();
            }
        }
        Err(_) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(make_filter())
                .try_init();
        }
    }
}

fn utc_log_timestamp() -> String {
    let mut timestamp = String::new();
    // Reuse the same ISO 8601 UTC clock as the regular tracing logs.
    let _ = UtcLogClock.format_time(&mut Writer::new(&mut timestamp));
    timestamp
}

fn install_panic_hook(data_dir: PathBuf, language: Language) {
    static PANIC_DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);
    let crash_path = data_dir.join("crash.log");
    let old_crash_path = data_dir.join("crash.log.old");
    std::panic::set_hook(Box::new(move |info| {
        let bt = std::backtrace::Backtrace::force_capture();
        tracing::error!(panic = %info, backtrace = %bt, "unhandled panic");

        rotate_log_if_over(&crash_path, &old_crash_path, 512 * 1024);
        let msg = text!(
            language,
            UnexpectedCrash,
            env!("CARGO_PKG_VERSION"),
            info,
            crash_path.display()
        );
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&crash_path)
        {
            let _ = writeln!(
                f,
                "=== CRASH ({}) ===\n{info}\n\nBacktrace:\n{bt}\n",
                utc_log_timestamp()
            );
        }
        eprintln!("{msg}");
        if !PANIC_DIALOG_SHOWN.swap(true, Ordering::SeqCst) {
            show_error_dialog(text!(language, CrashTitle), &msg);
        }
    }));
}

#[cfg(test)]
#[test]
fn crash_timestamps_carry_an_explicit_utc_offset() {
    let stamp = utc_log_timestamp();
    assert!(stamp.contains('T') && stamp.ends_with('Z'), "{stamp}");
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    attach_parent_console_if_cli();
    init_dpi_awareness();

    let args = Args::parse();
    let custom_dir = args.data_dir.is_some();
    let data_dir = args.data_dir.unwrap_or_else(AppConfig::default_data_dir);
    let _ = std::fs::create_dir_all(&data_dir);

    if args.print_identity {
        let id = load_or_create_identity(&data_dir);
        println!("{}", id.device_id().to_compact());
        return Ok(());
    }

    if args.print_device_public_key {
        let identity = load_or_create_identity(&data_dir);
        println!("{}", identity.public_key_hex());
        return Ok(());
    }

    if args.self_test_benchmark {
        benchmark::run_real_machine_benchmark();
        return Ok(());
    }

    init_logging(&data_dir);

    let (mut cfg, recovered_backup) = AppConfig::load_with_status(&data_dir);
    let config_recovered = recovered_backup.is_some();
    let startup_language = cfg.language;
    install_panic_hook(data_dir.clone(), startup_language);

    let _instance_guard = if !args.allow_multiple {
        let lock_name = if custom_dir {
            let mut hasher = DefaultHasher::new();
            data_dir.to_string_lossy().to_lowercase().hash(&mut hasher);
            format!(r"Local\RMTDesk.Client.{:016x}", hasher.finish())
        } else {
            r"Local\RMTDesk.Client".to_string()
        };
        match SingleInstanceGuard::acquire(&lock_name) {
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

    if let Some(srv) = args.server {
        // Preserve the old CLI behavior when a token was already configured.
        let token = args.token.unwrap_or_else(|| cfg.server_token.clone());
        cfg.use_shared_server(srv, token);
    } else {
        if args.embedded_server {
            cfg.use_embedded_server();
        }
        if let Some(tok) = args.token {
            cfg.server_token = tok;
        }
    }

    let identity = Arc::new(load_or_create_identity(&data_dir));
    let capture_source = if args.synthetic_capture {
        CaptureSource::SyntheticDual
    } else {
        CaptureSource::Native
    };

    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            show_error_dialog(text!(startup_language, StartupError), &e.to_string());
            return Ok(());
        }
    };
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
                config_recovered,
            )))
        }),
    );

    drop(_rt_guard);
    rt.shutdown_timeout(Duration::from_millis(300));

    if let Err(ref e) = res {
        let msg = text!(startup_language, GraphicsError, e = e);
        show_error_dialog(text!(startup_language, StartupError), &msg);
    }
    res
}
