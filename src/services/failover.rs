//! Automatic failover between the nodes of a subscription.
//!
//! A subscription can have several named failover groups. The node selected on
//! the Proxies page is always the primary; the other nodes in the group are
//! backups. Every node in the active group is periodically checked with the
//! same suite as the Network page's Test button (latency, Google exit, Google
//! ping, IPPure location/human ratio, DNS leak and Service Access) and the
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
//!
//! Each node's measurements are published into the app-wide per-node result
//! store (`SharedTestResults`), the same one the Dashboard and Network page
//! write, so the Failover page shows results from any of them and a result
//! stays until that node's next test replaces it.

use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use dioxus::prelude::{Signal, WritableExt};

use super::{
    app_log::{AppLog, LogLevel},
    database::{Database, FailoverGroup, Subscription},
    network_test::{self, DnsLeakProvider, DnsLeakResult, DnsLeakVerdict, IppureResult},
    proxy_core::ProxyCoreService,
    proxy_test::{self, GoogleExitResult},
    service_access::{self, ServiceCheck, ServiceId},
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
    },
    test_results::{NetworkCheck, SharedTestResults},
};

/// Base tick for the loop (new active group, edited chain, elapsed test
/// interval). The primary itself is probed on the configurable
/// [`PRIMARY_CHECK_INTERVAL_SETTING`] cadence, which also caps this tick.
const NODE_TEST_CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Consecutive failed connectivity probes before a fresh check and failover
/// decision are forced.
pub const FAILURE_THRESHOLD: u32 = 2;

/// After a failed primary probe, confirm once more after this short delay
/// instead of waiting a whole monitoring interval. A dead node is then
/// replaced within seconds of the first failure, while the second probe still
/// filters out a single transient error.
const PRIMARY_CONFIRM_DELAY: Duration = Duration::from_secs(2);

/// Delay before the first node test so startup is not competing with it.
const NODE_TEST_START_DELAY: Duration = Duration::from_secs(20);

/// Results of the Network-style checks the Failover page shows per node.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeProbe {
    /// `None` when the latency probe did not answer.
    pub latency_ms: Option<u64>,
    /// Packet loss reported by the latency probe.
    pub packet_loss_percent: Option<u8>,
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
    /// Service Access results, keyed by service; `None` when the check was not
    /// selected.
    pub services: Option<HashMap<ServiceId, Result<ServiceCheck, String>>>,
    // The full results are kept so they can be published to the shared store.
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

/// `app_settings` key storing how often the active group's primary is probed
/// for availability, in seconds.
pub const PRIMARY_CHECK_INTERVAL_SETTING: &str = "failover_primary_check_interval_seconds";

pub const DEFAULT_PRIMARY_CHECK_INTERVAL_SECONDS: u64 = 5;
pub const MIN_PRIMARY_CHECK_INTERVAL_SECONDS: u64 = 5;
pub const MAX_PRIMARY_CHECK_INTERVAL_SECONDS: u64 = 600;

/// Reads the primary availability-check interval, falling back to the default
/// when the stored value is missing or out of range.
pub fn primary_check_interval_seconds(database: &Database) -> u64 {
    database
        .get_setting(PRIMARY_CHECK_INTERVAL_SETTING)
        .ok()
        .flatten()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|seconds| {
            (MIN_PRIMARY_CHECK_INTERVAL_SECONDS..=MAX_PRIMARY_CHECK_INTERVAL_SECONDS)
                .contains(seconds)
        })
        .unwrap_or(DEFAULT_PRIMARY_CHECK_INTERVAL_SECONDS)
}

/// Saves the primary availability-check interval, clamped to a usable range.
pub fn set_primary_check_interval_seconds(database: &Database, seconds: u64) -> Result<(), String> {
    let seconds = seconds.clamp(
        MIN_PRIMARY_CHECK_INTERVAL_SECONDS,
        MAX_PRIMARY_CHECK_INTERVAL_SECONDS,
    );
    database
        .set_setting(PRIMARY_CHECK_INTERVAL_SETTING, &seconds.to_string())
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
    Services,
}

