# Page: Proxy Nodes

The Proxy Nodes page lists the nodes of the selected subscription, runs
latency/exit/download tests, sorts and filters the grid, and selects the node the
core serves.

## Services used

- [proxy-core](../services/proxy-core.md) — engine selection, live node switch,
  restart fallback, per-engine node selection.
- [proxy-test](../services/proxy-test.md) — latency, Google exit, download/upload
  and IPPure classification.
- [network-test](../services/network-test.md) — exit, IPPure and DNS results
  shared with the other pages.
- [subscription](../services/subscription.md) — protocol filtering and node
  identity.
- [storage](../services/storage.md) — persisted latency, exit, speed, IPPure and
  risk results.

## Header and engine selector

- The header offers one entry per installed engine. Choosing another engine goes
  through the same `select_core` path as Core Management: the node the running
  core serves is stored under that engine, the process is stopped, and the other
  engine becomes selected.
- If a core was running, the page starts it again on the new engine immediately;
  otherwise the choice applies the next time a subscription starts. Engines
  without an installed binary are not offered.
- The page lists only the nodes the active engine can dial. Xray hides protocols
  it has no outbound for (Hysteria/Hysteria2, TUIC, AnyTLS, ShadowsocksR, SSH);
  sing-box keeps Hysteria2/TUIC/AnyTLS/SSH and hides ShadowsocksR; mihomo keeps
  Hysteria2/TUIC/AnyTLS and hides ShadowsocksR, SSH and WireGuard. A previously
  selected node that disappears falls back to the first visible node. The card
  builder is shared with the Network header selector through
  `displayed_proxy_nodes`, so both selectors show the same nodes, filters and
  order.
- Clicking a node card persists the selection and asks the running core to switch.
  The Network header switch button calls the same `switch_subscription_node`
  helper; hot-switch/restart behavior, rollback and toast/probe handling are
  owned by
  [proxy-core](../services/proxy-core.md#switching-when-the-user-clicks-a-node).

## Node cards

Each card displays:

- The proxy protocol type, transport network, and TLS security/encryption state.
- Latency + packet loss.
- Download / upload.
- IPPure human/bot share directly below the speeds (`--` until an IPPure test
  classifies the exit).
- Google exit country, region, and IP, with the IP check's risk score in the
  middle of the bottom row (between "Google exit IP" and the IP). It is shown
  whenever a score exists, live or persisted.
- Each card can be tested individually: Google exit, latency + exit, speed. The
  speed test also refreshes the human/bot share, and its icon calls the same
  shared handler as the Network page's Speed Test card, so cancellation,
  persistence and result publishing follow one code path.

The node grid keeps a fixed 330 px card width; widening the window adds columns
instead of shrinking every card to fit one more. The 1200 px default window
shows two per row; wider windows add columns.

## Batch actions

- The toolbar exposes one **Batch test** selector whose default (empty) option is
  selected. Picking **Test Latency** starts a latency + Google exit run for all
  nodes; picking **Speed Test All** starts download/upload plus the IPPure
  human/bot classification for all nodes; picking **IP Check** runs the Network
  page's exit-IP check for every node through temporary cores. After an action
  starts the selector returns to its empty option.
- **Test All** runs the full suite for every node through the shared runner in
  `src/components/test_suite.rs`: the Proxies latency pipeline, the Proxies
  speed pipeline, and the Network checks (Google exit, IP check, DNS leak,
  Service Access and Google Ping). The Network page can call the same runner
  with a single node later without duplicating the sequencing.
- **IP Check** reuses the Network page's IPPure check, publishing the human/bot
  share, risk score and persisted IPPure row per node rather than starting a
  second implementation.
- While a batch run is active the selector is disabled and its empty option
  label shows which test is running. A progress toast in the header shows
  `completed / total` (with a visual gap around the slash), where `total` is
  the number of nodes the active engine can dial (not every node in the
  subscription); the toast is cleared as soon as
  the run finishes or is cancelled.
- The page caches the selected subscription and its parsed node list in memos,
  and batch workers share the subscription through an `Arc`. Frequent test
  result/progress updates therefore do not re-query the database or re-parse a
  large subscription on every render.
- Test concurrency is configured in Settings (**Node Testing → Test
  concurrency**) and read at the start of each run; see
  [proxy-test](../services/proxy-test.md#speed-test-concurrency-control).

## Result display

- The page reads the database's latency, exit, IPPure human/bot and risk-score
  results on startup, so after restarting the app the previous latency / packet
  loss / exit / human / bot / risk results are still visible.
- Starting a test run first clears the previous values of the nodes it is about
  to test: the matching signals are emptied and the corresponding
  `node_test_results` columns are removed in the same event
  (`clear_previous_results`). Without this the grid kept showing — and sorting
  by — the previous run's latency/exit until each replacement arrived. A latency
  run clears latency, packet loss and exit columns but keeps the speed and
  IPPure columns (`clear_node_latency_and_exit`); an exit-only run clears just
  the exit columns. Speed runs empty the live download/upload values while the
  persisted speeds and human/bot ratios stay visible until the new results
  replace them.
- Rows render `-- ms` rather than `Failed` when a row exists only for an
  exit/IPPure measurement. Persistence details are in
  [storage](../services/storage.md#node-test-results).

## Sorting and hiding

Sorting:

- **Latency**: ascending latency, failures / untested at the end;
- **Download speed**: descending download, untested / failed at the end;
- **Human / Bot**: descending IPPure human share, nodes without a human ratio
  at the end;
- **Address & exit**: one primary key decides the block — nodes whose Google
  exit country matches the node region come first, mismatches second, nodes
  without exit data last. Inside each of the two known blocks the nodes are
  ordered by ascending latency (untested/unknown last); the no-exit block keeps
  the subscription order. The node region is read from the name: a flag emoji
  first, then a Chinese region or city (`香港06`), an English country name
  (`Hong Kong 01`), or an uppercase code (`US-LN`); info-only entries such as
  `剩余流量：77.37 GB` stay in the last block.

**Hide Timeout**:

- Shown only while the **Latency** sort is selected; the toolbar then offers it
  in place of Address & exit's own filter;
- Stored in `app_settings` as `hide_timeout`;
- Enabled: removes cards whose most recent test failed;
- Failures are read only from the active engine's rows, and switching engines
  clears the previous engine's in-memory results in the same event. A stale
  failure from the old core therefore cannot hide a node the new engine can
  dial;
- If all cards are removed, a prompt is shown telling the user to turn the option
  off.

**Hide without exit**:

- Shown only while **Address & exit** is selected;
- Stored in `app_settings` as `hide_without_exit`;
- Enabled: removes cards whose Google exit test produced no result, so the grid
  keeps only the nodes that mode can classify;
- Each mode applies only its own filter: a stored `hide_timeout` does not hide
  cards in Address & exit, and a stored `hide_without_exit` does not hide cards
  in Latency or Download speed.
