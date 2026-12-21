# Service: failover

Implementation: `src/services/failover.rs`; UI in `src/components/failover.rs`.
The Failover page provides application-level automatic failover. A subscription
can have several named groups, each holding a primary and a pool of backups.

The engine-level `auto_failover` switch (Xray observatory `leastPing` / sing-box
`urltest` / mihomo `url-test`) was removed: it fought manual node selection and
could not express a user-defined backup order. Automatic failover now lives in
the application, as an ordered primary/backup chain managed on the Failover
page.

Every hot-switchable config (Xray balancer, sing-box selector, mihomo select
group) keeps its `HotSwitch` metadata, so the Proxies page and the failover
monitor can move the running core without a restart (see
[proxy-core](proxy-core.md#hot-update-for-node-switching)).

## Data model

- Groups live in `failover_groups(id, subscription_id, name, active)` and their
  node lists in `failover_group_nodes(group_id, position, node_key)`. At most one
  group per subscription has `active = 1`.
- Creating a group leaves it inactive; the **Activate group** button is what
  enables it, and switching the edited group (the tab bar) never changes which
  group is active. Deleting the active group leaves no group active.
- The **Add to chain** selector lists the nodes not already in the chain and
  defaults to the node currently in use when it is among them, otherwise to the
  first available node. An explicit pick survives chain edits.
- Persistence details are in [storage](storage.md).

## Primary and chain rules

- **The primary is always the node selected on the Proxies page.** The
  background task keeps the group containing that node active and reorders its
  chain so the node is at position 0; backups are the other nodes of that group.
- Activating a group switches the connection to that group's stored primary (its
  first node) instead of moving the in-use node into the group; the node used
  before the switch stays in its own group.
- In the chain editor every node except the first can move up and every node
  except the last can move down: moving a backup above position 0, or moving the
  primary down, makes the node now at position 0 the primary; when the edited
  group contains the in-use node, that new primary is saved as the selection and
  the running core switches to it (editing another group only changes its stored
  order).
- **Rule 1:** when the selected node does not belong to any group, the background
  task turns the Auto Failover switch off and logs it.

## Testing

- **Rule 2:** every group tab has its own **Test group** button; it runs the
  Dashboard's Test All / Network page's Test flow on every node of the group
  without activating it. Latency + Google exit go through the Proxies pipeline
  (`start_test_run`), and Google exit, IPPure, DNS leak and Service Access call
  the same `check_*` functions the Network page uses
  (`src/components/network.rs`). Results land in the shared per-node store. All
  test buttons are disabled while one run is in progress.

## Background probes

`run_failover_probes` (started once by `App`) re-tests every node of the active
group in the background — **only while the Auto Failover switch is on**; with
the switch off no automatic checks or decisions run, although the per-group Test
buttons still work — one node at a time, using the Network page's Test suite.
Each node gets one temporary core whose SOCKS inbound is reused for:

- the latency probe (which also reports the Google exit,
  `proxy_test::probe_latency`),
- the Google ping (`service_access::test_google_ping`),
- IPPure (`network_test::test_ippure`),
- the DNS leak check (`network_test::test_dns_leak`),
- Service Access (`service_access::test_service` for every watched service, the
  same list the Network page and Dashboard use).

The background checks are controlled by a multi-select menu left of the interval
(Latency, Google exit, Google connectivity, IPPure, DNS leak, Service Access),
stored in `app_settings.failover_test_selection` as `all` or a comma-separated
key list (empty means none); the manual **Test group** button always runs the
full suite. Every selected background check runs concurrently through the node's
temporary core. The interval is configured in the groups card ("Test every … min"),
stored in `app_settings.failover_test_interval_minutes` (default 5, clamped
1–1440). A cycle also runs immediately when the active group, its chain, or the
selection changes.

## Replacement rules

- **Rules 4 and 5 — replacement:** a node is *healthy* when latency, Google
  exit, Google ping, IPPure location, human/bot ratio and the DNS verdict
  (`Protected`) are all present. A healthy primary is never replaced. When the
  primary is unhealthy, the best backup whose checks are all healthy replaces it
  (latency and Google exit problems make a backup ineligible); "best" means
  lowest latency, then lowest Google ping, then highest human ratio. The switch
  uses `switch_to_node`, which persists the new node, so the Proxies page and the
  next start follow it. Decisions run only when the check selection is `all`; a
  partial selection is diagnostic and never moves the connection.
- A fast probe through the running core (`proxy_test::probe_switched_node`)
  still catches a dead primary between cycles: two failures force a fresh full
  check before the replacement decision. The probe cadence is the **Primary
  check interval** in Settings → General
  (`app_settings.failover_primary_check_interval_seconds`, default 5 s, clamped
  5–600 s); the loop wakes at that cadence (capped at 30 s so group/chain edits
  are noticed quickly). A failed probe is **retried after a 2 s confirmation
  delay** instead of waiting for the next interval, so a sudden outage is
  detected within seconds while one transient error still cannot trigger a
  switch. When the probe confirms the running connection is dead, the decision
  overrides Rule 4 and, if no backup passes every check, falls back to the best
  backup that at least answered the latency probe, so the connection moves off
  the dead node.

## Results and persistence

- Results live in the shared in-memory per-node store (`SharedTestResults`) and
  appear as compact badges to the right of each node's name: latency in ms (or
  `Failed`), the Google exit country flag, the Google ping (`G … ms`), IPPure's
  location flag plus its human/bot ratio (`92% / 8%`), and the DNS verdict
  (`DNS OK` / `DNS ?` / `DNS LEAK`). The latency, Google exit, speed and IPPure
  human/bot values are persisted in `node_test_results`; the remaining
  Network-style checks are memory-only.
- When the primary is the node in use, its check results are written into the
  same app-wide per-node result store the Network page and the Dashboard use
  (Google exit, Google ping, IPPure, DNS leak, Service Access, and latency/packet
  loss for the Proxies grid), so the automatic measurements appear everywhere
  without clicking Test. The active group's automatic suite matches the Network
  page's Test button, plus latency because the replacement rules depend on it.
- Persistence is detailed in [storage](storage.md).

## UI summary

The **Auto Failover** switch has a help button that opens a dialog listing the
rules above. The sidebar's Failover nav item is tinted green (icon/text, border
and background) while Auto Failover is on and amber while it is off; the normal
nav colour is not used for this item, so the switch state is visible from any
page. Only the selected subscription is configurable for now. Page details are
in [Failover](../pages/failover.md).
