use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering as AtomicOrdering},
        mpsc::{self, TryRecvError},
        Arc, Mutex,
    },
    time::Duration,
};

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::{
    components::{
        network::{check_ippure, NetworkTestUi, NodeProbe, NodeResultPersistence, ProbeTarget},
        proxy_test_select::{ProxyTestAction, ProxyTestSelect},
        select::{Select, SelectOption},
    },
    i18n::I18n,
    services::{
        app_log::{AppLog, LogLevel},
        country::country_flag,
        database::{Database, NodeTestResult, SpeedQualityRecord, Subscription},
        network_test,
        proxy_core::ProxyCoreService,
        proxy_test::{
            self, GoogleExitResult, SpeedTestProvider, SpeedTestQuality, SpeedTestResult,
        },
        subscription_manager::{
            engine_understands, filter_nodes_for_engine, parse_subscription_nodes,
            refresh_subscription, subscription_node_country_code, subscription_node_key,
            SubscriptionNode,
        },
        test_results::SharedTestResults,
    },
};

const LATENCY_FAILED: &str = "Failed";
const SPEED_FAILED: &str = "Failed";
const HIDE_TIMEOUT_SETTING: &str = "hide_timeout";
const HIDE_WITHOUT_EXIT_SETTING: &str = "hide_without_exit";

/// Bumped when the selected subscription changes. Test workers capture the
/// value when they start and stop as soon as it no longer matches, so a run
/// that belonged to the previous subscription cannot keep probing nodes or
/// repopulate the progress indicators.
static TEST_RUN_EPOCH: AtomicU64 = AtomicU64::new(0);

pub(crate) fn test_run_is_current(epoch: u64) -> bool {
    TEST_RUN_EPOCH.load(AtomicOrdering::SeqCst) == epoch
}

pub(crate) fn current_test_run_epoch() -> u64 {
    TEST_RUN_EPOCH.load(AtomicOrdering::SeqCst)
}

/// Stops every latency/speed/exit run started for the previous subscription
/// and clears their progress state. Workers already inside a probe finish that
/// probe, then exit without starting another node.
pub(crate) fn cancel_proxy_test_runs(ui: ProxyTestUi) {
    invalidate_proxy_test_runs();
    let mut testing = ui.testing;
    testing.set(HashMap::new());
    let mut batch_running = ui.batch_running;
    let mut ip_check_running = ui.ip_check_running;
    let mut all_tests_running = ui.all_tests_running;
    let mut test_progress = ui.test_progress;
    batch_running.set(None);
    ip_check_running.set(false);
    all_tests_running.set(false);
    test_progress.set(None);
}

/// Stops every running test worker and drops all in-memory measurements.
///
/// Used when the active engine changes: the stored rows are already scoped by
/// engine, but live values belong to the previous core. Clearing them in the
/// same event that switches engines avoids a render where old failures would
/// still be applied to the new engine's node list (and hidden by Hide Timeout).
pub(crate) fn reset_proxy_test_results(ui: ProxyTestUi, shared: SharedTestResults) {
    invalidate_proxy_test_runs();
    let mut latencies = ui.latencies;
    let mut packet_losses = ui.packet_losses;
    let mut downloads = ui.downloads;
    let mut uploads = ui.uploads;
    let mut human_ratios = ui.human_ratios;
    let mut bot_ratios = ui.bot_ratios;
    let mut quality_scores = ui.quality_scores;
    let mut exits = ui.exits;
    let mut testing = ui.testing;
    let mut batch_running = ui.batch_running;
    let mut ip_check_running = ui.ip_check_running;
    let mut all_tests_running = ui.all_tests_running;
    let mut test_progress = ui.test_progress;
    latencies.set(HashMap::new());
    packet_losses.set(HashMap::new());
    downloads.set(HashMap::new());
    uploads.set(HashMap::new());
    human_ratios.set(HashMap::new());
    bot_ratios.set(HashMap::new());
    quality_scores.set(HashMap::new());
    exits.set(HashMap::new());
    testing.set(HashMap::new());
    batch_running.set(None);
    ip_check_running.set(false);
    all_tests_running.set(false);
    test_progress.set(None);
    shared.clear();
}

/// Makes every running test worker stop before its next node. Callers that
/// also keep the progress signals should clear them themselves.
pub(crate) fn invalidate_proxy_test_runs() {
    TEST_RUN_EPOCH.fetch_add(1, AtomicOrdering::SeqCst);
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum TestKind {
    Latency,
    Speed,
    /// Only the Google exit probe, triggered from a node card.
    Exit,
}

/// How the node grid is ordered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortMode {
    Latency,
    Region,
    Download,
    Human,
}

impl SortMode {
    fn value(self) -> &'static str {
        match self {
            SortMode::Latency => "latency",
            SortMode::Region => "region",
            SortMode::Download => "download",
            SortMode::Human => "human",
        }
    }

    fn from_value(value: &str) -> Self {
        match value {
            "latency" => SortMode::Latency,
            "download" => SortMode::Download,
            "human" => SortMode::Human,
            _ => SortMode::Region,
        }
    }
}

enum TestMessage {
    NodeStarted {
        key: String,
        kind: TestKind,
    },
    LatencyResult {
        key: String,
        result: Result<proxy_test::LatencyTestResult, String>,
    },
    SpeedResult {
        key: String,
        result: Result<SpeedTestResult, String>,
    },
    ExitResult {
        key: String,
        result: Result<GoogleExitResult, String>,
    },
    Finished,
}

/// Test results live at the app level so they survive page and node changes.
#[derive(Clone, Copy)]
pub struct ProxyTestUi {
    pub latencies: Signal<HashMap<String, String>>,
    /// Packet loss measured by the same probes that produce `latencies`.
    pub packet_losses: Signal<HashMap<String, String>>,
    pub downloads: Signal<HashMap<String, String>>,
    pub uploads: Signal<HashMap<String, String>>,
    /// IPPure human/bot share, formatted for the card.
    pub human_ratios: Signal<HashMap<String, String>>,
    pub bot_ratios: Signal<HashMap<String, String>>,
    /// Quality grades from the last speed test, keyed by node.
    pub quality_scores: Signal<HashMap<String, SpeedTestQuality>>,
    pub exits: Signal<HashMap<String, GoogleExitResult>>,
    pub testing: Signal<HashMap<String, TestKind>>,
    pub batch_running: Signal<Option<TestKind>>,
    pub ip_check_running: Signal<bool>,
    pub all_tests_running: Signal<bool>,
    pub sort_mode: Signal<SortMode>,
    pub toast_message: Signal<String>,
    pub toast_generation: Signal<u64>,
    /// Completed / total nodes for an active batch test; `None` when idle.
    pub test_progress: Signal<Option<(usize, usize)>>,
}

struct NodeCardData {
    index: usize,
    node: SubscriptionNode,
    selected: bool,
    latency: String,
    download_speed: String,
    upload_speed: String,
    human_ratio: String,
    bot_ratio: String,
    country_code: Option<String>,
    google_exit: Option<GoogleExitResult>,
    risk_score: Option<u32>,
    failed: bool,
    testing_latency: bool,
    testing_speed: bool,
    testing_exit: bool,
}

