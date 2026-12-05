use std::net::{IpAddr, SocketAddr};

use rmtdesk_net::cloud::{is_cloud_address, normalize_cloud_address};
use rmtdesk_net::signaling_client::{probe_server_with_identity, ServerProbeError};
use rmtdesk_proto::signaling::DEFAULT_SERVER_PORT;
use tokio::sync::oneshot;

use super::*;
use crate::theme::{CONTROL, FIELD, SM, SMALL_TEXT, XS};

pub(super) struct ServiceSetup {
    address: String,
    token: String,
    error: Option<String>,
    pending: Option<PendingCheck>,
}

struct PendingCheck {
    address: String,
    token: String,
    result: oneshot::Receiver<Result<(), ServerProbeError>>,
}

impl ServiceSetup {
    fn new(config: &AppConfig) -> Self {
        let shared = !config.uses_embedded_server();
        Self {
            address: if shared {
                config.server_addr.clone()
            } else {
                String::new()
            },
            token: if shared {
                config.server_token.clone()
            } else {
                String::new()
            },
            error: None,
            pending: None,
        }
    }
}

impl RmtDeskApp {
    pub(super) fn service_check_pending(&self) -> bool {
        self.service_setup
            .as_ref()
            .is_some_and(|setup| setup.pending.is_some())
    }

