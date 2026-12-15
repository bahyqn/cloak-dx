# Cloak DX Code Audit and Fix Log

> Audit date: 2026-12-13
> Baseline: `main` (before the audit: no clippy warnings, 291 unit tests passing; after fixes: 303 passing)
> Target platform: Debian 13 (primary), while retaining and verifying the Arch Linux-specific branch; no Arch handling was removed.

Status legend:

- **Fixed**: code changed in this pass and verified by tests/compilation.
- **Kept**: confirmed present, but not changed in this pass due to compatibility or risk concerns; rationale recorded.

---

## 0. Requirements Implemented in This Pass

### 0.1 Network Page IPPure Changed to a Dropdown (Reserving Room for Future Check Sites)

- **Fixed**: The IPPure card title on the Network page is now `IP Check`, and a check-site dropdown was added to the card header; currently only `IPPure` is an option, and any future site added to `IpCheckProvider::ALL` will automatically appear in the dropdown.
- The selected value is persisted to `app_settings.ip_check_provider` and survives restarts.
- `network_test.rs` adds `IpCheckProvider` (`ALL` / `value` / `from_value` / `label`) and a unified entry point `test_ip_check(socks_port, provider)`; adding a site only requires implementing a probe function that returns `IppureResult` and dispatching it in the match.
- The Network page, Dashboard's Test All, and Failover's group test all now use the currently selected check site.
- Risk level, IP type, and native/broadcast labels were previously hardcoded in Chinese in the service layer; they are now English i18n keys translated by the UI, consistent with "theme/copy separated from UI".

### 0.2 Debian/GNOME Lock-Screen Resume Option (Xray-core, Off by Default)

- **Implemented**: Settings → Xray-core → General adds a **Restart Xray after screen unlock** toggle, stored in `app_settings.xray_restart_on_unlock`, off by default.
- Added `src/services/session_lock.rs`: checks the session lock state every 2 seconds, preferring `loginctl show-session <id> -p LockedHint --value`, and falling back to GNOME ScreenSaver's `GetActive` D-Bus method when the session id cannot be obtained.
- Triggers only on "locked → unlocked" state changes; only when the toggle is on and the currently running engine is Xray does it restart the core with the current subscription/node (rebuilding TUN, routes, and listening ports).
- It does not start a stopped core and does not affect sing-box; the option is not included in the generated core config, and toggling it does not restart the core.
- In-app logs record restart results; a failed restart writes an error log and preserves the original state.

### 0.3 Cloudflare / Speedtest.net Speed-Test Network Quality Ratings

- **Implemented**: Both speed-test sites collect 10 zero-byte latency probes before download/upload and sample loaded latency every 100 ms during load.
- **Cloudflare**: computes **Streaming / Gaming / RTC** ratings using the official AIM thresholds and points.
- **Speedtest.net**: computes **Browsing / Gaming / Streaming / Video call** ratings; since Ookla does not publish its scoring algorithm, it uses the same metric points as AIM, with reasonable aggregate thresholds documented in `docs/design/services/proxy-test.md`.
- The Speed Test card displays the current site's rating on a **5-star** scale (Bad = 1 star … Great = 5 stars), colored by grade; switching sites shows that site's rating.
- Packet loss cannot be measured over HTTP and is treated as 0 points; if Speedtest.net upload fails, the Video call upload component scores 0.
- **Persistence**: download/upload and ratings are written to `node_speed_results`, keyed by `(subscription_id, engine, node_key, provider)`. Cloudflare uses `quality_streaming/gaming/rtc`; Speedtest.net uses `quality_browsing/gaming/streaming/video_call`; a failed test only deletes rows for the current provider. The legacy `node_test_results.download_mbps/upload_mbps` are migrated to the currently selected provider and cleared.
- **Default display**: The Network Speed Test card always shows the current site's Network quality rows (3 for Cloudflare, 4 for Speedtest.net); with no data it shows 5 empty stars and `—`, and renders immediately once persisted or live data exists.

---

## 1. Core Lifecycle (`proxy_core.rs` / `system_proxy.rs` / `core_manager.rs`)

