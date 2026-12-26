use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
};

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::components::proxies::{
    displayed_proxy_nodes, proxy_display_filters, start_speed_test, switch_subscription_node,
    ProxyTestUi, SpeedTestState, TestKind,
};
use crate::components::select::{Select, SelectOption};
use crate::components::signal_ext::SignalWriteExt;
use crate::i18n::I18n;
use crate::services::{
    app_log::{AppLog, LogLevel},
    country::{country_flag, country_name},
    database::{Database, Subscription},
    network_test::{
        self, DnsLeakProvider, DnsLeakResult, DnsLeakVerdict, DnsResolver, IpCheckProvider,
        IppureResult,
    },
    proxy_core::{ProxyCoreService, TemporaryCore},
    proxy_test::{
        self, CloudflareQualityScores, GoogleExitResult, NetworkQualityGrade, SpeedTestProvider,
        SpeedTestQuality, SpeedtestQualityScores,
    },
    service_access::{self, ServiceCategory, ServiceCheck, ServiceId},
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
    },
    test_results::{NetworkCheck, SharedTestResults},
};

/// Connection a network check runs through.
///
/// The active node is probed through the running core, which is what the
/// Dashboard shows. Any other node selected on the Network page gets a
/// temporary core of its own, so testing it never disturbs the live
/// connection.
#[derive(Clone)]
pub(crate) enum ProbeTarget {
    /// The checks run through the already-running core.
    Running(u16),
    /// The checks run through a throwaway core started for this node.
    Node(Box<NodeProbe>),
}

#[derive(Clone)]
pub(crate) struct NodeProbe {
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Arc<Subscription>,
    node_key: String,
    /// Started once and shared by every clone of this target. A Network test
    /// runs several checks against one node; reusing the temporary core keeps
    /// them from starting four engine processes/config parses for one node.
    core: Arc<OnceLock<Result<SharedTemporaryCore, String>>>,
}

struct SharedTemporaryCore {
    port: u16,
    /// Keeps the process alive until every clone of the target is dropped.
    _core: Mutex<TemporaryCore>,
}

impl NodeProbe {
    /// A temporary-core target for testing one node without touching the
    /// running connection. Used by the Network page and the Failover group
    /// test.
    pub(crate) fn new(
        service: Arc<ProxyCoreService>,
        database: Arc<Database>,
        subscription: Subscription,
        node_key: String,
    ) -> Self {
        Self::with_shared_subscription(service, database, Arc::new(subscription), node_key)
    }

    pub(crate) fn with_shared_subscription(
        service: Arc<ProxyCoreService>,
        database: Arc<Database>,
        subscription: Arc<Subscription>,
        node_key: String,
    ) -> Self {
        Self {
            service,
            database,
            subscription,
            node_key,
            core: Arc::new(OnceLock::new()),
        }
    }

    async fn port(&self) -> Result<u16, String> {
        let probe = self.clone();
        tokio::task::spawn_blocking(move || {
            let shared = probe.core.get_or_init(|| {
                let temporary = probe.service.start_temporary_core(
                    &probe.database,
                    &probe.subscription,
                    &probe.node_key,
                )?;
                let port = temporary
                    .socks_port()
                    .ok_or_else(|| "The test core did not expose a SOCKS inbound.".to_string())?;
                Ok(SharedTemporaryCore {
                    port,
                    _core: Mutex::new(temporary),
                })
            });
            shared
                .as_ref()
                .map(|shared| shared.port)
                .map_err(Clone::clone)
        })
        .await
        .map_err(|error| error.to_string())?
    }
}

impl ProbeTarget {
    /// Resolves the SOCKS port the checks should use. The shared temporary
    /// core lives on the target so every check through a clone reuses it.
    async fn port(&self) -> Result<(u16, Option<TemporaryCore>), String> {
        match self {
            Self::Running(port) => Ok((*port, None)),
            Self::Node(probe) => Ok((probe.port().await?, None)),
        }
    }
}

/// Where a node result should also be persisted.
///
/// The Proxies cards read the same signals and the same database rows, so a
/// Test on the Network page updates the persisted exit/speed/human-bot values
/// without waiting for a Proxies-page run.
#[derive(Clone)]
pub(crate) struct NodeResultPersistence {
    pub database: Arc<Database>,
    pub subscription_id: i64,
    pub engine: String,
}

/// App-scoped inputs for the Network page and the dashboard's test card.
///
/// The measured results themselves live in [`SharedTestResults`], keyed by
/// node, so every view reads one set of values.
#[derive(Clone, Copy)]
pub struct NetworkTestUi {
    pub provider: Signal<DnsLeakProvider>,
    /// Detection site used by the exit-IP quality card. Only IPPure exists
    /// today; the select is ready for additional sites.
    pub ip_provider: Signal<IpCheckProvider>,
    /// The services watched by the Service Access card and the dashboard.
    /// Shared so both views always show the same list.
    pub services: Signal<Vec<ServiceId>>,
}

