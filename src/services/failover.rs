//! Automatic failover between the nodes of a subscription.
//!
//! A subscription can have several named failover groups. The node selected on
//! the Proxies page is always the primary; the other nodes in the group are
//! backups. Every node in the active group is periodically checked (latency,
//! Google exit, Google ping, IPPure location/human ratio and DNS leak) and the
//! results decide whether the primary is healthy enough to keep, or which
//! backup should replace it.
//!
//! Decisions are based on measurements, not on the stored order:
//! - a healthy primary is never replaced;
//! - a backup is eligible only when every check is normal (latency and Google
//!   exit problems rule it out);
//! - the best eligible backup (lowest latency, then lowest Google ping, then
//!   highest human ratio) replaces an unhealthy primary.
//!
//! A fast connectivity probe through the running core still catches a dead
//! primary between measurement cycles; it triggers a fresh full check before
//! choosing the replacement.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use dioxus::prelude::{ReadableExt, Signal, WritableExt};

use super::{
    app_log::{AppLog, LogLevel},
    database::{Database, FailoverGroup, Subscription},
    network_test::{self, DnsLeakProvider, DnsLeakResult, DnsLeakVerdict, IppureResult},
    proxy_core::ProxyCoreService,
    proxy_test::{self, GoogleExitResult},
    service_access,
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
    },
};

/// How often the loop looks for a reason to run (new active group, edited
/// chain, elapsed interval). The running primary is also probed this often.
const NODE_TEST_CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Consecutive failed connectivity probes before a fresh check and failover
/// decision are forced.
pub const FAILURE_THRESHOLD: u32 = 2;

/// Delay before the first node test so startup is not competing with it.
const NODE_TEST_START_DELAY: Duration = Duration::from_secs(20);

/// Periodic connectivity results for the nodes of the active failover group.
///
/// The Failover page reads this to show the checks next to each node. It keeps
/// the results in memory only: they describe the current chain, not persisted
/// history.
#[derive(Clone, Copy)]
pub struct FailoverProbeUi {
    pub results: Signal<HashMap<String, NodeConnectivity>>,
}

/// The Network page's app-wide result signals.
///
/// Failover tests the same checks as Network's Test All, so its results for
/// the node in use are published here; Network and the Dashboard then show
/// them without the user having to run a test manually.
#[derive(Clone, Copy)]
pub struct SharedNetworkResults {
    pub google: Signal<Option<Result<GoogleExitResult, String>>>,
    pub ippure: Signal<Option<Result<IppureResult, String>>>,
    pub dns: Signal<Option<Result<DnsLeakResult, String>>>,
    pub google_ping: Signal<Option<Result<u64, String>>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NodeConnectivity {
    Testing,
    Ready(Box<NodeProbe>),
    Failed(String),
}

/// Results of the Network-style checks the Failover page shows per node.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeProbe {
    /// `None` when the latency probe did not answer.
    pub latency_ms: Option<u64>,
    /// Google exit country, when the exit lookup succeeded.
    pub exit_country: Option<String>,
    /// Google round trip measured by the connectivity check.
    pub google_ping_ms: Option<u64>,
    /// IPPure's location for the node's exit.
    pub ippure_country: Option<String>,
    pub ippure_place: Option<String>,
    /// Share of IPPure traffic classified as human / bot.
    pub human_ratio: Option<f64>,
    pub bot_ratio: Option<f64>,
    /// DNS leak verdict; `None` when the check itself failed.
    pub dns_verdict: Option<DnsLeakVerdict>,
    // The full results are kept so they can be published to the Network page.
    pub google_exit: Option<GoogleExitResult>,
    pub ippure: Option<IppureResult>,
    pub dns: Option<DnsLeakResult>,
}

/// `app_settings` key storing how often the active group is re-tested, in
/// minutes.
pub const TEST_INTERVAL_SETTING: &str = "failover_test_interval_minutes";

pub const DEFAULT_TEST_INTERVAL_MINUTES: u64 = 5;
pub const MAX_TEST_INTERVAL_MINUTES: u64 = 24 * 60;