    pub(super) fn render_service_setup(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        p: Palette,
    ) {
        let language = self.config.language;
        let mut setup = self
            .service_setup
            .take()
            .unwrap_or_else(|| ServiceSetup::new(&self.config));
        let shared = !self.config.uses_embedded_server();
        let mut apply = false;
        let mut restore_local = false;
        surface_card(p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), CONTROL),
                Layout::right_to_left(Align::Center),
                |ui| {
                    if shared {
                        let (dot, label, bg, fg) = self.signaling_badge_info(p);
                        status_pill(ui, dot, label, bg, fg);
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        card_header(
                            ui,
                            p,
                            Icon::Network,
                            text!(language, PublicNetworkAccess),
                            None,
                        );
                    });
                },
            );
            ui.add_space(XS);
            ui.label(
                RichText::new(text!(language, SharedServiceHint))
                    .size(SMALL_TEXT)
                    .color(p.text_secondary),
            );
            ui.add_space(SM);

            let testing = setup.pending.is_some();
            ui.add_enabled_ui(!testing, |ui| {
                let width = ui.available_width().min(460.0);
                ui.label(text!(language, SharedServiceAddress));
                if compact_input(
                    ui,
                    p,
                    "remote_service_address",
                    &mut setup.address,
                    "tls://rmt.example.com:443",
                    width,
                    false,
                )
                .changed()
                {
                    setup.error = None;
                }
                ui.add_space(XS);
                if !is_cloud_address(&setup.address) && !setup.address.trim().is_empty() {
                    ui.label(text!(language, SharedServiceToken));
                    if compact_input(
                        ui,
                        p,
                        "remote_service_token",
                        &mut setup.token,
                        text!(language, SharedServiceTokenHint),
                        width,
                        true,
                    )
                    .changed()
                    {
                        setup.error = None;
                    }
                } else {
                    ui.label(
                        RichText::new(text!(language, CloudAddressHelp))
                            .size(12.0)
                            .color(p.text_secondary),
                    );
                    if icon_pill_button(
                        ui,
                        p,
                        Icon::Copy,
                        text!(language, CopyDevicePublicKey),
                        false,
                    )
                    .clicked()
                    {
                        let _ = clipboard_set_text(&self.identity.public_key_hex());
                    }
                }

                ui.add_space(SM);
                ui.horizontal_wrapped(|ui| {
                    apply = primary_button(
                        ui,
                        p,
                        Some(Icon::Check),
                        text!(language, CheckAndConnectService),
                        Vec2::new(142.0, FIELD),
                    )
                    .clicked();
                    if shared {
                        restore_local =
                            secondary_button(ui, p, text!(language, UseLocalService), FIELD)
                                .clicked();
                    }
                });
            });
            if testing {
                ui.add_space(XS);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(text!(language, CheckingSharedService));
                });
            }
            if let Some(error) = &setup.error {
                ui.add_space(XS);
                ui.label(RichText::new(error).size(12.0).color(p.danger_text));
            }
        });

        if apply {
            self.start_service_check(ctx, &mut setup);
        } else if restore_local {
            match self.apply_service(ctx, None) {
                Ok(()) => return,
                Err(error) => setup.error = Some(error.into()),
            }
        }
        self.service_setup = Some(setup);
    }

    fn start_service_check(&self, ctx: &egui::Context, setup: &mut ServiceSetup) {
        let language = self.config.language;
        setup.error = None;
        let Some(address) = normalize_shared_address(&setup.address) else {
            setup.error = Some(text!(language, InvalidSharedServiceAddress).into());
            return;
        };
        let token = if is_cloud_address(&address) {
            String::new()
        } else {
            setup.token.trim().to_owned()
        };
        if token.len() > 1024 {
            setup.error = Some(text!(language, SharedServiceTokenTooLong).into());
            return;
        }
        if self.service_change_busy() {
            setup.error = Some(text!(language, ServiceChangeBusy).into());
            return;
        }

        let proxy = self.config.proxy_mode;
        let check_address = address.clone();
        let check_token = non_empty_opt(&token);
        let identity = Arc::clone(&self.identity);
        let (mut sender, result) = oneshot::channel();
        let ctx = ctx.clone();
        self.rt.spawn(async move {
            tokio::select! {
                _ = sender.closed() => {}
                outcome = probe_server_with_identity(&check_address, check_token, &identity, proxy) => {
                    let _ = sender.send(outcome);
                    ctx.request_repaint();
                }
            }
        });
        setup.pending = Some(PendingCheck {
            address,
            token,
            result,
        });
    }

    pub(super) fn poll_service_check(&mut self, ctx: &egui::Context) {
        if self.nav_tab != NavTab::Settings || self.settings_tab != SettingsTab::Network {
            self.service_setup = None;
            return;
        }
        let Some(mut setup) = self.service_setup.take() else {
            return;
        };
        if let Some(mut pending) = setup.pending.take() {
            use oneshot::error::TryRecvError;
            match pending.result.try_recv() {
                Ok(Ok(())) => match self.apply_service(ctx, Some((pending.address, pending.token)))
                {
                    Ok(()) => return,
                    Err(error) => setup.error = Some(error.into()),
                },
                Ok(Err(ServerProbeError::Unauthorized)) => {
                    let language = self.config.language;
                    setup.error = Some(
                        if is_cloud_address(&pending.address) {
                            text!(language, CloudEnrollmentRequired)
                        } else {
                            text!(language, SharedServiceDenied)
                        }
                        .into(),
                    );
                }
                Ok(Err(ServerProbeError::Tls)) => {
                    setup.error = Some(text!(self.config.language, CloudTlsFailed).into());
                }
                Ok(Err(ServerProbeError::InvalidResponse)) => {
                    setup.error =
                        Some(text!(self.config.language, SharedServiceBadResponse).into());
                }
                Ok(Err(ServerProbeError::Unreachable)) | Err(TryRecvError::Closed) => {
                    setup.error =
                        Some(text!(self.config.language, SharedServiceUnreachable).into());
                }
                Err(TryRecvError::Empty) => setup.pending = Some(pending),
            }
        }
        self.service_setup = Some(setup);
    }

    fn service_change_busy(&self) -> bool {
        self.viewer.is_some()
            || self
                .host_ctrl_slot
                .lock()
                .map_or(true, |slot| slot.is_some())
    }

    fn apply_service(
        &mut self,
        ctx: &egui::Context,
        shared: Option<(String, String)>,
    ) -> Result<(), &'static str> {
        let language = self.config.language;
        // Keep the old dispatcher from reserving an incoming session during the commit.
        // Cancellation alone cannot interrupt a task synchronously waiting for this lock.
        let host_slot = Arc::clone(&self.host_ctrl_slot);
        let _admission = host_slot
            .lock()
            .ok()
            .filter(|slot| slot.is_none() && self.viewer.is_none())
            .ok_or(text!(language, ServiceChangeBusy))?;
        if self.pending_consent.is_some() {
            return Err(text!(language, ServiceChangeBusy));
        }
        let mut next = self.config.clone();
        if let Some((address, token)) = shared {
            next.use_shared_server(address, token);
        } else {
            next.use_embedded_server();
        }
        next.try_save(&self.data_dir)
            .map_err(|_| text!(language, SaveFailed))?;

        if next.uses_embedded_server() {
            if self.embedded_server_task.is_none() {
                self.embedded_server_task = Some(spawn_embedded_server(
                    &self.rt,
                    next.embedded_server_port,
                    &next.server_token,
                ));
            }
        } else if let Some(task) = self.embedded_server_task.take() {
            task.abort();
        }
        self.config = next;
        self.connection_form.error = None;
        self.reconnect_signaling(ctx);
        Ok(())
    }
}

