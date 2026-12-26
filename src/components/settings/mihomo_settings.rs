use std::sync::Arc;

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::{
    components::select::{Select, SelectOption},
    components::signal_ext::SignalWriteExt,
    i18n::I18n,
    services::{
        database::Database,
        mihomo_settings::{
            apply_settings as apply_mihomo_settings, MihomoSettings, LOG_LEVELS, ROUTING_MODES,
            TUN_MTU_OPTIONS, TUN_STACKS,
        },
        proxy_core::{last_dynamic_mihomo_mixed_port, local_lan_ipv4, ProxyCoreService},
    },
};

/// mihomo settings, kept in their own module so changes to one engine can
/// never leak into another. Every section here has its own tab and its own
/// `mihomo_*` storage keys.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MihomoSettingsSection {
    General,
    Routing,
    Dns,
    Tun,
    Advanced,
}

impl MihomoSettingsSection {
    /// Sections with their own tab. General is shown next to the Preferences
    /// card in the shared General tab.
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

/// mihomo options that feed the Clash YAML config generated for that engine.
///
/// The controls save immediately under `mihomo_*` keys. While mihomo is the
/// running core, saving also restarts it so the generated config matches the
/// values shown here.
#[component]
pub(super) fn MihomoSettingsPanel(section: MihomoSettingsSection) -> Element {
    let database = use_context::<Arc<Database>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let i18n = use_context::<I18n>();
    let mut settings = use_signal(|| MihomoSettings::load(&database));
    let mut status = use_signal(String::new);
    let mut busy = use_signal(|| false);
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
    let core = core_status();
    let core_running = core.running && core.engine.as_deref() == Some("mihomo");

    let persist_database = Arc::clone(&database);
    let persist_core = Arc::clone(&proxy_core);
    let grant_database = Arc::clone(&database);
    let grant_core = Arc::clone(&proxy_core);
    let persist = EventHandler::new(move |next: MihomoSettings| {
        if busy() {
            return;
        }
        let previous = settings();
        busy.set_if_alive(true);
        status.set_if_alive(
            if core_running {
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
            let outcome = tokio::task::spawn_blocking(move || {
                apply_mihomo_settings(&proxy_core, &database, &blocking_previous, &blocking_next)
            })
            .await;
            match outcome {
                Ok(Ok(message)) => {
                    settings.set_if_alive(next);
                    status.set_if_alive(message);
                }
                Ok(Err(message)) => {
                    settings.set_if_alive(previous);
                    status.set_if_alive(message);
                }
                Err(error) => {
                    settings.set_if_alive(previous);
                    status.set_if_alive(error.to_string());
                }
            }
            core_status.set_if_alive(status_core.status());
            busy.set_if_alive(false);
        });
    });

    let current = settings();
    let mixed_port = if current.dynamic_local_ports {
        core.socks_port
            .filter(|_| core_running)
            .or_else(|| last_dynamic_mihomo_mixed_port(&database))
            .unwrap_or(current.mixed_port)
    } else {
        current.mixed_port
    };
    let lan_address = local_lan_ipv4();
    let lan_host = lan_address
        .map(|address| address.to_string())
        .unwrap_or_else(|| i18n.t("LAN IP").to_string());
    let lan_port = if core_running {
        core.lan_socks_port.unwrap_or(current.lan_port)
    } else {
        current.lan_port
    };
    let heading = match section {
        MihomoSettingsSection::General => "mihomo · General",
        MihomoSettingsSection::Routing => "mihomo · Routing",
        MihomoSettingsSection::Dns => "mihomo · DNS",
        MihomoSettingsSection::Tun => "mihomo · TUN",
        MihomoSettingsSection::Advanced => "mihomo · Advanced",
    };
    let reject_ads_description = i18n.t("Reject geosite:category-ads-all");
    let custom_rules_description = i18n.t("One rule per line: <domain-or-ip> <direct|proxy|block>. Rules run before the automatic bypass rules, so they can override them.");

    rsx! {
        section { class: "card settings-card",
            h3 {
                i { class: section.icon() }
                "{i18n.t(heading)}"
            }
            p { class: "settings-hint",
                i { class: "fa-solid fa-circle-info" }
                if core_running {
                    "{i18n.t(\"Changes apply immediately and restart the running core.\")}"
                } else {
                    "{i18n.t(\"These options are saved immediately and take effect the next time mihomo starts.\")}"
                }
            }

            match section {
                MihomoSettingsSection::General => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"Logging\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Log level\")}" }
                            span { "{i18n.t(\"Verbosity written to the core log\")}" }
                        }
                        Select {
                            class: "setting-select",
                            value: current.log_level.clone(),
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

                    div { class: "setting-divider", "{i18n.t(\"Network\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable IPv6\")}" }
                            span { "{i18n.t(\"Allow AAAA lookups and IPv6 addresses in the generated config\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.ipv6_enabled,
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.ipv6_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Local Ports\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Dynamic local ports\")}" }
                            span { "{i18n.t(\"Choose a new random free mixed port on every core start. The system proxy and tests use the actual port.\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.dynamic_local_ports,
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
                            label { "{i18n.t(\"Mixed port\")}" }
                            span { "{i18n.t(\"Single loopback port serving both SOCKS and HTTP for apps and the system proxy\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "number",
                            min: "1",
                            max: "65535",
                            value: "{mixed_port}",
                            disabled: current.dynamic_local_ports,
                            onchange: move |event| {
                                let mut next = settings();
                                match event.value().parse::<u16>() {
                                    Ok(value) if value != 0 => next.mixed_port = value,
                                    _ => {
                                        status.set_if_alive(
                                            i18n.t("Enter a port between 1 and 65535.")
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
                                label { "{i18n.t(\"LAN port\")}" }
                                span { "{i18n.t(\"Port other devices connect to for mixed SOCKS/HTTP traffic\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "number",
                                min: "1",
                                max: "65535",
                                value: "{current.lan_port}",
                                onchange: move |event| {
                                    let mut next = settings();
                                    match event.value().parse::<u16>() {
                                        Ok(value) if value != 0 => next.lan_port = value,
                                        _ => {
                                            status.set_if_alive(
                                                i18n.t("Enter a port between 1 and 65535.")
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
                                label { "{i18n.t(\"LAN address\")}" }
                                span { "{i18n.t(\"Point other devices at this address with the port above\")}" }
                            }
                            div { class: "lan-port-values",
                                span { class: "lan-port-value",
                                    span { class: "lan-port-label", "MIXED" }
                                    code { "{lan_host}:{lan_port}" }
                                }
                            }
                        }
                        if lan_address.is_none() {
                            p { class: "settings-hint",
                                i { class: "fa-solid fa-circle-info" }
                                "{i18n.t(\"Could not detect this machine's LAN address. Use its network IP with the port above.\")}"
                            }
                        }
                    }
                },

                MihomoSettingsSection::Routing => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"Routing mode\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Routing mode\")}" }
                            span { "{i18n.t(\"Rule follows the routing rules below, Global proxies every connection, Direct disables the proxy\")}" }
                        }
                        Select {
                            class: "setting-select",
                            value: current.routing_mode.clone(),
                            options: ROUTING_MODES
                                .iter()
                                .map(|mode| {
                                    SelectOption::new(*mode, i18n.t(routing_mode_label(mode)))
                                })
                                .collect::<Vec<_>>(),
                            onchange: move |value: String| {
                                let mut next = settings();
                                next.routing_mode = value;
                                persist.call(next);
                            },
                        }
                    }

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
                            span { "{reject_ads_description}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.block_ads,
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
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.block_quic = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }

                    div { class: "setting-divider", "{i18n.t(\"Custom routing rules\")}" }
                    div { class: "setting-item setting-item-stacked",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Custom routing rules\")}" }
                            span { "{i18n.t(\"Send a domain or IP to the proxy, direct, or the blackhole\")}" }
                        }
                        textarea {
                            class: "setting-input setting-textarea",
                            rows: 5,
                            placeholder: "example.com block\n10.0.0.0/8 direct\ngeosite:google proxy",
                            onchange: move |event| {
                                let mut next = settings();
                                next.custom_rules = event.value();
                                persist.call(next);
                            },
                            "{current.custom_rules}"
                        }
                    }
                    p { class: "settings-hint",
                        i { class: "fa-solid fa-circle-info" }
                        "{custom_rules_description}"
                    }
                },

                MihomoSettingsSection::Dns => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"Resolvers\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Local DNS server\")}" }
                            span { "{i18n.t(\"Resolves bypassed domains (China, private and custom direct rules); empty uses the system resolver\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "text",
                            value: "{current.local_dns}",
                            placeholder: "1.1.1.1 or https://1.1.1.1/dns-query",
                            onchange: move |event| {
                                let mut next = settings();
                                next.local_dns = event.value().trim().to_string();
                                persist.call(next);
                            },
                        }
                    }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Remote DNS server\")}" }
                            span { "{i18n.t(\"Resolves proxied domains; the query is routed through the proxy, so it answers from the exit's region\")}" }
                        }
                        input {
                            class: "setting-input",
                            r#type: "text",
                            value: "{current.remote_dns}",
                            placeholder: "1.1.1.1 or https://1.1.1.1/dns-query",
                            onchange: move |event| {
                                let mut next = settings();
                                next.remote_dns = event.value().trim().to_string();
                                persist.call(next);
                            },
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
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"IPv4 range\")}" }
                                span { "{i18n.t(\"CIDR used for synthetic IPv4 answers, e.g. 198.18.0.0/15\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.fake_dns_ipv4_pool}",
                                placeholder: "198.18.0.0/15",
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fake_dns_ipv4_pool = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"IPv6 range\")}" }
                                span { "{i18n.t(\"CIDR used for synthetic IPv6 answers, e.g. fc00::/18\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.fake_dns_ipv6_pool}",
                                placeholder: "fc00::/18",
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.fake_dns_ipv6_pool = event.value().trim().to_string();
                                    persist.call(next);
                                },
                            }
                        }
                        p { class: "settings-hint",
                            i { class: "fa-solid fa-circle-info" }
                            "{i18n.t(\"Fake DNS needs sniffing, and is most useful with TUN mode enabled in the TUN tab.\")}"
                        }
                    }
                },

                MihomoSettingsSection::Tun => rsx! {
                    div { class: "setting-divider", "{i18n.t(\"TUN Interface\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Enable TUN mode\")}" }
                            span { "{i18n.t(\"Route all system traffic through mihomo without app-level proxy settings\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.tun_enabled,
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
                        "{i18n.t(\"TUN needs administrator capabilities on the mihomo binary (CAP_NET_ADMIN, CAP_NET_RAW). Cloak DX asks for them automatically when mihomo starts with TUN enabled; you can also grant them now.\")}"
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
                            "{i18n.t(\"The permission is stored on the selected mihomo binary; grant it again after the core is updated.\")}"
                        }
                    }
                    if current.tun_enabled {
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Interface name\")}" }
                                span { "{i18n.t(\"Name of the TUN device created by mihomo\")}" }
                            }
                            input {
                                class: "setting-input",
                                r#type: "text",
                                value: "{current.tun_name}",
                                placeholder: "cloak0",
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
                                label { "{i18n.t(\"Stack\")}" }
                                span { "{i18n.t(\"Network stack implementation\")}" }
                            }
                            Select {
                                class: "setting-select",
                                value: current.tun_stack.clone(),
                                options: TUN_STACKS
                                    .iter()
                                    .map(|stack| {
                                        SelectOption::new(*stack, i18n.t(stack_label(stack)))
                                    })
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let mut next = settings();
                                    next.tun_stack = value;
                                    persist.call(next);
                                },
                            }
                        }
                        div { class: "setting-item",
                            div { class: "setting-info",
                                label { "{i18n.t(\"Auto route\")}" }
                                span { "{i18n.t(\"Add default routes so traffic enters the TUN interface\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.tun_auto_route,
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
                                label { "{i18n.t(\"Auto detect interface\")}" }
                                span { "{i18n.t(\"Bind outbound traffic to the interface that holds the default route\")}" }
                            }
                            label { class: "toggle-switch small",
                                input {
                                    r#type: "checkbox",
                                    checked: current.tun_auto_detect_interface,
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.tun_auto_detect_interface = event.checked();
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
                                    onchange: move |event| {
                                        let mut next = settings();
                                        next.tun_strict_route = event.checked();
                                        persist.call(next);
                                    },
                                }
                                span { class: "slider" }
                            }
                        }
                    }
                },

                MihomoSettingsSection::Advanced => rsx! {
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
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.sniffing_enabled = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
                        }
                    }
                    div { class: "setting-divider", "{i18n.t(\"State\")}" }
                    div { class: "setting-item",
                        div { class: "setting-info",
                            label { "{i18n.t(\"Remember selected node\")}" }
                            span { "{i18n.t(\"Restore the last selected node after a restart\")}" }
                        }
                        label { class: "toggle-switch small",
                            input {
                                r#type: "checkbox",
                                checked: current.store_selected,
                                onchange: move |event| {
                                    let mut next = settings();
                                    next.store_selected = event.checked();
                                    persist.call(next);
                                },
                            }
                            span { class: "slider" }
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

fn routing_mode_label(mode: &str) -> &'static str {
    match mode {
        "global" => "Global",
        "direct" => "Direct",
        _ => "Rule",
    }
}

fn stack_label(stack: &str) -> &'static str {
    match stack {
        "system" => "System",
        "gvisor" => "gVisor",
        _ => "Mixed",
    }
}
