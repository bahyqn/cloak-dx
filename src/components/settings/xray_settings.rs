use std::sync::Arc;

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::components::select::{Select, SelectOption};
use crate::components::signal_ext::SignalWriteExt;
use crate::i18n::I18n;
use crate::services::{
    database::Database,
    proxy_core::{last_dynamic_xray_ports, local_lan_ipv4, ProxyCoreService},
    xray_settings::{
        validate_bypass_list, validate_outbound_rules, XraySettings, DEFAULT_LAN_HTTP_PORT,
        DEFAULT_LAN_SOCKS_PORT, DOMAIN_STRATEGIES, FAKE_DNS_POOL_SIZE_OPTIONS, LOG_LEVELS,
        MUX_CONCURRENCY_OPTIONS, MUX_PROXY_UDP443_OPTIONS, MUX_XUDP_CONCURRENCY_OPTIONS,
        REMOTE_DNS_PRESETS, TCP_CONGESTION_OPTIONS, TUN_MTU_OPTIONS,
    },
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum XraySettingsSection {
    General,
    Routing,
    Dns,
    Tun,
    Advanced,
}

impl XraySettingsSection {
    /// Sections with their own tab. General is shown next to the Preferences
    /// card in the shared General tab, and belongs to Xray only like the rest.
    pub(super) const TABS: &'static [Self] = &[Self::Routing, Self::Dns, Self::Tun, Self::Advanced];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Routing => "Routing",
            Self::Dns => "DNS",
            Self::Tun => "TUN",
            Self::Advanced => "Advanced",
        }
    }

    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::General => "fa-solid fa-sliders",
            Self::Routing => "fa-solid fa-route",
            Self::Dns => "fa-solid fa-server",
            Self::Tun => "fa-solid fa-network-wired",
            Self::Advanced => "fa-solid fa-gears",
        }
    }
}

