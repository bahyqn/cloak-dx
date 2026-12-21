# Service: storage

The persistence layer is SQLite (`cdx.sqlite3`), owned by
`src/services/database.rs`; `src/services/test_results.rs` holds the app-scoped
in-memory per-node result store. The data directory is described in the
[overview](../overview.md#data-directory).

## Subscription and configuration

- `subscriptions` stores the subscription, its `raw_config`, traffic metadata,
  node counts, refresh metadata (`auto_update`, `update_interval`,
  `last_updated`), and the legacy `selected_node_key`.
- `engine_node_selection(subscription_id, engine, node_key)` stores node
  selection per engine, primary key `(subscription_id, engine)`. The legacy
  column is the fallback. See
  [subscription](subscription.md#node-identifier).
- `app_settings` stores all preferences and engine settings key by key. Xray keys
  are listed in [xray-core](xray-core.md#setting-keys-overview); sing-box keys
  are `sing_box_*` and documented in [sing-box](sing-box.md#settings); mihomo
  keys are `mihomo_*` and documented in [mihomo](mihomo.md#settings).
  `save` writes all keys after validation, so a partial update cannot land
  (see the [configuration matrix](../configuration-matrix.md)).
- `core_installs` stores one row per installed core with an
  `engine IN ('xray', 'sing-box', 'mihomo')` check; opening a database from an
  older build rebuilds the table to accept `mihomo` while preserving ids and
  the `core_selection` reference. It also rewrites stored executable paths from
  the old `cloak-dx` data directory to `cdx` so copied core binaries remain
  launchable after the folder rename.

## Failover groups

- `failover_groups(id, subscription_id, name, active)` and
  `failover_group_nodes(group_id, position, node_key)`. At most one group per
  subscription is active. See [failover](failover.md#data-model).

## Node test results

- Latency test:
  - Success: `node_test_results.latency_ms` is updated, `latency_failed = 0`,
    and `packet_loss` is updated;
  - Failure: `latency_ms = NULL`, `latency_failed = 1`;
  - If the same test succeeds for Google Exit, it separately updates `exit_ip` /
    `exit_country_code` / `exit_country` / `exit_region`.
- Manual "Test Google exit" updates only the exit fields and leaves latency
  unchanged.
- Rows are keyed by `(subscription_id, engine, node_key)`. `engine` is the
  running core, or the core selected in Settings when nothing is running; rows
  written by an older build predate the column and are attributed to `xray`.
  Switching engines therefore reads only that engine's history, drops the
  in-memory values measured with the previous core, and cancels running tests.
- Download/upload speeds (MiB/s) and the site's quality grades are persisted in
  `node_speed_results`, keyed by `(subscription_id, engine, node_key, provider)`.
  Cloudflare and Speedtest.net therefore keep separate rows for the same node,
  and selecting a site shows that site's last stored result. Cloudflare stores
  `quality_streaming/gaming/rtc`; Speedtest.net stores
  `quality_browsing/gaming/streaming/video_call`. The legacy
  `node_test_results.download_mbps` / `upload_mbps` columns are migrated once to
  the currently selected site and cleared, so the migration is idempotent. A
  failed speed test deletes only that site's row, letting the UI fall back to its
  default quality rows. The same speed test also persists the IPPure human/bot
  ratios and risk score in `node_test_results.human_ratio` / `bot_ratio` /
  `risk_score`; a probe without a classification clears them instead of leaving
  stale values.
- IPPure results are persisted in `node_test_results.human_ratio` / `bot_ratio`
  / `risk_score`; see [network-test](network-test.md#ip-check-ippure).
- Google exit writes use the same change detection:
  `record_node_google_exit` skips an identical exit IP/country/region row.
  Proxies latency/exit tests, Network/Dashboard tests and the failover probes all
  persist the exit through it.
- `latency_failed` is the only failure marker. A row can also exist for an
  exit-only or IPPure-only measurement, which leaves `latency_ms` NULL without
  saying the node is unreachable; such rows render `-- ms`, not `Failed`.
- The in-memory `SharedTestResults` lives at app scope: a check's result is kept
  until the next test of the same node replaces it; switching nodes or pages
  does not clear it. Changing the subscription or the active engine clears the
  store (`data_revision`); changing the selected node does not.

## Runtime state

- Runtime configs, one fixed test config per engine, the fixed mihomo test
  home, the sing-box cache file and the system proxy backup live under
  `runtime/` (see the [overview](../overview.md#data-directory)). Core logs
  live in memory only; no log file is written there.
- Core binaries and geo assets live under `cores/` and `geo/`; see
  [core-management](core-management.md).