fn normalize_shared_address(raw: &str) -> Option<String> {
    if is_cloud_address(raw) {
        return normalize_cloud_address(raw);
    }
    fn usable_ip(ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V6(ip) => ip
                .to_ipv4_mapped()
                .map(IpAddr::V4)
                .unwrap_or(IpAddr::V6(ip)),
            ipv4 => ipv4,
        };
        !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_multicast()
            && !matches!(ip, IpAddr::V4(ip) if ip.is_broadcast())
    }

    let address = raw.trim();
    if address.is_empty() || address.len() > 260 {
        return None;
    }
    if let Ok(socket) = address.parse::<SocketAddr>() {
        return (socket.port() != 0 && usable_ip(socket.ip())).then(|| socket.to_string());
    }
    let bare_ip = address
        .strip_prefix('[')
        .and_then(|addr| addr.strip_suffix(']'))
        .unwrap_or(address);
    if let Ok(ip) = bare_ip.parse::<IpAddr>() {
        return usable_ip(ip).then(|| SocketAddr::new(ip, DEFAULT_SERVER_PORT).to_string());
    }

    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) => (host, port.parse::<u16>().ok().filter(|p| *p > 0)?),
        None => (address, DEFAULT_SERVER_PORT),
    };
    let host = host.trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost")
        || host.len() > 253
        || host.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    let valid = host.split('.').all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    valid.then(|| format!("{}:{port}", host.to_ascii_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::normalize_shared_address;

    #[test]
    fn shared_address_accepts_dns_ipv4_ipv6_and_defaults_the_port() {
        for (input, expected) in [
            (" rmt.EXAMPLE.com ", "rmt.example.com:21116"),
            ("rmt.example.com:443", "rmt.example.com:443"),
            ("10.20.30.40", "10.20.30.40:21116"),
            ("2001:db8::2", "[2001:db8::2]:21116"),
            ("[2001:db8::2]:3443", "[2001:db8::2]:3443"),
        ] {
            assert_eq!(normalize_shared_address(input).as_deref(), Some(expected));
        }
    }

    #[test]
    fn shared_address_rejects_loopback_bind_addresses_and_invalid_authorities() {
        for address in [
            "127.0.0.1:21116",
            "localhost.",
            "127.0.0.1.:21116",
            "127.1",
            "[::1]",
            "[::ffff:127.0.0.1]:21116",
            "0.0.0.0",
            "255.255.255.255",
            "rmt.example.com:0",
            "rmt.example.com:65536",
            "https://rmt.example.com",
            "user@rmt.example.com",
            "rmt.example.com:21116/path",
            "-host.example.com",
        ] {
            assert_eq!(normalize_shared_address(address), None);
        }
    }
}
