use std::sync::Arc;

use crate::{
    components::proxies::ProxyTestUi,
    components::signal_ext::SignalWriteExt,
    i18n::I18n,
    services::{
        app_log::{AppLog, LogLevel},
        country::country_flag,
        database::{Database, Subscription},
        proxy_core::ProxyCoreService,
        subscription_manager::{
            subscription_node_country_code, subscription_node_key, SubscriptionNode,
        },
        test_results::SharedTestResults,
    },
};
use dioxus::{dioxus_core::spawn_forever, prelude::*};

#[component]
pub(super) fn ConnectionCard(
    selected_node: Option<SubscriptionNode>,
    subscription: Option<Subscription>,
) -> Element {
    let i18n = use_context::<I18n>();
    let database = use_context::<Arc<Database>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let app_log = use_context::<AppLog>();
    let mut core_status = use_signal(|| proxy_core.status());
    let mut core_error = use_signal(String::new);
    let mut core_busy = use_signal(|| false);
    // While the core is stopped, its status does not carry an engine. The
    // selected install still names the core a failed start was attempted with.
    let selected_engine = database
        .core_installs()
        .ok()
        .and_then(|installs| installs.into_iter().find(|install| install.selected))
        .map(|install| install.engine);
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
    let database_for_toggle = Arc::clone(&database);
    let proxy_core_for_toggle = Arc::clone(&proxy_core);
    let on_toggle = move |_| {
        if core_busy() {
            return;
        }
        core_busy.set_if_alive(true);
        core_error.set_if_alive(String::new());
        let current = core_status();
        let proxy_core = Arc::clone(&proxy_core_for_toggle);
        let database = Arc::clone(&database_for_toggle);
        let selected_engine = selected_engine.clone();
        // Starting or stopping a core waits for a process (up to the port
        // timeout) and must not block the UI thread or the click that started
        // it. The busy flag stays set until the blocking work finishes.
        spawn_forever(async move {
            if current.running {
                let core = Arc::clone(&proxy_core);
                let _ = tokio::task::spawn_blocking(move || core.stop()).await;
                app_log.record(
                    LogLevel::Info,
                    "Proxy core",
                    format!(
                        "{}: {}",
                        current.engine_name(),
                        i18n.t("Proxy core stopped.")
                    ),
                );
                core_status.set_if_alive(proxy_core.status());
            } else {
                let core = Arc::clone(&proxy_core);
                let database = Arc::clone(&database);
                let outcome = tokio::task::spawn_blocking(move || {
                    core.start_selected_subscription(&database)
                })
                .await;
                match outcome {
                    Ok(Ok(status)) => {
                        if let Some(warning) = status.warning.clone() {
                            app_log.record(
                                LogLevel::Error,
                                "Proxy core",
                                format!("{}: {warning}", status.engine_name()),
                            );
                            core_error.set_if_alive(warning);
                        } else {
                            app_log.record(
                                LogLevel::Success,
                                "Proxy core",
                                format!(
                                    "{}: {}",
                                    status.engine_name(),
                                    i18n.t("Proxy core started.")
                                ),
                            );
                        }
                        core_status.set_if_alive(status);
                    }
                    Ok(Err(error)) => {
                        let core_name = selected_engine.as_deref().unwrap_or("core");
                        app_log.record(
                            LogLevel::Error,
                            "Proxy core",
                            format!("{core_name}: {error}"),
                        );
                        core_status.set_if_alive(proxy_core.status());
                        core_error.set_if_alive(error);
                    }
                    Err(error) => {
                        app_log.record(
                            LogLevel::Error,
                            "Proxy core",
                            format!("Proxy core task failed: {error}"),
                        );
                        core_status.set_if_alive(proxy_core.status());
                        core_error.set_if_alive(error.to_string());
                    }
                }
            }
            core_busy.set_if_alive(false);
        });
    };
    let running = core_status().running;
    let uptime = format_uptime(core_status().uptime_seconds);
    // The flag describes where traffic actually exits, so it comes from the
    // node's Google exit probe. The subscription's own flag is only a
    // fallback until that node has been tested.
    let test_ui = use_context::<ProxyTestUi>();
    let shared = use_context::<SharedTestResults>();
    let exit_snapshot = (test_ui.exits)();
    let network_snapshot = (shared.network)();
    let active_engine = proxy_core.active_engine(&database);
    let node_key = selected_node.as_ref().map(subscription_node_key);
    let exit_country_code = node_key.as_deref().and_then(|node_key| {
        // A Network-page or failover test may be the most recent exit probe.
        network_snapshot
            .get(node_key)
            .and_then(|results| results.google_exit.as_ref())
            .and_then(|result| result.as_ref().ok())
            .and_then(|exit| exit.country_code.clone())
            .or_else(|| {
                exit_snapshot
                    .get(node_key)
                    .and_then(|exit| exit.country_code.clone())
            })
            .or_else(|| {
                let subscription = subscription.as_ref()?;
                database
                    .node_test_results(subscription.id, &active_engine)
                    .ok()?
                    .into_iter()
                    .find(|result| result.node_key == node_key)?
                    .exit_country_code
            })
    });
    let exit_flag = exit_country_code
        .as_deref()
        .and_then(country_flag)
        .or_else(|| {
            selected_node
                .as_ref()
                .and_then(subscription_node_country_code)
                .and_then(|code| country_flag(&code))
        })
        .unwrap_or_else(|| "🌐".to_string());
    let node_name = selected_node
        .as_ref()
        .map(|node| node.name.as_str())
        .unwrap_or(i18n.t("Selecting..."));
    // The meta row shows how the node is dialled (`vless tcp reality`) instead
    // of its server address: the protocol is what tells the two apart at a
    // glance, and the address is already listed with the node elsewhere.
    let protocol_label = selected_node
        .as_ref()
        .map(protocol_label)
        .unwrap_or_else(|| "---".to_string());
    let expire_at = subscription
        .as_ref()
        .and_then(|subscription| subscription.expire_at);
    let used_traffic = subscription
        .as_ref()
        .map(|subscription| {
            format!(
                "{} / {}",
                format_used_traffic(&subscription.upload, &subscription.download),
                subscription.total
            )
        })
        .unwrap_or_else(|| "-- / --".to_string());

    rsx! {
        section { class: "card status-card",
            div { class: "status-content",
                div { class: "status-details",
                    h2 { id: "dashboard-node-name", "{node_name}" }
                    div { class: "status-meta",
                        span {
                            class: "meta-item node-protocol",
                            title: "{protocol_label}",
                            i { class: "fa-solid fa-code" }
                            span {
                                class: "protocol-chip",
                                id: "dashboard-node-protocol",
                                "{protocol_label}"
                            }
                        }
                        span { class: "meta-item",
                            i { class: "fa-regular fa-clock" }
                            span { id: "uptime", "{uptime}" }
                        }
                    }
                    div { class: "sub-info",
                        span {
                            class: "status-icon subscription-flag",
                            id: "dashboard-flag",
                            "{exit_flag}"
                        }
                        // span { class: "sub-item", title: "Reset Time",
                        //     i { class: "fa-solid fa-rotate" }
                        //     span { id: "sub-reset", "{format_dashboard_date(reset_at)}" }
                        // }
                        span {
                            class: "sub-item",
                            title: i18n.t("Subscription Expiry"),
                            i { class: "fa-regular fa-calendar-check" }
                            span { id: "sub-expiry", "{format_dashboard_date(expire_at)}" }
                        }
                        span {
                            class: "sub-item",
                            title: i18n.t("Used / Total Traffic"),
                            i { class: "fa-solid fa-chart-pie" }
                            span { id: "sub-data", "{used_traffic}" }
                        }
                    }
                    if !core_error().is_empty() {
                        p { class: "subscription-error", role: "alert", "{core_error}" }
                    }
                }
                button {
                    id: "toggle-btn",
                    class: if running { "btn-toggle stop" } else { "btn-toggle start" },
                    disabled: core_busy(),
                    onclick: on_toggle,
                    if running {
                        "{i18n.t(\"Stop\")}"
                    } else {
                        "{i18n.t(\"Start\")}"
                    }
                }
            }
        }
    }
}