| # | Severity | Issue | Status |
| - | -------- | ----- | ------ |
| 1 | High | `stop()` held the `running` lock while running `terminate_core` for up to 5 seconds, while `status()` polled that same lock every 2 seconds, blocking the async worker. | **Fixed**: `take()` under the lock first, release the lock, then terminate gracefully. |
| 2 | High | A concurrent `stop()` during startup saw `None` and returned immediately; the startup flow then wrote the child process back, leaking the process/TUN/nftables. | **Fixed**: Added `stop_generation`; `stop()` increments it under the same lock, and startup validates the generation under the same lock before installing the child process, terminating the child and returning "cancelled" on mismatch. |
| 3 | Medium | Settings save, Dashboard TUN/LAN, and system proxy toggles ran `apply_settings`/`start`/`stop` synchronously on the UI thread, freezing the UI. | **Fixed**: The connection card, Proxy Modes, Xray/sing-box settings panels, proxy page engine switch, and system proxy toggle all moved to `spawn_forever` + `spawn_blocking`, with busy state covering the entire operation. |
| 4 | Medium | After a node switch failure, the database still saved the new node, so Proxies highlighting disagreed with the actual egress. | **Fixed**: Both the Proxies click and background failover record the old selection first and roll back on failure; failover persists the new node before switching and rolls back on failure. |
| 5 | Medium | `set_system_proxy_enabled(true)` remained "enabled" after `enable` failed. | **Fixed**: Restores the atomic toggle and `system_proxy_applied` on failure. |
| 6 | Medium | `restore()` deleted the backup even if some `gsettings set` calls failed, permanently losing the user's original proxy settings. | **Fixed**: Deletes the backup only when all restores succeed; keeps it on failure for retry. |
| 7 | Medium | The generated core config (containing node credentials) defaulted to 0644, and the runtime directory to 0755. | **Fixed**: Runtime directory 0700; config and logs 0600 (Unix). |
| 8 | Medium | `core_log()` read the entire log and tailed it on every call; Logs page polling repeatedly allocated large memory. | **Fixed**: `seek` to `len - 256 KiB` and read only the tail. |
| 9 | Medium | `foreign_core()` treated any process with a config path on its command line (editors, `tail`) as a running core. | **Fixed**: Requires the basename of `/proc/<pid>/exe` or argv[0] to be `xray` / `sing-box`. |
| 10 | Medium | Core download had no timeout or size cap and wrote directly to the final path; a failure could leave a truncated executable. | **Fixed**: 120-second timeout, 256 MiB cap, write to `.partial` then atomic `rename`. |
| 11 | Low | `remove_install` deleted the DB row before the directory; a failed directory removal left an orphan directory invisible to the UI. | **Fixed**: Delete the directory first, then the DB row on success. |
| 12 | Low | `enable`/`restore` had no concurrency protection; two calls could back up the app's own loopback proxy as the "original config". | **Fixed**: A static `Mutex` serializes them, using `restore_locked` internally to avoid self-deadlock. |
| 13 | Medium | A leftover `system-proxy-backup.json` after a crash is not restored on startup. | **Kept**: In multi-window scenarios, restoring at the second window's startup would break the proxy the first window is using. Restoration still happens via `stop()`/window close/core self-exit paths. |
| 14 | Medium | `bind_free_port` releases the port after probing, leaving a race window. | **Kept**: A complete fix requires holding the socket until the core starts or retrying the whole startup flow, which is a large change; the existing logic already verifies core liveness and port listening. |

---

## 2. Subscriptions, Database, and Parsing

