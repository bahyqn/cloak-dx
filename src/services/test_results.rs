//! In-memory, per-node test results shared by the Dashboard, Network and
//! Failover pages.
//!
//! The three entry points run the same Network-style checks against a node,
//! sometimes through the running core and sometimes through a temporary one.
//! They all publish into these signals, keyed by node, so a result measured
//! anywhere is visible everywhere and stays until the next test of that node
//! replaces it.
//!
//! Latency and Google exit keep using the Proxies grid's signals (they are the
//! same values its cards show); the handles here are passed to the background
//! failover probes so their measurements land in those cards too.

use std::collections::{HashMap, HashSet};

use dioxus::prelude::{Signal, WritableExt};

use super::{
    network_test::{DnsLeakResult, IppureResult},
    proxy_test::GoogleExitResult,
    service_access::{ServiceCheck, ServiceId},
    subscription_manager::country_code_from_name,
};

/// A Network-style check that can be running for a node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NetworkCheck {
    Latency,
    GoogleExit,
    GooglePing,
    Ippure,
    Dns,
    Services,
}

/// Latest Network-style results for one node.
///
/// `None` means the check never ran for this node; `Some(Err(..))` is the last
/// failure, kept so a failed re-test replaces the previous value instead of
/// leaving it on screen.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeNetworkResults {
    pub google_exit: Option<Result<GoogleExitResult, String>>,
    pub google_ping: Option<Result<u64, String>>,
    pub ippure: Option<Result<IppureResult, String>>,
    pub dns: Option<Result<DnsLeakResult, String>>,
    pub services: Option<HashMap<ServiceId, Result<ServiceCheck, String>>>,
}

impl NodeNetworkResults {
    /// Country the node exits from, preferring Google's localization over IP
    /// databases. The Network page and the dashboard's DNS summary both use it
    /// so they judge the same resolver set the same way.
    ///
    /// When neither probe has reported a country yet, the node's own flag is
    /// the intended exit, so a DNS test run on its own can still tell whether
    /// the resolvers sit outside the tunnel.
    pub fn exit_country(&self, node_name: Option<&str>) -> Option<String> {
        self.google_exit
            .as_ref()
            .and_then(|result| result.as_ref().ok())
            .and_then(|exit| exit.country_code.clone())
            .or_else(|| {
                self.ippure
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .and_then(|ippure| ippure.country_code.clone())
            })
            .or_else(|| node_name.and_then(country_code_from_name))
    }
}

/// App-scoped handles to the shared result signals.
#[derive(Clone, Copy)]
pub struct SharedTestResults {
    /// Latency text (`123 ms` or `Failed`) shown by the Proxies grid and the
    /// Dashboard.
    pub latencies: Signal<HashMap<String, String>>,
    /// Packet loss measured by the same probes that produce `latencies`.
    pub packet_losses: Signal<HashMap<String, String>>,
    /// Google exit found by the latency/exit probes, shown on node cards.
    pub exits: Signal<HashMap<String, GoogleExitResult>>,
    /// IPPure human/bot share shown on the node cards. Any IPPure probe
    /// (Network page, dashboard, failover, speed test) publishes here.
    pub human_ratios: Signal<HashMap<String, String>>,
    pub bot_ratios: Signal<HashMap<String, String>>,
    /// Every Network-style result, keyed by node.
    pub network: Signal<HashMap<String, NodeNetworkResults>>,
    /// Checks currently running, keyed by node.
    pub running: Signal<HashMap<String, HashSet<NetworkCheck>>>,
    /// Incremented whenever [`Self::clear`] drops the store. A probe captures
    /// it when it starts and discards its result if the store was reset while
    /// it was in flight (engine or subscription change).
    pub generation: Signal<u64>,
}

impl SharedTestResults {
    /// Current result generation; see [`Self::generation`].
    pub fn current_generation(&self) -> u64 {
        (self.generation)()
    }

    /// Whether a probe started at `generation` may still publish its result.
    pub fn is_current(&self, generation: u64) -> bool {
        self.current_generation() == generation
    }

    /// Marks a check as running for a node.
    pub fn start(&self, node_key: &str, check: NetworkCheck) {
        let mut running = self.running;
        running.with_mut(|map| {
            map.entry(node_key.to_string()).or_default().insert(check);
        });
    }

    /// Clears the running marker once a check produced its result.
    pub fn finish(&self, node_key: &str, check: NetworkCheck) {
        let mut running = self.running;
        running.with_mut(|map| {
            if let Some(checks) = map.get_mut(node_key) {
                checks.remove(&check);
                if checks.is_empty() {
                    map.remove(node_key);
                }
            }
        });
    }

    /// Applies one result field to a node, keeping the other checks intact.
    pub fn update(&self, node_key: &str, update: impl FnOnce(&mut NodeNetworkResults)) {
        let mut network = self.network;
        network.with_mut(|map| update(map.entry(node_key.to_string()).or_default()));
    }

    /// Drops the Network-style results and progress. Latency/exit signals are
    /// cleared by the Proxies reset that runs alongside this one.
    pub fn clear(&self) {
        let mut network = self.network;
        let mut running = self.running;
        let mut generation = self.generation;
        network.set(HashMap::new());
        running.set(HashMap::new());
        generation.with_mut(|value| *value += 1);
    }
}

#[cfg(test)]
mod tests {
    use super::NodeNetworkResults;
    use crate::services::{network_test::IppureResult, proxy_test::GoogleExitResult};

    fn google_exit(country: &str) -> GoogleExitResult {
        GoogleExitResult {
            ip: "1.2.3.4".to_string(),
            country_code: Some(country.to_string()),
            country: None,
            region: None,
        }
    }

    #[test]
    fn exit_country_prefers_google_then_ippure_then_the_node_name() {
        let mut results = NodeNetworkResults::default();
        assert_eq!(
            results.exit_country(Some("Hong Kong 01")).as_deref(),
            Some("HK")
        );

        let ippure = IppureResult {
            country_code: Some("JP".to_string()),
            ..IppureResult::default()
        };
        results.ippure = Some(Ok(ippure));
        assert_eq!(
            results.exit_country(Some("Hong Kong 01")).as_deref(),
            Some("JP")
        );

        results.google_exit = Some(Ok(google_exit("US")));
        assert_eq!(
            results.exit_country(Some("Hong Kong 01")).as_deref(),
            Some("US")
        );

        // A failed Google probe falls back to the other source.
        results.google_exit = Some(Err("timeout".to_string()));
        assert_eq!(
            results.exit_country(Some("Hong Kong 01")).as_deref(),
            Some("JP")
        );
    }
}
