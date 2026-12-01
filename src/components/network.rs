use std::{collections::HashMap, sync::Arc};

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::i18n::I18n;
use crate::services::{
    app_log::{AppLog, LogLevel},
    country::{country_flag, country_name},
    database::{Database, Subscription},
    network_test::{
        self, DnsLeakProvider, DnsLeakResult, DnsLeakVerdict, DnsResolver, IppureResult,
    },
    proxy_core::{ProxyCoreService, TemporaryCore},
    proxy_test::GoogleExitResult,
    service_access::{self, ServiceCheck, ServiceId},
    subscription_manager::{
        country_code_from_name, filter_nodes_for_engine, parse_subscription_nodes,
        subscription_node_key,
    },
};

type GoogleState = Signal<Option<Result<GoogleExitResult, String>>>;
type IppureState = Signal<Option<Result<IppureResult, String>>>;
type DnsState = Signal<Option<Result<DnsLeakResult, String>>>;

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
    subscription: Subscription,
    node_key: String,
}

impl ProbeTarget {
    /// Whether the result belongs to the app-wide "active node" signals.
    pub(crate) fn is_running_node(&self) -> bool {
        matches!(self, Self::Running(_))
    }

    /// Resolves the SOCKS port the checks should use.
    ///
    /// The returned temporary core is kept alive by the caller for as long as
    /// the probe runs; dropping it stops the process.
    async fn port(&self) -> Result<(u16, Option<TemporaryCore>), String> {
        match self {
            Self::Running(port) => Ok((*port, None)),
            Self::Node(probe) => {
                let service = Arc::clone(&probe.service);
                let database = Arc::clone(&probe.database);
                let subscription = probe.subscription.clone();
                let node_key = probe.node_key.clone();
                let temporary = tokio::task::spawn_blocking(move || {
                    service.start_temporary_core(&database, &subscription, &node_key)
                })
                .await
                .map_err(|error| error.to_string())??;
                let port = temporary
                    .socks_port()
                    .ok_or_else(|| "The test core did not expose a SOCKS inbound.".to_string())?;
                Ok((port, Some(temporary)))
            }
        }
    }
}

/// Results and per-card progress for the Network page.
///
/// The state lives at the app scope, so switching to another view and back
/// keeps whatever finished earlier (and a test keeps running while the page is
/// closed).
#[derive(Clone, Copy)]
pub struct NetworkTestUi {
    pub google: GoogleState,
    pub ippure: IppureState,
    pub dns: DnsState,
    pub google_running: Signal<bool>,
    pub ippure_running: Signal<bool>,
    pub dns_running: Signal<bool>,
    pub provider: Signal<DnsLeakProvider>,
    /// The services watched by the Service Access card and the dashboard.
    /// Shared so both views always show the same list.
    pub services: Signal<Vec<ServiceId>>,
    pub service_results: Signal<HashMap<ServiceId, Result<ServiceCheck, String>>>,
    pub services_running: Signal<bool>,
    /// Google round trip measured by the service checks, for the dashboard's
    /// Google Ping row.
    pub google_ping: Signal<Option<Result<u64, String>>>,
    /// Subscription + node the stored results describe. Results that finish
    /// after the selection changed are discarded instead of attributed to the
    /// new node.
    pub owner: Signal<String>,
}

impl NetworkTestUi {
    /// Country the active connection exits from, preferring Google's own
    /// localization over IP databases. The Network page and the dashboard's
    /// DNS summary both use it so they judge the same resolver set the same
    /// way.
    ///
    /// When neither probe has reported a country yet, the running node's flag
    /// is the intended exit (`node_name`), so a DNS test run on its own can
    /// still tell whether the resolvers sit outside the tunnel.
    pub(crate) fn exit_country(self, node_name: Option<&str>) -> Option<String> {
        (self.google)()
            .and_then(|result| result.ok())
            .and_then(|exit| exit.country_code)
            .or_else(|| {
                (self.ippure)()
                    .and_then(|result| result.ok())
                    .and_then(|ippure| ippure.country_code)
            })
            .or_else(|| node_name.and_then(country_code_from_name))
    }
}