/// Reads the configured test interval, falling back to the default when the
/// stored value is missing or out of range.
pub fn test_interval_minutes(database: &Database) -> u64 {
    database
        .get_setting(TEST_INTERVAL_SETTING)
        .ok()
        .flatten()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|minutes| (1..=MAX_TEST_INTERVAL_MINUTES).contains(minutes))
        .unwrap_or(DEFAULT_TEST_INTERVAL_MINUTES)
}

/// Saves the interval, clamped to a usable range.
pub fn set_test_interval_minutes(database: &Database, minutes: u64) -> Result<(), String> {
    let minutes = minutes.clamp(1, MAX_TEST_INTERVAL_MINUTES);
    database
        .set_setting(TEST_INTERVAL_SETTING, &minutes.to_string())
        .map_err(|error| error.to_string())
}

/// One check the periodic node test can run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeCheck {
    Latency,
    GoogleExit,
    GoogleConnectivity,
    Ippure,
    Dns,
}

impl NodeCheck {
    pub const ALL: [Self; 5] = [
        Self::Latency,
        Self::GoogleExit,
        Self::GoogleConnectivity,
        Self::Ippure,
        Self::Dns,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Latency => "latency",
            Self::GoogleExit => "google_exit",
            Self::GoogleConnectivity => "google_connectivity",
            Self::Ippure => "ippure",
            Self::Dns => "dns",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Latency => "Latency",
            Self::GoogleExit => "Google exit",
            Self::GoogleConnectivity => "Google connectivity",
            Self::Ippure => "IPPure",
            Self::Dns => "DNS leak",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "latency" => Some(Self::Latency),
            "google_exit" => Some(Self::GoogleExit),
            "google_connectivity" => Some(Self::GoogleConnectivity),
            "ippure" => Some(Self::Ippure),
            "dns" => Some(Self::Dns),
            _ => None,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Latency => 0,
            Self::GoogleExit => 1,
            Self::GoogleConnectivity => 2,
            Self::Ippure => 3,
            Self::Dns => 4,
        }
    }
}

/// Multi-selection of the checks the periodic node test runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestSelection([bool; 5]);

impl Default for TestSelection {
    fn default() -> Self {
        Self::ALL
    }
}

impl TestSelection {
    pub const ALL: Self = Self([true; 5]);
    pub const NONE: Self = Self([false; 5]);

    pub fn contains(self, check: NodeCheck) -> bool {
        self.0[check.index()]
    }

    pub fn count(self) -> usize {
        self.0.iter().filter(|selected| **selected).count()
    }

    pub fn is_empty(self) -> bool {
        self.count() == 0
    }

    pub fn with(self, check: NodeCheck, enabled: bool) -> Self {
        let mut next = self;
        next.0[check.index()] = enabled;
        next
    }

    /// Stored form: `all`, an empty string for nothing, or a comma-separated
    /// list of check keys.
    pub fn to_setting(self) -> String {
        if self == Self::ALL {
            "all".to_string()
        } else {
            NodeCheck::ALL
                .iter()
                .filter(|check| self.contains(**check))
                .map(|check| check.key())
                .collect::<Vec<_>>()
                .join(",")
        }
    }

    pub fn from_setting(value: &str) -> Self {
        let value = value.trim();
        if value.eq_ignore_ascii_case("all") {
            return Self::ALL;
        }
        let mut selection = Self::NONE;
        for part in value.split(',') {
            if let Some(check) = NodeCheck::from_key(part) {
                selection = selection.with(check, true);
            }
        }
        selection
    }
}

/// `app_settings` key storing which checks the periodic node test runs.
pub const TEST_SELECTION_SETTING: &str = "failover_test_selection";

pub fn selected_test(database: &Database) -> TestSelection {
    match database.get_setting(TEST_SELECTION_SETTING).ok().flatten() {
        Some(value) => TestSelection::from_setting(&value),
        None => TestSelection::ALL,
    }
}

pub fn set_selected_test(database: &Database, selection: TestSelection) -> Result<(), String> {
    database
        .set_setting(TEST_SELECTION_SETTING, &selection.to_setting())
        .map_err(|error| error.to_string())
}

#[derive(Clone)]
struct NodeTestTarget {
    subscription: Subscription,
    group: FailoverGroup,
    keys: Vec<String>,
}

