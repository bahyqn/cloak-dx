# System Overview

> Version: based on the current working tree (2026-10-30)
>
> This document describes only the actual behavior of the code as implemented,
> including known limitations. When referring to code locations,
> repository-relative paths are used for direct navigation.

## Tech stack and process model

- UI: Rust + Dioxus 0.7 desktop app (`#[component]`, `use_signal`, `use_context`,
  `use_resource`, `spawn_forever`, etc.).
- Proxy core: it does not embed any engine; instead, it downloads the official
  **Xray-core**, **sing-box** or **mihomo** binary from GitHub Releases and
  runs it as a child process. The engine chosen in Settings is the one that
  starts, serves the Proxies page, and runs node tests.
- Data storage: SQLite (`cloak-dx.sqlite3`), which stores subscriptions, core
  installation records, node test results, per-engine node selection, and all app
  settings.
- Only one main core is allowed to run at a time. The main core is an
  `xray run -c <config>`, `sing-box run -c <config>` or
  `mihomo -d <home> -f <config>` child process owned by `ProxyCoreService`.
- Latency/speed tests start an additional **temporary core** (one per tested
  node) of the same engine, kill it immediately after the test, and delete temp
  files so the main core is unaffected.

Behavior of the main core is documented in
[proxy-core](services/proxy-core.md); engine-specific config is documented in
[xray-core](services/xray-core.md), [sing-box](services/sing-box.md) and
[mihomo](services/mihomo.md).

## Data directory

This is determined uniformly by `data_directory()`. On Linux, it is:

```text
$XDG_DATA_HOME/cloak-dx        # usually ~/.local/share/cloak-dx
$XDG_DATA_HOME/cloak-dx/cloak-dx.sqlite3
$XDG_DATA_HOME/cloak-dx/cores/<engine>/<channel>/<version>/xray
$XDG_DATA_HOME/cloak-dx/cores/sing-box/<channel>/<version>/sing-box
$XDG_DATA_HOME/cloak-dx/cores/mihomo/<channel>/<version>/mihomo
$XDG_DATA_HOME/cloak-dx/geo/geosite.dat
$XDG_DATA_HOME/cloak-dx/geo/geoip.dat
$XDG_DATA_HOME/cloak-dx/geo/geoip-only-cn-private.dat
$XDG_DATA_HOME/cloak-dx/geo/geosite-cn.srs
$XDG_DATA_HOME/cloak-dx/geo/geoip-cn.srs
$XDG_DATA_HOME/cloak-dx/geo/geosite-category-ads-all.srs
$XDG_DATA_HOME/cloak-dx/runtime/xray-config.json
$XDG_DATA_HOME/cloak-dx/runtime/xray.log
$XDG_DATA_HOME/cloak-dx/runtime/xray-test-<pid>-<nanos>-<seq>.json
$XDG_DATA_HOME/cloak-dx/runtime/xray-test-<pid>-<nanos>-<seq>.log
$XDG_DATA_HOME/cloak-dx/runtime/sing-box-config.json
$XDG_DATA_HOME/cloak-dx/runtime/sing-box.log
$XDG_DATA_HOME/cloak-dx/runtime/sing-box-test-<pid>-<nanos>-<seq>.json
$XDG_DATA_HOME/cloak-dx/runtime/sing-box-test-<pid>-<nanos>-<seq>.log
$XDG_DATA_HOME/cloak-dx/runtime/sing-box-cache.db
$XDG_DATA_HOME/cloak-dx/runtime/mihomo-config.yaml
$XDG_DATA_HOME/cloak-dx/runtime/mihomo.log
$XDG_DATA_HOME/cloak-dx/runtime/mihomo-test-<pid>-<nanos>-<seq>.yaml
$XDG_DATA_HOME/cloak-dx/runtime/mihomo-test-<pid>-<nanos>-<seq>.log
$XDG_DATA_HOME/cloak-dx/runtime/mihomo-home-<pid>-<nanos>-<seq>
$XDG_DATA_HOME/cloak-dx/runtime/system-proxy-backup.json
```

- `cores/`: binaries downloaded by the core management page, organized by engine /
  channel / version. See [core-management](services/core-management.md).
- `geo/`: shared geodata for all cores. Xray reads the `.dat` files through the
  environment variable `XRAY_LOCATION_ASSET`; sing-box reads the SagerNet `.srs`
  rule-sets by absolute path from the generated config; mihomo uses the same
  `.dat` files through its `-d` home directory (startup aliases them as
  `GeoIP.dat` / `GeoSite.dat`). Each engine ignores the other engine's files.
- `runtime/`: runtime files, including the current config, logs, temp test
  configs, and system proxy backup. `sing-box-cache.db` is sing-box's own cache
  file (DNS and selector state), created only when "Cache file" is enabled;
  mihomo keeps its cache in its `-d` home (main: `geo/`, test cores: their
  temporary `mihomo-home-*` directory).
- The main core truncates its log on startup; the log page reads only the last
  500 lines (and at most 256 KiB). See [logging](services/logging.md).

## Page structure

| Page        | Purpose                                                                                                                 |
| ----------- | ----------------------------------------------------------------------------------------------------------------------- |
| Dashboard   | Start/stop core, subscription and node information, TUN/system-proxy/LAN toggles, connectivity tests, real-time traffic |
| Proxy Nodes | Node cards, latency/exit/download testing, sorting, failure hiding, node selection                                      |
| Failover    | Ordered primary/backup chain for the selected subscription, with an on/off switch                                       |
| Subscribes  | Subscription management, automatic and manual refresh, node count, traffic information                                  |
| Network     | Exit, IPPure, Service Access, and DNS Leak checks for the currently running node                                        |
| Logs        | App logs + tail of the core log                                                                                         |
| Settings    | Preferences; engine-specific General and tabs; core management                                                          |

The Dashboard's left column stacks the connection card, network activity, and
Proxy Modes; both grid columns stretch to the same height, and Proxy Modes takes
the leftover height so its bottom edge lines up with the Connectivity Test card
on the right. Proxy Modes has three switches: TUN, system proxy, and **Allow LAN
connections**. The LAN switch stores the selected engine's `lan_enabled` and,
while it is on, reveals the address other devices can use — SOCKS5 and HTTP
`ip:port` chips for Xray, one MIXED chip for sing-box and mihomo, using the ports
the running core actually bound and the configured port while it is stopped. The
address row puts the **LAN address** label on the left and the port chips on the
right, keeping its layout while LAN is off (only visibility changes), so
toggling it never shifts the dashboard; when the row is too narrow for both
chips beside the label, they stack right-aligned under it. The dashboard applies
changes through the same per-engine path as Settings, so the two views never
diverge. Page details are in [Dashboard](pages/dashboard.md).
