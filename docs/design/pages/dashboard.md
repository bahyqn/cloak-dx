# Page: Dashboard

The Dashboard is the landing page. It starts and stops the core, shows
subscription and node information, exposes TUN/system-proxy/LAN toggles, runs
connectivity tests, and shows real-time traffic.

## Services used

- [proxy-core](../services/proxy-core.md) — start/stop, status polling, traffic
  samples, TUN permission handling, per-engine node state.
- [system-proxy](../services/system-proxy.md) — GNOME system proxy toggle and
  warnings.
- [network-test](../services/network-test.md) — Google Exit, IPPure, DNS Leak
  results shown in the connectivity rows.
- [service-access](../services/service-access.md) — watched services and Google
  ping shown by Test All.
- [failover](../services/failover.md) — automatic probes feed the same result
  store.
- [subscription](../services/subscription.md) — subscription and node
  information.

## Layout

The left column stacks the connection card, network activity, and Proxy Modes;
both grid columns stretch to the same height, and Proxy Modes takes the leftover
height so its bottom edge lines up with the Connectivity Test card on the right.

Proxy Modes has three switches: TUN, system proxy, and **Allow LAN
connections**.

- The LAN switch stores the selected engine's `lan_enabled` and, while it is on,
  reveals the address other devices can use — SOCKS5 and HTTP `ip:port` chips for
  Xray, one MIXED chip for sing-box — using the ports the running core actually
  bound and the configured port while it is stopped.
- The address row puts the **LAN address** label on the left and the port chips
  on the right, keeping its layout while LAN is off (only visibility changes), so
  toggling it never shifts the dashboard; when the row is too narrow for both
  chips beside the label, they stack right-aligned under it.
- The TUN/system-proxy/LAN controls are persisted through the selected engine's
  own settings path, so the Dashboard and Settings never diverge.

## Core state and traffic

- The Start button starts the selected subscription on the selected engine; the
  flow is owned by [proxy-core](../services/proxy-core.md#startup-entry-and-full-flow).
- The Dashboard follows the running core state; when the child exits or the
  status poll notices it, the page returns to the not-running state.
- Traffic cards read the engine's API: Xray cumulative counters via
  `xray api statsquery`, sing-box `GET /connections`. The first sample only
  establishes a baseline and is displayed as 0; without an API the cards show
  idle. Sampling details are in
  [proxy-core](../services/proxy-core.md#traffic-statistics).
- The Connectivity Test card reads the same live signals and the same
  `node_test_results` rows as the Proxies page, so a latency / packet-loss result
  produced by a test run on either page appears on both.
- The Network-style rows (Google exit/ping, IPPure, DNS, Service Access) come
  from the shared per-node store, so the Dashboard's Test All, the Network page's
  Test and the Failover group test all fill the same values; IPPure also updates
  the Proxies card's human/bot row. Switching nodes keeps every node's
  measurements; switching engines drops the in-memory values because they were
  measured with the previous core.
- The DNS row maps the DNS Leak verdict: `Protected` → `Safe (No Leak)` /
  `Clean`; `Mixed` → `Unknown` / `Unknown`; `Leaking` → `Leaking` / `Polluted`.
- **Test All** launches the Network page's suite (Google Exit, IP check, DNS
  Leak, Service Access including Google Ping) for the current node. The IP check
  site and Service Access selection are the same persisted values used by the
  Network page.
- System-proxy failures do not fail the core start; they are shown as a warning
  on the Dashboard.

## Related

- [System overview](../overview.md)
- [Settings](settings.md)
- [Network](network.md)
- [Proxy Nodes](proxies.md)
