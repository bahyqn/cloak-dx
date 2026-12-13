use std::{collections::HashMap, sync::Arc};

use dioxus::prelude::*;

use crate::{
    components::{
        network::{
            google_ping_outcome, run_dns_test, run_google_test, run_ippure_test, run_service_tests,
            service_outcome, NetworkTestUi, NodeProbe, NodeResultPersistence, ProbeTarget,
        },
        proxies::{start_test_run, ProxyTestUi, TestKind},
    },
    i18n::I18n,
    services::{
        app_log::AppLog,
        database::{Database, Subscription},
        network_test::{DnsLeakResult, DnsLeakVerdict},
        proxy_core::{ProxyCoreService, ProxyCoreStatus},
        subscription_manager::{subscription_node_key, SubscriptionNode},
        test_results::{NetworkCheck, SharedTestResults},
    },
};

#[component]
pub(super) fn ConnectivityTests(
    selected_node: Option<SubscriptionNode>,
    subscription: Option<Subscription>,
) -> Element {
    let i18n = use_context::<I18n>();
    let database = use_context::<Arc<Database>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let app_log = use_context::<AppLog>();
    let test_ui = use_context::<ProxyTestUi>();
    let shared = use_context::<SharedTestResults>();
    let NetworkTestUi {
        provider,
        ip_provider,
        services,
    } = use_context::<NetworkTestUi>();
    let node_key = selected_node.as_ref().map(subscription_node_key);
    // The Dashboard reads the same per-node results the Network page and the
    // failover probes publish, so a test started anywhere fills this card.
    let network_snapshot = (shared.network)();
    let running_snapshot = (shared.running)();
    let node_results = node_key
        .as_deref()
        .and_then(|key| network_snapshot.get(key))
        .cloned()
        .unwrap_or_default();
    let node_running = node_key
        .as_deref()
        .and_then(|key| running_snapshot.get(key));
    let dns_result = node_results.dns.clone();
    let running = node_running.is_some_and(|checks| checks.contains(&NetworkCheck::Dns));
    let services_running = node_running.is_some_and(|checks| {
        checks.contains(&NetworkCheck::Services) || checks.contains(&NetworkCheck::GooglePing)
    });
    let status = use_core_status(Arc::clone(&proxy_core));
    let running_here = status.running
        && subscription
            .as_ref()
            .is_some_and(|subscription| status.subscription_id == Some(subscription.id));
    let running_key = running_here
        .then(|| {
            subscription
                .as_ref()
                .and_then(|subscription| subscription.selected_node_key.clone())
        })
        .flatten();
    let running_port = running_here.then_some(status.socks_port).flatten();
    // Never probe through a core that serves another subscription or node:
    // that would attribute one connection's results to the selected node. The
    // Network page falls back to a temporary core for the same reason.
    let probe_target = match (node_key.as_deref(), subscription.as_ref()) {
        (Some(key), Some(_subscription))
            if running_port.is_some() && running_key.as_deref() == Some(key) =>
        {
            running_port.map(ProbeTarget::Running)
        }
        (Some(key), Some(subscription)) => Some(ProbeTarget::Node(Box::new(NodeProbe::new(
            Arc::clone(&proxy_core),
            Arc::clone(&database),
            subscription.clone(),
            key.to_string(),
        )))),
        _ => None,
    };
    let node_name = selected_node
        .as_ref()
        .map(|node| node.name.as_str())
        .or(status.node_name.as_deref());
    let (leak_summary, leak_style, pollution_summary, pollution_style) = dns_summary(
        dns_result.as_ref(),
        node_results.exit_country(node_name).as_deref(),
        running,
    );
    let leak_text = i18n.t(leak_summary);
    let pollution_text = i18n.t(pollution_summary);
    let dns_key = node_key.clone();
    let dns_target = probe_target.clone();
    let run_dns = move |_| {
        let (Some(target), Some(key)) = (dns_target.clone(), dns_key.clone()) else {
            return;
        };
        run_dns_test(target, shared, key, provider(), app_log);
    };

    // Latency and packet loss are measured by the Proxies page; this card
    // mirrors the selected node's latest values (live signals first, then the
    // persisted result from an earlier test). Reading the same signals and the
    // same database rows keeps the two pages in sync in both directions, even
    // after node switches or a restart.
    let data_revision = use_context::<Signal<u64>>();
    let _revision = data_revision();
    let subscription_id = subscription.as_ref().map(|subscription| subscription.id);
    let engine = proxy_core.active_engine(&database);
    // Query for the engine this render describes, so a node switch or engine
    // switch never reads another engine's rows.
    let persisted_results = subscription_id
        .and_then(|subscription_id| database.node_test_results(subscription_id, &engine).ok())
        .unwrap_or_default();
    let persisted_result = node_key.as_deref().and_then(|node_key| {
        persisted_results
            .iter()
            .find(|result| result.node_key == node_key)
    });
    // Proxies runs the same function, so the spinner and the result are shared
    // between the two pages.
    let testing_snapshot = (test_ui.testing)();
    let latency_running = node_key
        .as_deref()
        .and_then(|key| testing_snapshot.get(key).copied())
        == Some(TestKind::Latency)
        || node_running.is_some_and(|checks| checks.contains(&NetworkCheck::Latency));
    let latency_snapshot = (test_ui.latencies)();
    let live_latency = node_key
        .as_deref()
        .and_then(|node_key| latency_snapshot.get(node_key).cloned());
    let persisted_failed = persisted_result.is_some_and(|result| result.latency_failed);
    let latency_failed =
        live_latency.as_deref() == Some("Failed") || (live_latency.is_none() && persisted_failed);
    let latency_text = if latency_running {
        i18n.t("Testing...").to_string()
    } else {
        live_latency
            .or_else(|| {
                if persisted_failed {
                    Some("Failed".to_string())
                } else {
                    persisted_result
                        .and_then(|result| result.latency_ms)
                        .map(|latency| format!("{latency} ms"))
                }
            })
            .unwrap_or_else(|| "-- ms".to_string())
    };
    let latency_label = if latency_failed {
        i18n.t("Failed").to_string()
    } else {
        latency_text
    };
    let latency_style = if latency_failed {
        failure_style()
    } else {
        String::new()
    };
    let loss_snapshot = (test_ui.packet_losses)();
    let packet_loss = node_key
        .as_deref()
        .and_then(|node_key| loss_snapshot.get(node_key))
        .and_then(|text| text.trim_end_matches('%').trim().parse::<u8>().ok())
        .or_else(|| persisted_result.and_then(|result| result.packet_loss));
    let (loss_text, loss_style) = match packet_loss {
        Some(loss) => (format!("{loss} %"), packet_loss_style(loss)),
        None => ("-- %".to_string(), String::new()),
    };
    let google_ping_result = node_results.google_ping.clone();
    let (ping_text, ping_color) =
        google_ping_outcome(google_ping_result.as_ref(), services_running);
    let selected_services = services();
    let service_snapshot = node_results.services.clone().unwrap_or_default();
    let can_run_services = probe_target.is_some() && !services_running;
    let services_key = node_key.clone();
    let services_target = probe_target.clone();
    let run_services = move |_| {
        let (Some(target), Some(key)) = (services_target.clone(), services_key.clone()) else {
            return;
        };
        run_service_tests(target, shared, key, services, app_log);
    };

    let can_test_latency = node_key.is_some() && subscription.is_some() && !latency_running;
    // Latency tests go through the Proxies pipeline, so the result lands in the
    // same shared signals and database row no matter which page started it.
    let latency_key = node_key.clone();
    let latency_name = selected_node.as_ref().map(|node| node.name.clone());
    let latency_subscription = subscription.clone();
    let latency_core = Arc::clone(&proxy_core);
    let latency_database = Arc::clone(&database);
    let run_latency = move |_| {
        run_selected_latency(
            latency_key.clone(),
            latency_name.clone(),
            latency_subscription.clone(),
            Arc::clone(&latency_core),
            Arc::clone(&latency_database),
            test_ui,
            app_log,
        );
    };

    // "Test All" adds the Network probes on top of the latency run. They use
    // the same target the Network page would pick for this node: the running
    // core when it serves the node, otherwise a temporary core.
    let all_key = node_key.clone();
    let all_target = probe_target.clone();
    let all_name = selected_node.as_ref().map(|node| node.name.clone());
    let all_subscription = subscription.clone();
    let all_core = Arc::clone(&proxy_core);
    let all_database = Arc::clone(&database);
    let all_result_persist = subscription
        .as_ref()
        .map(|subscription| NodeResultPersistence {
            database: Arc::clone(&database),
            subscription_id: subscription.id,
            engine: engine.clone(),
        });
    let run_all = move |_| {
        run_selected_latency(
            all_key.clone(),
            all_name.clone(),
            all_subscription.clone(),
            Arc::clone(&all_core),
            Arc::clone(&all_database),
            test_ui,
            app_log,
        );
        let (Some(target), Some(key)) = (all_target.clone(), all_key.clone()) else {
            return;
        };
        run_google_test(
            target.clone(),
            shared,
            key.clone(),
            app_log,
            all_result_persist.clone(),
        );
        run_ippure_test(
            target.clone(),
            shared,
            key.clone(),
            ip_provider(),
            app_log,
            all_result_persist.clone(),
        );
        run_dns_test(target.clone(), shared, key.clone(), provider(), app_log);
        run_service_tests(target, shared, key, services, app_log);
    };

    rsx! {
        section { class: "card test-card",
            div { class: "card-header", h3 { "{i18n.t(\"Connectivity Test\")}" } }
            div { class: "test-controls",
                button {
                    id: "dash-test-all-btn",
                    class: "btn-primary",
                    disabled: !can_test_latency,
                    onclick: run_all,
                    i { class: "fa-solid fa-check-double" }
                    "{i18n.t(\"Test All\")}"
                }
                button {
                    id: "dash-test-lat-btn",
                    class: "btn-secondary small",
                    disabled: !can_test_latency,
                    onclick: run_latency,
                    if latency_running {
                        i { class: "fa-solid fa-bolt fa-spin" }
                    } else {
                        i { class: "fa-solid fa-bolt" }
                    }
                    if latency_running { "{i18n.t(\"Testing...\")}" } else { "{i18n.t(\"Latency\")}" }
                }
            }
            div { class: "test-results", id: "test-results",
                div { class: "result-item",
                    span { class: "label", "{i18n.t(\"Latency\")}" }
                    span { class: "value", id: "ping-result", style: latency_style, "{latency_label}" }
                }
                div { class: "result-item",
                    span { class: "label", "{i18n.t(\"Packet Loss\")}" }
                    span { class: "value", id: "packet-loss", style: loss_style, "{loss_text}" }
                }
                div { class: "result-item",
                    span { class: "label", "Google Ping" }
                    span { class: "value", id: "google-ping", style: "color: {ping_color}", "{ping_text}" }
                }
            }

            div { class: "dns-header",
                div { class: "test-header-small", style: "margin: 0", "{i18n.t(\"DNS Analysis\")}" }
                button {
                    id: "dash-test-dns-btn",
                    class: "btn-secondary small",
                    disabled: probe_target.is_none() || running,
                    onclick: run_dns,
                    if running {
                        i { class: "fa-solid fa-rotate fa-spin" }
                    } else {
                        i { class: "fa-solid fa-play" }
                    }
                    if running {
                        "{i18n.t(\"Running...\")}"
                    } else if dns_result.is_some() {
                        "{i18n.t(\"Re-run\")}"
                    } else {
                        "{i18n.t(\"Run\")}"
                    }
                }
            }
            div { class: "test-results", id: "dns-results",
                div { class: "result-item",
                    span { class: "label", "{i18n.t(\"DNS Leak\")}" }
                    span { class: "value", id: "dns-leak", style: leak_style, "{leak_text}" }
                }
                div { class: "result-item",
                    span { class: "label", "{i18n.t(\"DNS Pollution\")}" }
                    span { class: "value", id: "dns-pollution", style: pollution_style, "{pollution_text}" }
                }
            }

            div { class: "dns-header",
                div { class: "test-header-small", style: "margin: 0", "{i18n.t(\"Service Access\")}" }
                button {
                    id: "dash-test-service-btn",
                    class: "btn-secondary small",
                    disabled: !can_run_services,
                    onclick: run_services,
                    if services_running {
                        i { class: "fa-solid fa-rotate fa-spin" }
                    } else {
                        i { class: "fa-solid fa-play" }
                    }
                    if services_running {
                        "{i18n.t(\"Running...\")}"
                    } else if service_snapshot.is_empty() {
                        "{i18n.t(\"Run\")}"
                    } else {
                        "{i18n.t(\"Re-run\")}"
                    }
                }
            }
            div { class: "test-results", id: "service-results",
                if selected_services.is_empty() {
                    div { class: "result-item",
                        span { class: "label", "{i18n.t(\"Services\")}" }
                        span { class: "value", "{i18n.t(\"Pick up to four on the Network page\")}" }
                    }
                } else {
                    for service in selected_services.iter() {
                        {
                            let (status, color) = service_outcome(service_snapshot.get(service), services_running);
                            rsx! {
                                div { key: "{service.id()}", class: "result-item",
                                    span { class: "label", "{service.label()}" }
                                    span { class: "value", style: "color: {color}", "{status}" }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Follows the core status so the DNS button enables as soon as the proxy is
/// started, without the dashboard having to be reopened.
fn use_core_status(proxy_core: Arc<ProxyCoreService>) -> ProxyCoreStatus {
    let mut core_status = use_signal(|| proxy_core.status());
    let status_probe = Arc::clone(&proxy_core);
    use_future(move || {
        let status_probe = Arc::clone(&status_probe);
        async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                let next = status_probe.status();
                if core_status() != next {
                    core_status.set(next);
                }
            }
        }
    });
    core_status()
}

/// Starts the Proxies latency pipeline for the node shown on the dashboard.
fn run_selected_latency(
    node_key: Option<String>,
    node_name: Option<String>,
    subscription: Option<Subscription>,
    proxy_core: Arc<ProxyCoreService>,
    database: Arc<Database>,
    test_ui: ProxyTestUi,
    logs: AppLog,
) {
    let (Some(node_key), Some(subscription)) = (node_key, subscription) else {
        return;
    };
    let node_names = Arc::new(
        node_name
            .map(|name| (node_key.clone(), name))
            .into_iter()
            .collect::<HashMap<String, String>>(),
    );
    start_test_run(
        TestKind::Latency,
        vec![node_key],
        proxy_core,
        database,
        subscription,
        false,
        test_ui,
        logs,
        node_names,
    );
}

fn failure_style() -> String {
    "color: var(--danger-color)".to_string()
}

fn packet_loss_style(loss: u8) -> String {
    let color = if loss == 0 {
        "var(--success-color)"
    } else if loss >= 100 {
        "var(--danger-color)"
    } else {
        "var(--warning-color)"
    };
    format!("color: {color}")
}

/// Text and color for the two dashboard DNS rows, derived from the same
/// resolver set the Network page's DNS card displays.
fn dns_summary(
    result: Option<&Result<DnsLeakResult, String>>,
    exit_country: Option<&str>,
    running: bool,
) -> (&'static str, String, &'static str, String) {
    let color = |color: &str| format!("color: {color}");
    match result {
        None if running => ("Testing...", String::new(), "Testing...", String::new()),
        None => ("--", String::new(), "--", String::new()),
        Some(Err(_)) => (
            "Check failed",
            color("var(--danger-color)"),
            "Unknown",
            String::new(),
        ),
        Some(Ok(data)) => {
            let verdict = data.verdict(exit_country);
            let (leak, pollution, tone) = match verdict {
                DnsLeakVerdict::Protected => {
                    ("Safe (No Leak)", "Clean", color("var(--success-color)"))
                }
                DnsLeakVerdict::Mixed => ("Unknown", "Unknown", color("var(--warning-color)")),
                DnsLeakVerdict::Leaking => ("Leaking", "Polluted", color("var(--danger-color)")),
            };
            (leak, tone.clone(), pollution, tone)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::dns_summary;
    use crate::services::network_test::{DnsLeakResult, DnsResolver};

    fn resolver(ip: &str, country: &str) -> DnsResolver {
        DnsResolver {
            ip: ip.to_string(),
            country_code: Some(country.to_string()),
            place: None,
            organization: None,
            sources: Vec::new(),
        }
    }

    fn result(resolvers: Vec<DnsResolver>) -> Result<DnsLeakResult, String> {
        Ok(DnsLeakResult {
            resolvers,
            fallback: None,
        })
    }

    #[test]
    fn dns_rows_stay_empty_until_the_probe_finishes() {
        assert_eq!(dns_summary(None, Some("HK"), false).0, "--");
        assert_eq!(dns_summary(None, Some("HK"), true).0, "Testing...");
    }

    #[test]
    fn resolvers_in_the_exit_country_show_a_clean_dns_path() {
        let value = result(vec![resolver("1.1.1.1", "HK"), resolver("2.2.2.2", "HK")]);

        let (leak, leak_style, pollution, pollution_style) =
            dns_summary(Some(&value), Some("HK"), false);

        assert_eq!(leak, "Safe (No Leak)");
        assert_eq!(pollution, "Clean");
        assert!(leak_style.contains("success-color"));
        assert!(pollution_style.contains("success-color"));
    }

    #[test]
    fn resolvers_outside_the_exit_country_show_a_leak() {
        let value = result(vec![resolver("1.1.1.1", "US")]);

        let (leak, leak_style, pollution, _) = dns_summary(Some(&value), Some("HK"), false);

        assert_eq!(leak, "Leaking");
        assert_eq!(pollution, "Polluted");
        assert!(leak_style.contains("danger-color"));
    }

    #[test]
    fn one_chinese_resolver_is_enough_to_report_a_leak() {
        let value = result(vec![
            resolver("1.1.1.1", "HK"),
            resolver("114.114.114.114", "CN"),
        ]);

        let (leak, _, pollution, _) = dns_summary(Some(&value), Some("HK"), false);

        assert_eq!(leak, "Leaking");
        assert_eq!(pollution, "Polluted");
    }

    #[test]
    fn a_failed_probe_is_reported_instead_of_showing_stale_data() {
        let value: Result<DnsLeakResult, String> = Err("timeout".to_string());

        let (leak, _, pollution, _) = dns_summary(Some(&value), Some("HK"), false);

        assert_eq!(leak, "Check failed");
        assert_eq!(pollution, "Unknown");
    }
}