#[component]
pub fn ProxiesPage() -> Element {
    let database = use_context::<Arc<Database>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let mut data_revision = use_context::<Signal<u64>>();
    let _revision = data_revision();
    // Parsing the subscription on every render is expensive for large node
    // lists, and test runs bump result signals many times per second. Cache the
    // selected row and parsed nodes until the underlying data revision changes.
    let selection_database = Arc::clone(&database);
    let selected_memo = use_memo(move || {
        let _ = data_revision();
        selection_database
            .selected_subscription()
            .ok()
            .flatten()
            .map(Arc::new)
    });
    let selected = selected_memo();
    // Only the nodes the active core can actually dial are listed; Xray, for
    // example, has no Hysteria/TUIC/AnyTLS outbound, so showing those cards
    // would only offer tests that are guaranteed to fail.
    let active_engine = proxy_core.active_engine(&database);
    // One entry per installed engine. The header select switches the active
    // core in place: the Proxies page then lists the nodes that engine can
    // dial, without a detour through Settings → Core Management.
    let engine_choices = core_engine_choices(&database);
    let engine_value = if engine_choices
        .iter()
        .any(|(engine, ..)| engine == &active_engine)
    {
        active_engine.clone()
    } else {
        engine_choices
            .first()
            .map(|(engine, ..)| engine.clone())
            .unwrap_or_default()
    };
    let nodes_database = Arc::clone(&database);
    let nodes_proxy_core = Arc::clone(&proxy_core);
    let nodes_memo = use_memo(move || {
        let _ = data_revision();
        let engine = nodes_proxy_core.active_engine(&nodes_database);
        selected_memo()
            .map(|subscription| {
                filter_nodes_for_engine(
                    Some(&engine),
                    parse_subscription_nodes(&subscription.raw_config),
                )
            })
            .unwrap_or_default()
    });
    let nodes = nodes_memo.read();
    let nodes_is_empty = nodes.is_empty();
    let mut hide_timeout = {
        let database = Arc::clone(&database);
        use_signal(move || {
            database
                .get_setting(HIDE_TIMEOUT_SETTING)
                .ok()
                .flatten()
                .is_some_and(|value| value == "1")
        })
    };
    // The Address & exit sort has its own filter: that mode groups nodes by
    // their Google exit, so hiding the ones the exit test found nothing for is
    // more useful than hiding latency failures, which carry no grouping signal.
    let mut hide_without_exit = {
        let database = Arc::clone(&database);
        use_signal(move || {
            database
                .get_setting(HIDE_WITHOUT_EXIT_SETTING)
                .ok()
                .flatten()
                .is_some_and(|value| value == "1")
        })
    };
    let test_ui = use_context::<ProxyTestUi>();
    let network_ui = use_context::<NetworkTestUi>();
    let shared_results = use_context::<SharedTestResults>();
    let app_log = use_context::<AppLog>();
    let i18n = use_context::<I18n>();
    let mut batch_running = test_ui.batch_running;
    let mut ip_check_running = test_ui.ip_check_running;
    let all_tests_running = test_ui.all_tests_running;
    let mut sort_mode = test_ui.sort_mode;
    let toast_message = test_ui.toast_message;
    let toast_generation = test_ui.toast_generation;
    let test_progress = test_ui.test_progress;

    let selected_node_key = selected
        .as_ref()
        .and_then(|subscription| subscription.selected_node_key.as_deref())
        .map(str::to_string)
        // A node the engine cannot dial is hidden, so it cannot stay selected.
        .filter(|key| nodes.iter().any(|node| &subscription_node_key(node) == key))
        .or_else(|| nodes.first().map(subscription_node_key));
    let subscription_id = selected.as_ref().map(|subscription| subscription.id);
    let node_keys = nodes.iter().map(subscription_node_key).collect::<Vec<_>>();
    let node_names = Arc::new(
        nodes
            .iter()
            .map(|node| (subscription_node_key(node), node.name.clone()))
            .collect::<HashMap<_, _>>(),
    );

    // Read the rows for the engine this render is describing. This is a direct
    // query rather than a memo: when the engine changes, a memo keyed only on
    // `data_revision` could still hold the previous engine's failures and, with
    // Hide Timeout on, hide nodes the new engine can actually dial.
    let persisted_results = subscription_id
        .and_then(|subscription_id| {
            database
                .node_test_results(subscription_id, &active_engine)
                .ok()
        })
        .unwrap_or_default();
    let persisted_latencies = persisted_results
        .iter()
        .filter_map(|result| {
            result
                .latency_ms
                .map(|latency| (result.node_key.clone(), latency))
        })
        .collect::<HashMap<_, _>>();
    let persisted_failures = persisted_results
        .iter()
        // Only the flag means the latency probe ran and failed. A row can also
        // exist for an exit or IPPure result alone, which leaves latency NULL
        // without saying anything about reachability.
        .filter(|result| result.latency_failed)
        .map(|result| result.node_key.clone())
        .collect::<HashSet<_>>();
    let persisted_exits = persisted_results
        .iter()
        .filter_map(|result| {
            exit_from_test_result(result).map(|exit| (result.node_key.clone(), exit))
        })
        .collect::<HashMap<_, _>>();
    let persisted_human = persisted_results
        .iter()
        .filter_map(|result| {
            result
                .human_ratio
                .map(|ratio| (result.node_key.clone(), format!("{ratio:.1}%")))
        })
        .collect::<HashMap<_, _>>();
    let persisted_bot = persisted_results
        .iter()
        .filter_map(|result| {
            result
                .bot_ratio
                .map(|ratio| (result.node_key.clone(), format!("{ratio:.1}%")))
        })
        .collect::<HashMap<_, _>>();
    let persisted_risks = persisted_results
        .iter()
        .filter_map(|result| {
            result
                .risk_score
                .map(|score| (result.node_key.clone(), score))
        })
        .collect::<HashMap<_, _>>();
    let speed_provider = proxy_test::speed_test_provider(&database);
    let persisted_speeds = subscription_id
        .and_then(|subscription_id| {
            database
                .node_speed_results(subscription_id, &active_engine)
                .ok()
        })
        .unwrap_or_default();
    let persisted_downloads = persisted_speeds
        .iter()
        .filter(|result| result.provider == speed_provider.value())
        .filter_map(|result| {
            result
                .download_mbps
                .map(|speed| (result.node_key.clone(), format!("{speed:.2} MB/s")))
        })
        .collect::<HashMap<_, _>>();
    let persisted_uploads = persisted_speeds
        .iter()
        .filter(|result| result.provider == speed_provider.value())
        .filter_map(|result| {
            result
                .upload_mbps
                .map(|speed| (result.node_key.clone(), format!("{speed:.2} MB/s")))
        })
        .collect::<HashMap<_, _>>();

    let latency_snapshot = (test_ui.latencies)();
    let download_snapshot = (test_ui.downloads)();
    let upload_snapshot = (test_ui.uploads)();
    let human_snapshot = (test_ui.human_ratios)();
    let bot_snapshot = (test_ui.bot_ratios)();
    let exit_snapshot = (test_ui.exits)();
    let network_snapshot = (shared_results.network)();
    let testing_snapshot = (test_ui.testing)();
    let mut node_cards = nodes
        .iter()
        .enumerate()
        .map(|(index, node)| {
            let node_key = subscription_node_key(node);
            let country_code = subscription_node_country_code(node);
            let google_exit = exit_snapshot
                .get(&node_key)
                .cloned()
                .or_else(|| persisted_exits.get(&node_key).cloned());
            // The IP check's risk score is shown next to the exit IP. Every
            // IPPure probe persists before it publishes, so the stored row is
            // the newest value across the Proxies, Network, Dashboard and
            // failover paths; the live result is a fallback when no row was
            // written.
            let risk_score = persisted_risks.get(&node_key).copied().or_else(|| {
                network_snapshot
                    .get(&node_key)
                    .and_then(|results| results.ippure.as_ref())
                    .and_then(|result| result.as_ref().ok())
                    .and_then(|ippure| ippure.risk_score)
            });
            let latency = latency_display(
                latency_snapshot.get(&node_key).cloned(),
                persisted_failures.contains(&node_key),
                persisted_latencies.get(&node_key).copied(),
            );
            NodeCardData {
                index,
                node: node.clone(),
                selected: selected_node_key.as_deref() == Some(node_key.as_str()),
                failed: latency == LATENCY_FAILED,
                latency,
                download_speed: download_snapshot
                    .get(&node_key)
                    .cloned()
                    .or_else(|| persisted_downloads.get(&node_key).cloned())
                    .unwrap_or_else(|| "-- MB/s".to_string()),
                upload_speed: upload_snapshot
                    .get(&node_key)
                    .cloned()
                    .or_else(|| persisted_uploads.get(&node_key).cloned())
                    .unwrap_or_else(|| "-- MB/s".to_string()),
                human_ratio: human_snapshot
                    .get(&node_key)
                    .cloned()
                    .or_else(|| persisted_human.get(&node_key).cloned())
                    .unwrap_or_else(|| "--".to_string()),
                bot_ratio: bot_snapshot
                    .get(&node_key)
                    .cloned()
                    .or_else(|| persisted_bot.get(&node_key).cloned())
                    .unwrap_or_else(|| "--".to_string()),
                country_code,
                google_exit,
                risk_score,
                testing_latency: testing_snapshot.get(&node_key) == Some(&TestKind::Latency),
                testing_speed: testing_snapshot.get(&node_key) == Some(&TestKind::Speed),
                testing_exit: testing_snapshot.get(&node_key) == Some(&TestKind::Exit),
            }
        })
        .collect::<Vec<_>>();
    // Each sort mode owns its filter: Latency hides failures, Address & exit
    // hides nodes the exit test returned nothing for. A setting from the other
    // mode must not silently remove cards while its toggle is not visible.
    let current_sort_mode = sort_mode();
    apply_sort_filter(
        &mut node_cards,
        current_sort_mode,
        hide_timeout(),
        hide_without_exit(),
    );
    sort_node_cards(&mut node_cards, current_sort_mode);
    // The filters can hide the selected node; the locate button has nothing to
    // scroll to then.
    let has_selected_card = node_cards.iter().any(|card| card.selected);
    drop(nodes);

    let node_service = Arc::clone(&proxy_core);
    let node_database = Arc::clone(&database);
    let node_subscription = selected.clone();
    let node_latency_names = Arc::clone(&node_names);
    let on_node_latency: EventHandler<String> = EventHandler::new(move |key| {
        let Some(subscription) = node_subscription.as_deref().cloned() else {
            return;
        };
        start_test_run_with_i18n(
            TestKind::Latency,
            vec![key],
            Arc::clone(&node_service),
            Arc::clone(&node_database),
            subscription,
            false,
            test_ui,
            app_log,
            Arc::clone(&node_latency_names),
            i18n,
        );
    });
    let node_speed_service = Arc::clone(&proxy_core);
    let node_speed_database = Arc::clone(&database);
    let node_speed_subscription = selected.clone();
    let node_speed_names = Arc::clone(&node_names);
    let node_speed_engine = active_engine.clone();
    // The card icon calls the same speed probe as the Network speed card, so it
    // needs the state that probe reports into.
    let speed_running = use_signal(|| false);
    let speed_cancel = use_signal(|| None::<Arc<AtomicBool>>);
    let speed_error = use_signal(|| None::<(String, String)>);
    let speed_state = SpeedTestState {
        running: speed_running,
        cancel: speed_cancel,
        error: speed_error,
    };
    let on_node_speed: EventHandler<String> = EventHandler::new(move |key: String| {
        let Some(subscription) = node_speed_subscription.as_deref().cloned() else {
            return;
        };
        start_speed_test(
            test_ui,
            speed_state,
            Arc::clone(&node_speed_service),
            Arc::clone(&node_speed_database),
            subscription,
            key.clone(),
            log_node_name(&node_speed_names, &key),
            node_speed_engine.clone(),
            app_log,
            data_revision,
            i18n,
        );
    });

    let node_exit_service = Arc::clone(&proxy_core);
    let node_exit_database = Arc::clone(&database);
    let node_exit_subscription = selected.clone();
    let node_exit_log = app_log;
    let node_exit_names = Arc::clone(&node_names);
    let on_node_exit: EventHandler<String> = EventHandler::new(move |key: String| {
        let Some(subscription) = node_exit_subscription.as_deref().cloned() else {
            return;
        };
        let name = log_node_name(&node_exit_names, &key);
        node_exit_log.record(
            LogLevel::Info,
            "Google exit",
            format!("Manual exit test started for {name}."),
        );
        start_test_run_with_i18n(
            TestKind::Exit,
            vec![key],
            Arc::clone(&node_exit_service),
            Arc::clone(&node_exit_database),
            subscription,
            false,
            test_ui,
            node_exit_log,
            Arc::clone(&node_exit_names),
            i18n,
        );
    });

    let batch_latency_service = Arc::clone(&proxy_core);
    let batch_latency_database = Arc::clone(&database);
    let batch_latency_subscription = selected.clone();
    let batch_latency_keys = node_keys.clone();
    let batch_latency_names = Arc::clone(&node_names);
    let batch_speed_service = Arc::clone(&proxy_core);
    let batch_speed_database = Arc::clone(&database);
    let batch_speed_subscription = selected.clone();
    let batch_speed_keys = node_keys.clone();
    let batch_speed_names = Arc::clone(&node_names);
    let batch_ip_check_service = Arc::clone(&proxy_core);
    let batch_ip_check_database = Arc::clone(&database);
    let batch_ip_check_subscription = selected.clone();
    let batch_ip_check_keys = node_keys.clone();
    let batch_all_tests_service = Arc::clone(&proxy_core);
    let batch_all_tests_database = Arc::clone(&database);
    let batch_all_tests_subscription = selected.clone();
    let batch_all_tests_keys = node_keys.clone();
    let batch_all_tests_names = Arc::clone(&node_names);
    let ip_check_provider = network_ui.ip_provider;
    let on_batch_test: EventHandler<ProxyTestAction> = EventHandler::new(move |action| {
        if batch_running().is_some() || ip_check_running() || all_tests_running() {
            return;
        }
        match action {
            ProxyTestAction::Latency => {
                if batch_latency_keys.is_empty() {
                    return;
                }
                let Some(subscription) = batch_latency_subscription.as_deref().cloned() else {
                    return;
                };
                batch_running.set(Some(TestKind::Latency));
                start_test_run_with_i18n(
                    TestKind::Latency,
                    batch_latency_keys.clone(),
                    Arc::clone(&batch_latency_service),
                    Arc::clone(&batch_latency_database),
                    subscription,
                    true,
                    test_ui,
                    app_log,
                    Arc::clone(&batch_latency_names),
                    i18n,
                );
            }
            ProxyTestAction::Speed => {
                if batch_speed_keys.is_empty() {
                    return;
                }
                let Some(subscription) = batch_speed_subscription.as_deref().cloned() else {
                    return;
                };
                batch_running.set(Some(TestKind::Speed));
                start_test_run_with_i18n(
                    TestKind::Speed,
                    batch_speed_keys.clone(),
                    Arc::clone(&batch_speed_service),
                    Arc::clone(&batch_speed_database),
                    subscription,
                    true,
                    test_ui,
                    app_log,
                    Arc::clone(&batch_speed_names),
                    i18n,
                );
            }
            ProxyTestAction::IpCheck => {
                if batch_ip_check_keys.is_empty() {
                    return;
                }
                let Some(subscription) = batch_ip_check_subscription.as_deref().cloned() else {
                    return;
                };
                ip_check_running.set(true);
                start_ip_check_run(
                    batch_ip_check_keys.clone(),
                    Arc::clone(&batch_ip_check_service),
                    Arc::clone(&batch_ip_check_database),
                    subscription,
                    shared_results,
                    ip_check_provider(),
                    app_log,
                    i18n,
                    test_ui,
                );
            }
            ProxyTestAction::AllTests => {
                if batch_all_tests_keys.is_empty() {
                    return;
                }
                let Some(subscription) = batch_all_tests_subscription.as_deref().cloned() else {
                    return;
                };
                crate::components::test_suite::start_all_tests_run(
                    batch_all_tests_keys.clone(),
                    Arc::clone(&batch_all_tests_service),
                    Arc::clone(&batch_all_tests_database),
                    subscription,
                    shared_results,
                    test_ui,
                    network_ui,
                    app_log,
                    Arc::clone(&batch_all_tests_names),
                    i18n,
                );
            }
        }
    });
    let hide_timeout_database = Arc::clone(&database);
    let hide_without_exit_database = Arc::clone(&database);

    let mut engine_busy = use_signal(|| false);
    let switch_database = Arc::clone(&database);
    let switch_core = Arc::clone(&proxy_core);
    let switch_choices = engine_choices.clone();
    let switch_logs = app_log;
    let switch_toast_message = toast_message;
    let switch_toast_generation = toast_generation;
    let current_engine = active_engine.clone();
    let mut switch_engine = move |target: String| {
        if engine_busy() || target == current_engine {
            return;
        }
        let Some((channel, version)) = switch_choices
            .iter()
            .find(|(engine, ..)| engine == &target)
            .map(|(_, channel, version)| (channel.clone(), version.clone()))
        else {
            return;
        };
        engine_busy.set(true);
        // Switching the engine stops the running core; remember whether the
        // user expected it to keep running so it can be started again on the
        // new engine right away.
        let was_running = switch_core.status().running;
        let switch_core = Arc::clone(&switch_core);
        let switch_database = Arc::clone(&switch_database);
        // Stopping the old core can wait for its graceful shutdown, so the
        // whole switch runs off the UI thread and the selector stays busy
        // until the restart has settled.
        spawn_forever(async move {
            let outcome = {
                let core = Arc::clone(&switch_core);
                let database = Arc::clone(&switch_database);
                let engine = target.clone();
                tokio::task::spawn_blocking(move || {
                    core.select_core(&database, &engine, &channel, &version)
                })
                .await
            };
            match outcome {
                Ok(Ok(())) => {
                    // The node list for the new engine is rendered right after
                    // the revision bump; drop the previous core's live
                    // failures first so Hide Timeout cannot hide nodes using
                    // stale results.
                    reset_proxy_test_results(test_ui, shared_results);
                    switch_logs.record(
                        LogLevel::Info,
                        "Proxy core",
                        format!("Switched proxy core to {}.", engine_option_label(&target)),
                    );
                    data_revision.with_mut(|revision| *revision += 1);
                    // Xray cannot run sing-box JSON or Clash YAML. When the
                    // stored payload is in one of those formats, ask the
                    // provider for the v2ray link list before the new core is
                    // started, otherwise the switch would leave Xray with
                    // nothing it can dial.
                    let selected_subscription =
                        switch_database.selected_subscription().ok().flatten();
                    let refresh_needed =
                        selected_subscription.as_ref().is_some_and(|subscription| {
                            !engine_understands(&target, &subscription.raw_config)
                        });
                    let restart_label = engine_option_label(&target);
                    if let Some(subscription) = selected_subscription {
                        if refresh_needed {
                            // The previous core was stopped by `select_core`,
                            // so this goes out directly.
                            let socks_port = switch_core.status().socks_port;
                            match refresh_subscription(
                                &switch_database,
                                &subscription,
                                socks_port,
                                &target,
                            )
                            .await
                            {
                                Ok(()) => {
                                    data_revision.with_mut(|revision| *revision += 1);
                                }
                                Err(message) => {
                                    switch_logs.record(
                                        LogLevel::Error,
                                        "Subscriptions",
                                        format!(
                                            "Could not fetch a {restart_label} payload for {}: {message}",
                                            subscription.name
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    if was_running {
                        let restart_core = Arc::clone(&switch_core);
                        let restart_database = Arc::clone(&switch_database);
                        let result = tokio::task::spawn_blocking(move || {
                            restart_core.start_selected_subscription(&restart_database)
                        })
                        .await;
                        match result {
                            Ok(Ok(_)) => {}
                            Ok(Err(message)) => {
                                show_proxy_toast(
                                    switch_toast_message,
                                    switch_toast_generation,
                                    format!("{restart_label}: {message}"),
                                );
                                switch_logs.record(
                                    LogLevel::Error,
                                    "Proxy core",
                                    format!("Failed to start {restart_label}: {message}"),
                                );
                            }
                            Err(error) => {
                                show_proxy_toast(
                                    switch_toast_message,
                                    switch_toast_generation,
                                    format!("{restart_label}: {error}"),
                                );
                                switch_logs.record(
                                    LogLevel::Error,
                                    "Proxy core",
                                    format!("Failed to start {restart_label}: {error}"),
                                );
                            }
                        }
                    }
                }
                Ok(Err(message)) => {
                    show_proxy_toast(switch_toast_message, switch_toast_generation, message);
                }
                Err(error) => {
                    show_proxy_toast(
                        switch_toast_message,
                        switch_toast_generation,
                        error.to_string(),
                    );
                }
            }
            engine_busy.set(false);
        });
    };

    rsx! {
        div { id: "proxies-view", class: "view-section active proxies-page",
            div { class: "view-header",
                h2 { class: "page-title", "{i18n.t(\"Proxy Nodes\")}" }
                div { class: "toolbar",
                    if !engine_choices.is_empty() {
                        Select {
                            id: "proxy-engine-select",
                            class: "proxy-sort-select",
                            title: i18n.t("Switch proxy core"),
                            aria_label: i18n.t("Switch proxy core"),
                            disabled: engine_busy(),
                            value: engine_value.clone(),
                            options: engine_choices
                                .iter()
                                .map(|(engine, _channel, version)| {
                                    SelectOption::new(
                                        engine.clone(),
                                        format!("{} · {version}", engine_option_label(engine)),
                                    )
                                })
                                .collect::<Vec<_>>(),
                            onchange: move |engine: String| switch_engine(engine),
                        }
                    }
                    Select {
                        id: "proxy-sort-select",
                        class: "proxy-sort-select",
                        title: i18n.t("Sort by latency, download speed, human ratio, or address & Google exit"),
                        aria_label: i18n.t("Sort nodes"),
                        value: sort_mode().value().to_string(),
                        options: vec![
                            SelectOption::new(SortMode::Region.value(), i18n.t("Address & exit")),
                            SelectOption::new(SortMode::Latency.value(), i18n.t("Latency")),
                            SelectOption::new(SortMode::Download.value(), i18n.t("Download speed")),
                            SelectOption::new(SortMode::Human.value(), i18n.t("Human / Bot")),
                        ],
                        onchange: move |value: String| sort_mode.set(SortMode::from_value(&value)),
                    }
                    button {
                        id: "locate-node-btn",
                        class: "btn-secondary locate-node-btn",
                        title: i18n.t("Locate selected node"),
                        "aria-label": i18n.t("Locate selected node"),
                        // The Proxies page can hold hundreds of cards; bring
                        // the active one into view instead of making the user
                        // scroll back to it after sorting or testing.
                        disabled: !has_selected_card,
                        onclick: move |_| {
                            document::eval(
                                "const card = document.querySelector('#node-grid .node-card.active');\n\
                                                                                                                 if (card) {\n\
                                                                                                                     card.scrollIntoView({ block: 'center', behavior: 'smooth' });\n\
                                                                                                                     card.animate(\n\
                                                                                                                         [{ boxShadow: '0 0 0 4px rgba(59, 130, 246, 0.75)' },\n\
                                                                                                                          { boxShadow: '0 0 0 0 rgba(59, 130, 246, 0)' }],\n\
                                                                                                                         { duration: 700, iterations: 2 },\n\
                                                                                                                     );\n\
                                                                                                                 }",
                            );
                        },
                        i { class: "fa-solid fa-crosshairs" }
                    }
                    ProxyTestSelect {
                        disabled: batch_running().is_some()
                            || ip_check_running()
                            || all_tests_running()
                            || node_keys.is_empty(),
                        running: if all_tests_running() {
                            Some(ProxyTestAction::AllTests)
                        } else if ip_check_running() {
                            Some(ProxyTestAction::IpCheck)
                        } else {
                            match batch_running() {
                                Some(TestKind::Latency) => Some(ProxyTestAction::Latency),
                                Some(TestKind::Speed) => Some(ProxyTestAction::Speed),
                                _ => None,
                            }
                        },
                        on_test: on_batch_test,
                    }
                    if sort_mode() == SortMode::Latency {
                        label { class: "toggle-switch",
                            input {
                                r#type: "checkbox",
                                id: "hide-timeout-toggle",
                                checked: hide_timeout(),
                                onchange: move |event| {
                                    let enabled = event.checked();
                                    hide_timeout.set(enabled);
                                    let _ = hide_timeout_database
                                        .set_setting(HIDE_TIMEOUT_SETTING, if enabled { "1" } else { "0" });
                                },
                            }
                            span { class: "slider" }
                            span { class: "label-text", "{i18n.t(\"Hide Timeout\")}" }
                        }
                    } else if sort_mode() == SortMode::Region {
                        label { class: "toggle-switch",
                            input {
                                r#type: "checkbox",
                                id: "hide-without-exit-toggle",
                                checked: hide_without_exit(),
                                onchange: move |event| {
                                    let enabled = event.checked();
                                    hide_without_exit.set(enabled);
                                    let _ = hide_without_exit_database
                                        .set_setting(HIDE_WITHOUT_EXIT_SETTING, if enabled { "1" } else { "0" });
                                },
                            }
                            span { class: "slider" }
                            span { class: "label-text", "{i18n.t(\"Hide without exit\")}" }
                        }
                    }
                    if let Some((completed, total)) = test_progress() {
                        div { class: "proxy-toast", role: "status",
                            span { class: "proxy-toast-progress",
                                span { "{completed}" }
                                span { class: "proxy-toast-slash", "/" }
                                span { "{total}" }
                            }
                        }
                    } else if !toast_message().is_empty() {
                        div { class: "proxy-toast", role: "status", "{toast_message}" }
                    }
                }
            }
            if selected.is_none() {
                div { class: "empty-state",
                    "{i18n.t(\"No subscription selected. Select one in Subscribes.\")}"
                }
            } else if nodes_is_empty {
                div { class: "empty-state",
                    "{i18n.t(\"The selected subscription has no parsed nodes. Refresh it from Subscribes first.\")}"
                }
            } else if node_cards.is_empty() {
                if current_sort_mode == SortMode::Region {
                    if batch_running().is_some() {
                        div { class: "empty-state", "{i18n.t(\"Waiting for Google exit results...\")}" }
                    } else {
                        div { class: "empty-state",
                            "{i18n.t(\"All nodes are without exit data. Turn off Hide without exit to show them.\")}"
                        }
                    }
                } else {
                    div { class: "empty-state",
                        "{i18n.t(\"All nodes failed their last test. Turn off Hide Timeout to show them.\")}"
                    }
                }
            } else {
                div { class: "node-grid", id: "node-grid",
                    for card in node_cards {
                        SubscriptionNodeCard {
                            key: "{subscription_node_key(&card.node)}",
                            node: card.node,
                            selected: card.selected,
                            subscription_id,
                            latency: card.latency,
                            download_speed: card.download_speed,
                            upload_speed: card.upload_speed,
                            human_ratio: card.human_ratio,
                            bot_ratio: card.bot_ratio,
                            country_code: card.country_code,
                            google_exit: card.google_exit,
                            risk_score: card.risk_score,
                            testing_latency: card.testing_latency,
                            testing_speed: card.testing_speed,
                            testing_exit: card.testing_exit,
                            on_test_latency: on_node_latency,
                            on_test_speed: on_node_speed,
                            on_test_exit: on_node_exit,
                        }
                    }
                }
            }
        }
    }
}

struct WorkerGuard {
    remaining: Arc<AtomicUsize>,
    sender: mpsc::Sender<TestMessage>,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        if self.remaining.fetch_sub(1, AtomicOrdering::SeqCst) == 1 {
            let _ = self.sender.send(TestMessage::Finished);
        }
    }
}

/// Entry point for callers that do not have access to the interface language.
/// Status toasts produced by this run stay in English.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_test_run(
    kind: TestKind,
    node_keys: Vec<String>,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    is_batch: bool,
    ui: ProxyTestUi,
    logs: AppLog,
    node_names: Arc<HashMap<String, String>>,
) {
    start_test_run_inner(
        kind,
        node_keys,
        service,
        database,
        subscription,
        is_batch,
        ui,
        logs,
        node_names,
        None,
        is_batch,
    );
}

/// Same as [`start_test_run`], but renders status toasts in the active
/// interface language.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_test_run_with_i18n(
    kind: TestKind,
    node_keys: Vec<String>,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    is_batch: bool,
    ui: ProxyTestUi,
    logs: AppLog,
    node_names: Arc<HashMap<String, String>>,
    i18n: I18n,
) {
    start_test_run_inner(
        kind,
        node_keys,
        service,
        database,
        subscription,
        is_batch,
        ui,
        logs,
        node_names,
        Some(i18n),
        is_batch,
    );
}

/// Runs one phase of the shared all-tests suite. The outer suite owns the
/// progress toast, so this variant does not overwrite it.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_test_run_phase_with_i18n(
    kind: TestKind,
    node_keys: Vec<String>,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    is_batch: bool,
    ui: ProxyTestUi,
    logs: AppLog,
    node_names: Arc<HashMap<String, String>>,
    i18n: I18n,
) {
    start_test_run_inner(
        kind,
        node_keys,
        service,
        database,
        subscription,
        is_batch,
        ui,
        logs,
        node_names,
        Some(i18n),
        false,
    );
}

/// Runs the Network page's exit-IP check for every node.
///
/// Each node gets the same temporary-core target the Network page builds for a
/// non-running node, and the shared `check_ippure` path publishes the human/bot
/// share, risk score and persisted IPPure row. The run stops starting new nodes
/// when the subscription or engine changes (`TEST_RUN_EPOCH`), while the
/// in-flight checks finish on their own.
#[allow(clippy::too_many_arguments)]
fn start_ip_check_run(
    node_keys: Vec<String>,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    shared: SharedTestResults,
    provider: network_test::IpCheckProvider,
    logs: AppLog,
    i18n: I18n,
    ui: ProxyTestUi,
) {
    let node_count = node_keys.len();
    if node_count == 0 {
        return;
    }
    let subscription = Arc::new(subscription);
    let result_engine = service.active_engine(&database);
    let persist = NodeResultPersistence {
        database: Arc::clone(&database),
        subscription_id: subscription.id,
        engine: result_engine,
    };
    let concurrency = usize::from(proxy_test::test_concurrency(&database)).max(1);
    let worker_count = node_count.min(concurrency);
    let run_epoch = TEST_RUN_EPOCH.load(AtomicOrdering::SeqCst);
    let mut ip_check_running = ui.ip_check_running;
    let toast_message = ui.toast_message;
    let toast_generation = ui.toast_generation;
    let mut test_progress = ui.test_progress;
    test_progress.set(Some((0, node_count)));
    logs.record(
        LogLevel::Info,
        "IP Check",
        format!("Batch IP Check test started for {node_count} node(s)."),
    );
    // Dioxus signals use unsync storage, so the workers run as app-scoped
    // futures rather than `tokio::spawn` tasks; each worker still owns its own
    // temporary core through the Network page's `check_ippure` path.
    let queue = Arc::new(Mutex::new(VecDeque::from(node_keys)));
    let remaining = Arc::new(AtomicUsize::new(node_count));
    for _ in 0..worker_count {
        let queue = Arc::clone(&queue);
        let remaining = Arc::clone(&remaining);
        let service = Arc::clone(&service);
        let database = Arc::clone(&database);
        let subscription = Arc::clone(&subscription);
        let persist = persist.clone();
        spawn_forever(async move {
            loop {
                if !test_run_is_current(run_epoch) {
                    break;
                }
                let Some(key) = queue
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .pop_front()
                else {
                    break;
                };
                let target = ProbeTarget::Node(Box::new(NodeProbe::with_shared_subscription(
                    Arc::clone(&service),
                    Arc::clone(&database),
                    Arc::clone(&subscription),
                    key.clone(),
                )));
                check_ippure(target, shared, key, provider, logs, Some(persist.clone())).await;
                remaining.fetch_sub(1, AtomicOrdering::SeqCst);
            }
        });
    }
    // One coordinator owns the progress toast so concurrent workers cannot
    // race each other's updates or leave a stale count after the last node.
    spawn_forever(async move {
        let mut last_completed = 0_usize;
        loop {
            if !test_run_is_current(run_epoch) {
                break;
            }
            let left = remaining.load(AtomicOrdering::SeqCst);
            let done = node_count - left;
            if done != last_completed {
                last_completed = done;
                test_progress.set(Some((done, node_count)));
            }
            if left == 0 {
                test_progress.set(None);
                ip_check_running.set(false);
                logs.record(
                    LogLevel::Success,
                    "IP Check",
                    format!("Batch IP Check test finished for {node_count} node(s)."),
                );
                show_proxy_toast(
                    toast_message,
                    toast_generation,
                    i18n.t("IP check finished."),
                );
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

/// Removes the values a new test run is about to replace.
///
/// The grid falls back to the persisted row whenever a live signal has no
/// value, so clearing the signals alone would bring the old result back until
/// the replacement arrives. Each kind only drops what it refills: an exit test
/// keeps the latency it does not retest.
fn clear_previous_results(
    kind: TestKind,
    node_keys: &[String],
    ui: ProxyTestUi,
    subscription_id: i64,
    engine: &str,
    database: &Database,
) {
    if node_keys.is_empty() {
        return;
    }
    let keys = node_keys.iter().map(String::as_str).collect::<HashSet<_>>();
    match kind {
        TestKind::Latency => {
            let mut latencies = ui.latencies;
            let mut packet_losses = ui.packet_losses;
            let mut exits = ui.exits;
            latencies
                .write()
                .retain(|key, _| !keys.contains(key.as_str()));
            packet_losses
                .write()
                .retain(|key, _| !keys.contains(key.as_str()));
            exits.write().retain(|key, _| !keys.contains(key.as_str()));
            // The latency test also reads the Google exit; speed and IPPure
            // values come from other probes and must be kept.
            let _ = database.clear_node_latency_and_exit(subscription_id, engine, node_keys);
        }
        TestKind::Exit => {
            let mut exits = ui.exits;
            exits.write().retain(|key, _| !keys.contains(key.as_str()));
            let _ = database.clear_node_google_exit(subscription_id, engine, node_keys);
        }
        TestKind::Speed => {
            let mut downloads = ui.downloads;
            let mut uploads = ui.uploads;
            let mut quality_scores = ui.quality_scores;
            downloads
                .write()
                .retain(|key, _| !keys.contains(key.as_str()));
            uploads
                .write()
                .retain(|key, _| !keys.contains(key.as_str()));
            quality_scores
                .write()
                .retain(|key, _| !keys.contains(key.as_str()));
        }
    }
}

/// Writes a completed speed measurement into the live card signals and the
/// persisted row.
///
/// Shared by the Proxies pipeline and the Network page's speed card, so both
/// show the same measurement no matter which page started it.
pub(crate) fn apply_speed_result(
    ui: ProxyTestUi,
    database: &Database,
    subscription_id: i64,
    engine: &str,
    key: &str,
    provider: SpeedTestProvider,
    result: &SpeedTestResult,
) {
    let mut downloads = ui.downloads;
    let mut uploads = ui.uploads;
    let mut human_ratios = ui.human_ratios;
    let mut bot_ratios = ui.bot_ratios;
    let mut quality_scores = ui.quality_scores;

    downloads
        .write()
        .insert(key.to_string(), format!("{:.2} MB/s", result.download_mbps));
    match result.quality {
        Some(scores) => {
            quality_scores.write().insert(key.to_string(), scores);
        }
        None => {
            quality_scores.write().remove(key);
        }
    }
    if let Some(upload_mbps) = result.upload_mbps {
        uploads
            .write()
            .insert(key.to_string(), format!("{upload_mbps:.2} MB/s"));
    } else {
        // A failed upload must not leave the previous run's value on the card.
        uploads.write().remove(key);
    }
    // The speed probe also classifies the exit with IPPure; keep both the live
    // card value and the persisted row in sync, including clearing the ratios
    // when the classification did not run.
    let _ = database.record_node_speed_result(
        subscription_id,
        engine,
        key,
        provider.value(),
        Some(result.download_mbps),
        result.upload_mbps,
        result.quality.map(|quality| match quality {
            SpeedTestQuality::Cloudflare(quality) => SpeedQualityRecord::Cloudflare {
                streaming: quality.streaming.index(),
                gaming: quality.gaming.index(),
                rtc: quality.rtc.index(),
            },
            SpeedTestQuality::Speedtest(quality) => SpeedQualityRecord::Speedtest {
                browsing: quality.browsing.index(),
                gaming: quality.gaming.index(),
                streaming: quality.streaming.index(),
                video_call: quality.video_call.index(),
            },
        }),
    );
    let _ = database.record_node_ippure(
        subscription_id,
        engine,
        key,
        result.human_ratio,
        result.bot_ratio,
        result.risk_score,
    );
    match result.human_ratio {
        Some(ratio) => {
            human_ratios
                .write()
                .insert(key.to_string(), format!("{ratio:.1}%"));
        }
        None => {
            human_ratios.write().remove(key);
        }
    }
    match result.bot_ratio {
        Some(ratio) => {
            bot_ratios
                .write()
                .insert(key.to_string(), format!("{ratio:.1}%"));
        }
        None => {
            bot_ratios.write().remove(key);
        }
    }
}

/// Page-level state for the cancellable single-node speed probe.
///
/// The Network speed card renders its run/cancel/error controls from these,
/// while the Proxies card icon uses the same probe through the shared helper.
#[derive(Clone, Copy)]
pub(crate) struct SpeedTestState {
    pub running: Signal<bool>,
    pub cancel: Signal<Option<Arc<AtomicBool>>>,
    pub error: Signal<Option<(String, String)>>,
}

/// Starts one throughput probe through a temporary core.
///
/// This is the click handler behind the Network page's speed card and the
/// speed icon on every Proxies card, so both paths cancel, persist and publish
/// results the same way.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_speed_test(
    mut ui: ProxyTestUi,
    state: SpeedTestState,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    node_key: String,
    node_name: String,
    engine: String,
    logs: AppLog,
    mut data_revision: Signal<u64>,
    i18n: I18n,
) {
    if (ui.testing)().get(&node_key) == Some(&TestKind::Speed) {
        return;
    }
    let subscription_id = subscription.id;
    let provider = proxy_test::speed_test_provider(&database);
    let mut state = state;
    let cancel = Arc::new(AtomicBool::new(false));
    state.cancel.set(Some(Arc::clone(&cancel)));
    state.running.set(true);
    state.error.set(None);
    ui.testing.write().insert(node_key.clone(), TestKind::Speed);
    logs.record(
        LogLevel::Info,
        "Speed",
        format!("Speed test started for {node_name}."),
    );

    let task_service = Arc::clone(&service);
    let task_database = Arc::clone(&database);
    let result_database = Arc::clone(&database);
    let task_key = node_key.clone();
    let task_cancel = Arc::clone(&cancel);
    let cleanup_key = node_key;
    spawn_forever(async move {
        let result = tokio::task::spawn_blocking(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            match runtime {
                Ok(runtime) => runtime.block_on(proxy_test::test_speed_with_cancel(
                    &task_service,
                    &task_database,
                    &subscription,
                    &task_key,
                    Some(&task_cancel),
                )),
                Err(error) => Err(error.to_string()),
            }
        })
        .await;
        let canceled = cancel.load(AtomicOrdering::SeqCst);
        ui.testing.write().remove(&cleanup_key);
        state.cancel.set(None);
        state.running.set(false);
        if canceled {
            return;
        }
        let error = match result {
            Ok(Ok(result)) => {
                apply_speed_result(
                    ui,
                    &result_database,
                    subscription_id,
                    &engine,
                    &cleanup_key,
                    provider,
                    &result,
                );
                let upload = result
                    .upload_mbps
                    .map(|upload| format!(" · {upload:.2} MB/s up"))
                    .unwrap_or_default();
                logs.record(
                    LogLevel::Success,
                    "Speed",
                    format!("{node_name}: {:.2} MB/s down{upload}", result.download_mbps),
                );
                data_revision.with_mut(|revision| *revision += 1);
                return;
            }
            Ok(Err(error)) => error,
            Err(error) => error.to_string(),
        };
        state.error.set(Some((cleanup_key.clone(), error.clone())));
        ui.downloads
            .write()
            .insert(cleanup_key.clone(), SPEED_FAILED.to_string());
        ui.uploads.write().remove(&cleanup_key);
        ui.quality_scores.write().remove(&cleanup_key);
        let _ = result_database.clear_node_speed_result(
            subscription_id,
            &engine,
            &cleanup_key,
            provider.value(),
        );
        logs.record(LogLevel::Error, "Speed", format!("{node_name}: {error}"));
        show_proxy_toast(
            ui.toast_message,
            ui.toast_generation,
            format!("{}: {error}", tr(Some(i18n), "Speed test failed")),
        );
    });
}

#[allow(clippy::too_many_arguments)]
fn start_test_run_inner(
    kind: TestKind,
    node_keys: Vec<String>,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    is_batch: bool,
    ui: ProxyTestUi,
    logs: AppLog,
    node_names: Arc<HashMap<String, String>>,
    i18n: Option<I18n>,
    show_progress: bool,
) {
    let (sender, receiver) = mpsc::channel();
    // Every worker only needs to read the subscription; keeping it behind an
    // Arc avoids duplicating a possibly large raw_config for each worker.
    let subscription = Arc::new(subscription);
    // Each tested node starts its own temporary core, so the user controls how
    // many run at once from Preferences instead of a fixed limit. The value is
    // shared by Xray and sing-box runs.
    let concurrency = usize::from(proxy_test::test_concurrency(&database));
    let worker_count = node_keys.len().min(concurrency).max(1);
    let node_count = node_keys.len();
    let log_target = match kind {
        TestKind::Latency => "Latency",
        TestKind::Speed => "Speed",
        TestKind::Exit => "Google exit",
    };
    if show_progress {
        let mut test_progress = ui.test_progress;
        test_progress.set(Some((0, node_count)));
    }
    if is_batch {
        logs.record(
            LogLevel::Info,
            log_target,
            format!("Batch {log_target} test started for {node_count} node(s)."),
        );
    } else if kind != TestKind::Exit {
        // A manual Google exit test logs its own start in the caller.
        if let Some(name) = node_keys.first().map(|key| log_node_name(&node_names, key)) {
            logs.record(
                LogLevel::Info,
                log_target,
                format!("{log_target} test started for {name}."),
            );
        }
    }
    let subscription_id = subscription.id;
    // Tag every result with the engine the tests belong to. Switching cores
    // later then reads only the matching rows instead of mixing measurements.
    let result_engine = service.active_engine(&database);
    let speed_provider = proxy_test::speed_test_provider(&database);
    // The cards have to go blank before the queue starts handing out nodes,
    // otherwise the grid keeps showing and sorting the previous run's answers
    // next to the new ones.
    clear_previous_results(
        kind,
        &node_keys,
        ui,
        subscription_id,
        &result_engine,
        &database,
    );
    let queue = Arc::new(Mutex::new(VecDeque::from(node_keys)));
    let remaining = Arc::new(AtomicUsize::new(worker_count));
    let result_database = Arc::clone(&database);
    let run_epoch = TEST_RUN_EPOCH.load(AtomicOrdering::SeqCst);

    for _ in 0..worker_count {
        let queue = Arc::clone(&queue);
        let remaining = Arc::clone(&remaining);
        let sender = sender.clone();
        let service = Arc::clone(&service);
        let database = Arc::clone(&database);
        let subscription = Arc::clone(&subscription);
        std::thread::spawn(move || {
            let _guard = WorkerGuard {
                remaining,
                sender: sender.clone(),
            };
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            runtime.block_on(async move {
                loop {
                    if !test_run_is_current(run_epoch) {
                        break;
                    }
                    let Some(key) = queue
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .pop_front()
                    else {
                        break;
                    };
                    if sender
                        .send(TestMessage::NodeStarted {
                            key: key.clone(),
                            kind,
                        })
                        .is_err()
                    {
                        break;
                    }
                    match kind {
                        TestKind::Latency => {
                            let result = proxy_test::test_latency(
                                &service,
                                &database,
                                subscription.as_ref(),
                                &key,
                            )
                            .await;
                            if sender
                                .send(TestMessage::LatencyResult { key, result })
                                .is_err()
                            {
                                break;
                            }
                        }
                        TestKind::Speed => {
                            let result = proxy_test::test_speed(
                                &service,
                                &database,
                                subscription.as_ref(),
                                &key,
                            )
                            .await;
                            if sender
                                .send(TestMessage::SpeedResult { key, result })
                                .is_err()
                            {
                                break;
                            }
                        }
                        TestKind::Exit => {
                            let result = proxy_test::test_google_exit(
                                &service,
                                &database,
                                subscription.as_ref(),
                                &key,
                            )
                            .await;
                            if sender
                                .send(TestMessage::ExitResult { key, result })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            });
        });
    }

    let mut latencies = ui.latencies;
    let mut packet_losses = ui.packet_losses;
    let mut downloads = ui.downloads;
    let mut uploads = ui.uploads;
    let mut quality_scores = ui.quality_scores;
    let mut exits = ui.exits;
    let mut testing = ui.testing;
    let mut batch_running = ui.batch_running;
    let mut test_progress = ui.test_progress;
    let mut completed = 0_usize;
    spawn_forever(async move {
        loop {
            // A subscription switch cancels the run: stop consuming results so
            // they cannot reappear in the new subscription's view.
            if !test_run_is_current(run_epoch) {
                break;
            }
            let mut finished = false;
            loop {
                if !test_run_is_current(run_epoch) {
                    break;
                }
                match receiver.try_recv() {
                    Ok(TestMessage::NodeStarted { key, kind }) => {
                        testing.write().insert(key, kind);
                    }
                    Ok(TestMessage::LatencyResult { key, result }) => {
                        testing.write().remove(&key);
                        if show_progress {
                            completed += 1;
                            test_progress.set(Some((completed, node_count)));
                        }
                        match result {
                            Ok(result) => {
                                latencies
                                    .write()
                                    .insert(key.clone(), format!("{} ms", result.milliseconds));
                                packet_losses.write().insert(
                                    key.clone(),
                                    format!("{} %", result.packet_loss_percent),
                                );
                                if !is_batch {
                                    let name = log_node_name(&node_names, &key);
                                    logs.record(
                                        LogLevel::Success,
                                        "Latency",
                                        format!(
                                            "{name}: {} ms · {} % loss",
                                            result.milliseconds, result.packet_loss_percent
                                        ),
                                    );
                                }
                                let _ = result_database.record_node_latency(
                                    subscription_id,
                                    &result_engine,
                                    &key,
                                    Some(result.milliseconds),
                                    Some(result.packet_loss_percent),
                                );
                                if let Ok(exit) = result.google_exit {
                                    let _ = result_database.record_node_google_exit(
                                        subscription_id,
                                        &result_engine,
                                        &key,
                                        &exit.ip,
                                        exit.country_code.as_deref(),
                                        exit.country.as_deref(),
                                        exit.region.as_deref(),
                                    );
                                    exits.write().insert(key, exit);
                                }
                            }
                            Err(error) => {
                                latencies
                                    .write()
                                    .insert(key.clone(), LATENCY_FAILED.to_string());
                                packet_losses.write().remove(&key);
                                if !is_batch {
                                    let name = log_node_name(&node_names, &key);
                                    logs.record(
                                        LogLevel::Error,
                                        "Latency",
                                        format!("{name}: {error}"),
                                    );
                                }
                                let _ = result_database.record_node_latency(
                                    subscription_id,
                                    &result_engine,
                                    &key,
                                    None,
                                    None,
                                );
                                show_proxy_toast(
                                    ui.toast_message,
                                    ui.toast_generation,
                                    format!("{}: {error}", tr(i18n, "Latency test failed")),
                                );
                            }
                        }
                    }
                    Ok(TestMessage::SpeedResult { key, result }) => {
                        testing.write().remove(&key);
                        if show_progress {
                            completed += 1;
                            test_progress.set(Some((completed, node_count)));
                        }
                        match result {
                            Ok(result) => {
                                apply_speed_result(
                                    ui,
                                    &result_database,
                                    subscription_id,
                                    &result_engine,
                                    &key,
                                    speed_provider,
                                    &result,
                                );
                                if !is_batch {
                                    let name = log_node_name(&node_names, &key);
                                    let upload = result
                                        .upload_mbps
                                        .map(|upload_mbps| format!(" · {upload_mbps:.2} MB/s up"))
                                        .unwrap_or_default();
                                    let ippure = match (result.human_ratio, result.bot_ratio) {
                                        (Some(human), Some(bot)) => {
                                            format!(" · {human:.1}% human / {bot:.1}% bot")
                                        }
                                        _ => String::new(),
                                    };
                                    logs.record(
                                        LogLevel::Success,
                                        "Speed",
                                        format!(
                                            "{name}: {:.2} MB/s down{upload}{ippure}",
                                            result.download_mbps
                                        ),
                                    );
                                }
                            }
                            Err(error) => {
                                downloads
                                    .write()
                                    .insert(key.clone(), SPEED_FAILED.to_string());
                                uploads.write().remove(&key);
                                quality_scores.write().remove(&key);
                                // The previous persisted numbers would otherwise
                                // reappear next to the failed live value.
                                let _ = result_database.clear_node_speed_result(
                                    subscription_id,
                                    &result_engine,
                                    &key,
                                    speed_provider.value(),
                                );
                                if !is_batch {
                                    let name = log_node_name(&node_names, &key);
                                    logs.record(
                                        LogLevel::Error,
                                        "Speed",
                                        format!("{name}: {error}"),
                                    );
                                }
                                show_proxy_toast(
                                    ui.toast_message,
                                    ui.toast_generation,
                                    format!("{}: {error}", tr(i18n, "Speed test failed")),
                                );
                            }
                        }
                    }
                    Ok(TestMessage::ExitResult { key, result }) => {
                        testing.write().remove(&key);
                        if show_progress {
                            completed += 1;
                            test_progress.set(Some((completed, node_count)));
                        }
                        match result {
                            Ok(exit) => {
                                let _ = result_database.record_node_google_exit(
                                    subscription_id,
                                    &result_engine,
                                    &key,
                                    &exit.ip,
                                    exit.country_code.as_deref(),
                                    exit.country.as_deref(),
                                    exit.region.as_deref(),
                                );
                                if kind == TestKind::Exit && !is_batch {
                                    let name = log_node_name(&node_names, &key);
                                    logs.record(
                                        LogLevel::Success,
                                        "Google exit",
                                        exit_log_message(&name, &exit),
                                    );
                                }
                                exits.write().insert(key, exit);
                            }
                            Err(error) => {
                                if kind == TestKind::Exit && !is_batch {
                                    let name = log_node_name(&node_names, &key);
                                    logs.record(
                                        LogLevel::Error,
                                        "Google exit",
                                        format!("{name}: {error}"),
                                    );
                                }
                                show_proxy_toast(
                                    ui.toast_message,
                                    ui.toast_generation,
                                    format!("{}: {error}", tr(i18n, "Google exit test failed")),
                                );
                            }
                        }
                    }
                    Ok(TestMessage::Finished) => finished = true,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }

            if !test_run_is_current(run_epoch) {
                break;
            }
            if finished {
                if is_batch {
                    if show_progress {
                        test_progress.set(None);
                    }
                    batch_running.set(None);
                    logs.record(
                        LogLevel::Success,
                        log_target,
                        format!("Batch {log_target} test finished for {node_count} node(s)."),
                    );
                    show_proxy_toast(
                        ui.toast_message,
                        ui.toast_generation,
                        match kind {
                            TestKind::Latency => {
                                tr(i18n, "Latency and Google exit tests finished.")
                            }
                            TestKind::Speed => tr(i18n, "Speed test finished."),
                            TestKind::Exit => tr(i18n, "Google exit tests finished."),
                        },
                    );
                }
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

fn tr(i18n: Option<I18n>, text: &'static str) -> &'static str {
    match i18n {
        Some(i18n) => i18n.t(text),
        None => text,
    }
}

/// Installed engines that can be selected from the Proxies header, with the
/// channel and version of the build each one should start.
///
/// An engine appears once: its selected installation when one exists, otherwise
/// the first installed build. Engines without an installation are omitted,
/// because selecting them could not start a core.
fn core_engine_choices(database: &Database) -> Vec<(String, String, String)> {
    let installs = database.core_installs().unwrap_or_default();
    ["xray", "sing-box", "mihomo"]
        .into_iter()
        .filter_map(|engine| {
            let install = installs
                .iter()
                .find(|install| install.engine == engine && install.selected)
                .or_else(|| installs.iter().find(|install| install.engine == engine))?;
            Some((
                engine.to_string(),
                install.channel.clone(),
                install.version.clone(),
            ))
        })
        .collect()
}

fn engine_option_label(engine: &str) -> &'static str {
    match engine {
        "sing-box" => "sing-box",
        "mihomo" => "mihomo",
        _ => "Xray-core",
    }
}

pub(crate) fn show_proxy_toast(
    mut message: Signal<String>,
    mut generation: Signal<u64>,
    text: impl Into<String>,
) {
    let current = generation() + 1;
    generation.set(current);
    message.set(text.into());
    spawn_forever(async move {
        tokio::time::sleep(Duration::from_millis(2800)).await;
        if generation() == current {
            message.set(String::new());
        }
    });
}

#[component]
fn SubscriptionNodeCard(
    node: SubscriptionNode,
    selected: bool,
    subscription_id: Option<i64>,
    latency: String,
    download_speed: String,
    upload_speed: String,
    human_ratio: String,
    bot_ratio: String,
    country_code: Option<String>,
    google_exit: Option<GoogleExitResult>,
    risk_score: Option<u32>,
    testing_latency: bool,
    testing_speed: bool,
    testing_exit: bool,
    on_test_latency: EventHandler<String>,
    on_test_speed: EventHandler<String>,
    on_test_exit: EventHandler<String>,
) -> Element {
    let database = use_context::<Arc<Database>>();
    let mut data_revision = use_context::<Signal<u64>>();
    let proxy_core = use_context::<Arc<ProxyCoreService>>();
    let test_ui = use_context::<ProxyTestUi>();
    let i18n = use_context::<I18n>();
    let app_log = use_context::<AppLog>();
    let selected_node_key = subscription_node_key(&node);
    let switch_name = node.name.clone();
    let card_database = Arc::clone(&database);
    let card_proxy_core = Arc::clone(&proxy_core);
    let card_node_key = selected_node_key.clone();
    let latency_node_key = selected_node_key.clone();
    let exit_node_key = selected_node_key.clone();
    let speed_node_key = selected_node_key;
    let exit_matches = google_exit_matches(country_code.as_deref(), google_exit.as_ref());
    let exit_country_label = google_exit
        .as_ref()
        .and_then(|exit| exit.country_code.as_deref())
        .map(|code| match country_flag(code) {
            Some(flag) => format!("{flag} {code}"),
            None => code.to_string(),
        })
        .unwrap_or_else(|| "—".to_string());
    let exit_region = google_exit
        .as_ref()
        .and_then(|exit| {
            exit.region
                .clone()
                .or_else(|| exit.country.clone())
                .or_else(|| exit.country_code.clone())
        })
        .unwrap_or_else(|| "—".to_string());
    let exit_ip = google_exit
        .as_ref()
        .map(|exit| exit.ip.clone())
        .unwrap_or_else(|| "—".to_string());
    // The IP check's risk coefficient, shown between the row label and the IP.
    let risk = risk_score.map(|score| {
        let (label, color) = network_test::risk_level(score);
        (score, i18n.t(label).to_string(), color)
    });
    let latency_label = if latency == LATENCY_FAILED {
        i18n.t("Failed")
    } else {
        latency.as_str()
    };
    let download_label = if download_speed == SPEED_FAILED {
        i18n.t("Failed")
    } else {
        download_speed.as_str()
    };
    let upload_label = if upload_speed == SPEED_FAILED {
        i18n.t("Failed")
    } else {
        upload_speed.as_str()
    };
    let human_label = human_ratio.as_str();
    let bot_label = bot_ratio.as_str();
    rsx! {
        article {
            class: if selected { "node-card active" } else { "node-card" },
            onclick: move |_| {
                // Selecting the node that is already active must not throw away
                // the measurements that belong to it.
                if selected {
                    return;
                }
                if let Some(subscription_id) = subscription_id {
                    // Keep the previous selection so a failed live/restart
                    // switch can put the card back on the node the core is
                    // still serving.
                    let previous_key = card_database
                        .selected_subscription()
                        .ok()
                        .flatten()
                        .and_then(|subscription| subscription.selected_node_key);
                    if card_database
                        .select_subscription_node(subscription_id, &card_node_key)
                        .is_ok()
                    {
                        data_revision.with_mut(|revision| *revision += 1);
                        // When this subscription is the one the core is
                        // serving, move it to the new node right away. The
                        // balancer override keeps the process (and every open
                        // connection) alive.
                        let status = card_proxy_core.status();
                        if status.running && status.subscription_id == Some(subscription_id) {
                            app_log
                                .record(
                                    LogLevel::Info,
                                    "Node switch",
                                    format!("Switching to {switch_name}..."),
                                );
                            let switch_core = Arc::clone(&card_proxy_core);
                            let switch_database = Arc::clone(&card_database);
                            let verify_database = Arc::clone(&card_database);
                            let mut refresh_revision = data_revision; // Restarting a config that cannot switch live
                            let switch_key = card_node_key.clone();
                            let switch_verify_key = switch_key.clone();
                            let switch_log_name = switch_name.clone();
                            let toast_message = test_ui.toast_message;
                            let toast_generation = test_ui.toast_generation;
                            let rollback_database = Arc::clone(&card_database); // A restart can land on another node
                            let rollback_key = previous_key.clone();
                            spawn_forever(async move {
                                let result = tokio::task::spawn_blocking(move || {
                                        switch_core
                                            .switch_to_node(
                                                &switch_database,
                                                subscription_id,
                                                &switch_key,
                                            )
                                    })
                                    .await;
                                match result {
                                    Ok(Ok((status, restarted))) => {
                                        if let Some(warning) = status.warning.clone() {
                                            refresh_revision.with_mut(|revision| *revision += 1);
                                            app_log
                                                .record(LogLevel::Error, "Node switch", warning.clone());
                                            show_proxy_toast(toast_message, toast_generation, warning);
                                            return; // Another node may have been
                                        }
                                        let method = if restarted {
                                            "core restarted"
                                        } else {
                                            "live switch"
                                        };
                                        app_log
                                            .record(
                                                LogLevel::Success,
                                                "Node switch",
                                                format!("Switched to {switch_log_name} ({method})."),
                                            );
                                        show_proxy_toast(
                                            toast_message,
                                            toast_generation,
                                            if restarted {
                                                i18n.t(
                                                    "Node switched. This subscription format restarts the core.",
                                                )
                                            } else {
                                                i18n.t("Node switched.")
                                            },
                                        );
                                        if !restarted {
                                            if let Some(socks_port) = status.socks_port {
                                                if let Err(error) = proxy_test::probe_switched_node(
                                                        socks_port,
                                                    )
                                                    .await
                                                {
                                                    let still_selected = verify_database
                                                        .subscriptions()
                                                        .ok()
                                                        .and_then(|subscriptions| {
                                                            subscriptions
                                                                .into_iter()
                                                                .find(|subscription| { subscription.id == subscription_id })
                                                        })
                                                        .and_then(|subscription| { subscription.selected_node_key })
                                                        .as_deref() == Some(switch_verify_key.as_str());
                                                    if still_selected {
                                                        app_log
                                                            .record(
                                                                LogLevel::Error,
                                                                "Node switch",
                                                                format!(
                                                                    "Switched to {switch_log_name}, but the node did not answer: {error}",
                                                                ),
                                                            );
                                                        show_proxy_toast(
                                                            toast_message,
                                                            toast_generation,
                                                            format!(
                                                                "{switch_log_name}: {}",
                                                                i18n.t("The node does not answer. Choose another node."),
                                                            ),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    Ok(Err(error)) => {
                                        if let Some(previous_key) = rollback_key.as_deref() {
                                            if rollback_database
                                                .select_subscription_node(subscription_id, previous_key)
                                                .is_ok()
                                            {
                                                refresh_revision.with_mut(|revision| *revision += 1);
                                            }
                                        }
                                        app_log
                                            .record(
                                                LogLevel::Error,
                                                "Node switch",
                                                format!("Could not switch to {switch_log_name}: {error}"),
                                            );
                                        show_proxy_toast(
                                            toast_message,
                                            toast_generation,
                                            format!("{}: {error}", i18n.t("Could not switch node")),
                                        );
                                    }
                                    Err(error) => {
                                        if let Some(previous_key) = rollback_key.as_deref() {
                                            if rollback_database
                                                .select_subscription_node(subscription_id, previous_key)
                                                .is_ok()
                                            {
                                                refresh_revision.with_mut(|revision| *revision += 1);
                                            }
                                        }
                                        app_log
                                            .record(
                                                LogLevel::Error,
                                                "Node switch",
                                                format!("Could not switch to {switch_log_name}: {error}"),
                                            );
                                        show_proxy_toast(
                                            toast_message,
                                            toast_generation,
                                            format!("{}: {error}", i18n.t("Could not switch node")),
                                        );
                                    }
                                }
                            });
                        } else {
                            app_log
                                .record(
                                    LogLevel::Info,
                                    "Node switch",
                                    format!("Selected {switch_name}."),
                                );
                        }
                    }
                }
            },
            div { class: "node-header",
                div {
                    class: if exit_matches { "google-exit-region matched" } else { "google-exit-region" },
                    title: i18n.t("Google exit"),
                    i { class: "fa-solid fa-earth-americas" }
                    span { "{i18n.t(\"Google exit\")}: {exit_country_label}" }
                }
                div { class: "node-latency-wrapper",
                    button {
                        class: "node-refresh-btn",
                        title: i18n.t("Test Google exit"),
                        "aria-label": "{i18n.t(\"Test Google exit for\")} {node.name}",
                        disabled: testing_exit,
                        onclick: move |event| {
                            event.stop_propagation();
                            on_test_exit.call(exit_node_key.clone());
                        },
                        if testing_exit {
                            i { class: "fa-solid fa-location-crosshairs fa-spin" }
                        } else {
                            i { class: "fa-solid fa-location-crosshairs" }
                        }
                    }
                    div { class: "node-latency", "{latency_label}" }
                    button {
                        class: "node-refresh-btn",
                        title: i18n.t("Test latency & Google exit"),
                        "aria-label": "{i18n.t(\"Test latency and Google exit for\")} {node.name}",
                        disabled: testing_latency,
                        onclick: move |event| {
                            event.stop_propagation();
                            on_test_latency.call(latency_node_key.clone());
                        },
                        if testing_latency {
                            i { class: "fa-solid fa-rotate fa-spin" }
                        } else {
                            i { class: "fa-solid fa-rotate" }
                        }
                    }
                }
            }
            div { class: "node-info",
                h3 { class: "node-name-scroll", title: "{node.name}", "{node.name}" }
                div { class: "node-meta-grid",
                    div { class: "meta-item",
                        i { class: "fa-solid fa-shield-halved" }
                        "{node.protocol}"
                    }
                    div { class: "meta-item",
                        i { class: "fa-solid fa-network-wired" }
                        "{node.transport}"
                    }
                    div { class: "meta-item",
                        i { class: "fa-solid fa-certificate" }
                        "{node.tls}"
                    }
                    div { class: "meta-item",
                        i { class: "fa-solid fa-location-dot" }
                        span {
                            class: "meta-value",
                            title: "{i18n.t(\"Exit region\")}: {exit_region}",
                            "{exit_region}"
                        }
                    }
                }
            }
            div { class: "node-speed-area",
                div { class: "speed-stack",
                    div { class: "speed-metrics",
                        div { class: "speed-item",
                            i { class: "fa-solid fa-arrow-down" }
                            span { "{download_label}" }
                        }
                        div { class: "speed-item",
                            i { class: "fa-solid fa-arrow-up" }
                            span { "{upload_label}" }
                        }
                    }
                    div { class: "ippure-metrics",
                        span {
                            class: "ippure-item",
                            title: i18n.t("IPPure human share of the exit"),
                            i { class: "fa-solid fa-user" }
                            "Human {human_label}"
                        }
                        span {
                            class: "ippure-item",
                            title: i18n.t("IPPure bot share of the exit"),
                            i { class: "fa-solid fa-robot" }
                            "Bot {bot_label}"
                        }
                    }
                }
                button {
                    class: "node-speed-test-btn",
                    title: i18n.t("Speed Test"),
                    "aria-label": "{i18n.t(\"Speed test for\")} {node.name}",
                    disabled: testing_speed,
                    onclick: move |event| {
                        event.stop_propagation();
                        on_test_speed.call(speed_node_key.clone());
                    },
                    if testing_speed {
                        i { class: "fa-solid fa-gauge-high fa-spin" }
                    } else {
                        i { class: "fa-solid fa-gauge-high" }
                    }
                }
            }
            div { class: "node-details",
                span { class: "cert-tag", "{i18n.t(\"Google exit IP\")}" }
                if let Some((score, label, color)) = risk {
                    span {
                        class: "risk-tag",
                        style: "color: {color}",
                        title: format!("{}: {score} · {label}", i18n.t("Risk score")),
                        i { class: "fa-solid fa-shield-halved" }
                        "{score}"
                    }
                }
                span { class: "ip-tag", title: "{exit_ip}", "{exit_ip}" }
            }
        }
    }
}

/// Looks up the display name for a node key captured when a test started.
fn log_node_name(names: &HashMap<String, String>, key: &str) -> String {
    names.get(key).cloned().unwrap_or_else(|| key.to_string())
}

/// Formats a manual exit result for the application log.
fn exit_log_message(name: &str, exit: &GoogleExitResult) -> String {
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
        Some(country) => format!("{name}: {country} · {place} · {}", exit.ip),
        None => format!("{name}: {place} · {}", exit.ip),
    }
}

/// Prefers the in-memory result, then falls back to the persisted one. A
/// stored failure is shown as "Failed" rather than "-- ms" so Hide Timeout
/// also removes nodes that failed before the last restart.
fn latency_display(
    live: Option<String>,
    persisted_failed: bool,
    persisted_latency_ms: Option<u64>,
) -> String {
    live.or_else(|| {
        if persisted_failed {
            Some(LATENCY_FAILED.to_string())
        } else {
            persisted_latency_ms.map(|latency| format!("{latency} ms"))
        }
    })
    .unwrap_or_else(|| "-- ms".to_string())
}

/// Applies the filter that belongs to the current sort mode.
fn apply_sort_filter(
    cards: &mut Vec<NodeCardData>,
    mode: SortMode,
    hide_timeout: bool,
    hide_without_exit: bool,
) {
    match mode {
        SortMode::Latency if hide_timeout => remove_failed_nodes(cards),
        SortMode::Region if hide_without_exit => remove_nodes_without_exit(cards),
        _ => {}
    }
}

fn remove_failed_nodes(cards: &mut Vec<NodeCardData>) {
    cards.retain(|card| !card.failed);
}

/// Removes cards whose Google exit test produced no result. Address & exit
/// cannot classify them, so the user can opt out of showing the trailing block.
fn remove_nodes_without_exit(cards: &mut Vec<NodeCardData>) {
    cards.retain(|card| card.google_exit.is_some());
}

fn sort_node_cards(cards: &mut [NodeCardData], mode: SortMode) {
    match mode {
        SortMode::Latency => cards.sort_by(|left, right| {
            latency_value(&left.latency)
                .unwrap_or(u64::MAX)
                .cmp(&latency_value(&right.latency).unwrap_or(u64::MAX))
                .then_with(|| left.index.cmp(&right.index))
        }),
        SortMode::Region => cards.sort_by(|left, right| {
            // The Google exit agreement decides the block: nodes whose exit
            // is in the node's own region come first, mismatches next, and
            // nodes without exit data stay behind both. Only the two known
            // blocks are ordered by latency; the no-exit block is not ranked
            // at all, it keeps the subscription order behind them.
            let left_rank = exit_match_rank(left);
            let right_rank = exit_match_rank(right);
            left_rank
                .cmp(&right_rank)
                .then_with(|| {
                    if left_rank < 2 {
                        latency_value(&left.latency)
                            .unwrap_or(u64::MAX)
                            .cmp(&latency_value(&right.latency).unwrap_or(u64::MAX))
                    } else {
                        Ordering::Equal
                    }
                })
                .then_with(|| left.index.cmp(&right.index))
        }),
        SortMode::Download => cards.sort_by(|left, right| {
            // Fastest download first; nodes without a successful speed test
            // (untested or failed) stay at the end.
            match (
                download_speed_value(&left.download_speed),
                download_speed_value(&right.download_speed),
            ) {
                (Some(left_speed), Some(right_speed)) => right_speed
                    .partial_cmp(&left_speed)
                    .unwrap_or(Ordering::Equal),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            }
            .then_with(|| left.index.cmp(&right.index))
        }),
        SortMode::Human => cards.sort_by(|left, right| {
            // Highest human share first; nodes without an IPPure result stay at
            // the end.
            match (
                human_ratio_value(&left.human_ratio),
                human_ratio_value(&right.human_ratio),
            ) {
                (Some(left_ratio), Some(right_ratio)) => right_ratio
                    .partial_cmp(&left_ratio)
                    .unwrap_or(Ordering::Equal),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            }
            .then_with(|| left.index.cmp(&right.index))
        }),
    }
}

fn latency_value(display: &str) -> Option<u64> {
    display.strip_suffix(" ms")?.trim().parse().ok()
}

fn download_speed_value(display: &str) -> Option<f64> {
    display.strip_suffix(" MB/s")?.trim().parse().ok()
}

fn human_ratio_value(display: &str) -> Option<f64> {
    display.strip_suffix('%')?.trim().parse().ok()
}

fn exit_match_rank(card: &NodeCardData) -> u8 {
    let exit_country = card
        .google_exit
        .as_ref()
        .and_then(|exit| exit.country_code.as_deref());
    match (card.country_code.as_deref(), exit_country) {
        (Some(node), Some(exit)) if node.eq_ignore_ascii_case(exit) => 0,
        (Some(_), Some(_)) => 1,
        _ => 2,
    }
}

fn google_exit_matches(node_country: Option<&str>, exit: Option<&GoogleExitResult>) -> bool {
    match (
        node_country,
        exit.and_then(|exit| exit.country_code.as_deref()),
    ) {
        (Some(node), Some(exit)) => node.eq_ignore_ascii_case(exit),
        _ => false,
    }
}

fn exit_from_test_result(result: &NodeTestResult) -> Option<GoogleExitResult> {
    Some(GoogleExitResult {
        ip: result.exit_ip.clone()?,
        country_code: result.exit_country_code.clone(),
        country: result.exit_country.clone(),
        region: result.exit_region.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::database::CoreInstall;

    fn install(engine: &str, version: &str) -> CoreInstall {
        CoreInstall {
            engine: engine.to_string(),
            channel: "main".to_string(),
            version: version.to_string(),
            executable_path: format!("/cores/{engine}/{version}"),
            selected: false,
        }
    }

    #[test]
    fn engine_choices_offer_each_installed_engine_once() {
        let database = Database::in_memory().unwrap();
        database
            .record_core_install(&install("xray", "1.0"))
            .unwrap();
        database
            .record_core_install(&install("xray", "1.1"))
            .unwrap();
        database
            .record_core_install(&install("sing-box", "1.14.4"))
            .unwrap();
        database.select_core("xray", "main", "1.1").unwrap();

        assert_eq!(
            core_engine_choices(&database),
            vec![
                ("xray".to_string(), "main".to_string(), "1.1".to_string()),
                (
                    "sing-box".to_string(),
                    "main".to_string(),
                    "1.14.4".to_string()
                ),
            ]
        );
    }

    #[test]
    fn engine_choices_hide_engines_that_are_not_installed() {
        let database = Database::in_memory().unwrap();
        assert!(core_engine_choices(&database).is_empty());
    }

    fn card(
        index: usize,
        name: &str,
        address: &str,
        latency: &str,
        country_code: Option<&str>,
        exit_country: Option<&str>,
    ) -> NodeCardData {
        NodeCardData {
            index,
            node: SubscriptionNode {
                name: name.to_string(),
                protocol: "vless".to_string(),
                transport: "ws".to_string(),
                tls: "tls".to_string(),
                address: address.to_string(),
            },
            selected: false,
            failed: latency == LATENCY_FAILED,
            latency: latency.to_string(),
            download_speed: "-- MB/s".to_string(),
            upload_speed: "-- MB/s".to_string(),
            human_ratio: "--".to_string(),
            bot_ratio: "--".to_string(),
            country_code: country_code.map(str::to_string),
            google_exit: exit_country.map(|country| GoogleExitResult {
                ip: "203.0.113.7".to_string(),
                country_code: Some(country.to_string()),
                country: None,
                region: None,
            }),
            risk_score: None,
            testing_latency: false,
            testing_speed: false,
            testing_exit: false,
        }
    }

    #[test]
    fn sort_mode_defaults_to_address_and_exit() {
        assert_eq!(SortMode::from_value("region"), SortMode::Region);
        assert_eq!(SortMode::from_value("latency"), SortMode::Latency);
        assert_eq!(SortMode::from_value("download"), SortMode::Download);
        assert_eq!(SortMode::from_value("human"), SortMode::Human);
        // Unknown values (including a missing persisted choice) fall back to
        // the default shown first in the picker.
        assert_eq!(SortMode::from_value(""), SortMode::Region);
        assert_eq!(SortMode::from_value("unknown"), SortMode::Region);
    }

    #[test]
    fn hide_timeout_removes_only_failed_nodes() {
        let mut cards = vec![
            card(0, "fast", "a.example", "40 ms", None, None),
            card(1, "failed", "b.example", LATENCY_FAILED, None, None),
            card(2, "untested", "c.example", "-- ms", None, None),
        ];

        remove_failed_nodes(&mut cards);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["fast", "untested"]);
    }

    #[test]
    fn hide_without_exit_removes_only_nodes_without_exit_data() {
        let mut cards = vec![
            card(0, "matched", "a.example", "40 ms", Some("HK"), Some("HK")),
            card(1, "no-exit", "b.example", "80 ms", Some("US"), None),
            card(2, "failed", "c.example", LATENCY_FAILED, Some("JP"), None),
        ];

        remove_nodes_without_exit(&mut cards);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["matched"]);
    }

    #[test]
    fn each_sort_mode_applies_only_its_own_filter() {
        let cards = || {
            vec![
                card(0, "failed", "a.example", LATENCY_FAILED, None, None),
                card(1, "with-exit", "b.example", "40 ms", Some("US"), Some("US")),
                card(2, "no-exit", "c.example", "50 ms", Some("JP"), None),
            ]
        };

        // Hide without exit is a stored setting, but while Latency is selected
        // only its own toggle may remove cards.
        let mut latency = cards();
        apply_sort_filter(&mut latency, SortMode::Latency, false, true);
        assert_eq!(latency.len(), 3);

        // The reverse holds in Address & exit mode.
        let mut region = cards();
        apply_sort_filter(&mut region, SortMode::Region, true, false);
        assert_eq!(region.len(), 3);

        apply_sort_filter(&mut region, SortMode::Region, false, true);
        let names = region
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["with-exit"]);
    }

    #[test]
    fn persisted_failures_render_as_failed_and_are_hidden() {
        assert_eq!(latency_display(None, true, None), LATENCY_FAILED);
        // A fresh live result wins over a stale persisted failure.
        assert_eq!(
            latency_display(Some("35 ms".to_string()), true, None),
            "35 ms"
        );
        assert_eq!(latency_display(None, false, Some(120)), "120 ms");
        assert_eq!(latency_display(None, false, None), "-- ms");

        let mut cards = vec![
            card(
                0,
                "persisted-failure",
                "a.example",
                &latency_display(None, true, None),
                None,
                None,
            ),
            card(1, "untested", "b.example", "-- ms", None, None),
        ];

        remove_failed_nodes(&mut cards);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["untested"]);
    }

    #[test]
    fn latency_sort_keeps_unknown_results_last() {
        let mut cards = vec![
            card(0, "unknown", "a.example", "-- ms", None, None),
            card(1, "slow", "b.example", "240 ms", None, None),
            card(2, "failed", "c.example", "Failed", None, None),
            card(3, "fast", "d.example", "40 ms", None, None),
        ];

        sort_node_cards(&mut cards, SortMode::Latency);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["fast", "slow", "unknown", "failed"]);
    }

    #[test]
    fn download_sort_places_fastest_first_and_unknown_last() {
        let mut cards = vec![
            card(0, "untested", "a.example", "-- ms", None, None),
            card(1, "slow", "b.example", "-- ms", None, None),
            card(2, "fast", "c.example", "-- ms", None, None),
            card(3, "failed", "d.example", "-- ms", None, None),
            card(4, "medium", "e.example", "-- ms", None, None),
        ];
        cards[1].download_speed = "1.20 MB/s".to_string();
        cards[2].download_speed = "12.50 MB/s".to_string();
        cards[3].download_speed = SPEED_FAILED.to_string();
        cards[4].download_speed = "4.00 MB/s".to_string();

        sort_node_cards(&mut cards, SortMode::Download);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["fast", "medium", "slow", "untested", "failed"]);
    }

    #[test]
    fn human_sort_places_highest_human_ratio_first_and_unknown_last() {
        let mut cards = vec![
            card(0, "untested", "a.example", "-- ms", None, None),
            card(1, "low", "b.example", "-- ms", None, None),
            card(2, "high", "c.example", "-- ms", None, None),
            card(3, "medium", "d.example", "-- ms", None, None),
        ];
        cards[1].human_ratio = "40.0%".to_string();
        cards[2].human_ratio = "96.5%".to_string();
        cards[3].human_ratio = "72.0%".to_string();

        sort_node_cards(&mut cards, SortMode::Human);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["high", "medium", "low", "untested"]);
    }

    #[test]
    fn region_sort_groups_by_exit_match_then_orders_each_group_by_latency() {
        let mut cards = vec![
            card(
                0,
                "mismatch-slow",
                "a.example",
                "180 ms",
                Some("US"),
                Some("JP"),
            ),
            card(
                1,
                "match-slow",
                "b.example",
                "120 ms",
                Some("US"),
                Some("US"),
            ),
            card(2, "no-exit-a", "c.example", "200 ms", Some("US"), None),
            card(
                3,
                "match-fast",
                "d.example",
                "45 ms",
                Some("JP"),
                Some("JP"),
            ),
            card(
                4,
                "mismatch-fast",
                "e.example",
                "30 ms",
                Some("US"),
                Some("JP"),
            ),
            card(
                5,
                "match-untested",
                "f.example",
                "-- ms",
                Some("US"),
                Some("US"),
            ),
            card(6, "no-exit-b", "g.example", "20 ms", Some("US"), None),
        ];

        sort_node_cards(&mut cards, SortMode::Region);

        let names = cards
            .iter()
            .map(|card| card.node.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            names,
            [
                // Matching exits first, fastest first and untested last.
                "match-fast",
                "match-slow",
                "match-untested",
                // Mismatched exits follow, ordered the same way.
                "mismatch-fast",
                "mismatch-slow",
                // No-exit nodes are appended in subscription order, even
                // though no-exit-b is faster.
                "no-exit-a",
                "no-exit-b",
            ]
        );
    }

    #[test]
    fn country_codes_become_flag_emojis() {
        assert_eq!(country_flag("US").as_deref(), Some("🇺🇸"));
        assert_eq!(country_flag("jp").as_deref(), Some("🇯🇵"));
        assert_eq!(country_flag("USA"), None);
        assert_eq!(country_flag("1A"), None);
    }

    #[test]
    fn exit_log_messages_name_the_node_and_place() {
        let exit = GoogleExitResult {
            ip: "203.0.113.7".to_string(),
            country_code: Some("JP".to_string()),
            country: Some("Japan".to_string()),
            region: Some("Tokyo".to_string()),
        };
        assert_eq!(
            exit_log_message("Tokyo 01", &exit),
            "Tokyo 01: 🇯🇵 JP · Tokyo, Japan · 203.0.113.7"
        );

        let country_only = GoogleExitResult {
            ip: "5.183.102.48".to_string(),
            country_code: Some("GB".to_string()),
            country: Some("United Kingdom".to_string()),
            region: None,
        };
        assert_eq!(
            exit_log_message("London 01", &country_only),
            "London 01: 🇬🇧 GB · United Kingdom · 5.183.102.48"
        );
    }

    #[test]
    fn exit_matches_only_when_both_regions_are_known() {
        let exit = GoogleExitResult {
            ip: "203.0.113.7".to_string(),
            country_code: Some("US".to_string()),
            country: None,
            region: None,
        };
        assert!(google_exit_matches(Some("us"), Some(&exit)));
        assert!(!google_exit_matches(Some("JP"), Some(&exit)));
        assert!(!google_exit_matches(None, Some(&exit)));
    }
}
