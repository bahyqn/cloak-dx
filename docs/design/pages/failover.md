# Page: Failover

The Failover page manages an ordered primary/backup chain for the selected
subscription, with an on/off switch. The automatic replacement logic lives in
[failover](../services/failover.md); this page only exposes it.

## Services used

- [failover](../services/failover.md) — groups, chain order, activation,
  background probes, replacement decisions.
- [proxy-core](../services/proxy-core.md) — switching the running core.
- [network-test](../services/network-test.md) and
  [service-access](../services/service-access.md) — checks run by Test group and
  the automatic probes.
- [storage](../services/storage.md) — group and chain persistence.

## Layout and controls

- A tab bar edits one group at a time; switching the edited group never changes
  which group is active. Only the selected subscription is configurable for now.
- **Activate group** enables the edited group; creating a group leaves it
  inactive, and deleting the active group leaves no group active.
- **Add to chain** lists the nodes not already in the chain and defaults to the
  node currently in use when it is among them, otherwise to the first available
  node. An explicit pick survives chain edits.
- Each chain row can move up/down within the rules described in
  [failover](../services/failover.md#primary-and-chain-rules).
- Every group tab has its own **Test group** button. It runs the Dashboard's Test
  All / Network page's Test flow on every node of the group without activating
  it, and is disabled while a run is in progress.
- The **Auto Failover** switch has a help button that opens a dialog listing the
  automatic rules.
- The interval control ("Test every … min") sets the background probe interval;
  the multi-select menu left of it chooses which checks the background cycle
  runs (Latency, Google exit, Google connectivity, IPPure, DNS leak, Service
  Access). The manual **Test group** button always runs the full suite.
- The **Primary check interval** for the fast dead-primary probe is configured in
  Settings → General.

## Result badges

Results appear as compact badges to the right of each node's name:

- latency in ms (or `Failed`);
- the Google exit country flag;
- the Google ping (`G … ms`);
- IPPure's location flag plus its human/bot ratio (`92% / 8%`);
- the DNS verdict (`DNS OK` / `DNS ?` / `DNS LEAK`).

## Global indicator

The sidebar's Failover nav item is tinted green (icon/text, border and
background) while Auto Failover is on and amber while it is off; the normal nav
colour is not used for this item, so the switch state is visible from any page.
The switch state and rules are owned by [failover](../services/failover.md).