| # | Severity | Issue | Status |
| - | -------- | ----- | ------ |
| 1 | High | Subscription refresh wrote HTTP 200 login/expired pages directly into `raw_config`; zero nodes also overwrote a working subscription. | **Fixed**: Reject writing and report an error when a non-empty payload parses to 0 nodes, preserving the old payload. |
| 2 | Medium | A missing `subscription-userinfo` header overwrote traffic/expiry with 0/None. | **Fixed**: Fields are now `Option`, SQL uses `COALESCE` to preserve old values, and fields are handled individually. |
| 3 | Medium | `node_test_results` did not clean up rows for vanished nodes, nor on URL change. | **Fixed**: On refresh, delete stale rows by the new node key set; on URL change, delete all test results for that subscription. |
| 4 | Medium | Node keys contain only protocol/name/address, not port, so different ports on the same host collide. | **Kept**: Changing the key format would invalidate all node selections in existing databases (the design falls back to the first node). Tracked as a follow-up migration item. |
| 5 | Medium | `response.text()` had no size cap. | **Fixed**: Streamed reading with a 16 MiB cap, rejecting non-UTF-8. |
| 6 | Low | `is_proxy_uri` did not include `https://`. | **Kept**: `https://` in a subscription body is more likely an ordinary web link; although the config builder supports the `https` protocol name, treating it as a proxy link may produce phantom nodes. |
| 7 | Low | base64 subscriptions with a BOM or newlines parsed to 0 nodes. | **Fixed**: Strip the BOM and all whitespace before decoding. |
| 8 | Low | In vmess JSON, `type` (TCP header obfuscation) was treated as the transport layer, so `net: tcp, type: http` was identified as `http`. | **Fixed**: vmess JSON now uses only `net`/`network` as the transport layer, with a regression test added. |
| 9 | Low | The auto-update loop read the engine only once at the start of the whole round; after switching cores it could save in the old engine's format. | **Fixed**: Re-read the engine and port before each subscription refresh. |
| 10 | Low | "Usable node count" always equaled the total node count. | **Fixed**: `statistics` now computes the usable count filtered by engine. |
| 11 | Low | `create_failover_group` documentation was self-contradictory. | **Fixed**: Removed the outdated paragraph. |
| 12 | Low | Schema migration auto-committed each statement and detected "column already exists" via English error text, risking a half-migration after a crash. | **Fixed**: Single transaction + `PRAGMA table_info` to check column existence. |
| 13 | Low | `NO.1-日本` was parsed as Norway (`NO`). | **Fixed**: A dot is no longer a country-code boundary, so `NO.1` does not match; `NO-01` is still recognized. |
| 14 | Low | Startup format repair silently swallowed database read errors. | **Fixed**: Logs the error and returns. |

---

## 3. Config Generation (`xray_config.rs` / `sing_box_config.rs` / Settings Validation)

| # | Severity | Issue | Status |
| - | -------- | ----- | ------ |
| 1 | High | A bare IPv6 DNS (`2001:4860:4860::8888`) was split at the last colon into an invalid host/port, and sing-box refused to start. | **Fixed**: Detect IPv6 via `IpAddr` first, then handle host/port. |
| 2 | High | Xray JSON's `packetEncoding: "packet"` was written to sing-box verbatim, but `packet` is not a valid value. | **Fixed**: Uniformly map `packet` → `packetaddr` and omit empty values. |
| 3 | Medium | `sniff_override` was saved/displayed but unused when generating config. | **Fixed**: Writes `override_destination` in the `sniff` action when enabled. |
| 4 | Medium | The FakeDNS pool size could exceed CIDR capacity, causing Xray to report "LRU size is bigger than subnet size" at startup. | **Fixed**: Validate against `2^(32-prefix)`. |
| 5 | Medium | In sing-box `global` mode, DNS still applied CN local-resolution rules, contradicting full proxying. | **Fixed**: Generate bypass rules only in `rules` mode. |
| 6 | Medium | sing-box custom rules checked only the token count, so `10.0.0.0/33` and `1.1.1.1:443` could be saved as invalid rules. | **Fixed**: Validate IP/CIDR/domain on both save and generation. |
| 7 | Medium | The test core for full Xray JSON subscriptions did not apply mux/fragment/sockopt, making test results potentially overly optimistic. | **Fixed**: `prepare_test_config` now applies mux/fragment/sockopt too. |
| 8 | Medium | After adding TUN to a full JSON subscription, only port 53 rules were added; other TUN traffic could fall through to the first (possibly direct) outbound. | **Fixed**: Append a low-priority rule that routes the TUN inbound to the proxy outbound. |
| 9 | Low | Local DNS under an IPv6 TUN gateway was not treated as "inside the tunnel" and could loop back. | **Fixed**: `fc00::1/64` prefix check. |
| 10 | Low | Port fallback values could still equal the other port. | **Fixed**: Guarantee the fallback differs from the other port. |
| 11 | Low | When LAN was not enabled, the LAN port was still forced to differ from the mixed port, making it impossible to set mixed to 2090. | **Fixed**: Validate only when LAN is enabled; still keep sensible defaults on load. |
| 12 | Low | The TUN interface name only checked for blanks; over 15 bytes or containing illegal characters would cause startup failure. | **Fixed**: Limit to 1–15 characters from a valid character set (Xray allows an empty name). |
| 13 | Low | Xray domain validation had no length limit. | **Fixed**: 253 total, 63 per label. |
| 14 | Low | `transport_from_parts` never used its two parameters. | **Fixed**: Removed the dead parameters. |
| 15 | Low | The two settings modules duplicated `is_known` / `parse_bool` / `is_domain_name`. | **Kept**: Extracting a shared helper across modules would widen the change surface, and keeping the two modules independent is an existing architectural constraint; recorded as a follow-up refactor item. |
| 16 | Low | Changing `tun_stack` restarted a running Xray, but the field is never written to the Xray config. | **Fixed**: `requires_core_restart` ignores `tun_stack`. |
| 17 | Low | `select_proxy_uri` accepted quic/http nodes removed in Xray 26, which the test core may fail to load. | **Fixed**: Without an explicit selection, pick only the first buildable node; the test core explicitly rejects unbuildable nodes; the main config retains the existing "skip node and fall back + warn" behavior. |

