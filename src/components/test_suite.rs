//! Shared "all tests" runner used by the Proxy Nodes batch selector and, later,
//! by the Network page.
//!
//! The suite runs every probe the app owns for each supplied node:
//! 1. the Proxies latency pipeline (latency + packet loss + Google exit);
//! 2. the Proxies speed pipeline (download/upload + IPPure classification);
//! 3. the Network checks (Google exit, IP check, DNS leak, Service Access and
//!    Google Ping) through the Network page's own check functions.
//!
//! Keeping the orchestration here means a caller only supplies the already
//! shared services/signals; the Network page can reuse the same entry point
//! for one node without duplicating the sequencing.

use std::{
    collections::{HashMap, VecDeque},
    sync::{
        atomic::{AtomicUsize, Ordering as AtomicOrdering},
        Arc, Mutex,
    },
    time::Duration,
};

use dioxus::{dioxus_core::spawn_forever, prelude::*};

use crate::{
    components::{
        network::{
            check_dns, check_google, check_ippure, check_services, NetworkTestUi, NodeProbe,
            NodeResultPersistence, ProbeTarget,
        },
        proxies::{
            current_test_run_epoch, show_proxy_toast, start_test_run_phase_with_i18n,
            test_run_is_current, ProxyTestUi, TestKind,
        },
    },
    i18n::I18n,
    services::{
        app_log::{AppLog, LogLevel},
        database::{Database, Subscription},
        proxy_core::ProxyCoreService,
        proxy_test,
        test_results::SharedTestResults,
    },
};

/// Starts the complete test suite for `node_keys`.
///
/// The latency and speed phases reuse the Proxies batch pipeline so their
/// concurrency, cancellation and persistence match the individual actions.
/// The final phase runs the Network checks through temporary cores (or the
/// caller's chosen target in future single-node callers) and writes into the
/// shared per-node result store.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_all_tests_run(
    node_keys: Vec<String>,
    service: Arc<ProxyCoreService>,
    database: Arc<Database>,
    subscription: Subscription,
    shared: SharedTestResults,
    proxy_ui: ProxyTestUi,
    network_ui: NetworkTestUi,
    logs: AppLog,
    node_names: Arc<HashMap<String, String>>,
    i18n: I18n,
) {
    let node_count = node_keys.len();
    if node_count == 0 {
        return;
    }
    let subscription = Arc::new(subscription);

    let run_epoch = current_test_run_epoch();
    let mut all_tests_running = proxy_ui.all_tests_running;
    let mut batch_running = proxy_ui.batch_running;
    let toast_message = proxy_ui.toast_message;
    let toast_generation = proxy_ui.toast_generation;
    all_tests_running.set(true);
    logs.record(
        LogLevel::Info,
        "All tests",
        format!("All-tests run started for {node_count} node(s)."),
    );
    let mut test_progress = proxy_ui.test_progress;
    test_progress.set(Some((0, node_count)));

    spawn_forever(async move {
        // Phase 1: latency + packet loss + Google exit through the Proxies
        // pipeline. `is_batch = true` is what makes that pipeline clear
        // `batch_running` when its worker queue drains, which is the signal
        // this coordinator waits on before starting the next phase.
        batch_running.set(Some(TestKind::Latency));
        start_test_run_phase_with_i18n(
            TestKind::Latency,
            node_keys.clone(),
            Arc::clone(&service),
            Arc::clone(&database),
            subscription.as_ref().clone(),
            true,
            proxy_ui,
            logs,
            Arc::clone(&node_names),
            i18n,
        );
        if !wait_for_phase(TestKind::Latency, batch_running, run_epoch).await {
            return;
        }

        // Phase 2: download/upload + IPPure classification through the Proxies
        // pipeline.
        batch_running.set(Some(TestKind::Speed));
        start_test_run_phase_with_i18n(
            TestKind::Speed,
            node_keys.clone(),
            Arc::clone(&service),
            Arc::clone(&database),
            subscription.as_ref().clone(),
            true,
            proxy_ui,
            logs,
            Arc::clone(&node_names),
            i18n,
        );
        if !wait_for_phase(TestKind::Speed, batch_running, run_epoch).await {
            return;
        }

        // Phase 3: Network page checks for every node. Each check uses the
        // Network page's own function and temporary-core target, so results
        // update the shared per-node store and persist exactly as if they had
        // been run from that page.
        let result_engine = service.active_engine(&database);
        let persist = NodeResultPersistence {
            database: Arc::clone(&database),
            subscription_id: subscription.id,
            engine: result_engine,
        };
        let dns_provider = (network_ui.provider)();
        let ip_provider = (network_ui.ip_provider)();
        let selected_services = (network_ui.services)();
        let concurrency = usize::from(proxy_test::test_concurrency(&database)).max(1);
        let worker_count = node_count.min(concurrency);
        let queue = Arc::new(Mutex::new(VecDeque::from(node_keys)));
        let remaining = Arc::new(AtomicUsize::new(node_count));
        for _ in 0..worker_count {
            let queue = Arc::clone(&queue);
            let remaining = Arc::clone(&remaining);
            let service = Arc::clone(&service);
            let database = Arc::clone(&database);
            let subscription = Arc::clone(&subscription);
            let persist = persist.clone();
            let selected_services = selected_services.clone();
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
                    check_google(
                        target.clone(),
                        shared,
                        key.clone(),
                        logs,
                        Some(persist.clone()),
                    )
                    .await;
                    check_ippure(
                        target.clone(),
                        shared,
                        key.clone(),
                        ip_provider,
                        logs,
                        Some(persist.clone()),
                    )
                    .await;
                    check_dns(target.clone(), shared, key.clone(), dns_provider, logs).await;
                    check_services(target, shared, key, selected_services.clone(), logs).await;
                    remaining.fetch_sub(1, AtomicOrdering::SeqCst);
                }
            });
        }

        let mut last_completed = 0_usize;
        loop {
            if !test_run_is_current(run_epoch) {
                return;
            }
            let left = remaining.load(AtomicOrdering::SeqCst);
            let done = node_count - left;
            if done != last_completed {
                last_completed = done;
                test_progress.set(Some((done, node_count)));
            }
            if left == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        test_progress.set(None);
        all_tests_running.set(false);
        logs.record(
            LogLevel::Success,
            "All tests",
            format!("All-tests run finished for {node_count} node(s)."),
        );
        show_proxy_toast(
            toast_message,
            toast_generation,
            i18n.t("All tests finished."),
        );
    });
}

async fn wait_for_phase(
    kind: TestKind,
    batch_running: Signal<Option<TestKind>>,
    run_epoch: u64,
) -> bool {
    loop {
        if !test_run_is_current(run_epoch) {
            return false;
        }
        if batch_running() != Some(kind) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
