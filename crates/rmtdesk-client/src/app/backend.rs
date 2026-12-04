use super::*;

pub(super) struct HostDispatcherDeps {
    pub(super) identity: Arc<DeviceIdentity>,
    pub(super) invites: Arc<Mutex<InviteManager>>,
    pub(super) capture_source: CaptureSource,
    pub(super) host_ctrl_slot: Arc<StdMutex<Option<mpsc::Sender<HostControlCmd>>>>,
    pub(super) viewer_active_flag: Arc<AtomicBool>,
    pub(super) host_prefs: Arc<StdMutex<HostRuntimePrefs>>,
    pub(super) file_receive_dir_rx: watch::Receiver<PathBuf>,
    pub(super) file_permission_rx: watch::Receiver<bool>,
    pub(super) ctx: egui::Context,
    pub(super) ui_events: std::sync::mpsc::Sender<HostEvent>,
}

pub(super) struct HostDispatcher {
    task: tokio::task::JoinHandle<()>,
    accepting: Arc<AtomicBool>,
}

impl Drop for HostDispatcher {
    fn drop(&mut self) {
        self.accepting.store(false, Ordering::SeqCst);
        self.task.abort();
    }
}

pub(super) fn spawn_host_background_dispatcher(
    rt: &TokioHandle,
    mut pair_rx_async: mpsc::Receiver<IncomingPairInfo>,
    deps: HostDispatcherDeps,
) -> HostDispatcher {
    let rt_inner = rt.clone();
    let accepting = Arc::new(AtomicBool::new(true));
    let active = Arc::clone(&accepting);
    let task = rt.spawn(async move {
        while let Some(pair) = pair_rx_async.recv().await {
            let (ev_tx, mut ev_rx) = mpsc::channel::<HostEvent>(64);
            let (ctrl_tx, ctrl_rx) = mpsc::channel::<HostControlCmd>(32);
            {
                let Ok(mut slot) = deps.host_ctrl_slot.lock() else {
                    continue;
                };
                if !active.load(Ordering::SeqCst) {
                    break;
                }
                if slot.is_some() || deps.viewer_active_flag.load(Ordering::SeqCst) {
                    continue;
                }
                *slot = Some(ctrl_tx.clone());
            }

            let prefs = deps
                .host_prefs
                .lock()
                .map(|g| *g)
                .unwrap_or(HostRuntimePrefs {
                    auto_clipboard: true,
                    share_audio_default: true,
                });
            let native_capture = matches!(deps.capture_source, CaptureSource::Native);
            let cfg = HostSessionConfig {
                capture_source: deps.capture_source,
                audio_source: if native_capture {
                    AudioSource::NativeLoopback
                } else {
                    AudioSource::SyntheticTone
                },
                file_receive_dir: deps.file_receive_dir_rx.clone(),
                auto_clipboard: prefs.auto_clipboard,
                allow_file_transfer: false,
                live_file_permission: Some(deps.file_permission_rx.clone()),
                auto_accept: false,
                auto_accept_allow_control: true,
                auto_accept_allow_audio: prefs.share_audio_default,
                inject_os_input: native_capture,
            };

            let ui_events = deps.ui_events.clone();
            let ctx = deps.ctx.clone();
            let slot = Arc::clone(&deps.host_ctrl_slot);
            let id = Arc::clone(&deps.identity);
            let invites = Arc::clone(&deps.invites);
            rt_inner.spawn(async move {
                let forward = async {
                    while let Some(event) = ev_rx.recv().await {
                        if matches!(event, HostEvent::IncomingConsent(_)) {
                            let _ = window_set_visible(MAIN_WIN_TITLE, true);
                        }
                        let _ = ui_events.send(event);
                        ctx.request_repaint();
                    }
                };
                let (outcome, ()) = tokio::join!(
                    run_host_session(id, invites, pair, cfg, ev_tx, ctrl_rx),
                    forward,
                );
                if let Err(error) = outcome {
                    tracing::debug!(%error, "incoming session failed");
                }
                if let Ok(mut slot) = slot.lock() {
                    if slot
                        .as_ref()
                        .is_some_and(|current| current.same_channel(&ctrl_tx))
                    {
                        *slot = None;
                    }
                }
                ctx.request_repaint();
            });
        }
    });
    HostDispatcher { task, accepting }
}

pub(super) fn spawn_embedded_server(
    rt: &TokioHandle,
    port: u16,
    token: &str,
) -> tokio::task::JoinHandle<()> {
    let bind = SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port);
    let cfg = ServerConfig {
        tcp_bind: bind,
        udp_bind: bind,
        auth_token: non_empty_opt(token),
    };
    rt.spawn(async move {
        let mut delay = Duration::from_secs(2);
        loop {
            match start_server(cfg.clone()).await {
                Ok(_server) => {
                    // Dropping the service on task cancellation closes its listeners.
                    std::future::pending::<()>().await;
                    return;
                }
                Err(error) => tracing::debug!(%error, port, "embedded service will retry"),
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_secs(30));
        }
    })
}
