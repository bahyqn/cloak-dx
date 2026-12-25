# Page: Network

The Network page inspects the node chosen in its header selector. When that node
is the one the running core serves, checks go through the running core's SOCKS
inbound and describe the live connection. Any other node — or any node while the
core is not running — is probed through a temporary core, so it can be inspected
without disturbing the live connection.

The probe algorithms are owned by [network-test](../services/network-test.md);
this document describes the page's behavior and the fields it renders.

## Services used

- [network-test](../services/network-test.md) — Google Exit, IPPure, DNS Leak
  probes and their result fields.
- [service-access](../services/service-access.md) — watched services, Google
  Ping, selection rules.
- [proxy-test](../services/proxy-test.md) — download/upload speed and quality
  grades.
- [proxy-core](../services/proxy-core.md) — running versus temporary core,
  status polling.
- [storage](../services/storage.md) — the shared per-node result store and
  persisted node results.

## Page state and entry points

- The header shows the same nodes the Proxies page currently displays, in the
  same order. Both pages build the list through `displayed_proxy_nodes`, so the
  active-engine filter, sort mode and Hide Timeout / Hide without exit toggles
  stay in sync. Each option shows the node name with its latest latency
  right-aligned; the same latency appears in the selected trigger. To the right
  of the selector, a static label names the node the running core is actually
  serving (or "No running node"); it deliberately does not follow the selector,
  because picking an option only changes what the checks target.
- To the left of the selector is a switch-node button. It selects the option
  currently chosen in the selector and moves the running core to it through the
  same `switch_subscription_node` helper as a Proxies card click. When the
  selector already points at the node the core is serving (or the subscription's
  saved node while the core is stopped), the button is disabled.
- When no subscription or node is available, the banner says so and all test
  buttons are disabled.
- The running core can only answer for the node it serves. Selecting another node
  switches the page to a temporary probe; its results are stored in the same
  per-node map, so they remain available when that node is selected again.
- Every result lives in one app-level, per-node store (`SharedTestResults` in
  `src/services/test_results.rs`) shared by the Dashboard's Test All, this page's
  Test button and the Failover page's group test. A check's result is kept until
  the next test of the same node replaces it; switching nodes or pages does not
  clear it.
- The page follows the core state while it stays open: the sidebar and the
  dashboard can start or stop the core, and `ProxyCoreService::status()` is only
  a snapshot, so the page polls it into a signal like the sidebar indicator does.
  Without that poll the header kept showing the state it was last rendered with.
- The top **Test** button launches four checks at once:
  - Google Exit;
  - IP check (the site selected in the card; IPPure today);
  - DNS Leak;
  - Service Access (including Google Ping).
- The shared all-tests runner in `src/components/test_suite.rs` owns the
  full-suite sequencing used by the Proxy Nodes **Test All** option and is
  designed to be called from this page for a single node as well.
- Each card has its own **Test / Re-test** button.
- The Service Access card has a **Choose** button next to its test button; it
  opens the service picker modal described below, so the watched services are
  edited in one place instead of through a row of selects.
- While any check is running for the selected node, the top button shows a
  spinning icon and the node selector is disabled. The Test button keeps a fixed
  width in both the idle and Testing states so the header does not shift.
- Results survive navigation and node switches because they are stored per node
  at the app scope. A probe started on this page is never canceled by leaving it.
- Selecting a node shows that node's last measurements; no clearing happens on
  selection.

## Layout

- The Google Exit, Service Access and IP check areas reserve the height of their
  populated layout through `min-height` in `assets/themes/default.css`: Google
  Exit and Service Access share one height (`15rem`) and IP check has its own,
  taller one (`20rem`) for its score, meter and badges. The empty and loading
  states therefore already occupy the final footprint, so the layout does not
  jump when results arrive; the cards also carry a small inner padding.
- The cards use a `repeat(auto-fit, minmax(380px, 1fr))` grid. When the grid has
  **three columns**, the DNS Leak card follows Speed Test and spans the next
  row's remaining two columns, so it sits immediately to the right of Speed Test.
  With two columns it spans the full row; with four or more it keeps its own
  full-width row. The placement is expressed with container queries on
  `.network-grid`, with the full-width `grid-column: 1 / -1` as the fallback.

## Google Exit

The card displays:

- Exit IP;
- Google country;
- City / region.

The probe and its country priority are documented in
[network-test](../services/network-test.md#google-exit).

## IP check (IPPure)

The card is titled **IP Check** and its header has a **detection-site select**.
Only **IPPure** is implemented today; additional sites can be added to
`network_test::IpCheckProvider::ALL` without changing the page layout. The choice
is stored in `app_settings.ip_check_provider` and is used by the Network page,
the Dashboard's Test All, and the Failover group test.

The card displays:

- Risk score (0–100) and its level;
- IP type and address nature (native / broadcast);
- WARP flag, ASN, location, and human/bot ratio.

The score bands and type mapping are documented in
[network-test](../services/network-test.md#ip-check-ippure).

The card's **Test / Re-test** button and the Proxies page's **IP Check** batch
both call `components::network::check_ippure`; the helper owns the probe,
`SharedTestResults` publishing and the SQLite row written through
`Database::record_node_ippure`, so human/bot share and risk score survive
navigation and restarts from either page.

## Service Access

- A **picker modal** opened from the card's **Choose** button has a checkbox per
  service and the service name beside it. Up to 4 services can be selected;
  further checkboxes are disabled until one is cleared. The same service cannot
  be selected twice.
- Selecting appends the service to the end of the list, and clearing one removes
  only its entry and its stored result, so the remaining rows keep their order.
  The modal footer shows the current count against the limit (`n / 4`).
- The picker and its checkboxes are disabled while a service test is running, so
  the list cannot change under an in-flight run.
- The selection is persisted in `app_settings.service_access` and is shared with
  the Dashboard.
- Each selected service shows its reachability, latency and HTTP status; Google
  Ping appears separately even when Google is not selected.

The service list, URLs, timeout and concurrency are documented in
[service-access](../services/service-access.md).

## DNS Leak

The card displays resolver IP, country, location, organization, and a result
banner (`Protected` / `Mixed` / `Leaking`). The two detection sites, fallback and
verdict rules are documented in
[network-test](../services/network-test.md#dns-leak). The Dashboard DNS row reads
the same result.

## Speed Test

The Speed Test card runs the download/upload test through the selected node and
shows:

- Download / upload speeds (MiB/s);
- **Network quality** rows for the selected site: three for Cloudflare
  (Streaming/Gaming/RTC) and four for Speedtest.net
  (Browsing/Gaming/Streaming/Video call).

Its Start/Re-test handler is the shared `components::proxies::start_speed_test`,
which every Proxies card speed icon also calls, so both pages use the same
cancellable, provider-aware probe and publish results through the same signals.
`apply_speed_result` writes download, upload and quality grades to
`node_speed_results` and the accompanying human/bot share to
`node_test_results`, so both pages read back the same persisted values.

The Network Speed Test card always shows the Network quality rows for the
selected site. A node without stored data shows five empty stars and `—`; a
stored or live result replaces them, so the card opens with a default state and
renders measurements as soon as they exist. Selecting a site shows that site's
last stored result. The measurement and grading algorithms are documented in
[proxy-test](../services/proxy-test.md#download-speed-test).
