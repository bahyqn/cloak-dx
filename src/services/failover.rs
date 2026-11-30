//! Automatic failover between the nodes of a subscription.
//!
//! A subscription can have an ordered failover chain. The first entry is the
//! primary node and the rest are backups, tried in order when the connection
//! through the current node stops working. The chain is stored in SQLite so it
//! survives restarts; this module only reads it and moves the running core.
//!
//! Failure is detected through the running core itself: a request over its
//! SOCKS inbound uses exactly the node that is carrying the user's traffic, so
//! a dead node is reported even while the process is still alive. A single
//! failed probe is ignored; [`FAILURE_THRESHOLD`] consecutive failures are
//! needed before the core is moved to the next node.

use std::{collections::HashMap, sync::Arc, time::Duration};

use dioxus::prelude::{Signal, WritableExt};

use super::{
    app_log::{AppLog, LogLevel},
    database::Database,
    proxy_core::ProxyCoreService,
    proxy_test,
    subscription_manager::{
        filter_nodes_for_engine, parse_subscription_nodes, subscription_node_key,
    },
};

/// How often the running node is probed.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(30);

/// Consecutive failed probes before the next node is used.
///
/// Each probe already retries, so one failure is a strong signal; requiring
/// two of them keeps a short network hiccup from moving the core.
pub const FAILURE_THRESHOLD: u32 = 2;

/// Delay before the first probe so a starting core and its first render are
/// not competing with a network request.
const STARTUP_DELAY: Duration = Duration::from_secs(15);

/// The node that follows `current` in `chain`.
///
/// The chain wraps around: after the last backup the primary is tried again,
/// so a recovered primary is picked back up. A current node that is not in the
/// chain starts the chain from its primary.
pub fn next_failover_node(chain: &[String], current: Option<&str>) -> Option<String> {
    let primary = chain.first()?;
    match current.and_then(|current| chain.iter().position(|key| key == current)) {
        Some(index) if index + 1 < chain.len() => Some(chain[index + 1].clone()),
        Some(_) => Some(primary.clone()),
        None => Some(primary.clone()),
    }
}

/// A running core whose connection is worth monitoring.
struct MonitorTarget {
    subscription_id: i64,
    chain: Vec<String>,
    names: HashMap<String, String>,
    current: Option<String>,
    socks_port: u16,
}

impl MonitorTarget {
    fn label(&self, key: Option<&str>) -> String {
        key.and_then(|key| self.names.get(key))
            .cloned()
            .unwrap_or_else(|| "the current node".to_string())
    }
}

/// Reads the state the monitor needs, or `None` when there is nothing to do:
/// no core, no chain, or fewer than two nodes the running engine can dial.
fn monitor_target(database: &Database, proxy_core: &ProxyCoreService) -> Option<MonitorTarget> {
    let status = proxy_core.status();
    if !status.running {
        return None;
    }
    let socks_port = status.socks_port?;
    let subscription_id = status.subscription_id?;
    let subscription = database
        .subscriptions()
        .ok()?
        .into_iter()
        .find(|subscription| subscription.id == subscription_id)?;
    // The switch on the Failover page is the only thing that turns the
    // monitor on; a prepared chain alone must not move a connection.
    if !database.failover_enabled(subscription_id).ok()? {
        return None;
    }
    // Only the group marked active is followed; the other named chains are
    // kept for quick switching but never used implicitly.
    let group = database.active_failover_group(subscription_id).ok()??;
    if group.nodes.len() < 2 {
        return None;
    }
    let chain = group.nodes;

    // A subscription refresh can rename or remove nodes. Keep only the chain
    // entries that still exist for the engine that is running, so a missing
    // node is skipped instead of breaking every failover.
    let engine = status.engine.as_deref().unwrap_or("xray");
    let nodes = filter_nodes_for_engine(
        Some(engine),
        parse_subscription_nodes(&subscription.raw_config),
    );
    let names = nodes
        .iter()
        .map(|node| (subscription_node_key(node), node.name.clone()))
        .collect::<HashMap<_, _>>();
    let chain = chain
        .into_iter()
        .filter(|key| names.contains_key(key))
        .collect::<Vec<_>>();
    if chain.len() < 2 {
        return None;
    }

    Some(MonitorTarget {
        subscription_id,
        chain,
        names,
        current: subscription.selected_node_key,
        socks_port,
    })
}