impl NodeTestTarget {
    /// Identity of the tested chain and checks; a change triggers a cycle.
    fn signature(&self, selection: TestSelection) -> (i64, i64, Vec<String>, TestSelection) {
        (
            self.subscription.id,
            self.group.id,
            self.keys.clone(),
            selection,
        )
    }
}

/// Background task started once by the app root.
///
/// It enforces the group/primary rules, re-tests the active group's nodes on
/// the configured schedule, and moves the running core when the measurements
/// say the primary is not healthy and a better backup exists.
pub async fn run_failover_probes(
    database: Arc<Database>,
    proxy_core: Arc<ProxyCoreService>,
    logs: AppLog,
    mut data_revision: Signal<u64>,
    mut ui: FailoverProbeUi,
    network: SharedNetworkResults,
) {
    tokio::time::sleep(NODE_TEST_START_DELAY).await;
    let mut signature: Option<(i64, i64, Vec<String>, TestSelection)> = None;
    let mut last_run: Option<Instant> = None;
    let mut failures = 0_u32;

    loop {
        let enabled = sync_failover_target(&database, logs, &mut data_revision);
        if !enabled {
            // Auto failover is off: the active group is not tested
            // automatically. Manual Tests on the group tabs still work, and
            // turning the switch back on starts a fresh cycle immediately.
            signature = None;
            last_run = None;
            failures = 0;
            tokio::time::sleep(NODE_TEST_CHECK_INTERVAL).await;
            continue;
        }
        let target = probe_target(&database, &proxy_core);
        match target {
            Some(target) => {
                let selection = selected_test(&database);
                let current = target.signature(selection);
                let interval = Duration::from_secs(test_interval_minutes(&database).max(1) * 60);
                let due = last_run.is_none_or(|last| last.elapsed() >= interval);
                if signature.as_ref() != Some(&current) || due {
                    signature = Some(current);
                    last_run = Some(Instant::now());
                    test_nodes(&proxy_core, &database, target.clone(), selection, ui).await;
                    publish_primary_results(&database, &target, selection, ui, network);
                    // Failover needs every measurement; a partial selection is
                    // diagnostic only and never moves the connection.
                    if selection == TestSelection::ALL {
                        evaluate_failover(&database, &proxy_core, logs, data_revision, ui).await;
                    }
                }
                failures = connectivity_check(
                    &database,
                    &proxy_core,
                    logs,
                    &mut data_revision,
                    ui,
                    network,
                    failures,
                )
                .await;
            }
            None => {
                signature = None;
                last_run = None;
                failures = 0;
                if !ui.results.read().is_empty() {
                    ui.results.set(HashMap::new());
                }
            }
        }
        tokio::time::sleep(NODE_TEST_CHECK_INTERVAL).await;
    }
}

/// Applies the group/primary rules and reports whether failover is enabled.
///
/// - The selected node must belong to a failover group, otherwise the switch
///   is turned off (rule 1).
/// - The group that contains the selected node becomes the active group, and
///   the selected node becomes its primary (position 0).
fn sync_failover_target(
    database: &Database,
    logs: AppLog,
    data_revision: &mut Signal<u64>,
) -> bool {
    let Some(subscription) = database.selected_subscription().ok().flatten() else {
        return false;
    };
    if !database.failover_enabled(subscription.id).unwrap_or(false) {
        return false;
    }
    let groups = database
        .failover_groups(subscription.id)
        .unwrap_or_default();
    let selected = subscription.selected_node_key.clone().unwrap_or_default();
    // Prefer the group the user activated when several groups contain the
    // in-use node; otherwise fall back to the first one that has it.
    let Some(group) = groups
        .iter()
        .find(|group| group.active && group.nodes.iter().any(|key| key == &selected))
        .or_else(|| {
            groups
                .iter()
                .find(|group| group.nodes.iter().any(|key| key == &selected))
        })
    else {
        if database
            .set_failover_enabled(subscription.id, false)
            .is_ok()
        {
            logs.record(
                LogLevel::Info,
                "Failover",
                "Auto failover was turned off because the selected node is not part of any failover group.",
            );
            data_revision.with_mut(|revision| *revision += 1);
        }
        return false;
    };

    let mut changed = false;
    if !group.active {
        changed |= database
            .set_active_failover_group(subscription.id, group.id)
            .is_ok();
    }
    if group.nodes.first().map(String::as_str) != Some(selected.as_str()) {
        let mut chain = group.nodes.clone();
        chain.retain(|key| key != &selected);
        chain.insert(0, selected);
        changed |= database.set_failover_group_nodes(group.id, &chain).is_ok();
    }
    if changed {
        data_revision.with_mut(|revision| *revision += 1);
    }
    true
}