---

## 4. Proxies / Failover / Dashboard / Network

| # | Severity | Issue | Status |
| - | -------- | ----- | ------ |
| 1 | High | Automatic failover switched without persisting the new node; a restart fallback would restart the old primary. | **Fixed**: Persist before switching and roll back on failure. |
| 2 | High | Dashboard starting/stopping the core synchronously blocked the UI. | **Fixed**: Async + `spawn_blocking`. |
| 3 | Medium | Dashboard took the SOCKS port from any running core, potentially attributing another subscription/node's results to the current node. | **Fixed**: Consistent with the Network page, use a temporary core when the core does not serve the current node. |
| 4 | Medium | Dashboard treated `latency_ms = NULL` as failure, while rows with only exit/speed/IPPure tests legitimately have no latency. | **Fixed**: Base it only on `latency_failed`. |
| 5 | Medium | Failover group test used component-scoped `spawn`, which was interrupted on leaving the page and left a "Testing..." marker. | **Fixed**: Changed to `spawn_forever`. |
| 6 | Medium | The failover background worker kept starting the remaining temporary cores after its results were reset. | **Fixed**: Added an `AtomicBool` cancellation flag checked per node. |
| 7 | Medium | The Proxies engine switch ran `select_core` synchronously on the UI thread (up to 5 seconds). | **Fixed**: Moved entirely into `spawn_forever` + `spawn_blocking`. |
| 8 | Medium | A failed speed test still displayed the previously persisted upload speed. | **Fixed**: Clear live and database download/upload values on failure; remove the live value when upload is missing. |
| 9 | Low | Node card keys used `subscription_id-index`, reusing the wrong card after a refresh reorders nodes. | **Fixed**: Use the stable `subscription_node_key`. |
| 10 | Low | Background failover DNS always used the default provider, potentially disagreeing with manual tests. | **Fixed**: Pass the user-selected provider into the background loop. |
| 11 | Medium | Concurrent tests of the same node have no run identity; batch tests and single-card tests clear each other's spinner/results. | **Kept**: Requires per-node run ids/reference counting across the Proxies, Dashboard, and Failover scheduling paths; existing busy limits reduce the likelihood. Recorded as a follow-up refactor item. |
| 12 | Low | Three 2-second core status polling loops are duplicated. | **Kept**: Functionally identical; extracting a shared hook is a pure refactor and is out of scope for this pass. |

---

## 5. Settings Pages and i18n