/// Background task started once by the app root.
///
/// It never starts or stops a core; it only moves the running core to the next
/// node of its chain after the current connection has failed repeatedly.
pub async fn run_failover(
    database: Arc<Database>,
    proxy_core: Arc<ProxyCoreService>,
    logs: AppLog,
    mut data_revision: Signal<u64>,
) {
    tokio::time::sleep(STARTUP_DELAY).await;
    let mut failures = 0_u32;
    // Reset the failure streak when the monitored connection changes (a user
    // switch, a restarted core, or a subscription change), so failures that
    // belonged to the previous node cannot move the new one.
    let mut last_target: Option<(i64, Option<String>)> = None;
    loop {
        let Some(target) = monitor_target(&database, &proxy_core) else {
            failures = 0;
            last_target = None;
            tokio::time::sleep(CHECK_INTERVAL).await;
            continue;
        };
        let identity = (target.subscription_id, target.current.clone());
        if last_target.as_ref() != Some(&identity) {
            failures = 0;
            last_target = Some(identity);
        }

        match proxy_test::probe_switched_node(target.socks_port).await {
            Ok(()) => failures = 0,
            Err(error) => {
                failures += 1;
                if failures < FAILURE_THRESHOLD {
                    logs.record(
                        LogLevel::Info,
                        "Failover",
                        format!(
                            "{} did not answer ({failures}/{FAILURE_THRESHOLD}): {error}",
                            target.label(target.current.as_deref())
                        ),
                    );
                } else {
                    failures = 0;
                    switch_to_next(&database, &proxy_core, &target, &logs, &mut data_revision)
                        .await;
                }
            }
        }

        tokio::time::sleep(CHECK_INTERVAL).await;
    }
}

/// Moves the running core to the node after the current one.
async fn switch_to_next(
    database: &Arc<Database>,
    proxy_core: &Arc<ProxyCoreService>,
    target: &MonitorTarget,
    logs: &AppLog,
    data_revision: &mut Signal<u64>,
) {
    // The user may have switched nodes while the probe was running; switching
    // again would undo a deliberate choice.
    let status = proxy_core.status();
    if !status.running || status.subscription_id != Some(target.subscription_id) {
        return;
    }
    let current = database
        .subscriptions()
        .ok()
        .and_then(|subscriptions| {
            subscriptions
                .into_iter()
                .find(|subscription| subscription.id == target.subscription_id)
        })
        .and_then(|subscription| subscription.selected_node_key);
    if current != target.current {
        return;
    }

    let Some(next_key) = next_failover_node(&target.chain, target.current.as_deref()) else {
        return;
    };
    let next_name = target.label(Some(&next_key));
    let current_name = target.label(target.current.as_deref());

    let switch_database = Arc::clone(database);
    let switch_core = Arc::clone(proxy_core);
    let switch_key = next_key.clone();
    let subscription_id = target.subscription_id;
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
                    "Switched from {current_name} to {next_name}{}.",
                    if restarted { " (core restarted)" } else { "" }
                ),
            );
        }
        Ok(Err(message)) => logs.record(
            LogLevel::Error,
            "Failover",
            format!("Could not switch from {current_name} to {next_name}: {message}"),
        ),
        Err(error) => logs.record(
            LogLevel::Error,
            "Failover",
            format!("Could not switch from {current_name} to {next_name}: {error}"),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::next_failover_node;

    fn chain() -> Vec<String> {
        ["primary", "backup-1", "backup-2"]
            .into_iter()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_next_failover_node_follows_the_chain_order() {
        assert_eq!(
            next_failover_node(&chain(), Some("primary")).as_deref(),
            Some("backup-1")
        );
        assert_eq!(
            next_failover_node(&chain(), Some("backup-1")).as_deref(),
            Some("backup-2")
        );
    }

    #[test]
    fn the_chain_wraps_back_to_the_primary() {
        assert_eq!(
            next_failover_node(&chain(), Some("backup-2")).as_deref(),
            Some("primary")
        );
    }

    #[test]
    fn an_unknown_or_missing_current_node_starts_at_the_primary() {
        assert_eq!(
            next_failover_node(&chain(), None).as_deref(),
            Some("primary")
        );
        assert_eq!(
            next_failover_node(&chain(), Some("somewhere-else")).as_deref(),
            Some("primary")
        );
        assert_eq!(next_failover_node(&[], Some("primary")), None);
    }
}
