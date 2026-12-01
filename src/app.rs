use dioxus::prelude::*;
use std::{collections::HashMap, sync::Arc};

use crate::{
    components::{
        dashboard::Dashboard,
        failover::FailoverPage,
        layout::Sidebar,
        logs::LogsPage,
        network::{NetworkPage, NetworkTestUi},
        proxies::{reset_proxy_test_results, ProxiesPage, ProxyTestUi, SortMode, TestKind},
        settings::SettingsPage,
        subscriptions::SubscriptionsPage,
    },
    i18n::{I18n, Language, LANGUAGE_SETTING_KEY},
    services::{
        app_log::{AppLog, AppLogEntry},
        database::Database,
        failover::{run_failover_probes, FailoverProbeUi, NodeConnectivity, SharedNetworkResults},
        network_test::{DnsLeakProvider, DnsLeakResult, IppureResult},
        proxy_core::ProxyCoreService,
        proxy_test::GoogleExitResult,
        service_access::{ServiceCheck, ServiceId},
        subscription_manager::{
            filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
        },
        subscription_updater::run_auto_updates,
    },
    theme::{Theme, ThemeStyles, THEME_SETTING_KEY},
};

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum AppPage {
    Dashboard,
    Proxies,
    Failover,
    Subscriptions,
    Network,
    Logs,
    Settings,
}

/// App-level state that background tasks also touch.
///
/// `spawn_forever` runs its future in the VirtualDom's root scope, and signals
/// are owned by the scope that creates them. Creating this state in `App`
/// would therefore leave those tasks reading and writing values they do not
/// own; Dioxus warns on every such access and the values could be dropped
/// while a task still holds them. Owning them in the root scope matches their
/// real lifetime, which is the whole application.
fn use_root_signal<T: 'static>(init: impl FnOnce() -> T) -> Signal<T> {
    use_hook(|| Signal::new_in_scope(init(), ScopeId::ROOT))
}