| # | Severity | Issue | Status |
| - | -------- | ----- | ------ |
| 1 | Medium | The sing-box settings panel's `persist()` silently drops changes when busy, and most controls are not disabled. | **Kept**: Adding `disabled` to each control is a large change; follow-up: unify into a form-level read-only overlay. |
| 2 | Medium | `apply_settings` returns hardcoded English status, so the Chinese UI shows English. | **Kept**: Requires converting service-layer messages to translation keys or returning structured results, touching the persistence paths of both engines. |
| 3 | Medium | "Auto redirect" can be enabled while "Auto route" is off but is silently ignored during generation. | **Kept**: Requires linkage-disable and hints in the UI. |
| 4 | Medium | Core Management download/refresh/geodata error strings do not go through i18n. | **Kept**: Errors originate from the downloader; follow-up: unify error keys. |
| 5 | Medium | Speed-test concurrency defaults to 15 in code but DESIGN says 8. | **Addressed**: Code is authoritative; DESIGN updated to 15. |
| 6 | Medium | An invalid port input returned silently with no UI feedback. | **Fixed**: Show "Please enter a valid port between 1 and 65535". |
| 7 | Medium | Deleting a core performed SQLite deletion and recursive directory removal on the UI thread. | **Fixed**: `spawn_forever` + `spawn_blocking`. |
| 8 | Medium | Saving settings restarted the core synchronously, blocking the runtime. | **Fixed**: Both the Xray and sing-box panels moved to `spawn_blocking`. |
| 9 | Low | Multiple directories contain identically named English keys; the later-loaded directory overrides earlier translations. | **Kept**: Needs key namespacing; a fairly large i18n refactor. |
| 10 | Low | Literals such as `"(Arch only)"` and `"Preview"` do not go through i18n. | **Kept**: No functional impact; the Arch branch remains unchanged. |
| 11 | Low | The old IPPure copy's translations became dead entries. | **Fixed**: Removed the old entries and added risk/type/attribute translations. |
| 12 | Low | The `no_catalog_entry_is_empty` test missed `failover::MESSAGES`. | **Fixed**: Added to the test list. |
| 13 | Low | Preferences save failures are ignored, and toggles may show an unpersisted state. | **Kept**: Needs unified preference error reporting. |
| 14 | Low | Subscription refresh error text is concatenated directly into a Chinese prompt. | **Kept**: Handle uniformly after service-layer errors become keys. |
| 15 | Low | `database.subscriptions().unwrap_or_default()` displayed a DB read failure as "no subscriptions". | **Fixed**: Show "Failed to load subscriptions: <error>". |

---

## 6. Code Cleanup (No Functional Impact)

- Removed the entire commented-out legacy IPPure implementation from the Network page.
- Unified `NetworkTestUi` to include `ip_provider`, with all call sites explicitly passing the provider to avoid implicit defaults.
- Unified `spawn_forever` for cross-page results/background tasks; component-scoped `spawn` is kept only for short-lived UI operations.
- `cargo fmt` applied project-wide; `cargo clippy --all-targets` clean; `cargo test` 294 passing.
- The Arch Linux branch (`is_arch_linux`, FakeDNS authorization, Arch packaging) is not removed and its semantics are unchanged.

---

## 7. Verification

```text
cargo fmt --all -- --check   # passes
cargo clippy --all-targets   # no warnings
cargo test                   # 303 passed
```

New/updated key tests:

- `IpCheckProvider` value round-trip.
- Reject writing a subscription payload with 0 nodes (via the statistics gate).
- Missing `subscription-userinfo` fields remain `None`.
- base64 BOM/whitespace decoding.
- vmess `type` is no longer treated as the transport layer.
- Country-code dot boundary (`NO.1-日本` → Japan).
- Usable node count filtered by engine.
- Database migration idempotence (covered by the existing schema-rebuild test).
- mux/fragment/sockopt applied to the Xray test core.
- FakeDNS pool capacity validation; sing-box port/rule/TUN-name validation.
- Xray setting `restart_on_unlock` persistence round-trip, and toggling it does not trigger a core restart.
- `session_lock` is a no-op on non-Linux platforms; the Linux branch uses logind/GNOME state detection.
