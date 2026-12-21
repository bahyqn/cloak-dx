use dioxus::prelude::*;
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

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
        failover::run_failover_probes,
        network_test::{self, DnsLeakProvider},
        proxy_core::ProxyCoreService,
        proxy_test::{GoogleExitResult, SpeedTestQuality},
        service_access::ServiceId,
        session_lock::run_unlock_restarts,
        subscription_manager::{
            filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
        },
        subscription_updater::run_auto_updates,
        test_results::{NetworkCheck, NodeNetworkResults, SharedTestResults},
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
    let human_ratios = use_root_signal(HashMap::<String, String>::new);
    let bot_ratios = use_root_signal(HashMap::<String, String>::new);
    let quality_scores = use_root_signal(HashMap::<String, SpeedTestQuality>::new);
    let exits = use_root_signal(HashMap::<String, GoogleExitResult>::new);
    let testing = use_root_signal(HashMap::<String, TestKind>::new);
    let batch_running = use_root_signal(|| None::<TestKind>);
    let ip_check_running = use_root_signal(|| false);
    let all_tests_running = use_root_signal(|| false);
    let sort_mode = use_root_signal(|| SortMode::Region);
    let toast_message = use_root_signal(String::new);
    let toast_generation = use_root_signal(|| 0_u64);
    let test_progress = use_root_signal(|| None::<(usize, usize)>);
    let app_log_entries = use_root_signal(Vec::<AppLogEntry>::new);
    // Every Network-style result is kept per node, in memory, until that node's
    // next test replaces it. The Dashboard, Network and Failover pages all read
    // and write these same signals.
    let network_results = use_root_signal(HashMap::<String, NodeNetworkResults>::new);
    let network_running = use_root_signal(HashMap::<String, HashSet<NetworkCheck>>::new);
    let network_generation = use_root_signal(|| 0_u64);
    let network_provider = use_root_signal(DnsLeakProvider::default);
    // The exit-IP check site used by the Network page. Persisted like the
    // speed-test site so the card opens with the last choice.
    let ip_check_provider = use_root_signal(|| network_test::ip_check_provider(&database));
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

    // Results are keyed by node, so only changing the subscription or the
    // engine invalidates them; the selected node may change freely.
    let results_owner_key = active_subscription
        .as_ref()
        .map(|subscription| format!("{}:{active_engine}", subscription.id))
        .unwrap_or_default();
    let mut results_owner = use_root_signal(|| results_owner_key.clone());
    // Tracks the core the live test values were measured with. Switching cores
    // then drops them together with the persisted history it no longer matches.
    let mut test_engine = use_root_signal(|| active_engine.clone());

    let shared_results = SharedTestResults {
        latencies,
        packet_losses,
        exits,
        human_ratios,
        bot_ratios,
        network: network_results,
        running: network_running,
        generation: network_generation,
    };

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
        human_ratios,
        bot_ratios,
        quality_scores,
        exits,
        testing,
        batch_running,
        ip_check_running,
        all_tests_running,
        sort_mode,
        toast_message,
        toast_generation,
        test_progress,
    });
    use_context_provider(|| SharedTestResults {
        latencies,
        packet_losses,
        exits,
        human_ratios,
        bot_ratios,
        network: network_results,
        running: network_running,
        generation: network_generation,
    });
    use_context_provider(|| NetworkTestUi {
        provider: network_provider,
        ip_provider: ip_check_provider,
        services,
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
            shared_results,
            network_provider,
            services,
        ));
    });

    // Debian/GNOME can leave a running Xray core with broken TUN/routing state
    // after the screen is locked. When the user enabled the recovery option,
    // restart it once the session unlocks. No-op for sing-box.
    use_hook(|| {
        let database = Arc::clone(&database);
        let proxy_core = Arc::clone(&proxy_core);
        spawn(run_unlock_restarts(
            database,
            proxy_core,
            AppLog {
                entries: app_log_entries,
            },
            data_revision,
        ));
    });

    // `data_revision` changes whenever the selected subscription or node
    // changes. Results are keyed by node, so only the subscription/engine pair
    // invalidates them; switching nodes keeps each node's last measurements.
    use_effect(move || {
        let _ = data_revision();
        let next_engine = active_engine.clone();
        if test_engine() != next_engine {
            test_engine.set(next_engine);
            // The stored history is already scoped by engine. Everything held
            // in memory was measured with the previous core, so stop the
            // workers and start the next view from the new engine's data.
            reset_proxy_test_results(
                ProxyTestUi {
                    latencies,
                    packet_losses,
                    downloads,
                    uploads,
                    human_ratios,
                    bot_ratios,
                    quality_scores,
                    exits,
                    testing,
                    batch_running,
                    ip_check_running,
                    all_tests_running,
                    sort_mode,
                    toast_message,
                    toast_generation,
                    test_progress,
                },
                shared_results,
            );
        }
        let next = results_owner_key.clone();
        if results_owner() != next {
            results_owner.set(next);
            shared_results.clear();
        }
    });

    // Remember which services the user watches, so the dashboard rows and the
    // Network card start with the same list after a restart.
    let settings_database = Arc::clone(&database);
    use_effect(move || {
        let selection = services();
        let _ = settings_database.set_setting("service_access", &ServiceId::serialize(&selection));
    });

    // Persist the selected exit-IP check site for the next session.
    let ip_provider_database = Arc::clone(&database);
    use_effect(move || {
        let selected = ip_check_provider();
        let _ = network_test::set_ip_check_provider(&ip_provider_database, selected);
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