/// A fast check of the primary through the running core.
///
/// A dead node must not wait for the next measurement cycle, so two failed
/// probes force a fresh full check and a failover decision.
async fn connectivity_check(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    logs: AppLog,
    data_revision: &mut Signal<u64>,
    ui: FailoverProbeUi,
    network: SharedNetworkResults,
    failures: u32,
) -> u32 {
    let Some(subscription) = database.selected_subscription().ok().flatten() else {
        return 0;
    };
    let status = proxy_core.status();
    if !status.running || status.subscription_id != Some(subscription.id) {
        return 0;
    }
    let Some(port) = status.socks_port else {
        return 0;
    };
    match proxy_test::probe_switched_node(port).await {
        Ok(()) => 0,
        Err(error) => {
            let next = failures + 1;
            if next < FAILURE_THRESHOLD {
                logs.record(
                    LogLevel::Info,
                    "Failover",
                    format!(
                        "The primary node did not answer ({next}/{FAILURE_THRESHOLD}): {error}"
                    ),
                );
                return next;
            }
            if let Some(target) = probe_target(database, proxy_core) {
                test_nodes(proxy_core, database, target.clone(), TestSelection::ALL, ui).await;
                publish_primary_results(database, &target, TestSelection::ALL, ui, network);
                evaluate_failover(database, proxy_core, logs, *data_revision, ui).await;
            }
            0
        }
    }
}

/// Replaces an unhealthy primary when a strictly good backup exists.
///
/// Rule 4: a primary whose checks are all normal is never replaced.
/// Rule 5: only backups whose checks are all normal (which includes latency
/// and Google exit) are eligible, and the best one is used.
async fn evaluate_failover(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    logs: AppLog,
    mut data_revision: Signal<u64>,
    ui: FailoverProbeUi,
) {
    let Some(subscription) = database.selected_subscription().ok().flatten() else {
        return;
    };
    if !database.failover_enabled(subscription.id).unwrap_or(false) {
        return;
    }
    let status = proxy_core.status();
    if !status.running || status.subscription_id != Some(subscription.id) {
        return;
    }
    let engine = status.engine.clone().unwrap_or_else(|| "xray".to_string());
    let Some(group) = database
        .active_failover_group(subscription.id)
        .ok()
        .flatten()
    else {
        return;
    };
    let primary_key = match subscription.selected_node_key.clone() {
        Some(key) => key,
        None => return,
    };

    let results = (ui.results)();
    let Some(NodeConnectivity::Ready(primary)) = results.get(&primary_key) else {
        return;
    };
    if metrics_normal(primary) {
        return;
    }

    let mut best: Option<(String, NodeProbe)> = None;
    for key in group.nodes.iter().filter(|key| key != &&primary_key) {
        if let Some(NodeConnectivity::Ready(probe)) = results.get(key) {
            if !metrics_normal(probe) {
                continue;
            }
            if best
                .as_ref()
                .is_none_or(|(_, current)| is_better(probe, current))
            {
                best = Some((key.clone(), (**probe).clone()));
            }
        }
    }
    let Some((next_key, _)) = best else {
        return;
    };

    let names = node_names(&engine, &subscription);
    let label = |key: &str| {
        names
            .get(key)
            .cloned()
            .unwrap_or_else(|| "another node".to_string())
    };
    let switch_database = Arc::clone(database);
    let switch_core = Arc::clone(proxy_core);
    let subscription_id = subscription.id;
    let switch_key = next_key.clone();
    let result = tokio::task::spawn_blocking(move || {
        switch_core.switch_to_node(&switch_database, subscription_id, &switch_key)
    })
    .await;

    match result {
        Ok(Ok((_status, restarted))) => {
            data_revision.with_mut(|revision| *revision += 1);
            logs.record(
                LogLevel::Success,
                "Failover",
                format!(
                    "Switched from {} to {}{} because the primary checks failed.",
                    label(&primary_key),
                    label(&next_key),
                    if restarted { " (core restarted)" } else { "" }
                ),
            );
        }
        Ok(Err(message)) => logs.record(
            LogLevel::Error,
            "Failover",
            format!(
                "Could not switch from {} to {}: {message}",
                label(&primary_key),
                label(&next_key)
            ),
        ),
        Err(error) => logs.record(
            LogLevel::Error,
            "Failover",
            format!(
                "Could not switch from {} to {}: {error}",
                label(&primary_key),
                label(&next_key)
            ),
        ),
    }
}