impl NodeCheck {
    pub const ALL: [Self; 6] = [
        Self::Latency,
        Self::GoogleExit,
        Self::GoogleConnectivity,
        Self::Ippure,
        Self::Dns,
        Self::Services,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Latency => "latency",
            Self::GoogleExit => "google_exit",
            Self::GoogleConnectivity => "google_connectivity",
            Self::Ippure => "ippure",
            Self::Dns => "dns",
            Self::Services => "services",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Latency => "Latency",
            Self::GoogleExit => "Google exit",
            Self::GoogleConnectivity => "Google connectivity",
            Self::Ippure => "IPPure",
            Self::Dns => "DNS leak",
            Self::Services => "Service Access",
        }
    }

    pub fn from_key(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "latency" => Some(Self::Latency),
            "google_exit" => Some(Self::GoogleExit),
            "google_connectivity" => Some(Self::GoogleConnectivity),
            "ippure" => Some(Self::Ippure),
            "dns" => Some(Self::Dns),
            "services" | "service_access" => Some(Self::Services),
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
            Self::Services => 5,
        }
    }
}

/// Multi-selection of the checks the periodic node test runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TestSelection([bool; 6]);

impl Default for TestSelection {
    fn default() -> Self {
        Self::ALL
    }
}

impl TestSelection {
    pub const ALL: Self = Self([true; 6]);
    pub const NONE: Self = Self([false; 6]);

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
    shared: SharedTestResults,
    dns_provider: Signal<DnsLeakProvider>,
    services: Signal<Vec<ServiceId>>,
) {
    tokio::time::sleep(NODE_TEST_START_DELAY).await;
    let mut signature: Option<(i64, i64, Vec<String>, TestSelection)> = None;
    let mut last_run: Option<Instant> = None;
    let mut last_primary_check: Option<Instant> = None;
    let mut failures = 0_u32;

    loop {
        let enabled = sync_failover_target(&database, logs, &mut data_revision);
        if !enabled {
            // Auto failover is off: the active group is not tested
            // automatically. Manual Tests on the group tabs still work, and
            // turning the switch back on starts a fresh cycle immediately.
            signature = None;
            last_run = None;
            last_primary_check = None;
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
                    let results = test_nodes(
                        &proxy_core,
                        &database,
                        target,
                        selection,
                        shared,
                        (dns_provider)(),
                        (services)(),
                    )
                    .await;
                    // Failover needs every measurement; a partial selection is
                    // diagnostic only and never moves the connection.
                    if selection == TestSelection::ALL {
                        evaluate_failover(
                            &database,
                            &proxy_core,
                            logs,
                            data_revision,
                            &results,
                            false,
                        )
                        .await;
                    }
                }
                // The primary's availability is monitored on its own interval;
                // when it stops answering, the checker runs a fresh full test
                // and moves to the best node of the same active group. A
                // failure is confirmed after a short delay instead of waiting
                // for the next interval, so a sudden outage is handled fast.
                let primary_interval =
                    Duration::from_secs(primary_check_interval_seconds(&database));
                if failures > 0
                    || last_primary_check.is_none_or(|last| last.elapsed() >= primary_interval)
                {
                    last_primary_check = Some(Instant::now());
                    failures = connectivity_check(
                        &database,
                        &proxy_core,
                        logs,
                        &mut data_revision,
                        shared,
                        dns_provider,
                        services,
                        failures,
                    )
                    .await;
                }
            }
            None => {
                signature = None;
                last_run = None;
                last_primary_check = None;
                failures = 0;
            }
        }
        // A failed probe is retried after the short confirmation delay; the
        // normal cadence is the configured interval (capped at the base tick
        // so a new group or an edited chain is still noticed soon).
        let tick = if failures > 0 {
            PRIMARY_CONFIRM_DELAY
        } else {
            Duration::from_secs(primary_check_interval_seconds(&database))
                .min(NODE_TEST_CHECK_INTERVAL)
        };
        tokio::time::sleep(tick).await;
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
#[allow(clippy::too_many_arguments)]
async fn connectivity_check(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    logs: AppLog,
    data_revision: &mut Signal<u64>,
    shared: SharedTestResults,
    dns_provider: Signal<DnsLeakProvider>,
    services: Signal<Vec<ServiceId>>,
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
                let results = test_nodes(
                    proxy_core,
                    database,
                    target,
                    TestSelection::ALL,
                    shared,
                    (dns_provider)(),
                    (services)(),
                )
                .await;
                // The running connection is confirmed dead, so move off the
                // primary even if the fresh measurements look healthy.
                evaluate_failover(database, proxy_core, logs, *data_revision, &results, true).await;
            }
            0
        }
    }
}