/// Network page.
///
/// The header selector picks the node to inspect. When it is the node the
/// running core is serving, every check goes through that core's SOCKS inbound
/// and the results are the app-wide "active node" results the Dashboard also
/// shows. Any other node is probed through a temporary core, so it can be
/// checked without touching the live connection and without overwriting the
/// active node's results.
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
    let subscription = database.selected_subscription().ok().flatten();
    let engine = proxy_core.active_engine(&database);
    let nodes = subscription
        .as_ref()
        .map(|subscription| {
            filter_nodes_for_engine(
                Some(&engine),
                parse_subscription_nodes(&subscription.raw_config),
            )
        })
        .unwrap_or_default();
    let mut picked_node = use_signal(String::new);

    // Results for the node the core is serving live at the app scope, so the
    // dashboard and this page always agree and a check survives navigation.
    let network_ui = use_context::<NetworkTestUi>();
    // A node that is not being served gets its own result signals. They stay on
    // this page: the dashboard describes the active connection, not whichever
    // node was manually inspected here.
    let mut local_google = use_signal(|| None::<Result<GoogleExitResult, String>>);
    let mut local_ippure = use_signal(|| None::<Result<IppureResult, String>>);
    let mut local_dns = use_signal(|| None::<Result<DnsLeakResult, String>>);
    let local_google_running = use_signal(|| false);
    let local_ippure_running = use_signal(|| false);
    let local_dns_running = use_signal(|| false);
    let mut local_service_results =
        use_signal(HashMap::<ServiceId, Result<ServiceCheck, String>>::new);
    let local_services_running = use_signal(|| false);
    let mut local_google_ping = use_signal(|| None::<Result<u64, String>>);
    let mut local_owner = use_signal(String::new);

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

    // The running core can only answer for the node it is serving. Testing any
    // other node starts a temporary core, so the live connection is untouched.
    let running_here = status.running
        && subscription
            .as_ref()
            .is_some_and(|subscription| status.subscription_id == Some(subscription.id));
    let running_key = running_here.then(|| app_selected_key.clone()).flatten();
    let running_port = running_here.then_some(status.socks_port).flatten();
    // Results are shared with the Dashboard whenever the inspected node is
    // the app's selected node, even while the core is stopped: Failover's
    // automatic checks publish there too, so the page fills itself.
    let shared_results =
        !selected_key.is_empty() && app_selected_key.as_deref() == Some(selected_key.as_str());
    let manual = !shared_results;

    let local_ui = NetworkTestUi {
        google: local_google,
        ippure: local_ippure,
        dns: local_dns,
        google_running: local_google_running,
        ippure_running: local_ippure_running,
        dns_running: local_dns_running,
        provider: network_ui.provider,
        services: network_ui.services,
        service_results: local_service_results,
        services_running: local_services_running,
        google_ping: local_google_ping,
        owner: local_owner,
    };
    let ui = if manual { local_ui } else { network_ui };

    let NetworkTestUi {
        google,
        ippure,
        mut dns,
        google_running,
        ippure_running,
        dns_running,
        mut provider,
        mut services,
        mut service_results,
        services_running,
        google_ping,
        owner,
    } = ui;

    let probe_target = if selected_key.is_empty() {
        None
    } else if running_port.is_some() && running_key.as_deref() == Some(selected_key.as_str()) {
        running_port.map(ProbeTarget::Running)
    } else {
        subscription.as_ref().map(|subscription| {
            ProbeTarget::Node(Box::new(NodeProbe {
                service: Arc::clone(&proxy_core),
                database: Arc::clone(&database),
                subscription: subscription.clone(),
                node_key: selected_key.clone(),
            }))
        })
    };
    // Each button owns a clone so it can start its own probe (and, for a
    // temporary node, its own throwaway core) without sharing a moved value.
    let header_target = probe_target.clone();
    let google_target = probe_target.clone();
    let ippure_target = probe_target.clone();
    let dns_target = probe_target.clone();
    let service_target = probe_target.clone();

    let any_running = google_running() || ippure_running() || dns_running() || services_running();
    // The service list is edited in a modal opened from the Service Access
    // card instead of a row of selects, so up to four services can be checked
    // in one place.
    let mut service_picker_open = use_signal(|| false);
    let google_result = google();
    let ippure_result = ippure();
    let dns_result = dns();
    let services_snapshot = services();
    let service_snapshot = service_results();
    let google_ping_snapshot = google_ping();
    let (ping_text, ping_color) = match google_ping_snapshot.as_ref() {
        None if services_running() => (i18n.t("Testing...").to_string(), "var(--text-secondary)"),
        None => ("-- ms".to_string(), "var(--text-secondary)"),
        Some(Ok(milliseconds)) => (format!("{milliseconds} ms"), "var(--success-color)"),
        Some(Err(_)) => (i18n.t("Failed").to_string(), "var(--danger-color)"),
    };

    // Google's own localization — the country domain it redirects to — is what
    // a browser experiences, and IP databases can disagree with it (a node
    // registered in one country can be routed to another). IPPure only fills in
    // when Google could not report a country.
    let exit_country = ui.exit_country(selected_node.map(|node| node.name.as_str()));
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
                        select {
                            id: "network-node-select",
                            class: "proxy-sort-select network-node-select",
                            title: i18n.t("Node to test"),
                            "aria-label": i18n.t("Node to test"),
                            disabled: nodes.is_empty() || any_running,
                            value: "{selected_key}",
                            onchange: move |event| {
                                let key = event.value();
                                picked_node.set(key.clone());
                                // Results of the previous node must not linger
                                // under the newly selected one.
                                local_google.set(None);
                                local_ippure.set(None);
                                local_dns.set(None);
                                local_service_results.set(HashMap::new());
                                local_google_ping.set(None);
                                local_owner.set(format!("network:{key}"));
                            },
                            if nodes.is_empty() {
                                option { value: "", selected: true, "{i18n.t(\"No active node\")}" }
                            } else {
                                for node in nodes.iter() {
                                    option {
                                        value: "{subscription_node_key(node)}",
                                        selected: subscription_node_key(node) == selected_key,
                                        "{node.name}"
                                    }
                                }
                            }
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
                            run_google_test(target.clone(), google, google_running, owner, app_log);
                            run_ippure_test(target.clone(), ippure, ippure_running, owner, app_log);
                            run_dns_test(target.clone(), dns, dns_running, provider(), owner, app_log);
                            run_service_tests(
                                target,
                                services,
                                service_results,
                                services_running,
                                google_ping,
                                owner,
                                app_log,
                            );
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
                div { class: "settings-card network-card",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-brands fa-google" }
                            "{i18n.t(\"Google Exit\")}"
                        }
                        button {
                            class: "btn-secondary small",
                            title: "{i18n.t(\"Test Google exit\")}",
                            disabled: google_target.is_none() || google_running(),
                            onclick: move |_| {
                                let Some(target) = google_target.clone() else {
                                    return;
                                };
                                run_google_test(target, google, google_running, owner, app_log);
                            },
                            if google_running() {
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
                    {google_card_body(i18n, google_result.as_ref(), google_running())}
                }

                // div { class: "settings-card network-card",
                //     h3 {
                //         span { class: "network-card-title",
                //             i { class: "fa-solid fa-shield-halved" }
                //             "IPPure"
                //         }
                //         button {
                //             class: "btn-secondary small",
                //             title: "{i18n.t(\"Test with IPPure\")}",
                //             disabled: socks_port.is_none() || ippure_running(),
                //             onclick: move |_| {
                //                 if let Some(port) = socks_port {
                //                     run_ippure_test(port, ippure, ippure_running, owner, app_log);
                //                 }
                //             },
                //             if ippure_running() {
                //                 i { class: "fa-solid fa-rotate fa-spin" }
                //             } else {
                //                 i { class: "fa-solid fa-rotate" }
                //             }
                //             if ippure_result.is_none() { "{i18n.t(\"Test\")}" } else { "{i18n.t(\"Re-test\")}" }
                //         }
                //     }
                //     {ippure_card_body(i18n, ippure_result.as_ref(), ippure_running())}
                // }
                div { class: "settings-card network-card",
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
                                disabled: services_running(),
                                onclick: move |_| service_picker_open.set(true),
                                i { class: "fa-solid fa-list-check" }
                                "{i18n.t(\"Choose\")}"
                            }
                            button {
                                class: "btn-secondary small",
                                title: "{i18n.t(\"Test the selected services\")}",
                                disabled: service_target.is_none() || services_running(),
                                onclick: move |_| {
                                    let Some(target) = service_target.clone() else {
                                        return;
                                    };
                                    run_service_tests(
                                        target,
                                        services,
                                        service_results,
                                        services_running,
                                        google_ping,
                                        owner,
                                        app_log,
                                    );
                                },
                                if services_running() {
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
                                {service_row(i18n, *service, service_snapshot.get(service), services_running())}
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

                div { class: "settings-card network-card",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-solid fa-shield-halved" }
                            "IPPure"
                        }
                        button {
                            class: "btn-secondary small",
                            title: "{i18n.t(\"Test with IPPure\")}",
                            disabled: ippure_target.is_none() || ippure_running(),
                            onclick: move |_| {
                                let Some(target) = ippure_target.clone() else {
                                    return;
                                };
                                run_ippure_test(target, ippure, ippure_running, owner, app_log);
                            },
                            if ippure_running() {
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
                    {ippure_card_body(i18n, ippure_result.as_ref(), ippure_running())}
                }

                div { class: "settings-card network-card dns-card",
                    h3 {
                        span { class: "network-card-title",
                            i { class: "fa-solid fa-magnifying-glass-location" }
                            "{i18n.t(\"DNS Leak\")}"
                        }
                        div { class: "network-card-actions",
                            select {
                                class: "dns-provider-select",
                                title: "{i18n.t(\"DNS leak check provider\")}",
                                "aria-label": "{i18n.t(\"DNS leak check provider\")}",
                                value: provider().value(),
                                disabled: dns_running(),
                                onchange: move |event| {
                                    let next = DnsLeakProvider::from_value(&event.value());
                                    if next != provider() {
                                        provider.set(next);
                                        dns.set(None);
                                    }
                                },
                                option {
                                    value: DnsLeakProvider::Ipleak.value(),
                                    selected: provider() == DnsLeakProvider::Ipleak,
                                    "https://ipleak.net/"
                                }
                                option {
                                    value: DnsLeakProvider::BrowserLeaks.value(),
                                    selected: provider() == DnsLeakProvider::BrowserLeaks,
                                    "https://browserleaks.com/dns"
                                }
                            }
                            button {
                                class: "btn-secondary small",
                                title: "{i18n.t(\"Run the DNS leak check\")}",
                                disabled: dns_target.is_none() || dns_running(),
                                onclick: move |_| {
                                    let Some(target) = dns_target.clone() else {
                                        return;
                                    };
                                    run_dns_test(target, dns, dns_running, provider(), owner, app_log);
                                },
                                if dns_running() {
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
                            dns_running(),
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
                            p { class: "service-picker-hint",
                                "{i18n.t(\"Pick up to four services to check.\")}"
                            }
                            div { class: "service-picker-list",
                                for service in ServiceId::ALL {
                                    {
                                        let selected = services_snapshot.contains(&service);
                                        let at_limit =
                                            !selected && services_snapshot.len() >= ServiceId::SELECTED_LIMIT;
                                        rsx! {
                                            label {
                                                key: "{service.id()}",
                                                class: if selected { "service-picker-row selected" } else if at_limit { "service-picker-row disabled" } else { "service-picker-row" },
                                                input {
                                                    r#type: "checkbox",
                                                    checked: selected,
                                                    disabled: services_running() || at_limit,
                                                    onchange: move |event| {
                                                        let next = ServiceId::set_selected(
                                                            &services(),
                                                            service,
                                                            event.checked(),
                                                        );
                                                        services.set(next.clone());
                                                        service_results
                                                            .with_mut(|results| {
                                                                results.retain(|watched, _| next.contains(watched));
                                                            });
                                                    },
                                                }
                                                span { class: "service-picker-name", "{service.label()}" }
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

pub(crate) fn run_google_test(
    target: ProbeTarget,
    mut state: GoogleState,
    mut running: Signal<bool>,
    owner: Signal<String>,
    logs: AppLog,
) {
    let test_owner = owner();
    running.set(true);
    logs.record(LogLevel::Info, "Google exit", "Google exit test started.");
    // Results for the active node live at the app scope, so navigating away
    // must not cancel them. A temporary node is page-local, so its probe is
    // cancelled together with the page state it writes into.
    let page_scoped = !target.is_running_node();
    let task = async move {
        let result = match target.port().await {
            Ok((socks_port, _core)) => network_test::test_google_exit(socks_port).await,
            Err(error) => Err(error),
        };
        // Results describe one node; a probe that finishes after the user
        // switched nodes is dropped instead of showing up under the new one.
        if owner() == test_owner {
            match &result {
                Ok(exit) => logs.record(
                    LogLevel::Success,
                    "Google exit",
                    google_exit_log_message(exit),
                ),
                Err(error) => logs.record(LogLevel::Error, "Google exit", error.clone()),
            }
            state.set(Some(result));
            running.set(false);
        }
    };
    if page_scoped {
        spawn(task);
    } else {
        spawn_forever(task);
    }
}

pub(crate) fn run_ippure_test(
    target: ProbeTarget,
    mut state: IppureState,
    mut running: Signal<bool>,
    owner: Signal<String>,
    logs: AppLog,
) {
    let test_owner = owner();
    running.set(true);
    logs.record(LogLevel::Info, "IPPure", "IPPure test started.");
    let page_scoped = !target.is_running_node();
    let task = async move {
        let result = match target.port().await {
            Ok((socks_port, _core)) => network_test::test_ippure(socks_port).await,
            Err(error) => Err(error),
        };
        if owner() == test_owner {
            match &result {
                Ok(ippure) => logs.record(LogLevel::Success, "IPPure", ippure_log_message(ippure)),
                Err(error) => logs.record(LogLevel::Error, "IPPure", error.clone()),
            }
            state.set(Some(result));
            running.set(false);
        }
    };
    if page_scoped {
        spawn(task);
    } else {
        spawn_forever(task);
    }
}

/// Starts the DNS leak probe and writes into the app-scoped result signals.
///
/// The dashboard's DNS section runs the same probe against the same signals,
/// so both views always show one result.
pub(crate) fn run_dns_test(
    target: ProbeTarget,
    mut state: DnsState,
    mut running: Signal<bool>,
    provider: DnsLeakProvider,
    owner: Signal<String>,
    logs: AppLog,
) {
    let test_owner = owner();
    running.set(true);
    logs.record(
        LogLevel::Info,
        "DNS leak",
        format!("DNS leak test started via {}.", provider.label()),
    );
    let page_scoped = !target.is_running_node();
    let task = async move {
        let result = match target.port().await {
            Ok((socks_port, _core)) => network_test::test_dns_leak(socks_port, provider).await,
            Err(error) => Err(error),
        };
        if owner() == test_owner {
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
            state.set(Some(result));
            running.set(false);
        }
    };
    if page_scoped {
        spawn(task);
    } else {
        spawn_forever(task);
    }
}

/// Starts the Service Access checks and the Google ping probe.
///
/// Selected services are probed concurrently; the ping always runs so the
/// dashboard's Google Ping row is filled even when Google is not one of the
/// watched services. Both views read the same signals.
pub(crate) fn run_service_tests(
    target: ProbeTarget,
    services: Signal<Vec<ServiceId>>,
    mut results: Signal<HashMap<ServiceId, Result<ServiceCheck, String>>>,
    mut running: Signal<bool>,
    mut google_ping: Signal<Option<Result<u64, String>>>,
    owner: Signal<String>,
    logs: AppLog,
) {
    let test_owner = owner();
    let selected = services();
    running.set(true);
    logs.record(
        LogLevel::Info,
        "Service Access",
        format!(
            "Service access test started for {} service(s); Google Ping started.",
            selected.len()
        ),
    );
    let page_scoped = !target.is_running_node();
    let task = async move {
        let outcome = match target.port().await {
            Ok((socks_port, core)) => {
                let mut probes = Vec::with_capacity(selected.len());
                for service in selected {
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
                // The temporary core (when one was started) must stay alive
                // until every probe through it has finished.
                drop(core);
                (Some(checks), ping)
            }
            Err(error) => (None, Err(error)),
        };
        let (checks, ping) = outcome;
        // Like the other probes, a result that lands after the user switched
        // nodes belongs to the previous node and is thrown away.
        if owner() == test_owner {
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
            google_ping.set(Some(ping));
            results.set(checks.unwrap_or_default());
            running.set(false);
        }
    };
    if page_scoped {
        spawn(task);
    } else {
        spawn_forever(task);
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
                        "{i18n.t(\"Asking IPPure...\")}"
                    } else {
                        "{i18n.t(\"Not tested yet\")}"
                    }
                }
                span {
                    "{i18n.t(\"IPPure scores the exit IP for risk, ASN type, native/broadcast and automation.\")}"
                }
            }
        },
        Some(Err(error)) => rsx! {
            div { class: "network-error",
                i { class: "fa-solid fa-triangle-exclamation" }
                p { "{i18n.t(\"IPPure lookup failed\")}" }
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
                            "{risk_label}"
                        }
                        span { class: "network-score-sub", "{i18n.t(\"IPPure risk score\")}" }
                    }
                }
                div { class: "network-meter",
                    div {
                        class: "network-meter-fill",
                        style: "width: {meter}%; background: {risk_color}",
                    }
                }
                div { class: "network-badges",
                    span { class: "network-badge", "{data.ip_type()}" }
                    span { class: "network-badge", "{data.nature()}" }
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