/// Mirrors the primary's results into the Network page's shared signals.
///
/// Only the node currently in use is published: the Network page and the
/// Dashboard describe that connection, while backups stay in the Failover
/// page's per-node map.
fn publish_primary_results(
    database: &Database,
    target: &NodeTestTarget,
    selection: TestSelection,
    ui: FailoverProbeUi,
    network: SharedNetworkResults,
) {
    let Some(current) = database.selected_subscription().ok().flatten() else {
        return;
    };
    if current.id != target.subscription.id {
        return;
    }
    let Some(primary_key) = current.selected_node_key.as_deref() else {
        return;
    };
    if !target.group.nodes.iter().any(|key| key == primary_key) {
        return;
    }
    let results = (ui.results)();
    let Some(NodeConnectivity::Ready(probe)) = results.get(primary_key) else {
        return;
    };

    if selection.contains(NodeCheck::Latency) || selection.contains(NodeCheck::GoogleExit) {
        if let Some(exit) = &probe.google_exit {
            let mut google = network.google;
            google.set(Some(Ok(exit.clone())));
        }
    }
    if selection.contains(NodeCheck::Ippure) {
        if let Some(ippure) = &probe.ippure {
            let mut signal = network.ippure;
            signal.set(Some(Ok(ippure.clone())));
        }
    }
    if selection.contains(NodeCheck::Dns) {
        if let Some(dns) = &probe.dns {
            let mut signal = network.dns;
            signal.set(Some(Ok(dns.clone())));
        }
    }
    if selection.contains(NodeCheck::GoogleConnectivity) {
        if let Some(milliseconds) = probe.google_ping_ms {
            let mut signal = network.google_ping;
            signal.set(Some(Ok(milliseconds)));
        }
    }
}

/// Every check the replacement rules rely on must have a value.
fn metrics_normal(probe: &NodeProbe) -> bool {
    probe.latency_ms.is_some()
        && probe.exit_country.is_some()
        && probe.google_ping_ms.is_some()
        && probe.ippure_country.is_some()
        && probe.human_ratio.is_some()
        && probe.bot_ratio.is_some()
        && probe.dns_verdict == Some(DnsLeakVerdict::Protected)
}

/// Whether `candidate` is a better replacement than `current`.
///
/// Lower latency wins, then lower Google ping, then a higher human ratio.
fn is_better(candidate: &NodeProbe, current: &NodeProbe) -> bool {
    match (candidate.latency_ms, current.latency_ms) {
        (Some(candidate_latency), Some(current_latency)) => {
            if candidate_latency != current_latency {
                return candidate_latency < current_latency;
            }
        }
        _ => return false,
    }
    match (candidate.google_ping_ms, current.google_ping_ms) {
        (Some(candidate_ping), Some(current_ping)) => {
            if candidate_ping != current_ping {
                return candidate_ping < current_ping;
            }
        }
        _ => return false,
    }
    match (candidate.human_ratio, current.human_ratio) {
        (Some(candidate_ratio), Some(current_ratio)) => candidate_ratio > current_ratio,
        _ => false,
    }
}

fn node_names(engine: &str, subscription: &Subscription) -> HashMap<String, String> {
    filter_nodes_for_engine(
        Some(engine),
        parse_subscription_nodes(&subscription.raw_config),
    )
    .into_iter()
    .map(|node| (subscription_node_key(&node), node.name))
    .collect()
}