/// How the node is dialled, e.g. `vless tcp reality`.
///
/// The security layer is left out when the node does not use one, so a plain
/// node reads `trojan tcp` instead of `trojan tcp none`.
fn protocol_label(node: &SubscriptionNode) -> String {
    let mut parts = vec![
        node.protocol.to_ascii_lowercase(),
        node.transport.to_ascii_lowercase(),
    ];
    let tls = node.tls.trim();
    if !tls.is_empty() && !tls.eq_ignore_ascii_case("none") {
        parts.push(tls.to_ascii_lowercase());
    }
    parts.join(" ")
}

fn format_uptime(seconds: Option<u64>) -> String {
    let seconds = seconds.unwrap_or_default();
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let seconds = seconds % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn format_dashboard_date(timestamp: Option<i64>) -> String {
    use chrono::{DateTime, Local, Utc};

    timestamp
        .and_then(|timestamp| DateTime::<Utc>::from_timestamp(timestamp, 0))
        .map(|date| date.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "--/--".to_string())
}

fn format_used_traffic(upload: &str, download: &str) -> String {
    let used_bytes = parse_traffic_bytes(upload).saturating_add(parse_traffic_bytes(download));
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut amount = used_bytes as f64;
    let mut unit = 0;
    while amount >= 1024.0 && unit < UNITS.len() - 1 {
        amount /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{used_bytes} B")
    } else {
        format!("{amount:.2} {}", UNITS[unit])
    }
}

fn parse_traffic_bytes(value: &str) -> u64 {
    let mut parts = value.split_whitespace();
    let Some(amount) = parts.next().and_then(|amount| amount.parse::<f64>().ok()) else {
        return 0;
    };
    let multiplier = match parts.next().unwrap_or("B").to_ascii_uppercase().as_str() {
        "KB" => 1024_f64,
        "MB" => 1024_f64.powi(2),
        "GB" => 1024_f64.powi(3),
        "TB" => 1024_f64.powi(4),
        _ => 1_f64,
    };
    (amount * multiplier).max(0.0) as u64
}

#[cfg(test)]
mod tests {
    use super::{format_uptime, format_used_traffic, protocol_label};
    use crate::services::subscription_manager::SubscriptionNode;

    fn node(protocol: &str, transport: &str, tls: &str) -> SubscriptionNode {
        SubscriptionNode {
            name: "node".to_string(),
            protocol: protocol.to_string(),
            transport: transport.to_string(),
            tls: tls.to_string(),
            address: "node.example.com".to_string(),
        }
    }

    #[test]
    fn dashboard_uptime_is_formatted_as_hours_minutes_seconds() {
        assert_eq!(format_uptime(None), "00:00:00");
        assert_eq!(format_uptime(Some(0)), "00:00:00");
        assert_eq!(format_uptime(Some(59)), "00:00:59");
        assert_eq!(format_uptime(Some(3661)), "01:01:01");
        assert_eq!(format_uptime(Some(100 * 3600)), "100:00:00");
    }

    #[test]
    fn dashboard_used_traffic_adds_upload_and_download() {
        assert_eq!(format_used_traffic("1.00 GB", "512.00 MB"), "1.50 GB");
    }

    #[test]
    fn dashboard_protocol_shows_protocol_transport_and_security() {
        assert_eq!(
            protocol_label(&node("VLESS", "TCP", "reality")),
            "vless tcp reality"
        );
        // A node without a security layer only names its protocol and transport.
        assert_eq!(protocol_label(&node("trojan", "tcp", "None")), "trojan tcp");
    }
}