/// Xray options that apply to every config the app generates.
///
/// Each control saves immediately. If a core is running it is restarted in the
/// background with the new config, so changes take effect without restarting
/// the application or reconnecting manually.
#[component]
pub(super) fn XraySettingsPanel(section: XraySettingsSection) -> Element {
    let database = use_context::<Arc<Database>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let i18n = use_context::<I18n>();
    let mut settings = use_signal(|| XraySettings::load(&database));
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut add_bypass_rule_open = use_signal(|| false);
    let mut bypass_rule_input = use_signal(String::new);
    let mut bypass_rule_error = use_signal(String::new);
    let mut add_outbound_rule_open = use_signal(|| false);
    let mut outbound_rule_input = use_signal(String::new);
    let mut outbound_rule_error = use_signal(String::new);
    let mut fake_dns_authorized_state =
        use_signal(crate::services::proxy_core::fake_dns_authorized);
    let arch_linux = crate::services::proxy_core::is_arch_linux();
    // The core can be restarted from another page while this panel stays open.
    // Polling the snapshot into a signal keeps the dynamic ports shown below in
    // sync with what the core is actually bound to.
    let mut core_status = use_signal(|| proxy_core.status());
    let status_probe = Arc::clone(&proxy_core);
    use_future(move || {
        let status_probe = Arc::clone(&status_probe);
        async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let next = status_probe.status();
                if core_status() != next {
                    core_status.set_if_alive(next);
                }
            }
        }
    });
    // Other devices need this machine's network address, not loopback.
    let lan_address = local_lan_ipv4();

    let persist_database = Arc::clone(&database);
    let persist_core = Arc::clone(&proxy_core);
    let persist = EventHandler::new(move |next: XraySettings| {
        if busy() {
            return;
        }
        let previous = settings();
        busy.set_if_alive(true);
        status.set_if_alive(
            if persist_core.status().running {
                i18n.t("Applying changes to the running core...")
            } else {
                i18n.t("Saving...")
            }
            .to_string(),
        );
        let database = Arc::clone(&persist_database);
        let proxy_core = Arc::clone(&persist_core);
        let status_core = Arc::clone(&persist_core);
        let blocking_previous = previous.clone();
        let blocking_next = next.clone();
        spawn_forever(async move {
            // Saving a setting that requires a restart can wait for the core
            // to bind its ports; keep that off the render thread.
            let outcome = tokio::task::spawn_blocking(move || {
                proxy_core.apply_settings(&database, &blocking_previous, &blocking_next)
            })
            .await;
            match outcome {
                Ok(Ok(message)) => {
                    settings.set_if_alive(next);
                    status.set_if_alive(message);
                }
                Ok(Err(message)) => {
                    // `apply_settings` already restored the previous values on
                    // disk when the restarted core refused the new config.
                    settings.set_if_alive(previous);
                    status.set_if_alive(message);
                }
                Err(error) => {
                    settings.set_if_alive(previous);
                    status.set_if_alive(error.to_string());
                }
            }
            // A restart may have bound a new dynamic port; show it right away
            // instead of waiting for the next poll.
            core_status.set_if_alive(status_core.status());
            busy.set_if_alive(false);
        });
    });

    let grant_database = Arc::clone(&database);
    let grant_core = Arc::clone(&proxy_core);

    let current = settings();
    let core = core_status();
    let core_running = core.running;
    // While the core is stopped the last active ports are unknown, so show the
    // defaults that the next start will prefer.
    let lan_socks_port = core.lan_socks_port.unwrap_or(DEFAULT_LAN_SOCKS_PORT);
    let lan_http_port = core.lan_http_port.unwrap_or(DEFAULT_LAN_HTTP_PORT);
    let xray_running = core_running && core.engine.as_deref() == Some("xray");
    // Dynamic mode owns the ports: show the port the running core actually
    // bound, and keep showing the last remembered one while it is stopped.
    let (last_dynamic_socks_port, last_dynamic_http_port) = last_dynamic_xray_ports(&database);
    let socks_port = if current.dynamic_local_ports {
        core.socks_port
            .filter(|_| xray_running)
            .or(last_dynamic_socks_port)
            .unwrap_or(current.local_socks_port)
    } else {
        current.local_socks_port
    };
    let http_port = if current.dynamic_local_ports {
        core.http_port
            .filter(|_| xray_running)
            .or(last_dynamic_http_port)
            .unwrap_or(current.local_http_port)
    } else {
        current.local_http_port
    };
    let lan_host = lan_address
        .map(|address| address.to_string())
        .unwrap_or_else(|| i18n.t("LAN IP").to_string());
    let lan_username = current.lan_username.trim();
    let lan_auth_enabled = !lan_username.is_empty() && !current.lan_password.is_empty();
    let lan_auth_partial = !lan_username.is_empty() != !current.lan_password.is_empty();
    let heading = match section {
        XraySettingsSection::General => "Xray-core · General",
        XraySettingsSection::Routing => "Xray-core · Routing",
        XraySettingsSection::Dns => "Xray-core · DNS",
        XraySettingsSection::Tun => "Xray-core · TUN",
        XraySettingsSection::Advanced => "Xray-core · Advanced",
    };
    let icon = match section {
        XraySettingsSection::General => "fa-solid fa-sliders",
        XraySettingsSection::Routing => "fa-solid fa-route",
        XraySettingsSection::Dns => "fa-solid fa-server",
        XraySettingsSection::Tun => "fa-solid fa-network-wired",
        XraySettingsSection::Advanced => "fa-solid fa-gears",
    };
    // The modal's gutter shows one number per visual line, including a
    // trailing empty line after the final newline, color-coded by validity.
    let bypass_rule_value = bypass_rule_input();
    let bypass_rule_statuses = rule_line_statuses(&bypass_rule_value, |line| {
        validate_bypass_list(line).is_ok()
    });
    let outbound_rule_value = outbound_rule_input();
    let outbound_rule_statuses = rule_line_statuses(&outbound_rule_value, |line| {
        validate_outbound_rules(line).is_ok()
    });

    rsx! {
        section { class: "card settings-card",
            h3 {
                i { class: "{icon}" }
                "{i18n.t(heading)}"
            }
            p { class: "settings-hint",
                i { class: "fa-solid fa-bolt" }
                if core_running {
                    "{i18n.t(\"Changes apply immediately and restart the running core.\")}"
                } else {
                    "{i18n.t(\"Changes are saved now and apply the next time a core starts.\")}"
                }
            }

            match section {
                XraySettingsSection::General => rsx! {
                    if arch_linux {
                        div { class: "setting-divider", "{i18n.t(\"FakeDNS\")}" }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label {
                                    "{i18n.t(\"Authorize System DNS Takeover\")}"
                                    span { class: "arch-only-note", "(Arch only)" }
                                }
                                span {
                                    if fake_dns_authorized_state() {
                                        "{i18n.t(\"Authorized. FakeDNS can point systemd-resolved at the TUN without asking for a password.\")}"
                                    } else {
                                        "{i18n.t(\"Not authorized. FakeDNS cannot capture system DNS until you authorize it here.\")}"
                                    }
                                }
                            }
                            div { class: "authorize-actions",
                                button {
                                    class: "btn-secondary small",
                                    r#type: "button",
                                    disabled: busy(),
                                    onclick: move |_| {
                                        if busy() {
                                            return;
                                        }
                                        busy.set_if_alive(true);
                                        status.set_if_alive(
                                            i18n.t("Waiting for administrator authorization...")
                                                .to_string(),
                                        );
                                        spawn(async move {
                                            let result = tokio::task::spawn_blocking(
                                                crate::services::proxy_core::remove_fake_dns_authorization,
                                            )
                                            .await;
                                            match result {
                                                Ok(Ok(())) => {
                                                    fake_dns_authorized_state.set_if_alive(
                                                        crate::services::proxy_core::fake_dns_authorized(),
                                                    );
                                                    status.set_if_alive(
                                                        i18n.t("FakeDNS authorization removed. Restart the core to restore the normal DNS.")
                                                            .to_string(),
                                                    );
                                                }
                                                Ok(Err(error)) => status.set_if_alive(error),
                                                Err(error) => status.set_if_alive(error.to_string()),
                                            }
                                            busy.set_if_alive(false);
                                        });
                                    },
                                    i { class: "fa-solid fa-trash-can" }
                                    "{i18n.t(\"Remove authorization\")}"
                                }
                                button {
                                    class: "btn-secondary small",
                                    r#type: "button",
                                    disabled: busy(),
                                    onclick: move |_| {
                                        if busy() {
                                            return;
                                        }
                                        busy.set_if_alive(true);
                                        status.set_if_alive(
                                            i18n.t("Waiting for administrator authorization...")
                                                .to_string(),
                                        );
                                        spawn(async move {
                                            let result = tokio::task::spawn_blocking(
                                                crate::services::proxy_core::install_fake_dns_authorization,
                                            )
                                            .await;
                                            match result {
                                                Ok(Ok(())) => {
                                                    fake_dns_authorized_state.set_if_alive(
                                                        crate::services::proxy_core::fake_dns_authorized(),
                                                    );
                                                    status.set_if_alive(
                                                        i18n.t("FakeDNS authorization installed. Restart the core to apply it.")
                                                            .to_string(),
                                                    );
                                                }
                                                Ok(Err(error)) => status.set_if_alive(error),
                                                Err(error) => status.set_if_alive(error.to_string()),
                                            }
                                            busy.set_if_alive(false);
                                        });
                                    },
                                    i { class: "fa-solid fa-key" }
                                    "{i18n.t(\"Authorize FakeDNS\")}"
                                }
                            }
                        }
                        p { class: "settings-hint",
                            i { class: "fa-solid fa-circle-info" }
                            "{i18n.t(\"One-time administrator prompt. It installs a scoped polkit rule for systemd-resolved; later core starts do not ask again.\")}"
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Session\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Restart Xray after screen unlock\")}" }
                            span {
                                "{i18n.t(\"Restart the running Xray core when the desktop session is unlocked. Enable this if the connection stops working after the Debian/GNOME screen locks.\")}"
                            }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.restart_on_unlock,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.restart_on_unlock = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Logging\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Log level\")}" }
                            span { "{i18n.t(\"Verbosity written to the core log\")}" }
                        }
                        Select {
                            class: "setting-select",
                            value: current.log_level.clone(),
                            disabled: busy(),
                            options: LOG_LEVELS
                                .iter()
                                .map(|level| SelectOption::new(*level, *level))
                                .collect::<Vec<_>>(),
                            onchange: move |value: String| {
                                let mut next = settings();
                                next.log_level = value;
                                persist.call(next);
                            },
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Multiplexing\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "Mux" }
                            span { "{i18n.t(\"Multiplex connections on the proxy outbound\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.mux_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.mux_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    if current.mux_enabled {
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Mux concurrency\")}" }
                                span { "{i18n.t(\"Maximum simultaneous multiplexed streams\")}" }
                            }
                            Select {
                                class: "setting-select",
                                value: current.mux_concurrency.to_string(),
                                disabled: busy(),
                                options: MUX_CONCURRENCY_OPTIONS
                                    .iter()
                                    .map(|concurrency| {
                                        SelectOption::new(
                                            concurrency.to_string(),
                                            concurrency.to_string(),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let mut next = settings();
                                    next.mux_concurrency = value
                                        .parse()
                                        .unwrap_or_else(|_| settings().mux_concurrency);
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"XUDP concurrency\")}" }
                                span { "{i18n.t(\"UDP sessions multiplexed over one connection. 0 disables XUDP.\")}" }
                            }
                            Select {
                                class: "setting-select",
                                value: current.mux_xudp_concurrency.to_string(),
                                disabled: busy(),
                                options: MUX_XUDP_CONCURRENCY_OPTIONS
                                    .iter()
                                    .map(|concurrency| {
                                        SelectOption::new(
                                            concurrency.to_string(),
                                            concurrency.to_string(),
                                        )
                                    })
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let mut next = settings();
                                    next.mux_xudp_concurrency = value
                                        .parse()
                                        .unwrap_or_else(|_| settings().mux_xudp_concurrency);
                                    persist.call(next);
                                },
                            }
                        }
                        if current.mux_xudp_concurrency > 0 {
                            div { class: "setting-item",
                                div { class: "setting-info",
                                    label { "{i18n.t(\"QUIC (UDP 443) via mux\")}" }
                                    span { "{i18n.t(\"Reject asks apps to fall back to TCP, allow tunnels QUIC, skip bypasses mux for it\")}" }
                                }
                                Select {
                                    class: "setting-select",
                                    value: current.mux_proxy_udp443.clone(),
                                    disabled: busy(),
                                    options: MUX_PROXY_UDP443_OPTIONS
                                        .iter()
                                        .map(|policy| {
                                            SelectOption::new(
                                                *policy,
                                                i18n.t(mux_udp443_label(policy)),
                                            )
                                        })
                                        .collect::<Vec<_>>(),
                                    onchange: move |value: String| {
                                        let mut next = settings();
                                        next.mux_proxy_udp443 = value;
                                        persist.call(next);
                                    },
                                }
                            }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Local Ports\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Dynamic local ports\")}" }
                            span { "{i18n.t(\"Choose a new random free SOCKS/HTTP port on every core start. The system proxy and tests use the actual ports.\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.dynamic_local_ports,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.dynamic_local_ports = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"SOCKS port\")}" }
                            span { "{i18n.t(\"Loopback port used by apps and the system proxy\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "number",
                            min: "1",
                            max: "65535",
                            value: "{socks_port}",
                            disabled: busy() || current.dynamic_local_ports,
                            onchange: move |event| {
                                let mut next = settings();
                                match event.value().parse() {
                                    Ok(port) if port != 0 => next.local_socks_port = port,
                                    _ => {
                                        status.set_if_alive(
                                            i18n.t("Enter a valid port between 1 and 65535.")
                                                .to_string(),
                                        );
                                        return;
                                    }
                                }
                                persist.call(next);
                            },
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"HTTP port\")}" }
                            span { "{i18n.t(\"Must differ from the SOCKS port\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "number",
                            min: "1",
                            max: "65535",
                            value: "{http_port}",
                            disabled: busy() || current.dynamic_local_ports,
                            onchange: move |event| {
                                let mut next = settings();
                                match event.value().parse() {
                                    Ok(port) if port != 0 => next.local_http_port = port,
                                    _ => {
                                        status.set_if_alive(
                                            i18n.t("Enter a valid port between 1 and 65535.")
                                                .to_string(),
                                        );
                                        return;
                                    }
                                }
                                persist.call(next);
                            },
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Local Network Access\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Allow LAN connections\")}" }
                            span { "{i18n.t(\"Let other devices on this network use this machine as a proxy\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.lan_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.lan_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    if current.lan_enabled {
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Username\")}" }
                                span { "{i18n.t(\"Leave both this and the password empty to accept connections without authentication\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.lan_username}",
                                placeholder: "proxy",
                                autocomplete: "off",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.lan_username = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Password\")}" }
                                span { "{i18n.t(\"Must be set together with the username\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "password",
                                value: "{current.lan_password}",
                                placeholder: i18n.t("No password"),
                                autocomplete: "new-password",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.lan_password = event.value();
                                    persist.call(next);
                                },
                            }
                        }
                        if lan_auth_partial {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-triangle-exclamation" }
                                "{i18n.t(\"Only one of the two fields is filled in, so authentication stays off. Set both a username and a password to require them.\")}"
                            }
                        } else if lan_auth_enabled {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-lock" }
                                "{i18n.t(\"LAN clients must send this username and password (SOCKS5 user/pass or HTTP basic auth).\")}"
                            }
                        } else {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-triangle-exclamation" }
                                "{i18n.t(\"Without a username and password, anyone who can reach this machine on the network can use the proxy. Only enable this on a trusted network.\")}"
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"LAN proxy ports\")}" }
                                span {
                                    if core_running && core.lan_socks_port.is_some() {
                                        "{i18n.t(\"Point other devices at this machine's LAN address with these ports\")}"
                                    } else {
                                        "{i18n.t(\"The next core start prefers these ports, and picks a free one if they are busy\")}"
                                    }
                                }
                            }
                            div { class: "lan-port-values",
                                span { class: "lan-port-value",
                                    span { class: "lan-port-label", "SOCKS5" }
                                    code { "{lan_host}:{lan_socks_port}" }
                                }
                                span { class: "lan-port-value",
                                    span { class: "lan-port-label", "HTTP" }
                                    code { "{lan_host}:{lan_http_port}" }
                                }
                            }
                        }
                        if lan_address.is_none() {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-circle-info" }
                                "{i18n.t(\"Could not detect this machine's LAN address. Use its network IP with the ports above.\")}"
                            }
                        }
                        p { class: "settings-hint",
                            i { class: "fa-solid fa-circle-info" }
                            "{i18n.t(\"Local applications keep using the loopback ports without a password, so the system proxy and built-in tests are unaffected.\")}"
                        }
                    }

                },
                XraySettingsSection::Routing => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"Bypass\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Bypass mainland China\")}" }
                            span { "{i18n.t(\"Send Chinese domains and IPs direct\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.bypass_cn,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.bypass_cn = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Bypass LAN and private networks\")}" }
                            span { "{i18n.t(\"Keep local addresses off the proxy\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.bypass_private,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.bypass_private = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Block ads\")}" }
                            span { {i18n.t("Reject geosite:category-ads-all")} }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.block_ads,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.block_ads = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Block QUIC (UDP 443)\")}" }
                            span { "{i18n.t(\"Make QUIC-capable apps fall back to TCP so the routing rules see their traffic\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.block_quic,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.block_quic = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Custom bypass\")}" }
                    div { class: "setting-item setting-item-stacked",
                        div { class: "setting-item-header",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Bypass list\")}" }
                                span { "{i18n.t(\"Domains and IPs that connect directly, one entry per line\")}" }
                            }
                            button {
                                class: "btn-secondary small",
                                r#type: "button",
                                id: "add-bypass-rule-btn",
                                disabled: busy(),
                                onclick: move |_| {
                                    bypass_rule_input.set(settings().bypass_list);
                                    bypass_rule_error.set(String::new());
                                    add_bypass_rule_open.set(true);
                                },
                                i { class: "fa-solid fa-plus" }
                                "{i18n.t(\"Add rule\")}"
                            }
                        }
                        textarea {
                            class: "setting-input setting-textarea",
                            rows: 5,
                            placeholder: "example.com\n*.example.org\n10.0.0.0/8\ngeoip:cn",
                            readonly: true,
                            "aria-readonly": "true",
                            disabled: busy(),
                            value: "",
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-circle-info" }
                        {i18n.t("Accepts domains (example.com, *.example.com), IPs and CIDRs (10.0.0.0/8, 2001:db8::/32), and Xray prefixes such as domain:, full:, keyword:, regexp:, geosite: and geoip:. Lines starting with # are ignored.")}
                    }
                    div { class: "settings-hint",
                        i { class: "fa-solid fa-lightbulb" }
                        span { "{i18n.t(\"Examples\")}" }
                    }
                    div { class: "settings-examples",
                        code { "example.com" }
                        code { "*.example.org" }
                        code { "domain:example.io" }
                        code { "full:www.example.net" }
                        code { "keyword:google" }
                        code { "regexp:^ads\\." }
                        code { "geosite:netflix" }
                        code { "geoip:cn" }
                        code { "8.8.8.8" }
                        code { "10.0.0.0/8" }
                        code { "192.168.0.0/16" }
                        code { "2001:db8::/32" }
                    }

                    if add_bypass_rule_open() {
                        div {
                            class: "modal-overlay active",
                            id: "add-bypass-rule-modal",
                            role: "dialog",
                            "aria-modal": "true",
                            div { class: "modal",
                                div { class: "modal-header",
                                    h3 { "{i18n.t(\"Bypass list\")}" }
                                    button {
                                        class: "modal-close",
                                        id: "close-bypass-rule-modal-btn",
                                        "aria-label": "{i18n.t(\"Close dialog\")}",
                                        onclick: move |_| add_bypass_rule_open.set(false),
                                        i { class: "fa-solid fa-xmark" }
                                    }
                                }
                                div { class: "modal-body",
                                    div { class: "form-group",
                                        label { class: "form-label", "{i18n.t(\"Rules\")}" }
                                        div { class: "line-numbered-textarea",
                                            div {
                                                class: "line-numbers",
                                                id: "bypass-rule-line-numbers",
                                                "aria-hidden": "true",
                                                for (index, status) in
                                                    bypass_rule_statuses.iter().enumerate()
                                                {
                                                    span {
                                                        class: line_status_class(*status),
                                                        "{index + 1}"
                                                    }
                                                }
                                            }
                                            textarea {
                                                id: "bypass-rule-input",
                                                class: "line-numbered-input",
                                                rows: 6,
                                                placeholder: "example.com\n*.example.org\n10.0.0.0/8\ngeoip:cn",
                                                spellcheck: "false",
                                                autocomplete: "off",
                                                disabled: busy(),
                                                value: "{bypass_rule_input()}",
                                                oninput: move |event| {
                                                    bypass_rule_input.set(event.value());
                                                    bypass_rule_error.set(String::new());
                                                },
                                                onscroll: move |_| {
                                                    document::eval(
                                                        "const t = document.getElementById('bypass-rule-input');\n\
                                                         const g = document.getElementById('bypass-rule-line-numbers');\n\
                                                         if (t && g) g.scrollTop = t.scrollTop;",
                                                    );
                                                },
                                            }
                                        }
                                        span { class: "settings-hint",
                                            {i18n.t("One rule per line. A domain, IP, CIDR, or Xray prefix such as domain:, geosite:, or geoip:. Lines starting with # are ignored.")}
                                        }
                                    }
                                    if !bypass_rule_error().is_empty() {
                                        p {
                                            class: "core-status-message error",
                                            role: "alert",
                                            "{bypass_rule_error()}"
                                        }
                                    }
                                }
                                div { class: "modal-footer",
                                    button {
                                        class: "btn-secondary",
                                        id: "cancel-bypass-rule-btn",
                                        onclick: move |_| add_bypass_rule_open.set(false),
                                        "{i18n.t(\"Cancel\")}"
                                    }
                                    button {
                                        class: "btn-primary",
                                        id: "save-bypass-rule-btn",
                                        disabled: busy(),
                                        onclick: move |_| {
                                            if busy() {
                                                return;
                                            }
                                            let mut entries: Vec<String> = Vec::new();
                                            for (index, raw) in
                                                bypass_rule_input().lines().enumerate()
                                            {
                                                let line = raw.trim();
                                                if line.is_empty() || line.starts_with('#') {
                                                    continue;
                                                }
                                                if validate_bypass_list(line).is_err() {
                                                    bypass_rule_error.set(format!(
                                                        "{} {} {}",
                                                        i18n.t("Line"),
                                                        index + 1,
                                                        i18n.t("not a valid rule.")
                                                    ));
                                                    return;
                                                }
                                                if entries.iter().any(|entry| entry == line) {
                                                    bypass_rule_error.set(format!(
                                                        "{} {} {}",
                                                        i18n.t("Line"),
                                                        index + 1,
                                                        i18n.t("already in the bypass list.")
                                                    ));
                                                    return;
                                                }
                                                entries.push(line.to_string());
                                            }
                                            let mut next = settings();
                                            next.bypass_list = entries.join("\n");
                                            add_bypass_rule_open.set(false);
                                            bypass_rule_input.set(String::new());
                                            bypass_rule_error.set(String::new());
                                            persist.call(next);
                                        },
                                        "{i18n.t(\"Save\")}"
                                    }
                                }
                            }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Outbound rules\")}" }
                    div { class: "setting-item setting-item-stacked",
                        div { class: "setting-item-header",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Outbound rules\")}" }
                                span { "{i18n.t(\"Send a domain or IP to the proxy, direct, or the blackhole\")}" }
                            }
                            button {
                                class: "btn-secondary small",
                                r#type: "button",
                                id: "add-outbound-rule-btn",
                                disabled: busy(),
                                onclick: move |_| {
                                    outbound_rule_input.set(settings().outbound_rules);
                                    outbound_rule_error.set(String::new());
                                    add_outbound_rule_open.set(true);
                                },
                                i { class: "fa-solid fa-plus" }
                                "{i18n.t(\"Add rule\")}"
                            }
                        }
                        textarea {
                            class: "setting-input setting-textarea",
                            rows: 5,
                            placeholder: "example.com block\n10.0.0.0/8 direct\ngeosite:google proxy\nprocess:firefox direct\nport:443 proxy",
                            readonly: true,
                            "aria-readonly": "true",
                            disabled: busy(),
                            value: "",
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-circle-info" }
                        {i18n.t("One rule per line: <matcher> <direct|proxy|block>. Matchers include domains/IPs, process:<name|path>, port:, sourcePort:, localPort:, network:, sourceIP:, localIP:, inboundTag:, protocol:, user: and vlessRoute:. Rules run before the bypass rules above, so they can override them.")}
                    }
                    div { class: "settings-hint",
                        i { class: "fa-solid fa-lightbulb" }
                        span { "{i18n.t(\"Examples\")}" }
                    }
                    div { class: "settings-examples",
                        code { "example.com proxy" }
                        code { "example.com block" }
                        code { "*.example.org direct" }
                        code { "domain:example.io direct" }
                        code { "full:www.example.net proxy" }
                        code { "keyword:ads block" }
                        code { "regexp:^ad[0-9]+\\. block" }
                        code { "geosite:google proxy" }
                        code { "geosite:netflix direct" }
                        code { "geosite:category-ads-all block" }
                        code { "geoip:cn direct" }
                        code { "geoip:private direct" }
                        code { "10.0.0.0/8 direct" }
                        code { "192.168.0.0/16 direct" }
                        code { "2001:db8::/32 direct" }
                        code { "process:firefox direct" }
                        code { "process:/usr/bin/curl proxy" }
                        code { "port:443 proxy" }
                        code { "port:8080-8090 direct" }
                        code { "sourcePort:53 direct" }
                        code { "localPort:1080 proxy" }
                        code { "network:udp block" }
                        code { "sourceIP:192.168.1.0/24 direct" }
                        code { "localIP:127.0.0.1 direct" }
                        code { "inboundTag:socks-in direct" }
                        code { "protocol:bittorrent block" }
                        code { "user:alice proxy" }
                        code { "vlessRoute:53 direct" }
                    }

                    if add_outbound_rule_open() {
                        div {
                            class: "modal-overlay active",
                            id: "add-outbound-rule-modal",
                            role: "dialog",
                            "aria-modal": "true",
                            div { class: "modal",
                                div { class: "modal-header",
                                    h3 { "{i18n.t(\"Outbound rules\")}" }
                                    button {
                                        class: "modal-close",
                                        id: "close-outbound-rule-modal-btn",
                                        "aria-label": "{i18n.t(\"Close dialog\")}",
                                        onclick: move |_| add_outbound_rule_open.set(false),
                                        i { class: "fa-solid fa-xmark" }
                                    }
                                }
                                div { class: "modal-body",
                                    div { class: "form-group",
                                        label { class: "form-label", "{i18n.t(\"Rules\")}" }
                                        div { class: "line-numbered-textarea",
                                            div {
                                                class: "line-numbers",
                                                id: "outbound-rule-line-numbers",
                                                "aria-hidden": "true",
                                                for (index, status) in
                                                    outbound_rule_statuses.iter().enumerate()
                                                {
                                                    span {
                                                        class: line_status_class(*status),
                                                        "{index + 1}"
                                                    }
                                                }
                                            }
                                            textarea {
                                                id: "outbound-rule-input",
                                                class: "line-numbered-input",
                                                rows: 6,
                                                placeholder: "example.com block\n10.0.0.0/8 direct\ngeosite:google proxy\nprocess:firefox direct\nport:443 proxy",
                                                spellcheck: "false",
                                                autocomplete: "off",
                                                disabled: busy(),
                                                value: "{outbound_rule_input()}",
                                                oninput: move |event| {
                                                    outbound_rule_input.set(event.value());
                                                    outbound_rule_error.set(String::new());
                                                },
                                                onscroll: move |_| {
                                                    document::eval(
                                                        "const t = document.getElementById('outbound-rule-input');\n\
                                                         const g = document.getElementById('outbound-rule-line-numbers');\n\
                                                         if (t && g) g.scrollTop = t.scrollTop;",
                                                    );
                                                },
                                            }
                                        }
                                        span { class: "settings-hint",
                                            {i18n.t("One rule per line: <matcher> <direct|proxy|block>. Lines starting with # are ignored.")}
                                        }
                                    }
                                    if !outbound_rule_error().is_empty() {
                                        p {
                                            class: "core-status-message error",
                                            role: "alert",
                                            "{outbound_rule_error()}"
                                        }
                                    }
                                }
                                div { class: "modal-footer",
                                    button {
                                        class: "btn-secondary",
                                        id: "cancel-outbound-rule-btn",
                                        onclick: move |_| add_outbound_rule_open.set(false),
                                        "{i18n.t(\"Cancel\")}"
                                    }
                                    button {
                                        class: "btn-primary",
                                        id: "save-outbound-rule-btn",
                                        disabled: busy(),
                                        onclick: move |_| {
                                            if busy() {
                                                return;
                                            }
                                            let mut entries: Vec<String> = Vec::new();
                                            for (index, raw) in
                                                outbound_rule_input().lines().enumerate()
                                            {
                                                let line = raw.trim();
                                                if line.is_empty() || line.starts_with('#') {
                                                    continue;
                                                }
                                                if validate_outbound_rules(line).is_err() {
                                                    outbound_rule_error.set(format!(
                                                        "{} {} {}",
                                                        i18n.t("Line"),
                                                        index + 1,
                                                        i18n.t("not a valid outbound rule.")
                                                    ));
                                                    return;
                                                }
                                                if entries.iter().any(|entry| entry == line) {
                                                    outbound_rule_error.set(format!(
                                                        "{} {} {}",
                                                        i18n.t("Line"),
                                                        index + 1,
                                                        i18n.t("already in the outbound rules.")
                                                    ));
                                                    return;
                                                }
                                                entries.push(line.to_string());
                                            }
                                            let mut next = settings();
                                            next.outbound_rules = entries.join("\n");
                                            add_outbound_rule_open.set(false);
                                            outbound_rule_input.set(String::new());
                                            outbound_rule_error.set(String::new());
                                            persist.call(next);
                                        },
                                        "{i18n.t(\"Save\")}"
                                    }
                                }
                            }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Resolution\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Domain strategy\")}" }
                            span { "{i18n.t(\"When Xray resolves a destination while routing\")}" }
                        }
                        Select {
                            class: "setting-select",
                            value: current.domain_strategy.clone(),
                            disabled: busy(),
                            options: DOMAIN_STRATEGIES
                                .iter()
                                .map(|strategy| SelectOption::new(*strategy, *strategy))
                                .collect::<Vec<_>>(),
                            onchange: move |value: String| {
                                let mut next = settings();
                                next.domain_strategy = value;
                                persist.call(next);
                            },
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-circle-info" }
                        "{i18n.t(\"Geo rules use the geodata downloaded in Core Management. Download Xray geodata there before enabling them.\")}"
                    }
                },
                XraySettingsSection::Dns => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"Resolvers\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Local DNS server\")}" }
                            span { "{i18n.t(\"Resolves bypassed domains (China, private and the custom bypass list); empty uses the system resolver\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "text",
                            value: "{current.local_dns}",
                            placeholder: "223.5.5.5",
                            disabled: busy(),
                            onchange: move |event| {
                                let mut next = settings();
                                next.local_dns = event.value().trim().to_string();
                                persist.call(next);
                            },
                        }
                    }
                    div { class: "setting-item setting-item-stacked",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Remote DNS server\")}" }
                            span { "{i18n.t(\"Resolves proxied domains; the query is routed through the proxy, so it answers from the exit's region\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "text",
                            value: "{current.remote_dns}",
                            placeholder: i18n.t("1.1.1.1 or https://1.1.1.1/dns-query"),
                            disabled: busy(),
                            onchange: move |event| {
                                let mut next = settings();
                                next.remote_dns = event.value().trim().to_string();
                                persist.call(next);
                            },
                        }
                        div { class: "dns-presets",
                            for (label, address) in REMOTE_DNS_PRESETS.iter().copied() {
                                button {
                                    class: "btn-secondary small",
                                    disabled: busy(),
                                    onclick: move |_| {
                                        let mut next = settings();
                                        next.remote_dns = address.to_string();
                                        persist.call(next);
                                    },
                                    "{label}"
                                }
                            }
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-circle-info" }
                        {i18n.t("Both resolvers can be enabled together: the local server answers bypassed domains and the remote server answers everything else. With only one set, it answers every query. While Fake DNS is on, proxied domains are answered by Fake DNS, so the remote server is not used.")}
                    }

                    div { class: "setting-divider", "{i18n.t(\"DNS behavior\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Use system hosts\")}" }
                            span { "{i18n.t(\"Append the operating system hosts file to Xray's DNS answers\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.dns_use_system_hosts,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.dns_use_system_hosts = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Fake DNS\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable Fake DNS\")}" }
                            span { "{i18n.t(\"Answer with synthetic IPs and recover the domain through sniffing\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.fake_dns_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fake_dns_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    if current.fake_dns_enabled {
                        if !current.tun_enabled {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-triangle-exclamation" }
                                "{i18n.t(\"Fake DNS is only used while TUN mode is enabled in the TUN tab.\")}"
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Fake IP pool\")}" }
                                span { "{i18n.t(\"IPv4 CIDR used for synthetic answers\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.fake_dns_ip_pool}",
                                placeholder: "198.18.0.0/15",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fake_dns_ip_pool = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Pool size\")}" }
                                span { "{i18n.t(\"Maximum number of cached fake mappings\")}" }
                            }
                            Select {
                                class: "setting-select",
                                value: current.fake_dns_pool_size.to_string(),
                                disabled: busy(),
                                options: FAKE_DNS_POOL_SIZE_OPTIONS
                                    .iter()
                                    .map(|size| {
                                        SelectOption::new(size.to_string(), size.to_string())
                                    })
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let mut next = settings();
                                    next.fake_dns_pool_size = value
                                        .parse()
                                        .unwrap_or_else(|_| settings().fake_dns_pool_size);
                                    persist.call(next);
                                },
                            }
                        }
                        p { class: "settings-hint",
                            i { class: "fa-solid fa-circle-info" }
                            {i18n.t("When IPv6 is enabled a 2001:2::/48 pool is added automatically.")}
                        }
                        if arch_linux {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-triangle-exclamation" }
                                {i18n.t("On Arch Linux, authorize the system DNS takeover once in Settings → General. Until then FakeDNS cannot capture system DNS; core starts never ask for a password.")}
                            }
                        }
                    }
                },
                XraySettingsSection::Tun => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"TUN Interface\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable TUN mode\")}" }
                            span { "{i18n.t(\"Route all system traffic through Xray without app-level proxy settings\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.tun_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.tun_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-triangle-exclamation" }
                        "{i18n.t(\"TUN needs network administrator privileges (CAP_NET_ADMIN, CAP_NET_RAW). Cloak DX asks for them automatically when the core starts with TUN enabled; you can also grant them now.\")}"
                    }
                    if cfg!(target_os = "linux") {
                        div { class: "tun-privilege-row",
                            button {
                                class: "btn-secondary small",
                                r#type: "button",
                                disabled: busy(),
                                onclick: move |_| {
                                    if busy() {
                                        return;
                                    }
                                    busy.set_if_alive(true);
                                    status.set_if_alive(
                                        i18n.t("Waiting for administrator authorization...")
                                            .to_string(),
                                    );
                                    let database = Arc::clone(&grant_database);
                                    let proxy_core = Arc::clone(&grant_core);
                                    spawn(async move {
                                        match proxy_core.grant_tun_privileges(&database).await {
                                            Ok(()) => status.set_if_alive(
                                                i18n.t("TUN permissions granted. Enable TUN mode if needed, then start the core.")
                                                    .to_string(),
                                            ),
                                            Err(error) => status.set_if_alive(error),
                                        }
                                        busy.set_if_alive(false);
                                    });
                                },
                                i { class: "fa-solid fa-shield-halved" }
                                "{i18n.t(\"Grant TUN permission\")}"
                            }
                        }
                        p { class: "settings-hint",
                            i { class: "fa-solid fa-circle-info" }
                            "{i18n.t(\"The permission is stored on the selected Xray binary; grant it again after the core is updated.\")}"
                        }
                    }

                    div { class: "setting-divider", "IPv6" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable IPv6\")}" }
                            span { "{i18n.t(\"Allow AAAA lookups and add IPv6 TUN addresses and routes\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.ipv6_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.ipv6_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }

                    if current.tun_enabled {
                        div { class: "setting-divider", "{i18n.t(\"Interface\")}" }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Interface name\")}" }
                                span { "{i18n.t(\"Empty lets Xray pick an available name\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.tun_name}",
                                placeholder: "cloak0",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.tun_name = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "MTU" }
                                span { "{i18n.t(\"Maximum packet size on the interface\")}" }
                            }
                            Select {
                                class: "setting-select",
                                value: current.tun_mtu.to_string(),
                                disabled: busy(),
                                options: TUN_MTU_OPTIONS
                                    .iter()
                                    .map(|mtu| SelectOption::new(mtu.to_string(), mtu.to_string()))
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let mut next = settings();
                                    next.tun_mtu = value
                                        .parse()
                                        .unwrap_or_else(|_| settings().tun_mtu);
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"IPv4 gateway\")}" }
                                span { "{i18n.t(\"Address prefix assigned to the TUN interface\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.tun_gateway}",
                                placeholder: "10.0.0.1/16",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.tun_gateway = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Auto route\")}" }
                                span { "{i18n.t(\"Add default routes and bind Xray outbounds to the physical interface\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.tun_auto_route,
                                    disabled: busy(),
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.tun_auto_route = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Strict route\")}" }
                                span { "{i18n.t(\"Use split default routes so existing routes cannot bypass the TUN\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.tun_strict_route,
                                    disabled: busy() || !current.tun_auto_route,
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.tun_strict_route = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                        if !current.tun_auto_route {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-circle-info" }
                                "{i18n.t(\"Strict route only takes effect while Auto route is enabled.\")}"
                            }
                        }
                        p { class: "settings-hint",
                            i { class: "fa-solid fa-circle-info" }
                            {i18n.t("IPv6 gateway fc00::1/64 and its routes are added automatically while IPv6 is enabled above.")}
                        }
                    }
                },
                XraySettingsSection::Advanced => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"Sniffing\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable sniffing\")}" }
                            span { "{i18n.t(\"Recover the hostname from HTTP, TLS and QUIC handshakes so domain rules also match apps that connect by IP\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.sniffing_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.sniffing_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    if current.sniffing_enabled {
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "HTTP" }
                                span { "{i18n.t(\"Detect plain HTTP requests\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.sniff_http,
                                    disabled: busy(),
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.sniff_http = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "TLS" }
                                span { "{i18n.t(\"Read the server name from the TLS handshake\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.sniff_tls,
                                    disabled: busy(),
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.sniff_tls = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "QUIC" }
                                span { "{i18n.t(\"Read the server name from QUIC Initial packets\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.sniff_quic,
                                    disabled: busy(),
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.sniff_quic = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Route only\")}" }
                                span { "{i18n.t(\"Use the sniffed hostname for routing only, keeping the original address for the connection\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.sniff_route_only,
                                    disabled: busy(),
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.sniff_route_only = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-circle-info" }
                        "{i18n.t(\"TUN keeps sniffing on while FakeDNS is enabled, otherwise the fake addresses cannot be mapped back to their domains.\")}"
                    }

                    div { class: "setting-divider", "{i18n.t(\"Fragment\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable fragment\")}" }
                            span { "{i18n.t(\"Split the TLS ClientHello sent to the node into small pieces to evade DPI\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.fragment_enabled,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fragment_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    if current.fragment_enabled {
                        div { class: "setting-item setting-item-stacked",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Packets\")}" }
                                span { {i18n.t("Which packets to split: tlshello or a packet range such as 1-3")} }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.fragment_packets}",
                                placeholder: "tlshello",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fragment_packets = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item setting-item-stacked",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Length\")}" }
                                span { "{i18n.t(\"Bytes per fragment, as a count or a range such as 100-200\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.fragment_length}",
                                placeholder: "100-200",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fragment_length = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item setting-item-stacked",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Interval\")}" }
                                span { "{i18n.t(\"Milliseconds between fragments, as a count or a range such as 10-20\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.fragment_interval}",
                                placeholder: "10-20",
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fragment_interval = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-triangle-exclamation" }
                        "{i18n.t(\"Some networks or nodes reject fragmented handshakes; turn fragment off if a node stops connecting. Fragment applies to node links; full Xray JSON subscriptions keep their own transport settings.\")}"
                    }

                    div { class: "setting-divider", "{i18n.t(\"Dialer\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"TCP Fast Open\")}" }
                            span { "{i18n.t(\"Reduce connection setup latency where the kernel and server support it\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.sockopt_tcp_fast_open,
                                disabled: busy(),
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.sockopt_tcp_fast_open = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"TCP congestion control\")}" }
                            span { "{i18n.t(\"Linux only. BBR is usually the best choice on modern kernels.\")}" }
                        }
                        Select {
                            class: "setting-select",
                            value: current.sockopt_tcpcongestion.clone(),
                            disabled: busy(),
                            options: TCP_CONGESTION_OPTIONS
                                .iter()
                                .map(|congestion| {
                                    SelectOption::new(
                                        *congestion,
                                        i18n.t(congestion_label(congestion)),
                                    )
                                })
                                .collect::<Vec<_>>(),
                            onchange: move |value: String| {
                                let mut next = settings();
                                next.sockopt_tcpcongestion = value;
                                persist.call(next);
                            },
                        }
                    }

                },
            }

            if !status().is_empty() {
                p { class: "core-status-message", role: "status", "{status}" }
            }
        }
    }
}

/// Classifies each visual line as valid (`Some(true)`), invalid (`Some(false)`),
/// or ignorable (`None` for blank and comment lines). Duplicate entries count
/// as invalid so the gutter matches the save-time validation.
fn rule_line_statuses(value: &str, validate: impl Fn(&str) -> bool) -> Vec<Option<bool>> {
    let mut seen: Vec<String> = Vec::new();
    value
        .split('\n')
        .map(|raw| {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let valid = validate(line) && !seen.iter().any(|entry| entry == line);
            seen.push(line.to_string());
            Some(valid)
        })
        .collect()
}

fn line_status_class(status: Option<bool>) -> &'static str {
    match status {
        Some(true) => "line-valid",
        Some(false) => "line-invalid",
        None => "line-neutral",
    }
}

/// Xray's `xudpProxyUDP443` values, named after what they do to QUIC traffic.
fn mux_udp443_label(policy: &str) -> &'static str {
    match policy {
        "allow" => "Allow",
        "skip" => "Skip mux",
        _ => "Reject",
    }
}

fn congestion_label(congestion: &str) -> &'static str {
    match congestion {
        "bbr" => "BBR",
        "cubic" => "CUBIC",
        "reno" => "Reno",
        _ => "System default",
    }
}