/// Network page.
///
/// The header selector picks the node to inspect. When it is the node the
/// running core is serving, every check goes through that core's SOCKS inbound;
/// any other node is probed through a temporary core, so it can be checked
/// without touching the live connection. Either way the results go into the
/// app-wide per-node store (`SharedTestResults`), which the Dashboard and the
/// Failover page read too.
#[component]
pub fn NetworkPage() -> Element {
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let i18n = use_context::<I18n>();
    let app_log = use_context::<AppLog>();
    // The core can be started or stopped from the sidebar or the dashboard
    // while this page stays open. `status()` is a plain snapshot, so polling it
    // into a signal is what makes the header and the test buttons follow the
    // real state instead of the state this page last rendered with.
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
    let status = core_status();
    let database = use_context::<Arc<Database>>();
    let network_ui = use_context::<NetworkTestUi>();
    let shared = use_context::<SharedTestResults>();
    let test_ui = use_context::<ProxyTestUi>();
    let data_revision = use_context::<Signal<u64>>();
    let _revision = data_revision();
    let NetworkTestUi {
        mut provider,
        mut ip_provider,
        mut services,
    } = network_ui;

    let subscription = database.selected_subscription().ok().flatten();
    let engine = proxy_core.active_engine(&database);
    let engine_nodes = subscription
        .as_ref()
        .map(|subscription| {
            filter_nodes_for_engine(
                Some(&engine),
                parse_subscription_nodes(&subscription.raw_config),
            )
        })
        .unwrap_or_default();
    let (hide_timeout, hide_without_exit) = proxy_display_filters(&database);
    // Use the Proxies page's own card builder so the Network selector mirrors
    // the nodes that page currently displays: same engine filter, sort order
    // and Hide Timeout / Hide without exit toggles.
    let displayed_nodes = displayed_proxy_nodes(
        &database,
        subscription.as_ref(),
        &engine,
        &engine_nodes,
        test_ui,
        shared,
        (test_ui.sort_mode)(),
        hide_timeout,
        hide_without_exit,
    );
    let node_latencies = displayed_nodes
        .iter()
        .map(|entry| (subscription_node_key(&entry.node), entry.latency.clone()))
        .collect::<HashMap<_, _>>();
    let nodes = displayed_nodes
        .into_iter()
        .map(|entry| entry.node)
        .collect::<Vec<_>>();
    let mut picked_node = use_signal(String::new);
    let switch_busy = use_signal(|| false);

    let app_selected_key = subscription
        .as_ref()
        .and_then(|subscription| subscription.selected_node_key.clone());
    let picked = picked_node();
    let selected_key = if nodes
        .iter()
        .any(|node| subscription_node_key(node) == picked)
    {
        picked
    } else {
        app_selected_key
            .clone()
            .filter(|key| nodes.iter().any(|node| &subscription_node_key(node) == key))
            .or_else(|| nodes.first().map(subscription_node_key))
            .unwrap_or_default()
    };
    let selected_node = nodes
        .iter()
        .find(|node| subscription_node_key(node) == selected_key);
    // The node the running core is actually serving (when it serves this
    // subscription), otherwise the subscription's saved selection. The switch
    // button is disabled when the selector already points at it.
    let running_same_subscription = status.running
        && subscription
            .as_ref()
            .is_some_and(|subscription| status.subscription_id == Some(subscription.id));
    let active_node_key = running_same_subscription
        .then(|| status.node_key.clone().or_else(|| app_selected_key.clone()))
        .flatten()
        .or_else(|| app_selected_key.clone());
    let switch_node_disabled = selected_key.is_empty()
        || active_node_key.as_deref() == Some(selected_key.as_str())
        || switch_busy();
    let switch_database = Arc::clone(&database);
    let switch_core = Arc::clone(&proxy_core);
    let switch_subscription_id = subscription.as_ref().map(|subscription| subscription.id);
    let switch_node_key = selected_key.clone();
    let switch_node_name = selected_node
        .map(|node| node.name.clone())
        .unwrap_or_else(|| selected_key.clone());

    // Speed card state. The throughput probe is the same function the Proxies
    // cards use, and its results land in the same shared signals and database
    // rows, so both views always show one measurement per node.
    let mut speed_provider = use_signal(|| proxy_test::speed_test_provider(&database));
    let speed_running = use_signal(|| false);
    let speed_cancel = use_signal(|| None::<Arc<AtomicBool>>);
    let speed_error = use_signal(|| None::<(String, String)>);
    let speed_external_running = (test_ui.testing)().get(&selected_key) == Some(&TestKind::Speed);
    let speed_busy = speed_running() || speed_external_running;
    let speed_error_message = speed_error()
        .filter(|(key, _)| key == &selected_key)
        .map(|(_, message)| message)
        .unwrap_or_default();
    let persisted_speed = subscription.as_ref().and_then(|subscription| {
        let provider = speed_provider().value();
        database
            .node_speed_results(subscription.id, &engine)
            .ok()
            .and_then(|rows| {
                rows.into_iter()
                    .find(|row| row.node_key == selected_key && row.provider == provider)
            })
    });
    let persisted_download = persisted_speed.as_ref().and_then(|row| row.download_mbps);
    let persisted_upload = persisted_speed.as_ref().and_then(|row| row.upload_mbps);
    let persisted_cloudflare = persisted_speed
        .as_ref()
        .and_then(|row| row.cloudflare_quality())
        .map(|(streaming, gaming, rtc)| CloudflareQualityScores {
            streaming: NetworkQualityGrade::from_index(streaming),
            gaming: NetworkQualityGrade::from_index(gaming),
            rtc: NetworkQualityGrade::from_index(rtc),
        });
    let persisted_speedtest = persisted_speed
        .as_ref()
        .and_then(|row| row.speedtest_quality())
        .map(
            |(browsing, gaming, streaming, video_call)| SpeedtestQualityScores {
                browsing: NetworkQualityGrade::from_index(browsing),
                gaming: NetworkQualityGrade::from_index(gaming),
                streaming: NetworkQualityGrade::from_index(streaming),
                video_call: NetworkQualityGrade::from_index(video_call),
            },
        );
    let live_download = (test_ui.downloads)().get(&selected_key).cloned();
    let live_upload = (test_ui.uploads)().get(&selected_key).cloned();
    let live_quality = (test_ui.quality_scores)().get(&selected_key).copied();
    let cloudflare_quality = match live_quality {
        Some(SpeedTestQuality::Cloudflare(quality)) => Some(quality),
        _ => persisted_cloudflare,
    };
    let speedtest_quality = match live_quality {
        Some(SpeedTestQuality::Speedtest(quality)) => Some(quality),
        _ => persisted_speedtest,
    };
    let speed_has_live_result = live_download
        .as_deref()
        .is_some_and(|value| value != "Failed");
    let (download_text, download_color) = match live_download.as_deref() {
        None if speed_busy => (i18n.t("Testing...").to_string(), "var(--text-secondary)"),
        None => persisted_download
            .map(|value| (format!("{value:.2} MB/s"), "var(--success-color)"))
            .unwrap_or_else(|| ("-- MB/s".to_string(), "var(--text-secondary)")),
        Some("Failed") => (i18n.t("Failed").to_string(), "var(--danger-color)"),
        Some(value) => (value.to_string(), "var(--success-color)"),
    };
    let (upload_text, upload_color) = match live_upload.as_deref() {
        None if speed_busy => (i18n.t("Testing...").to_string(), "var(--text-secondary)"),
        None => persisted_upload
            .map(|value| (format!("{value:.2} MB/s"), "var(--success-color)"))
            .unwrap_or_else(|| ("-- MB/s".to_string(), "var(--text-secondary)")),
        Some("Failed") => (i18n.t("Failed").to_string(), "var(--danger-color)"),
        Some(value) => (value.to_string(), "var(--success-color)"),
    };

    // The running core can only answer for the node it is serving. Testing any
    // other node starts a temporary core, so the live connection is untouched.
    let running_here = status.running
        && subscription
            .as_ref()
            .is_some_and(|subscription| status.subscription_id == Some(subscription.id));
    let running_key = running_here.then(|| app_selected_key.clone()).flatten();
    let running_port = running_here.then_some(status.socks_port).flatten();

    let probe_target = if selected_key.is_empty() {
        None
    } else if running_port.is_some() && running_key.as_deref() == Some(selected_key.as_str()) {
        running_port.map(ProbeTarget::Running)
    } else {
        subscription.as_ref().map(|subscription| {
            ProbeTarget::Node(Box::new(NodeProbe::new(
                Arc::clone(&proxy_core),
                Arc::clone(&database),
                subscription.clone(),
                selected_key.clone(),
            )))
        })
    };
    // A Network-page IPPure test also writes the Proxies card's human/bot
    // values and the persisted row for the subscription/engine under test.
    let result_persist = subscription
        .as_ref()
        .map(|subscription| NodeResultPersistence {
            database: Arc::clone(&database),
            subscription_id: subscription.id,
            engine: engine.clone(),
        });
    // Each button owns a clone so it can start its own probe (and, for a
    // temporary node, its own throwaway core) without sharing a moved value.
    let header_target = probe_target.clone();
    let header_key = selected_key.clone();
    let google_target = probe_target.clone();
    let google_key = selected_key.clone();
    let ippure_target = probe_target.clone();
    let ippure_key = selected_key.clone();
    let header_result_persist = result_persist.clone();
    let card_google_persist = result_persist.clone();
    let card_ippure_persist = result_persist;
    let dns_target = probe_target.clone();
    let dns_key = selected_key.clone();
    let service_target = probe_target.clone();
    let service_key = selected_key.clone();
    let provider_key = selected_key.clone();
    let ip_provider_key = selected_key.clone();
    let speed_provider_database = Arc::clone(&database);

    // Speed card handlers. The measurement is persisted and published through
    // the shared Proxies signals, so a run started here also updates the node
    // card there (and vice versa). The Proxies card icon calls this same helper.
    let speed_state = SpeedTestState {
        running: speed_running,
        cancel: speed_cancel,
        error: speed_error,
    };
    let speed_start_core = Arc::clone(&proxy_core);
    let speed_start_database = Arc::clone(&database);
    let speed_start_subscription = subscription.clone();
    let speed_start_key = selected_key.clone();
    let speed_start_name = selected_node
        .map(|node| node.name.clone())
        .unwrap_or_else(|| selected_key.clone());
    let speed_start_engine = engine.clone();
    let on_speed_start = move |_| {
        if speed_start_key.is_empty() {
            return;
        }
        let Some(subscription) = speed_start_subscription.clone() else {
            return;
        };
        start_speed_test(
            test_ui,
            speed_state,
            Arc::clone(&speed_start_core),
            Arc::clone(&speed_start_database),
            subscription,
            speed_start_key.clone(),
            speed_start_name.clone(),
            speed_start_engine.clone(),
            app_log,
            data_revision,
            i18n,
        );
    };
    let on_speed_cancel = move |_| {
        if let Some(cancel) = speed_cancel() {
            cancel.store(true, Ordering::SeqCst);
        }
    };

    // Every view publishes into one per-node map, so whichever page (or the
    // background failover cycle) started a test, this selector shows the
    // node's latest results until that node's next test replaces them.
    let network_snapshot = (shared.network)();
    let running_snapshot = (shared.running)();
    let node_results = network_snapshot
        .get(&selected_key)
        .cloned()
        .unwrap_or_default();
    let node_running = running_snapshot.get(&selected_key);
    let google_running =
        node_running.is_some_and(|checks| checks.contains(&NetworkCheck::GoogleExit));
    let ippure_running = node_running.is_some_and(|checks| checks.contains(&NetworkCheck::Ippure));
    let dns_running = node_running.is_some_and(|checks| checks.contains(&NetworkCheck::Dns));
    let services_running = node_running.is_some_and(|checks| {
        checks.contains(&NetworkCheck::Services) || checks.contains(&NetworkCheck::GooglePing)
    });
    let any_running = node_running.is_some_and(|checks| !checks.is_empty());

    // The service list is edited in a modal opened from the Service Access
    // card instead of a row of selects, so up to four services can be checked
    // in one place.
    let mut service_picker_open = use_signal(|| false);
    // Active category tab in the picker; opens on All every time.
    let mut service_picker_tab = use_signal(|| ServiceCategory::All);
    let visible_services = ServiceId::ALL
        .into_iter()
        .filter(|service| service_picker_tab().matches(*service))
        .collect::<Vec<_>>();
    // Under All, rows are grouped under their category name; on a single
    // category tab the tab itself already names the group.
    let service_groups = if service_picker_tab() == ServiceCategory::All {
        ServiceCategory::ALL
            .into_iter()
            .filter(|category| *category != ServiceCategory::All)
            .map(|category| {
                (
                    category,
                    visible_services
                        .iter()
                        .copied()
                        .filter(|service| category.matches(*service))
                        .collect::<Vec<_>>(),
                )
            })
            .filter(|(_, services)| !services.is_empty())
            .collect::<Vec<_>>()
    } else {
        vec![(ServiceCategory::All, visible_services.clone())]
    };
    // Services with an individual probe in flight from the picker modal.
    let service_single_running = use_signal(HashSet::<ServiceId>::new);
    let google_result = node_results.google_exit.clone();
    let ippure_result = node_results.ippure.clone();
    let dns_result = node_results.dns.clone();
    let services_snapshot = services();
    let service_snapshot = node_results.services.clone().unwrap_or_default();
    let google_ping_snapshot = node_results.google_ping.clone();
    let (ping_text, ping_color) = match google_ping_snapshot.as_ref() {
        None if services_running => (i18n.t("Testing...").to_string(), "var(--text-secondary)"),
        None => ("-- ms".to_string(), "var(--text-secondary)"),
        Some(Ok(milliseconds)) => (format!("{milliseconds} ms"), "var(--success-color)"),
        Some(Err(_)) => (i18n.t("Failed").to_string(), "var(--danger-color)"),
    };

    // Google's own localization — the country domain it redirects to — is what
    // a browser experiences, and IP databases can disagree with it (a node
    // registered in one country can be routed to another). IPPure only fills in
    // when Google could not report a country.
    let exit_country = node_results.exit_country(selected_node.map(|node| node.name.as_str()));
    let exit_label = exit_country
        .as_deref()
        .map(|code| {
            country_name(code)
                .map(str::to_string)
                .unwrap_or_else(|| code.to_ascii_uppercase())
        })
        .unwrap_or_else(|| i18n.t("the exit country").to_string());

    // The label next to the selector describes the connection the core is
    // actually serving. Changing the selector only changes what the checks
    // target, so this text deliberately does not follow the selected option.
    let running_node = if status.running {
        status
            .node_name
            .clone()
            .unwrap_or_else(|| i18n.t("No active node").to_string())
    } else {
        i18n.t("No running node").to_string()
    };

    rsx! {
        div { id: "network-view", class: "view-section active network-page",
            div { class: "settings-header",
                h2 { class: "page-title", "{i18n.t(\"Network\")}" }
                div { class: "settings-header-actions",
                    div { class: "network-node-picker",
                        button {
                            id: "network-switch-node-btn",
                            class: "btn-secondary network-switch-node-btn",
                            title: "{i18n.t(\"Switch to selected node\")}",
                            "aria-label": "{i18n.t(\"Switch to selected node\")}",
                            disabled: switch_node_disabled,
                            onclick: move |_| {
                                let Some(subscription_id) = switch_subscription_id else {
                                    return;
                                };
                                switch_subscription_node(
                                    Arc::clone(&switch_database),
                                    Arc::clone(&switch_core),
                                    subscription_id,
                                    switch_node_key.clone(),
                                    switch_node_name.clone(),
                                    app_log,
                                    data_revision,
                                    switch_busy,
                                    test_ui.toast_message,
                                    test_ui.toast_generation,
                                    i18n,
                                );
                            },
                            if switch_busy() {
                                i { class: "fa-solid fa-rotate fa-spin" }
                            } else {
                                i { class: "fa-solid fa-right-left" }
                            }
                        }
                        Select {
                            id: "network-node-select",
                            class: "proxy-sort-select network-node-select",
                            title: i18n.t("Node to test"),
                            aria_label: i18n.t("Node to test"),
                            disabled: nodes.is_empty() || any_running || speed_busy,
                            value: selected_key.clone(),
                            placeholder: i18n.t("No active node").to_string(),
                            options: if nodes.is_empty() {
                                vec![SelectOption::new("", i18n.t("No active node"))]
                            } else {
                                nodes
                                    .iter()
                                    .map(|node| {
                                        let key = subscription_node_key(node);
                                        let latency = node_latencies
                                            .get(&key)
                                            .cloned()
                                            .unwrap_or_default();
                                        let latency = if latency == "Failed" {
                                            i18n.t("Failed").to_string()
                                        } else {
                                            latency
                                        };
                                        SelectOption::new(key, node.name.clone())
                                            .with_trailing(latency)
                                    })
                                    .collect::<Vec<_>>()
                            },
                            onchange: move |value: String| {
                                // Results stay keyed by node, so switching the
                                // selector shows that node's last measurements.
                                picked_node.set(value);
                            },
                        }
                        p { class: "settings-hint network-running-node",
                            i { class: "fa-solid fa-satellite-dish" }
                            "{running_node}"
                        }
                    }
                    button {
                        class: "btn-primary network-run-btn",
                        disabled: probe_target.is_none() || any_running,
                        onclick: move |_| {
                            let Some(target) = header_target.clone() else {
                                return;
                            };
                            run_google_test(
                                target.clone(),
                                shared,
                                header_key.clone(),
                                app_log,
                                header_result_persist.clone(),
                            );
                            run_ippure_test(
                                target.clone(),
                                shared,
                                header_key.clone(),
                                ip_provider(),
                                app_log,
                                header_result_persist.clone(),
                            );
                            run_dns_test(target.clone(), shared, header_key.clone(), provider(), app_log);
                            run_service_tests(target, shared, header_key.clone(), services, app_log);
                        },
                        if any_running {
                            i { class: "fa-solid fa-rotate fa-spin" }
                            "{i18n.t(\"Testing...\")}"
                        } else {
                            i { class: "fa-solid fa-play" }
                            "{i18n.t(\"Test\")}"
                        }
                    }
                }
            }

            if nodes.is_empty() {
                div { class: "network-banner",
                    i { class: "fa-solid fa-circle-info" }
                    div {
                        strong { "{i18n.t(\"No node selected\")}" }
                        span {
                            "{i18n.t(\"Select a subscription in Subscribes; its nodes will appear in the selector above.\")}"
                        }
                    }
                }
            }

            div { class: "network-grid",
                div { class: "settings-card network-card network-card-google",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-brands fa-google" }
                            "{i18n.t(\"Google Exit\")}"
                        }
                        button {
                            class: "btn-secondary small",
                            title: "{i18n.t(\"Test Google exit\")}",
                            disabled: google_target.is_none() || google_running,
                            onclick: move |_| {
                                let Some(target) = google_target.clone() else {
                                    return;
                                };
                                run_google_test(
                                    target,
                                    shared,
                                    google_key.clone(),
                                    app_log,
                                    card_google_persist.clone(),
                                );
                            },
                            if google_running {
                                i { class: "fa-solid fa-rotate fa-spin" }
                            } else {
                                i { class: "fa-solid fa-rotate" }
                            }
                            if google_result.is_none() {
                                "{i18n.t(\"Test\")}"
                            } else {
                                "{i18n.t(\"Re-test\")}"
                            }
                        }
                    }
                    {google_card_body(i18n, google_result.as_ref(), google_running)}
                }

                div { class: "settings-card network-card network-card-services",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-solid fa-globe" }
                            "{i18n.t(\"Service Access\")}"
                        }
                        div { class: "network-card-actions",
                            button {
                                class: "btn-secondary small",
                                id: "service-picker-btn",
                                title: "{i18n.t(\"Choose services\")}",
                                "aria-label": "{i18n.t(\"Choose services\")}",
                                disabled: services_running,
                                onclick: move |_| {
                                    service_picker_tab.set(ServiceCategory::All);
                                    service_picker_open.set(true);
                                },
                                i { class: "fa-solid fa-list-check" }
                                "{i18n.t(\"Choose\")}"
                            }
                            button {
                                class: "btn-secondary small",
                                title: "{i18n.t(\"Test the selected services\")}",
                                disabled: service_target.is_none() || services_running,
                                onclick: move |_| {
                                    let Some(target) = service_target.clone() else {
                                        return;
                                    };
                                    run_service_tests(
                                        target,
                                        shared,
                                        service_key.clone(),
                                        services,
                                        app_log,
                                    );
                                },
                                if services_running {
                                    i { class: "fa-solid fa-rotate fa-spin" }
                                } else {
                                    i { class: "fa-solid fa-rotate" }
                                }
                                if service_snapshot.is_empty() {
                                    "{i18n.t(\"Test\")}"
                                } else {
                                    "{i18n.t(\"Re-test\")}"
                                }
                            }
                        }
                    }
                    div { class: "network-kv-list",
                        if services_snapshot.is_empty() {
                            div { class: "network-empty",
                                i { class: "fa-solid fa-globe" }
                                p { "{i18n.t(\"Pick up to four services to check.\")}" }
                            }
                        } else {
                            for service in services_snapshot.iter() {
                                {service_row(i18n, *service, service_snapshot.get(service), services_running)}
                            }
                        }
                        div { class: "network-kv",
                            span { class: "network-k", "{i18n.t(\"Google ping\")}" }
                            span {
                                class: "network-v",
                                style: "color: {ping_color}",
                                "{ping_text}"
                            }
                        }
                    }
                }

                div { class: "settings-card network-card network-card-ippure",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-solid fa-shield-halved" }
                            "{i18n.t(\"IP Check\")}"
                        }
                        div { class: "network-card-actions",
                            Select {
                                class: "dns-provider-select",
                                title: i18n.t("IP check site"),
                                aria_label: i18n.t("IP check site"),
                                value: ip_provider().value().to_string(),
                                disabled: ippure_running,
                                options: IpCheckProvider::ALL
                                    .iter()
                                    .map(|site| SelectOption::new(site.value(), site.label()))
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let next = IpCheckProvider::from_value(&value);
                                    if next != ip_provider() {
                                        ip_provider.set(next);
                                        // The stored result was measured with
                                        // the previous site.
                                        if !ip_provider_key.is_empty() {
                                            shared.update(&ip_provider_key, |results| {
                                                results.ippure = None;
                                            });
                                        }
                                    }
                                },
                            }
                            button {
                                class: "btn-secondary small",
                                title: "{i18n.t(\"Test the exit IP\")}",
                                disabled: ippure_target.is_none() || ippure_running,
                                onclick: move |_| {
                                    let Some(target) = ippure_target.clone() else {
                                        return;
                                    };
                                    run_ippure_test(
                                        target,
                                        shared,
                                        ippure_key.clone(),
                                        ip_provider(),
                                        app_log,
                                        card_ippure_persist.clone(),
                                    );
                                },
                                if ippure_running {
                                    i { class: "fa-solid fa-rotate fa-spin" }
                                } else {
                                    i { class: "fa-solid fa-rotate" }
                                }
                                if ippure_result.is_none() {
                                    "{i18n.t(\"Test\")}"
                                } else {
                                    "{i18n.t(\"Re-test\")}"
                                }
                            }
                        }
                    }
                    {ippure_card_body(i18n, ippure_result.as_ref(), ippure_running)}
                }

                div { class: "settings-card network-card network-card-speed",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-solid fa-gauge-high" }
                            "{i18n.t(\"Speed Test\")}"
                        }
                        div { class: "network-card-actions speed-card-actions",
                            Select {
                                class: "dns-provider-select",
                                title: i18n.t("Speed test site"),
                                aria_label: i18n.t("Speed test site"),
                                value: speed_provider().value().to_string(),
                                disabled: speed_busy,
                                options: SpeedTestProvider::ALL
                                    .iter()
                                    .map(|site| SelectOption::new(site.value(), site.label()))
                                    .collect::<Vec<_>>(),
                                onchange: move |value: String| {
                                    let next = SpeedTestProvider::from_value(&value);
                                    if next != speed_provider() {
                                        speed_provider.set(next);
                                        let _ = proxy_test::set_speed_test_provider(
                                            &speed_provider_database,
                                            next,
                                        );
                                    }
                                },
                            }
                            div { class: "speed-card-buttons",
                                button {
                                    class: "btn-primary small",
                                    title: "{i18n.t(\"Run the speed test\")}",
                                    disabled: probe_target.is_none() || speed_busy,
                                    onclick: on_speed_start,
                                    if speed_busy {
                                        i { class: "fa-solid fa-rotate fa-spin" }
                                    } else {
                                        i { class: "fa-solid fa-play" }
                                    }
                                    if download_text == "-- MB/s" {
                                        "{i18n.t(\"Start\")}"
                                    } else {
                                        "{i18n.t(\"Re-test\")}"
                                    }
                                }
                                button {
                                    class: "btn-secondary small",
                                    title: "{i18n.t(\"Cancel the speed test\")}",
                                    disabled: speed_cancel().is_none(),
                                    onclick: on_speed_cancel,
                                    i { class: "fa-solid fa-stop" }
                                    "{i18n.t(\"Cancel\")}"
                                }
                            }
                        }
                    }
                    if !speed_error_message.is_empty() && !speed_has_live_result {
                        div { class: "network-error",
                            i { class: "fa-solid fa-triangle-exclamation" }
                            p { "{i18n.t(\"Speed test failed\")}" }
                            span { "{speed_error_message}" }
                        }
                    } else if download_text == "-- MB/s" && upload_text == "-- MB/s" {
                        div { class: "network-empty",
                            if speed_busy {
                                i { class: "fa-solid fa-rotate fa-spin" }
                            } else {
                                i { class: "fa-solid fa-gauge-high" }
                            }
                            p {
                                if speed_busy {
                                    "{i18n.t(\"Testing throughput...\")}"
                                } else {
                                    "{i18n.t(\"Not tested yet\")}"
                                }
                            }
                            span {
                                "{i18n.t(\"Download and upload are measured through the selected node with the same probe the Subscribes node cards use.\")}"
                            }
                        }
                    } else {
                        div { class: "network-kv-list",
                            div { class: "network-kv",
                                span { class: "network-k", "{i18n.t(\"Download\")}" }
                                span {
                                    class: "network-v",
                                    style: "color: {download_color}",
                                    "{download_text}"
                                }
                            }
                            div { class: "network-kv",
                                span { class: "network-k", "{i18n.t(\"Upload\")}" }
                                span {
                                    class: "network-v",
                                    style: "color: {upload_color}",
                                    "{upload_text}"
                                }
                            }
                        }
                    }
                    if speed_provider() == SpeedTestProvider::Cloudflare {
                        div { class: "network-quality",
                            span { class: "network-quality-title",
                                "{i18n.t(\"Network quality\")}"
                            }
                            {quality_row(i18n, "Streaming", cloudflare_quality.map(|quality| quality.streaming))}
                            {quality_row(i18n, "Gaming", cloudflare_quality.map(|quality| quality.gaming))}
                            {quality_row(i18n, "RTC", cloudflare_quality.map(|quality| quality.rtc))}
                        }
                    } else if speed_provider() == SpeedTestProvider::Speedtest {
                        div { class: "network-quality",
                            span { class: "network-quality-title",
                                "{i18n.t(\"Network quality\")}"
                            }
                            {quality_row(i18n, "Browsing", speedtest_quality.map(|quality| quality.browsing))}
                            {quality_row(i18n, "Gaming", speedtest_quality.map(|quality| quality.gaming))}
                            {quality_row(i18n, "Streaming", speedtest_quality.map(|quality| quality.streaming))}
                            {quality_row(i18n, "Video call", speedtest_quality.map(|quality| quality.video_call))}
                        }
                    }
                }

                div { class: "settings-card network-card dns-card",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-solid fa-magnifying-glass-location" }
                            "{i18n.t(\"DNS Leak\")}"
                        }
                        div { class: "network-card-actions",
                            Select {
                                class: "dns-provider-select",
                                title: i18n.t("DNS leak check provider"),
                                aria_label: i18n.t("DNS leak check provider"),
                                value: provider().value().to_string(),
                                disabled: dns_running,
                                options: vec![
                                    SelectOption::new(
                                        DnsLeakProvider::Ipleak.value(),
                                        "https://ipleak.net/",
                                    ),
                                    SelectOption::new(
                                        DnsLeakProvider::BrowserLeaks.value(),
                                        "https://browserleaks.com/dns",
                                    ),
                                ],
                                onchange: move |value: String| {
                                    let next = DnsLeakProvider::from_value(&value);
                                    if next != provider() {
                                        provider.set(next);
                                        // The stored verdict was measured with
                                        // the previous provider.
                                        if !provider_key.is_empty() {
                                            shared.update(&provider_key, |results| {
                                                results.dns = None;
                                            });
                                        }
                                    }
                                },
                            }
                            button {
                                class: "btn-secondary small",
                                title: "{i18n.t(\"Run the DNS leak check\")}",
                                disabled: dns_target.is_none() || dns_running,
                                onclick: move |_| {
                                    let Some(target) = dns_target.clone() else {
                                        return;
                                    };
                                    run_dns_test(target, shared, dns_key.clone(), provider(), app_log);
                                },
                                if dns_running {
                                    i { class: "fa-solid fa-rotate fa-spin" }
                                } else {
                                    i { class: "fa-solid fa-rotate" }
                                }
                                if dns_result.is_none() {
                                    "{i18n.t(\"Test\")}"
                                } else {
                                    "{i18n.t(\"Re-test\")}"
                                }
                            }
                        }
                    }
                    {
                        dns_card_body(
                            i18n,
                            dns_result.as_ref(),
                            exit_country.as_deref(),
                            &exit_label,
                            dns_running,
                        )
                    }
                }
            }

            if service_picker_open() {
                div {
                    class: "modal-overlay active",
                    id: "service-picker-modal",
                    role: "dialog",
                    "aria-modal": "true",
                    div { class: "modal service-picker-modal",
                        div { class: "modal-header",
                            h3 { "{i18n.t(\"Select Services\")}" }
                            button {
                                class: "modal-close",
                                id: "close-service-picker-btn",
                                "aria-label": "{i18n.t(\"Close dialog\")}",
                                onclick: move |_| service_picker_open.set(false),
                                i { class: "fa-solid fa-xmark" }
                            }
                        }
                        div { class: "modal-body",
                            div { class: "service-picker-tabs", role: "tablist",
                                for category in ServiceCategory::ALL {
                                    button {
                                        key: "{category.id()}",
                                        r#type: "button",
                                        role: "tab",
                                        "aria-selected": (service_picker_tab() == category).to_string(),
                                        class: if service_picker_tab() == category { "service-picker-tab active" } else { "service-picker-tab" },
                                        onclick: move |_| service_picker_tab.set(category),
                                        "{i18n.t(category.label())}"
                                    }
                                }
                            }
                            div { class: "service-picker-header",
                                p { class: "service-picker-hint",
                                    "{i18n.t(\"Pick up to four services to check.\")}"
                                }
                                {
                                    let all_target = service_target.clone();
                                    let all_key = service_key.clone();
                                    let all_services = visible_services.clone();
                                    let test_all_disabled = all_target.is_none() || services_running;
                                    rsx! {
                                        button {
                                            class: "btn-secondary small",
                                            id: "service-test-all-btn",
                                            title: "{i18n.t(\"Test all services\")}",
                                            "aria-label": "{i18n.t(\"Test all services\")}",
                                            disabled: test_all_disabled,
                                            onclick: move |_| {
                                                let Some(target) = all_target.clone() else {
                                                    return;
                                                };
                                                run_picker_service_tests(
                                                    target,
                                                    shared,
                                                    all_key.clone(),
                                                    all_services.clone(),
                                                    app_log,
                                                );
                                            },
                                            if services_running {
                                                i { class: "fa-solid fa-rotate fa-spin" }
                                            } else {
                                                i { class: "fa-solid fa-rotate" }
                                            }
                                            "{i18n.t(\"Test all\")}"
                                        }
                                    }
                                }
                            }
                            div { class: "service-picker-list",
                                for group in service_groups {
                                    if group.0 != ServiceCategory::All {
                                        div {
                                            key: "service-group-{group.0.id()}",
                                            class: "service-picker-group",
                                            "{i18n.t(group.0.label())}"
                                        }
                                    }
                                    for service in group.1 {
                                    {
                                        let selected = services_snapshot.contains(&service);
                                        let at_limit =
                                            !selected && services_snapshot.len() >= ServiceId::SELECTED_LIMIT;
                                        let row_target = service_target.clone();
                                        let row_key = service_key.clone();
                                        let mut row_running_signal = service_single_running;
                                        let row_active = services_running
                                            || (service_single_running)().contains(&service);
                                        let (result_text, result_color) = {
                                            let (text, color) = match service_snapshot.get(&service) {
                                                None if row_active => (
                                                    i18n.t("Testing...").to_string(),
                                                    "var(--text-secondary)",
                                                ),
                                                None => ("--".to_string(), "var(--text-secondary)"),
                                                Some(Ok(check)) => (
                                                    format!(
                                                        "{} · {} ms",
                                                        i18n.t("OK"),
                                                        check.latency_ms
                                                    ),
                                                    "var(--success-color)",
                                                ),
                                                Some(Err(_)) => (
                                                    i18n.t("Failed").to_string(),
                                                    "var(--danger-color)",
                                                ),
                                            };
                                            (text, color.to_string())
                                        };
                                        let result_title = match service_snapshot.get(&service) {
                                            Some(Ok(check)) => format!("HTTP {}", check.status),
                                            Some(Err(error)) => error.clone(),
                                            None => String::new(),
                                        };
                                        let row_test_disabled =
                                            row_target.is_none() || row_active;
                                        let row_service = service;
                                        rsx! {
                                            div {
                                                key: "{service.id()}",
                                                class: if selected { "service-picker-row selected" } else if at_limit { "service-picker-row disabled" } else { "service-picker-row" },
                                                label { class: "service-picker-select",
                                                    input {
                                                        r#type: "checkbox",
                                                        checked: selected,
                                                        disabled: services_running || at_limit,
                                                        onchange: move |event| {
                                                            let next = ServiceId::set_selected(
                                                                &services(),
                                                                service,
                                                                event.checked(),
                                                            );
                                                            services.set(next.clone());
                                                            // Results are shared between the card and
                                                            // the picker, so changing the watched list
                                                            // must not discard any stored results.
                                                        },
                                                    }
                                                    span { class: "service-picker-name", "{service.label()}" }
                                                }
                                                div { class: "service-picker-actions",
                                                    button {
                                                        class: "btn-icon service-test-btn",
                                                        title: "{i18n.t(\"Test this service\")}",
                                                        "aria-label": "{i18n.t(\"Test this service\")}",
                                                        disabled: row_test_disabled,
                                                        onclick: move |_| {
                                                            let Some(target) = row_target.clone() else {
                                                                return;
                                                            };
                                                            if row_running_signal().contains(&row_service) {
                                                                return;
                                                            }
                                                            row_running_signal
                                                                .with_mut(|set| { set.insert(row_service); });
                                                            let shared = shared;
                                                            let key = row_key.clone();
                                                            let logs = app_log;
                                                            spawn_forever(async move {
                                                                check_single_service(
                                                                    target,
                                                                    shared,
                                                                    key,
                                                                    row_service,
                                                                    logs,
                                                                )
                                                                .await;
                                                                row_running_signal.with_mut_if_alive(
                                                                    |set| {
                                                                        set.remove(&row_service);
                                                                    },
                                                                );
                                                            });
                                                        },
                                                        if row_active {
                                                            i { class: "fa-solid fa-rotate fa-spin" }
                                                        } else {
                                                            i { class: "fa-solid fa-rotate" }
                                                        }
                                                    }
                                                    span {
                                                        class: "service-picker-result",
                                                        title: "{result_title}",
                                                        style: "color: {result_color}",
                                                        "{result_text}"
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                }
                            }
                        }
                        div { class: "modal-footer",
                            span { class: "service-picker-count",
                                "{services_snapshot.len()} / {ServiceId::SELECTED_LIMIT}"
                            }
                            button {
                                class: "btn-primary",
                                id: "service-picker-done-btn",
                                onclick: move |_| service_picker_open.set(false),
                                "{i18n.t(\"Done\")}"
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Runs the Google exit probe for one node and publishes the result.
///
/// This is the same check the Network page's Google card, the dashboard's
/// Test All and the Failover page's group test run; callers that do not want
/// to wait (the per-card buttons) use [`run_google_test`] instead.
pub(crate) async fn check_google(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    logs: AppLog,
    persist: Option<NodeResultPersistence>,
) {
    shared.start(&node_key, NetworkCheck::GoogleExit);
    let generation = shared.current_generation();
    logs.record(LogLevel::Info, "Google exit", "Google exit test started.");
    let result = match target.port().await {
        Ok((socks_port, _core)) => network_test::test_google_exit(socks_port).await,
        Err(error) => Err(error),
    };
    match &result {
        Ok(exit) => logs.record(
            LogLevel::Success,
            "Google exit",
            google_exit_log_message(exit),
        ),
        Err(error) => logs.record(LogLevel::Error, "Google exit", error.clone()),
    }
    if shared.is_current(generation) {
        if let Ok(exit) = &result {
            if let Some(persist) = &persist {
                // Change detection lives in the database layer: an identical
                // exit is not written again.
                let _ = persist.database.record_node_google_exit(
                    persist.subscription_id,
                    &persist.engine,
                    &node_key,
                    &exit.ip,
                    exit.country_code.as_deref(),
                    exit.country.as_deref(),
                    exit.region.as_deref(),
                );
            }
        }
        shared.update(&node_key, |results| results.google_exit = Some(result));
        shared.finish(&node_key, NetworkCheck::GoogleExit);
    }
}

pub(crate) fn run_google_test(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    logs: AppLog,
    persist: Option<NodeResultPersistence>,
) {
    // Results live at the app scope, so navigating away must not cancel them;
    // the node key keeps a late answer attached to the node it describes.
    spawn_forever(check_google(target, shared, node_key, logs, persist));
}

pub(crate) async fn check_ippure(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    provider: IpCheckProvider,
    logs: AppLog,
    persist: Option<NodeResultPersistence>,
) {
    shared.start(&node_key, NetworkCheck::Ippure);
    let generation = shared.current_generation();
    logs.record(
        LogLevel::Info,
        provider.label(),
        format!("{} test started.", provider.label()),
    );
    let result = match target.port().await {
        Ok((socks_port, _core)) => network_test::test_ip_check(socks_port, provider).await,
        Err(error) => Err(error),
    };
    match &result {
        Ok(ippure) => logs.record(
            LogLevel::Success,
            provider.label(),
            ippure_log_message(ippure),
        ),
        Err(error) => logs.record(LogLevel::Error, provider.label(), error.clone()),
    }
    if shared.is_current(generation) {
        publish_ippure(&node_key, &result, shared, persist.as_ref());
        shared.update(&node_key, |results| results.ippure = Some(result));
        shared.finish(&node_key, NetworkCheck::Ippure);
    }
}

/// Writes one IPPure result into the Proxies card signals and the persisted
/// row, so a Network/Dashboard/Failover test updates both views.
pub(crate) fn publish_ippure(
    node_key: &str,
    result: &Result<IppureResult, String>,
    shared: SharedTestResults,
    persist: Option<&NodeResultPersistence>,
) {
    let (human, bot, risk) = match result {
        Ok(ippure) => (ippure.human_ratio, ippure.bot_ratio, ippure.risk_score),
        Err(_) => (None, None, None),
    };
    let mut human_ratios = shared.human_ratios;
    let mut bot_ratios = shared.bot_ratios;
    match human {
        Some(ratio) => {
            human_ratios
                .write()
                .insert(node_key.to_string(), format!("{ratio:.1}%"));
        }
        None => {
            human_ratios.write().remove(node_key);
        }
    }
    match bot {
        Some(ratio) => {
            bot_ratios
                .write()
                .insert(node_key.to_string(), format!("{ratio:.1}%"));
        }
        None => {
            bot_ratios.write().remove(node_key);
        }
    }
    if let Some(persist) = persist {
        let _ = persist.database.record_node_ippure(
            persist.subscription_id,
            &persist.engine,
            node_key,
            human,
            bot,
            risk,
        );
    }
}

pub(crate) fn run_ippure_test(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    provider: IpCheckProvider,
    logs: AppLog,
    persist: Option<NodeResultPersistence>,
) {
    spawn_forever(check_ippure(
        target, shared, node_key, provider, logs, persist,
    ));
}

pub(crate) async fn check_dns(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    provider: DnsLeakProvider,
    logs: AppLog,
) {
    shared.start(&node_key, NetworkCheck::Dns);
    let generation = shared.current_generation();
    logs.record(
        LogLevel::Info,
        "DNS leak",
        format!("DNS leak test started via {}.", provider.label()),
    );
    let result = match target.port().await {
        Ok((socks_port, _core)) => network_test::test_dns_leak(socks_port, provider).await,
        Err(error) => Err(error),
    };
    match &result {
        Ok(data) => {
            let fallback = data
                .fallback
                .map(|fallback| format!(" (via {})", fallback.label()))
                .unwrap_or_default();
            logs.record(
                LogLevel::Success,
                "DNS leak",
                format!(
                    "{}: {} resolver(s) observed{fallback}.",
                    provider.label(),
                    data.resolvers.len()
                ),
            );
        }
        Err(error) => logs.record(
            LogLevel::Error,
            "DNS leak",
            format!("{}: {error}", provider.label()),
        ),
    }
    if shared.is_current(generation) {
        shared.update(&node_key, |results| results.dns = Some(result));
        shared.finish(&node_key, NetworkCheck::Dns);
    }
}

/// Starts the DNS leak probe and writes into the shared per-node results.
///
/// The dashboard's DNS section runs the same probe against the same node, so
/// both views always show one result.
pub(crate) fn run_dns_test(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    provider: DnsLeakProvider,
    logs: AppLog,
) {
    spawn_forever(check_dns(target, shared, node_key, provider, logs));
}

/// Runs the Service Access checks and the Google ping probe for one node.
///
/// Selected services are probed concurrently; the ping always runs so the
/// dashboard's Google Ping row is filled even when Google is not one of the
/// watched services. Both views read the same per-node results.
pub(crate) async fn check_services(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    selected: Vec<ServiceId>,
    logs: AppLog,
) {
    shared.start(&node_key, NetworkCheck::Services);
    shared.start(&node_key, NetworkCheck::GooglePing);
    let generation = shared.current_generation();
    logs.record(
        LogLevel::Info,
        "Service Access",
        format!(
            "Service access test started for {} service(s); Google Ping started.",
            selected.len()
        ),
    );
    let outcome = match target.port().await {
        Ok((socks_port, core)) => {
            let mut probes = Vec::with_capacity(selected.len());
            for service in selected.iter().copied() {
                probes.push(tokio::spawn(async move {
                    (
                        service,
                        service_access::test_service(socks_port, service).await,
                    )
                }));
            }
            let ping = service_access::test_google_ping(socks_port).await;
            let mut checks = HashMap::new();
            for probe in probes {
                if let Ok((service, outcome)) = probe.await {
                    checks.insert(service, outcome);
                }
            }
            // The temporary core (when one was started) must stay alive until
            // every probe through it has finished.
            drop(core);
            (Some(checks), ping)
        }
        Err(error) => {
            // Record the failure under every watched service so the rows show
            // it instead of a blank slot.
            let failed = selected
                .iter()
                .copied()
                .map(|service| (service, Err(error.clone())))
                .collect();
            (Some(failed), Err(error))
        }
    };
    let (checks, ping) = outcome;
    if let Some(checks) = &checks {
        for (service, outcome) in checks {
            match outcome {
                Ok(check) => logs.record(
                    LogLevel::Success,
                    "Service Access",
                    format!(
                        "{}: OK · {} ms (HTTP {})",
                        service.label(),
                        check.latency_ms,
                        check.status
                    ),
                ),
                Err(error) => logs.record(
                    LogLevel::Error,
                    "Service Access",
                    format!("{}: {error}", service.label()),
                ),
            }
        }
    }
    match &ping {
        Ok(milliseconds) => logs.record(
            LogLevel::Success,
            "Google Ping",
            format!("{milliseconds} ms"),
        ),
        Err(error) => logs.record(LogLevel::Error, "Google Ping", error.clone()),
    }
    if shared.is_current(generation) {
        shared.update(&node_key, |results| {
            // Merge instead of replacing: the card's selected-service test and
            // the picker's individual/all tests share one result map, so a
            // partial run must keep the other services' latest results.
            if let Some(checks) = checks {
                results
                    .services
                    .get_or_insert_with(HashMap::new)
                    .extend(checks);
            }
            results.google_ping = Some(ping);
        });
        shared.finish(&node_key, NetworkCheck::Services);
        shared.finish(&node_key, NetworkCheck::GooglePing);
    }
}

pub(crate) fn run_service_tests(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    services: Signal<Vec<ServiceId>>,
    logs: AppLog,
) {
    spawn_forever(check_services(target, shared, node_key, services(), logs));
}

/// Runs the Service Access check for the services in the picker's active tab
/// (every service when the All tab is selected).
pub(crate) fn run_picker_service_tests(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    services: Vec<ServiceId>,
    logs: AppLog,
) {
    spawn_forever(check_services(target, shared, node_key, services, logs));
}

/// Probes one service and merges its result into the node's existing service
/// map, leaving other services' results intact.
pub(crate) async fn check_single_service(
    target: ProbeTarget,
    shared: SharedTestResults,
    node_key: String,
    service: ServiceId,
    logs: AppLog,
) {
    let generation = shared.current_generation();
    logs.record(
        LogLevel::Info,
        "Service Access",
        format!("Service access test started for {}.", service.label()),
    );
    let result = match target.port().await {
        Ok((socks_port, _core)) => service_access::test_service(socks_port, service).await,
        Err(error) => Err(error),
    };
    match &result {
        Ok(check) => logs.record(
            LogLevel::Success,
            "Service Access",
            format!(
                "{}: OK · {} ms (HTTP {})",
                service.label(),
                check.latency_ms,
                check.status
            ),
        ),
        Err(error) => logs.record(
            LogLevel::Error,
            "Service Access",
            format!("{}: {error}", service.label()),
        ),
    }
    if shared.is_current(generation) {
        shared.update(&node_key, |results| {
            results
                .services
                .get_or_insert_with(HashMap::new)
                .insert(service, result);
        });
    }
}

/// Formats a Google exit result for the application log.
fn google_exit_log_message(exit: &GoogleExitResult) -> String {
    let country = exit
        .country_code
        .as_deref()
        .map(|code| match country_flag(code) {
            Some(flag) => format!("{flag} {code}"),
            None => code.to_string(),
        });
    let place = match (exit.region.as_deref(), exit.country.as_deref()) {
        (Some(region), Some(country)) => format!("{region}, {country}"),
        (Some(region), None) => region.to_string(),
        (None, Some(country)) => country.to_string(),
        (None, None) => "unknown location".to_string(),
    };
    match country {
        Some(country) => format!("{country} · {place} · {}", exit.ip),
        None => format!("{place} · {}", exit.ip),
    }
}

/// Formats an IPPure result for the application log.
fn ippure_log_message(result: &IppureResult) -> String {
    let place = result
        .place
        .clone()
        .or_else(|| result.country_code.clone())
        .unwrap_or_else(|| "unknown location".to_string());
    match result.risk_score {
        Some(score) => format!("{} · {place} · risk {score}/100", result.ip),
        None => format!("{} · {place}", result.ip),
    }
}

/// Text and color for one service row, shared by the Network card and the
/// dashboard.
pub(crate) fn service_outcome(
    result: Option<&Result<ServiceCheck, String>>,
    running: bool,
) -> (String, &'static str) {
    match result {
        None if running => ("Testing...".to_string(), "var(--text-secondary)"),
        None => ("--".to_string(), "var(--text-secondary)"),
        Some(Ok(check)) => (
            format!("OK · {} ms", check.latency_ms),
            "var(--success-color)",
        ),
        Some(Err(_)) => ("Failed".to_string(), "var(--danger-color)"),
    }
}

/// Text and color for the dashboard's Google Ping row.
pub(crate) fn google_ping_outcome(
    result: Option<&Result<u64, String>>,
    running: bool,
) -> (String, &'static str) {
    match result {
        None if running => ("Testing...".to_string(), "var(--text-secondary)"),
        None => ("-- ms".to_string(), "var(--text-secondary)"),
        Some(Ok(milliseconds)) => (format!("{milliseconds} ms"), "var(--success-color)"),
        Some(Err(_)) => ("Failed".to_string(), "var(--danger-color)"),
    }
}

fn service_row(
    i18n: I18n,
    service: ServiceId,
    result: Option<&Result<ServiceCheck, String>>,
    running: bool,
) -> Element {
    let (status, color) = match result {
        None if running => (i18n.t("Testing...").to_string(), "var(--text-secondary)"),
        None => ("--".to_string(), "var(--text-secondary)"),
        Some(Ok(check)) => (
            format!("{} · {} ms", i18n.t("OK"), check.latency_ms),
            "var(--success-color)",
        ),
        Some(Err(_)) => (i18n.t("Failed").to_string(), "var(--danger-color)"),
    };
    let title = match result {
        Some(Ok(check)) => format!("HTTP {}", check.status),
        Some(Err(error)) => error.clone(),
        None => String::new(),
    };
    rsx! {
        div { key: "{service.id()}", class: "network-kv",
            span { class: "network-k", "{service.label()}" }
            span {
                class: "network-v",
                title: "{title}",
                style: "color: {color}",
                "{status}"
            }
        }
    }
}

/// One Cloudflare AIM score row: name, five stars and the grade label.
///
/// `None` keeps the row visible in its default state (five empty stars and an
/// em dash) while the node has no stored result for the selected site.
fn quality_row(i18n: I18n, label: &'static str, grade: Option<NetworkQualityGrade>) -> Element {
    let stars = grade.map_or(0, NetworkQualityGrade::stars);
    let color = grade.map_or("var(--text-secondary)", NetworkQualityGrade::color);
    let grade_label = grade
        .map(|grade| i18n.t(grade.label()).to_string())
        .unwrap_or_else(|| "—".to_string());
    rsx! {
        div { class: "network-quality-row",
            span { class: "network-quality-name", "{i18n.t(label)}" }
            span { class: "network-quality-rating",
                span {
                    class: "network-quality-stars",
                    style: "color: {color}",
                    for index in 0..5u8 {
                        i {
                            class: if index < stars { "fa-solid fa-star" } else { "fa-regular fa-star" },
                        }
                    }
                }
                span {
                    class: "network-quality-grade",
                    style: "color: {color}",
                    "{grade_label}"
                }
            }
        }
    }
}

fn google_card_body(
    i18n: I18n,
    result: Option<&Result<GoogleExitResult, String>>,
    running: bool,
) -> Element {
    match result {
        None => rsx! {
            div { class: "network-empty",
                if running {
                    i { class: "fa-solid fa-rotate fa-spin" }
                } else {
                    i { class: "fa-solid fa-globe" }
                }
                p {
                    if running {
                        "{i18n.t(\"Probing Google...\")}"
                    } else {
                        "{i18n.t(\"Not tested yet\")}"
                    }
                }
                span { "{i18n.t(\"Shows the country and city Google infers from the active exit IP.\")}" }
            }
        },
        Some(Err(error)) => rsx! {
            div { class: "network-error",
                i { class: "fa-solid fa-triangle-exclamation" }
                p { "{i18n.t(\"Google exit probe failed\")}" }
                span { "{error}" }
            }
        },
        Some(Ok(exit)) => {
            let flag = exit
                .country_code
                .as_deref()
                .and_then(country_flag)
                .unwrap_or_else(|| "🌐".to_string());
            let code = exit.country_code.clone().unwrap_or_else(|| "—".to_string());
            let country = exit
                .country
                .clone()
                .or_else(|| {
                    exit.country_code
                        .as_deref()
                        .and_then(country_name)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| i18n.t("Unknown").to_string());
            let region = exit
                .region
                .clone()
                .unwrap_or_else(|| i18n.t("Unknown").to_string());
            rsx! {
                div { class: "network-hero",
                    span { class: "network-hero-flag", "{flag}" }
                    div { class: "network-hero-text",
                        span { class: "network-hero-value", "{country}" }
                        span { class: "network-hero-sub", "{code} · {region}" }
                    }
                }
                div { class: "network-kv-list",
                    div { class: "network-kv",
                        span { class: "network-k", "{i18n.t(\"Exit IP\")}" }
                        span {
                            class: "network-v network-mono",
                            title: "{exit.ip}",
                            "{exit.ip}"
                        }
                    }
                    div { class: "network-kv",
                        span { class: "network-k", "{i18n.t(\"Google country\")}" }
                        span { class: "network-v", "{country} · {code}" }
                    }
                    div { class: "network-kv",
                        span { class: "network-k", "{i18n.t(\"City / region\")}" }
                        span { class: "network-v", "{region}" }
                    }
                }
            }
        }
    }
}

fn ippure_card_body(
    i18n: I18n,
    result: Option<&Result<IppureResult, String>>,
    running: bool,
) -> Element {
    match result {
        None => rsx! {
            div { class: "network-empty",
                if running {
                    i { class: "fa-solid fa-rotate fa-spin" }
                } else {
                    i { class: "fa-solid fa-shield-halved" }
                }
                p {
                    if running {
                        "{i18n.t(\"Checking the exit IP...\")}"
                    } else {
                        "{i18n.t(\"Not tested yet\")}"
                    }
                }
                span {
                    "{i18n.t(\"The selected site scores the exit IP for risk, ASN type, native/broadcast and automation.\")}"
                }
            }
        },
        Some(Err(error)) => rsx! {
            div { class: "network-error",
                i { class: "fa-solid fa-triangle-exclamation" }
                p { "{i18n.t(\"IP check failed\")}" }
                span { "{error}" }
            }
        },
        Some(Ok(data)) => {
            let (risk_label, risk_color) = data.risk_level().unwrap_or(("—", "#64748b"));
            let score = data
                .risk_score
                .map(|score| score.to_string())
                .unwrap_or_else(|| "—".to_string());
            let meter = data.risk_score.unwrap_or(0).min(100);
            let asn = data
                .asn_number
                .map(|number| format!("AS{number}"))
                .unwrap_or_else(|| "—".to_string());
            let organization = data
                .asn_organization
                .clone()
                .unwrap_or_else(|| i18n.t("Unknown").to_string());
            let flag = data
                .country_code
                .as_deref()
                .and_then(country_flag)
                .unwrap_or_else(|| "🌐".to_string());
            let place = data
                .place
                .clone()
                .or_else(|| {
                    data.country_code
                        .as_deref()
                        .and_then(country_name)
                        .map(str::to_string)
                })
                .unwrap_or_else(|| i18n.t("Unknown").to_string());
            let ratios = match (data.human_ratio, data.bot_ratio) {
                (Some(human), Some(bot)) => format!(
                    "{human:.1}% {} · {bot:.1}% {}",
                    i18n.t("human"),
                    i18n.t("bot")
                ),
                (Some(human), None) => format!("{human:.1}% {}", i18n.t("human")),
                (None, Some(bot)) => format!("{bot:.1}% {}", i18n.t("bot")),
                (None, None) => "—".to_string(),
            };
            rsx! {
                div { class: "network-score",
                    span {
                        class: "network-score-value",
                        style: "color: {risk_color}",
                        "{score}"
                    }
                    div { class: "network-score-meta",
                        span {
                            class: "network-score-label",
                            style: "color: {risk_color}",
                            "{i18n.t(risk_label)}"
                        }
                        span { class: "network-score-sub", "{i18n.t(\"Risk score\")}" }
                    }
                }
                div { class: "network-meter",
                    div {
                        class: "network-meter-fill",
                        style: "width: {meter}%; background: {risk_color}",
                    }
                }
                div { class: "network-badges",
                    span { class: "network-badge", "{i18n.t(data.ip_type())}" }
                    span { class: "network-badge", "{i18n.t(data.nature())}" }
                    if data.is_warp == Some(true) {
                        span { class: "network-badge warp", "WARP" }
                    }
                }
                div { class: "network-kv-list",
                    div { class: "network-kv",
                        span { class: "network-k", "{i18n.t(\"Exit IP\")}" }
                        span {
                            class: "network-v network-mono",
                            title: "{data.ip}",
                            "{data.ip}"
                        }
                    }
                    div { class: "network-kv",
                        span { class: "network-k", "ASN" }
                        span { class: "network-v", "{asn} · {organization}" }
                    }
                    div { class: "network-kv",
                        span { class: "network-k", "{i18n.t(\"Location\")}" }
                        span { class: "network-v", "{flag} {place}" }
                    }
                    div { class: "network-kv",
                        span { class: "network-k", "{i18n.t(\"Human / bot\")}" }
                        span { class: "network-v", "{ratios}" }
                    }
                }
            }
        }
    }
}

fn dns_card_body(
    i18n: I18n,
    result: Option<&Result<DnsLeakResult, String>>,
    exit_country: Option<&str>,
    exit_label: &str,
    running: bool,
) -> Element {
    match result {
        None => rsx! {
            div { class: "network-empty",
                if running {
                    i { class: "fa-solid fa-rotate fa-spin" }
                } else {
                    i { class: "fa-solid fa-magnifying-glass-location" }
                }
                p {
                    if running {
                        "{i18n.t(\"Probing public resolvers...\")}"
                    } else {
                        "{i18n.t(\"Not tested yet\")}"
                    }
                }
                span {
                    "{i18n.t(\"Random hostnames are resolved through the proxy, so the resolvers this connection actually uses show up here.\")}"
                }
            }
        },
        Some(Err(error)) => rsx! {
            div { class: "network-error",
                i { class: "fa-solid fa-triangle-exclamation" }
                p { "{i18n.t(\"DNS leak check failed\")}" }
                span { "{error}" }
            }
        },
        Some(Ok(data)) => {
            let verdict = data.verdict(exit_country);
            let (icon, summary) = match verdict {
                DnsLeakVerdict::Protected => (
                    "fa-solid fa-circle-check",
                    format!(
                        "{} {} ({} {}).",
                        i18n.t("Resolvers are consistent with"),
                        exit_label,
                        data.resolvers.len(),
                        i18n.t("seen")
                    ),
                ),
                DnsLeakVerdict::Mixed => {
                    let summary = if exit_country.is_none() {
                        i18n.t("The exit country is unknown, so resolver locations cannot be compared. Run the Google exit or IPPure test first.")
                            .to_string()
                    } else {
                        i18n.t("The resolvers have no location data, so they cannot be compared with the exit country.")
                            .to_string()
                    };
                    ("fa-solid fa-scale-balanced", summary)
                }
                DnsLeakVerdict::Leaking => {
                    let known = data
                        .resolvers
                        .iter()
                        .filter(|resolver| resolver.country_code.is_some())
                        .count();
                    let outside = data
                        .resolvers
                        .iter()
                        .filter(|resolver| {
                            resolver.country_code.as_deref().is_some_and(|code| {
                                !exit_country.is_some_and(|exit| {
                                    code.trim().eq_ignore_ascii_case(exit.trim())
                                })
                            })
                        })
                        .count();
                    (
                        "fa-solid fa-triangle-exclamation",
                        format!(
                            "{} {} {} {} {}.",
                            outside,
                            i18n.t("of"),
                            known,
                            i18n.t("resolvers sit outside"),
                            exit_label
                        ),
                    )
                }
            };
            rsx! {
                if let Some(fallback) = data.fallback {
                    div { class: "dns-fallback-note",
                        i { class: "fa-solid fa-circle-info" }
                        span {
                            "{i18n.t(\"ipleak.net did not see this connection's DNS lookups (the resolver answered the probe names from cache), so the resolvers below were measured with\")} {fallback.label()} {i18n.t(\"probes.\")}"
                        }
                    }
                }
                div { class: "dns-verdict {verdict.slug()}",
                    i { class: "{icon}" }
                    div { class: "dns-verdict-text",
                        span { class: "dns-verdict-title", "{i18n.t(verdict.label())}" }
                        span { class: "dns-verdict-sub", "{summary}" }
                    }
                }
                div { class: "dns-resolver-list",
                    for resolver in data.resolvers.iter() {
                        {dns_resolver_row(i18n, resolver)}
                    }
                }
            }
        }
    }
}

fn dns_resolver_row(i18n: I18n, resolver: &DnsResolver) -> Element {
    let flag = resolver
        .country_code
        .as_deref()
        .and_then(country_flag)
        .unwrap_or_else(|| "🌐".to_string());
    let place = resolver
        .place
        .clone()
        .or_else(|| {
            resolver
                .country_code
                .as_deref()
                .and_then(country_name)
                .map(str::to_string)
        })
        .unwrap_or_else(|| i18n.t("Unknown location").to_string());
    let organization = resolver.organization.clone().unwrap_or_default();
    rsx! {
        div { key: "{resolver.ip}", class: "dns-resolver-row",
            span { class: "dns-resolver-flag", "{flag}" }
            div { class: "dns-resolver-main",
                span { class: "dns-resolver-ip", "{resolver.ip}" }
                span { class: "dns-resolver-place", "{place}" }
            }
            span { class: "dns-resolver-org", title: "{organization}", "{organization}" }
            div { class: "dns-resolver-sources",
                for source in resolver.sources.iter() {
                    span { class: "dns-source", "{source}" }
                }
            }
        }
    }
}