/// Tests a group's nodes immediately, for the group's Test button.
pub async fn test_group_now(
    database: Arc<Database>,
    proxy_core: Arc<ProxyCoreService>,
    subscription: Subscription,
    group: FailoverGroup,
    ui: FailoverProbeUi,
) {
    let selection = selected_test(&database);
    if selection.is_empty() {
        return;
    }
    if let Some(target) = target_for_group(&database, &proxy_core, subscription, group) {
        test_nodes(&proxy_core, &database, target, selection, ui).await;
    }
}

/// Filters a group's chain down to the nodes the active engine can dial.
fn target_for_group(
    database: &Database,
    proxy_core: &ProxyCoreService,
    subscription: Subscription,
    group: FailoverGroup,
) -> Option<NodeTestTarget> {
    let engine = proxy_core.active_engine(database);
    let nodes = filter_nodes_for_engine(
        Some(&engine),
        parse_subscription_nodes(&subscription.raw_config),
    );
    let keys = group
        .nodes
        .iter()
        .filter(|key| {
            nodes
                .iter()
                .any(|node| &subscription_node_key(node) == *key)
        })
        .cloned()
        .collect::<Vec<_>>();
    if keys.is_empty() {
        return None;
    }
    Some(NodeTestTarget {
        subscription,
        group,
        keys,
    })
}

/// Reads the selected subscription's active group and the nodes it can probe.
fn probe_target(database: &Database, proxy_core: &ProxyCoreService) -> Option<NodeTestTarget> {
    let subscription = database.selected_subscription().ok().flatten()?;
    let group = database
        .active_failover_group(subscription.id)
        .ok()
        .flatten()?;
    target_for_group(database, proxy_core, subscription, group)
}

/// Runs the selected checks through one temporary core's SOCKS inbound.
///
/// All selected checks run concurrently: they only share the SOCKS port, so
/// their requests can be in flight at the same time instead of adding their
/// durations together.
fn probe_node(runtime: &tokio::runtime::Runtime, port: u16, selection: TestSelection) -> NodeProbe {
    let run_latency = selection.contains(NodeCheck::Latency);
    // The latency probe also reports the Google exit, so a separate exit probe
    // is only needed when latency is not selected.
    let run_google_exit = selection.contains(NodeCheck::GoogleExit) && !run_latency;
    let run_ping = selection.contains(NodeCheck::GoogleConnectivity);
    let run_ippure = selection.contains(NodeCheck::Ippure);
    let run_dns = selection.contains(NodeCheck::Dns);

    let (latency, exit, ping, ippure, dns) = runtime.block_on(async move {
        let latency = async {
            if !run_latency {
                return None;
            }
            proxy_test::probe_latency(port).await.ok()
        };
        let exit = async {
            if !run_google_exit {
                return None;
            }
            network_test::test_google_exit(port).await.ok()
        };
        let ping = async {
            if !run_ping {
                return None;
            }
            service_access::test_google_ping(port).await.ok()
        };
        let ippure = async {
            if !run_ippure {
                return None;
            }
            network_test::test_ippure(port).await.ok()
        };
        let dns = async {
            if !run_dns {
                return None;
            }
            network_test::test_dns_leak(port, DnsLeakProvider::default())
                .await
                .ok()
        };
        tokio::join!(latency, exit, ping, ippure, dns)
    });

    let mut probe = NodeProbe::default();
    if let Some(result) = latency {
        probe.latency_ms = Some(result.milliseconds);
        if let Ok(exit) = result.google_exit {
            probe.exit_country = exit.country_code.clone();
            probe.google_exit = Some(exit);
        }
    }
    if let Some(exit) = exit {
        probe.exit_country = exit.country_code.clone();
        probe.google_exit = Some(exit);
    }
    probe.google_ping_ms = ping;
    if let Some(result) = ippure {
        probe.ippure_country = result.country_code.clone();
        probe.ippure_place = result.place.clone();
        probe.human_ratio = result.human_ratio;
        probe.bot_ratio = result.bot_ratio;
        probe.ippure = Some(result);
    }
    if let Some(data) = dns {
        probe.dns_verdict = Some(data.verdict(probe.exit_country.as_deref()));
        probe.dns = Some(data);
    }
    probe
}