/// Replaces an unhealthy primary with the best node of the same active group.
///
/// Rule 4: a primary whose checks are all normal is never replaced.
/// Rule 5: only backups whose checks are all normal (which includes latency
/// and Google exit) are eligible, and the best one is used.
///
/// `primary_unreachable` is set when the fast probe through the running core
/// confirmed the connection is dead. It overrides Rule 4 and, when no backup
/// passes every check, falls back to the best backup that at least answered
/// the latency probe, so the connection still moves off the dead node.
async fn evaluate_failover(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    logs: AppLog,
    mut data_revision: Signal<u64>,
    results: &HashMap<String, NodeProbe>,
    primary_unreachable: bool,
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

    if !primary_unreachable {
        let Some(primary) = results.get(&primary_key) else {
            return;
        };
        if metrics_normal(primary) {
            return;
        }
    }

    let mut best: Option<(String, NodeProbe)> = None;
    let mut fallback: Option<(String, NodeProbe)> = None;
    for key in group.nodes.iter().filter(|key| key != &&primary_key) {
        let Some(probe) = results.get(key) else {
            continue;
        };
        if metrics_normal(probe) {
            if best
                .as_ref()
                .is_none_or(|(_, current)| is_better(probe, current))
            {
                best = Some((key.clone(), probe.clone()));
            }
        } else if primary_unreachable && probe.latency_ms.is_some() {
            // The primary is confirmed dead; a node that at least answered its
            // latency probe is better than staying on a dead connection.
            if fallback
                .as_ref()
                .is_none_or(|(_, current)| is_better_available(probe, current))
            {
                fallback = Some((key.clone(), probe.clone()));
            }
        }
    }
    let Some((next_key, _)) = best.or(fallback) else {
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
    // Persist first: a restart fallback rebuilds the core from the stored
    // selection, so without this it would come back on the dead primary.
    if let Err(error) =
        database.select_subscription_node_for_engine(subscription_id, &engine, &switch_key)
    {
        logs.record(
            LogLevel::Error,
            "Failover",
            format!("Could not save the new node selection: {error}"),
        );
        return;
    }
    let result = tokio::task::spawn_blocking(move || {
        switch_core.switch_to_node(&switch_database, subscription_id, &switch_key)
    })
    .await;

    if !matches!(&result, Ok(Ok(_))) {
        // The live switch failed; leave the stored selection on the node the
        // core is still serving instead of highlighting the backup.
        let _ =
            database.select_subscription_node_for_engine(subscription_id, &engine, &primary_key);
    }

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

/// Publishes one node's probe into the shared per-node result store.
///
/// The Failover page, Dashboard and Network page all read the same signals, so
/// a result measured by the background cycle shows up everywhere and is only
/// replaced by that node's next test.
fn publish_node_results(
    key: &str,
    probe: &NodeProbe,
    selection: TestSelection,
    shared: SharedTestResults,
) {
    let latency_selected = selection.contains(NodeCheck::Latency);
    let exit_selected = selection.contains(NodeCheck::GoogleExit);
    if latency_selected {
        let mut latencies = shared.latencies;
        let mut packet_losses = shared.packet_losses;
        match probe.latency_ms {
            Some(milliseconds) => {
                latencies
                    .write()
                    .insert(key.to_string(), format!("{milliseconds} ms"));
                match probe.packet_loss_percent {
                    Some(loss) => {
                        packet_losses
                            .write()
                            .insert(key.to_string(), format!("{loss} %"));
                    }
                    None => {
                        packet_losses.write().remove(key);
                    }
                }
            }
            None => {
                latencies
                    .write()
                    .insert(key.to_string(), "Failed".to_string());
                packet_losses.write().remove(key);
            }
        }
    }
    if let Some(exit) = &probe.google_exit {
        let mut exits = shared.exits;
        exits.write().insert(key.to_string(), exit.clone());
    }
    if selection.contains(NodeCheck::Ippure) {
        // The Proxies card reads the same human/bot signals as the Network
        // page; a background check should refresh it too.
        let mut human_ratios = shared.human_ratios;
        let mut bot_ratios = shared.bot_ratios;
        match probe.ippure.as_ref().and_then(|ippure| ippure.human_ratio) {
            Some(ratio) => {
                human_ratios
                    .write()
                    .insert(key.to_string(), format!("{ratio:.1}%"));
            }
            None => {
                human_ratios.write().remove(key);
            }
        }
        match probe.ippure.as_ref().and_then(|ippure| ippure.bot_ratio) {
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

    shared.update(key, |results| {
        if latency_selected || exit_selected {
            results.google_exit = Some(match &probe.google_exit {
                Some(exit) => Ok(exit.clone()),
                None => Err("Google exit check failed.".to_string()),
            });
        }
        if selection.contains(NodeCheck::GoogleConnectivity) {
            results.google_ping = Some(match probe.google_ping_ms {
                Some(milliseconds) => Ok(milliseconds),
                None => Err("Google connectivity check failed.".to_string()),
            });
        }
        if selection.contains(NodeCheck::Ippure) {
            results.ippure = Some(match &probe.ippure {
                Some(ippure) => Ok(ippure.clone()),
                None => Err("IPPure check failed.".to_string()),
            });
        }
        if selection.contains(NodeCheck::Dns) {
            results.dns = Some(match &probe.dns {
                Some(dns) => Ok(dns.clone()),
                None => Err("DNS leak check failed.".to_string()),
            });
        }
        if selection.contains(NodeCheck::Services) {
            results.services = match &probe.services {
                Some(services) => Some(services.clone()),
                None => Some(HashMap::new()),
            };
        }
    });
}

/// Replaces a node's results with the failure that prevented the probe.
fn publish_node_failure(
    key: &str,
    error: &str,
    selection: TestSelection,
    services: &[ServiceId],
    shared: SharedTestResults,
) {
    if selection.contains(NodeCheck::Latency) {
        let mut latencies = shared.latencies;
        let mut packet_losses = shared.packet_losses;
        latencies
            .write()
            .insert(key.to_string(), "Failed".to_string());
        packet_losses.write().remove(key);
    }
    if selection.contains(NodeCheck::Ippure) {
        let mut human_ratios = shared.human_ratios;
        let mut bot_ratios = shared.bot_ratios;
        human_ratios.write().remove(key);
        bot_ratios.write().remove(key);
    }
    shared.update(key, |results| {
        if selection.contains(NodeCheck::Latency) || selection.contains(NodeCheck::GoogleExit) {
            results.google_exit = Some(Err(error.to_string()));
        }
        if selection.contains(NodeCheck::GoogleConnectivity) {
            results.google_ping = Some(Err(error.to_string()));
        }
        if selection.contains(NodeCheck::Ippure) {
            results.ippure = Some(Err(error.to_string()));
        }
        if selection.contains(NodeCheck::Dns) {
            results.dns = Some(Err(error.to_string()));
        }
        if selection.contains(NodeCheck::Services) {
            // Mirror the Network page: a failed probe is recorded under every
            // watched service so the rows show the failure instead of a blank.
            results.services = Some(
                services
                    .iter()
                    .map(|service| (*service, Err(error.to_string())))
                    .collect(),
            );
        }
    });
}

fn network_check(check: NodeCheck) -> NetworkCheck {
    match check {
        NodeCheck::Latency => NetworkCheck::Latency,
        NodeCheck::GoogleExit => NetworkCheck::GoogleExit,
        NodeCheck::GoogleConnectivity => NetworkCheck::GooglePing,
        NodeCheck::Ippure => NetworkCheck::Ippure,
        NodeCheck::Dns => NetworkCheck::Dns,
        NodeCheck::Services => NetworkCheck::Services,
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

/// Best-effort comparison used only when the primary is confirmed unreachable.
///
/// Unlike [`is_better`], missing values are tolerated: a lower latency wins,
/// then a lower Google ping, then a higher human ratio, and a node that has a
/// value beats one that does not at the same step.
fn is_better_available(candidate: &NodeProbe, current: &NodeProbe) -> bool {
    match (candidate.latency_ms, current.latency_ms) {
        (Some(candidate_latency), Some(current_latency))
            if candidate_latency != current_latency =>
        {
            return candidate_latency < current_latency;
        }
        (Some(_), None) => return true,
        (None, _) => return false,
        _ => {}
    }
    match (candidate.google_ping_ms, current.google_ping_ms) {
        (Some(candidate_ping), Some(current_ping)) if candidate_ping != current_ping => {
            return candidate_ping < current_ping;
        }
        (Some(_), None) => return true,
        (None, _) => return false,
        _ => {}
    }
    match (candidate.human_ratio, current.human_ratio) {
        (Some(candidate_ratio), Some(current_ratio)) => candidate_ratio > current_ratio,
        (Some(_), None) => true,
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
fn probe_node(
    runtime: &tokio::runtime::Runtime,
    port: u16,
    selection: TestSelection,
    dns_provider: DnsLeakProvider,
    services: Vec<ServiceId>,
) -> NodeProbe {
    let run_latency = selection.contains(NodeCheck::Latency);
    // The latency probe also reports the Google exit, so a separate exit probe
    // is only needed when latency is not selected.
    let run_google_exit = selection.contains(NodeCheck::GoogleExit) && !run_latency;
    let run_ping = selection.contains(NodeCheck::GoogleConnectivity);
    let run_ippure = selection.contains(NodeCheck::Ippure);
    let run_dns = selection.contains(NodeCheck::Dns);
    let run_services = selection.contains(NodeCheck::Services);

    let (latency, exit, ping, ippure, dns, service_checks) = runtime.block_on(async move {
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
            network_test::test_dns_leak(port, dns_provider).await.ok()
        };
        // Same as the Network page's Service Access button: every watched
        // service is probed concurrently through the node.
        let services = async move {
            if !run_services {
                return None;
            }
            let handles = services
                .into_iter()
                .map(|service| {
                    tokio::spawn(async move {
                        (service, service_access::test_service(port, service).await)
                    })
                })
                .collect::<Vec<_>>();
            let mut checks = HashMap::new();
            for handle in handles {
                if let Ok((service, outcome)) = handle.await {
                    checks.insert(service, outcome);
                }
            }
            Some(checks)
        };
        tokio::join!(latency, exit, ping, ippure, dns, services)
    });

    let mut probe = NodeProbe::default();
    if let Some(result) = latency {
        probe.latency_ms = Some(result.milliseconds);
        probe.packet_loss_percent = Some(result.packet_loss_percent);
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
    probe.services = service_checks;
    probe
}

/// Probes every node sequentially and publishes each result as it completes.
///
/// Returns the structured probes so the caller can decide whether to fail
/// over. Every result is also written to the shared per-node store, which the
/// Failover, Dashboard and Network pages read; a node whose temporary core
/// cannot start replaces its stored results with that failure.
async fn test_nodes(
    proxy_core: &Arc<ProxyCoreService>,
    database: &Arc<Database>,
    target: NodeTestTarget,
    selection: TestSelection,
    shared: SharedTestResults,
    dns_provider: DnsLeakProvider,
    services: Vec<ServiceId>,
) -> HashMap<String, NodeProbe> {
    let mut results = HashMap::new();
    if selection.is_empty() {
        // Nothing selected: no checks to run, and no temporary cores either.
        return results;
    }
    let NodeTestTarget {
        subscription, keys, ..
    } = target;
    let subscription_id = subscription.id;
    let engine = proxy_core.active_engine(database);
    let persist_database = Arc::clone(database);
    let generation = shared.current_generation();
    for key in &keys {
        for check in NodeCheck::ALL {
            if selection.contains(check) {
                shared.start(key, network_check(check));
            }
        }
    }
    // A worker that cannot start its runtime returns without sending anything;
    // this copy lets the cleanup below drop the progress markers either way.
    let progress_keys = keys.clone();

    let service = Arc::clone(proxy_core);
    let database = Arc::clone(database);
    // Signals use unsynchronised storage, so the blocking worker sends results
    // back to this async side instead of touching them across threads.
    let (sender, mut receiver) =
        tokio::sync::mpsc::unbounded_channel::<(String, Result<NodeProbe, String>)>();
    // Set when this cycle's results are no longer wanted, so the blocking
    // worker stops starting temporary cores for the remaining nodes instead of
    // running the whole group after the store was reset.
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let worker_services = services.clone();
    let worker = tokio::task::spawn_blocking(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        for key in keys {
            if worker_cancelled.load(Ordering::SeqCst) {
                break;
            }
            let outcome = match service.start_temporary_core(&database, &subscription, &key) {
                Ok(core) => {
                    let probe = core.socks_port().map(|port| {
                        probe_node(
                            &runtime,
                            port,
                            selection,
                            dns_provider,
                            worker_services.clone(),
                        )
                    });
                    // Keep the temporary core alive until the checks finish.
                    drop(core);
                    probe.ok_or_else(|| "The test core did not expose a SOCKS inbound.".to_string())
                }
                Err(error) => Err(error),
            };
            if sender.send((key, outcome)).is_err() {
                break;
            }
        }
    });
    while let Some((key, outcome)) = receiver.recv().await {
        // The store was reset (engine or subscription change): stop consuming
        // results so they cannot land in the new view.
        if !shared.is_current(generation) {
            cancelled.store(true, Ordering::SeqCst);
            break;
        }
        match outcome {
            Ok(probe) => {
                publish_node_results(&key, &probe, selection, shared);
                if selection.contains(NodeCheck::Ippure) {
                    let (human, bot, risk) =
                        probe.ippure.as_ref().map_or((None, None, None), |ippure| {
                            (ippure.human_ratio, ippure.bot_ratio, ippure.risk_score)
                        });
                    let _ = persist_database.record_node_ippure(
                        subscription_id,
                        &engine,
                        &key,
                        human,
                        bot,
                        risk,
                    );
                }
                if let Some(exit) = probe.google_exit.as_ref() {
                    let _ = persist_database.record_node_google_exit(
                        subscription_id,
                        &engine,
                        &key,
                        &exit.ip,
                        exit.country_code.as_deref(),
                        exit.country.as_deref(),
                        exit.region.as_deref(),
                    );
                }
                results.insert(key.clone(), probe);
            }
            Err(error) => {
                publish_node_failure(&key, &error, selection, &services, shared);
                if selection.contains(NodeCheck::Ippure) {
                    let _ = persist_database.record_node_ippure(
                        subscription_id,
                        &engine,
                        &key,
                        None,
                        None,
                        None,
                    );
                }
            }
        }
        for check in NodeCheck::ALL {
            if selection.contains(check) {
                shared.finish(&key, network_check(check));
            }
        }
    }
    drop(receiver);
    cancelled.store(true, Ordering::SeqCst);
    let _ = worker.await;
    // Every node that produced a result cleared its own markers above; this
    // also clears any node the worker never reached.
    if shared.is_current(generation) {
        for key in &progress_keys {
            for check in NodeCheck::ALL {
                if selection.contains(check) {
                    shared.finish(key, network_check(check));
                }
            }
        }
    } else {
        // A stale cycle must not drive a failover decision on a partial set.
        results.clear();
    }
    results
}

#[cfg(test)]
mod tests {
    use super::{
        is_better, metrics_normal, primary_check_interval_seconds,
        set_primary_check_interval_seconds, NodeProbe, TestSelection,
        DEFAULT_PRIMARY_CHECK_INTERVAL_SECONDS, MAX_PRIMARY_CHECK_INTERVAL_SECONDS,
        MIN_PRIMARY_CHECK_INTERVAL_SECONDS,
    };
    use crate::services::{database::Database, network_test::DnsLeakVerdict};

    #[test]
    fn primary_check_interval_defaults_to_a_fast_cadence_and_is_clamped() {
        let database = Database::in_memory().unwrap();
        assert_eq!(
            primary_check_interval_seconds(&database),
            DEFAULT_PRIMARY_CHECK_INTERVAL_SECONDS
        );

        set_primary_check_interval_seconds(&database, 1).unwrap();
        assert_eq!(
            primary_check_interval_seconds(&database),
            MIN_PRIMARY_CHECK_INTERVAL_SECONDS
        );

        set_primary_check_interval_seconds(&database, 99_999).unwrap();
        assert_eq!(
            primary_check_interval_seconds(&database),
            MAX_PRIMARY_CHECK_INTERVAL_SECONDS
        );
    }

    fn healthy(latency: u64, ping: u64, human: f64) -> NodeProbe {
        NodeProbe {
            latency_ms: Some(latency),
            packet_loss_percent: Some(0),
            exit_country: Some("US".to_string()),
            google_ping_ms: Some(ping),
            ippure_country: Some("US".to_string()),
            ippure_place: Some("Los Angeles".to_string()),
            human_ratio: Some(human),
            bot_ratio: Some(100.0 - human),
            dns_verdict: Some(DnsLeakVerdict::Protected),
            services: None,
            google_exit: None,
            ippure: None,
            dns: None,
        }
    }

    #[test]
    fn a_dead_primary_can_fall_back_to_the_best_reachable_backup() {
        let reachable = healthy(120, 300, 50.0);
        let mut no_latency = healthy(0, 10, 99.0);
        no_latency.latency_ms = None;
        assert!(super::is_better_available(&reachable, &no_latency));
        assert!(!super::is_better_available(&no_latency, &reachable));

        let better_ping = healthy(120, 40, 50.0);
        assert!(super::is_better_available(&better_ping, &reachable));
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