#[component]
pub fn App() -> Element {
    let current_page = use_root_signal(|| AppPage::Dashboard);
    let database =
        use_hook(|| Arc::new(Database::open().expect("failed to open cloak-dx database")));
    // Themes are a UI preference, kept next to the other app settings so the
    // window opens with the same look it was closed with.
    let theme = use_root_signal(|| {
        database
            .get_setting(THEME_SETTING_KEY)
            .ok()
            .flatten()
            .map(|value| Theme::from_key(&value))
            .unwrap_or_default()
    });
    let language = use_root_signal(|| {
        database
            .get_setting(LANGUAGE_SETTING_KEY)
            .ok()
            .flatten()
            .map(|value| Language::from_key(&value))
            .unwrap_or_default()
    });
    let proxy_core = use_hook(|| Arc::new(ProxyCoreService::new()));
    let data_revision = use_root_signal(|| 0_u64);
    let latencies = use_root_signal(HashMap::<String, String>::new);
    let packet_losses = use_root_signal(HashMap::<String, String>::new);
    let downloads = use_root_signal(HashMap::<String, String>::new);
    let uploads = use_root_signal(HashMap::<String, String>::new);
    let exits = use_root_signal(HashMap::<String, GoogleExitResult>::new);
    let testing = use_root_signal(HashMap::<String, TestKind>::new);
    let batch_running = use_root_signal(|| None::<TestKind>);
    let sort_mode = use_root_signal(|| SortMode::Region);
    let toast_message = use_root_signal(String::new);
    let toast_generation = use_root_signal(|| 0_u64);
    let app_log_entries = use_root_signal(Vec::<AppLogEntry>::new);
    // Per-node connectivity of the active failover group, refreshed in the
    // background and shown next to each node on the Failover page.
    let failover_probe_results = use_root_signal(HashMap::<String, NodeConnectivity>::new);
    // Network results are app-scoped: leaving the page must not throw away a
    // finished test, and a running one must keep going while it is closed.
    let mut network_google = use_root_signal(|| None::<Result<GoogleExitResult, String>>);
    let mut network_ippure = use_root_signal(|| None::<Result<IppureResult, String>>);
    let mut network_dns = use_root_signal(|| None::<Result<DnsLeakResult, String>>);
    let mut network_google_running = use_root_signal(|| false);
    let mut network_ippure_running = use_root_signal(|| false);
    let mut network_dns_running = use_root_signal(|| false);
    let network_provider = use_root_signal(DnsLeakProvider::default);
    // Service Access is shared by the Network card (where the services are
    // picked in a modal) and the dashboard rows, so both views test the same
    // list.
    let service_selection = database
        .get_setting("service_access")
        .ok()
        .flatten()
        .map(|value| ServiceId::parse_selection(&value))
        .filter(|selection| !selection.is_empty())
        .unwrap_or_else(ServiceId::default_selection);
    let services = use_root_signal(|| service_selection);
    let mut service_results =
        use_root_signal(HashMap::<ServiceId, Result<ServiceCheck, String>>::new);
    let mut services_running = use_root_signal(|| false);
    let mut google_ping = use_root_signal(|| None::<Result<u64, String>>);

    let _revision = data_revision();
    let active_subscription = database.selected_subscription().ok().flatten();
    // The dashboard follows the same core the Proxies page does, so a node the
    // running engine cannot dial is never shown as the active connection.
    let active_engine = proxy_core.active_engine(&database);
    let selected_node = active_subscription.as_ref().and_then(|subscription| {
        let nodes = filter_nodes_for_engine(
            Some(active_engine.as_str()),
            parse_subscription_nodes(&subscription.raw_config),
        );
        nodes
            .iter()
            .find(|node| {
                subscription
                    .selected_node_key
                    .as_deref()
                    .is_some_and(|key| key == subscription_node_key(node))
            })
            .cloned()
            .or_else(|| nodes.first().cloned())
    });

    // Network results describe one node. The owner is the subscription plus
    // the selected node's key, so changing either drops every stored result
    // instead of showing the previous node's measurements.
    let network_owner_key = active_subscription
        .as_ref()
        .map(|subscription| {
            let node_key = selected_node
                .as_ref()
                .map(subscription_node_key)
                .unwrap_or_default();
            format!("{}:{}:{node_key}", subscription.id, active_engine)
        })
        .unwrap_or_default();
    let mut network_owner = use_root_signal(|| network_owner_key.clone());
    // Tracks the core the live test values were measured with. Switching cores
    // then drops them together with the persisted history it no longer matches.
    let mut test_engine = use_root_signal(|| active_engine.clone());

    use_context_provider(|| AppLog {
        entries: app_log_entries,
    });
    use_context_provider(|| Arc::clone(&database));
    use_context_provider(|| theme);
    use_context_provider(|| I18n::new(language));
    use_context_provider(|| Arc::clone(&proxy_core));
    use_context_provider(|| data_revision);
    use_context_provider(|| ProxyTestUi {
        latencies,
        packet_losses,
        downloads,
        uploads,
        exits,
        testing,
        batch_running,
        sort_mode,
        toast_message,
        toast_generation,
    });
    use_context_provider(|| FailoverProbeUi {
        results: failover_probe_results,
    });
    use_context_provider(|| NetworkTestUi {
        google: network_google,
        ippure: network_ippure,
        dns: network_dns,
        google_running: network_google_running,
        ippure_running: network_ippure_running,
        dns_running: network_dns_running,
        provider: network_provider,
        owner: network_owner,
        services,
        service_results,
        services_running,
        google_ping,
    });

    // Auto update runs for the whole session. It starts with the app, checks
    // the stored cadence itself, and only rewrites subscription data in the
    // database: the running core and the active node are never touched.
    use_hook(|| {
        let database = Arc::clone(&database);
        let proxy_core = Arc::clone(&proxy_core);
        spawn(run_auto_updates(
            database,
            proxy_core,
            AppLog {
                entries: app_log_entries,
            },
            data_revision,
        ));
    });

    // Failover checks the active group's nodes on a timer, enforces the
    // group/primary rules, and moves the running core when the measurements
    // say the primary is unhealthy and a better backup exists.
    use_hook(|| {
        let database = Arc::clone(&database);
        let proxy_core = Arc::clone(&proxy_core);
        spawn(run_failover_probes(
            database,
            proxy_core,
            AppLog {
                entries: app_log_entries,
            },
            data_revision,
            FailoverProbeUi {
                results: failover_probe_results,
            },
            SharedNetworkResults {
                google: network_google,
                ippure: network_ippure,
                dns: network_dns,
                google_ping,
            },
        ));
    });

    // `data_revision` changes whenever the selected subscription or node
    // changes, which is exactly when the network results stop describing the
    // active connection.
    use_effect(move || {
        let _ = data_revision();
        let next_engine = active_engine.clone();
        if test_engine() != next_engine {
            test_engine.set(next_engine);
            // The stored history is already scoped by engine. Everything held
            // in memory was measured with the previous core, so stop the
            // workers and start the next view from the new engine's data.
            reset_proxy_test_results(ProxyTestUi {
                latencies,
                packet_losses,
                downloads,
                uploads,
                exits,
                testing,
                batch_running,
                sort_mode,
                toast_message,
                toast_generation,
            });
        }
        let next = network_owner_key.clone();
        if network_owner() != next {
            network_owner.set(next);
            network_google.set(None);
            network_ippure.set(None);
            network_dns.set(None);
            network_google_running.set(false);
            network_ippure_running.set(false);
            network_dns_running.set(false);
            service_results.set(HashMap::new());
            services_running.set(false);
            google_ping.set(None);
        }
    });

    // Remember which services the user watches, so the dashboard rows and the
    // Network card start with the same list after a restart.
    let settings_database = Arc::clone(&database);
    use_effect(move || {
        let selection = services();
        let _ = settings_database.set_setting("service_access", &ServiceId::serialize(&selection));
    });

    // Persist appearance changes immediately; the picker writes to the same
    // signal `ThemeStyles` reads, so switching is instant.
    let theme_database = Arc::clone(&database);
    use_effect(move || {
        let selected = theme();
        let _ = theme_database.set_setting(THEME_SETTING_KEY, selected.key());
    });

    let language_database = Arc::clone(&database);
    use_effect(move || {
        let selected = language();
        let _ = language_database.set_setting(LANGUAGE_SETTING_KEY, selected.key());
    });

    // The desktop event loop exits the process without unwinding, so stop the
    // core (and restore the system proxy) while the window is still closing.
    #[cfg(feature = "desktop")]
    {
        let proxy_core = Arc::clone(&proxy_core);
        dioxus::desktop::use_wry_event_handler(move |event, _| {
            if matches!(
                event,
                dioxus::desktop::tao::event::Event::WindowEvent {
                    event: dioxus::desktop::WindowEvent::CloseRequested,
                    ..
                }
            ) {
                proxy_core.stop();
            }
        });
    }

    rsx! {
        ThemeStyles { theme: theme() }
        div { class: "app-container",
            Sidebar { current_page }
            main { class: if current_page() == AppPage::Proxies { "main-content proxies-main-content" } else { "main-content" },
                if current_page() == AppPage::Dashboard {
                    Dashboard {
                        selected_node: selected_node.clone(),
                        subscription: active_subscription.clone(),
                    }
                } else if current_page() == AppPage::Proxies {
                    ProxiesPage {}
                } else if current_page() == AppPage::Failover {
                    FailoverPage {}
                } else if current_page() == AppPage::Subscriptions {
                    SubscriptionsPage {}
                } else if current_page() == AppPage::Network {
                    NetworkPage {}
                } else if current_page() == AppPage::Logs {
                    LogsPage {}
                } else {
                    SettingsPage {}
                }
            }
        }
    }
}