/// Probes every node sequentially and updates the shared result map.
async fn test_nodes(
    proxy_core: &Arc<ProxyCoreService>,
    database: &Arc<Database>,
    target: NodeTestTarget,
    selection: TestSelection,
    mut ui: FailoverProbeUi,
) {
    if selection.is_empty() {
        // Nothing selected: no checks to run, and no temporary cores either.
        ui.results.set(HashMap::new());
        return;
    }
    let NodeTestTarget {
        subscription, keys, ..
    } = target;
    ui.results.set(
        keys.iter()
            .map(|key| (key.clone(), NodeConnectivity::Testing))
            .collect(),
    );

    let service = Arc::clone(proxy_core);
    let database = Arc::clone(database);
    // Signals use unsynchronised storage, so the blocking worker sends results
    // back to this async side instead of touching them across threads.
    let (sender, mut receiver) =
        tokio::sync::mpsc::unbounded_channel::<(String, NodeConnectivity)>();
    let worker = tokio::task::spawn_blocking(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        for key in keys {
            let connectivity = match service.start_temporary_core(&database, &subscription, &key) {
                Ok(core) => {
                    let probe = core
                        .socks_port()
                        .map(|port| probe_node(&runtime, port, selection));
                    // Keep the temporary core alive until the checks finish.
                    drop(core);
                    match probe {
                        Some(probe) => NodeConnectivity::Ready(Box::new(probe)),
                        None => NodeConnectivity::Failed(
                            "The test core did not expose a SOCKS inbound.".to_string(),
                        ),
                    }
                }
                Err(error) => NodeConnectivity::Failed(error),
            };
            if sender.send((key, connectivity)).is_err() {
                break;
            }
        }
    });
    while let Some((key, connectivity)) = receiver.recv().await {
        ui.results.with_mut(|map| {
            map.insert(key, connectivity);
        });
    }
    let _ = worker.await;
}

#[cfg(test)]
mod tests {
    use super::{is_better, metrics_normal, NodeProbe, TestSelection};
    use crate::services::network_test::DnsLeakVerdict;

    fn healthy(latency: u64, ping: u64, human: f64) -> NodeProbe {
        NodeProbe {
            latency_ms: Some(latency),
            exit_country: Some("US".to_string()),
            google_ping_ms: Some(ping),
            ippure_country: Some("US".to_string()),
            ippure_place: Some("Los Angeles".to_string()),
            human_ratio: Some(human),
            bot_ratio: Some(100.0 - human),
            dns_verdict: Some(DnsLeakVerdict::Protected),
            google_exit: None,
            ippure: None,
            dns: None,
        }
    }

    #[test]
    fn only_nodes_with_every_check_normal_are_usable_for_failover() {
        let full = healthy(100, 50, 90.0);
        assert!(metrics_normal(&full));

        let mut missing_exit = full.clone();
        missing_exit.exit_country = None;
        assert!(!metrics_normal(&missing_exit));

        let mut leaking = full.clone();
        leaking.dns_verdict = Some(DnsLeakVerdict::Leaking);
        assert!(!metrics_normal(&leaking));

        let mut no_ippure = full.clone();
        no_ippure.ippure_country = None;
        assert!(!metrics_normal(&no_ippure));
    }

    #[test]
    fn the_best_backup_is_chosen_by_latency_then_ping_then_human_ratio() {
        let low_latency = healthy(80, 300, 50.0);
        let lower_ping = healthy(90, 40, 50.0);
        let more_human = healthy(80, 300, 95.0);

        assert!(is_better(&low_latency, &lower_ping));
        assert!(!is_better(&lower_ping, &low_latency));
        assert!(is_better(&more_human, &low_latency));
    }

    #[test]
    fn test_selection_round_trips_through_its_stored_form() {
        let all = TestSelection::ALL;
        assert_eq!(TestSelection::from_setting(&all.to_setting()), all);

        let none = TestSelection::NONE;
        assert_eq!(TestSelection::from_setting(&none.to_setting()), none);

        let partial = all.with(super::NodeCheck::Dns, false);
        assert_eq!(TestSelection::from_setting(&partial.to_setting()), partial);
        assert_eq!(TestSelection::from_setting(""), TestSelection::NONE);
    }
}
