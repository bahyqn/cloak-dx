# Page: Settings

Settings is scoped to the selected core. With no core selected, only **General**
(preferences) and **Core Management** are shown; choosing a core adds that
engine's tabs. Xray-specific sections live in `settings/xray_settings.rs`,
sing-box sections in `settings/sing_box_settings.rs`, and mihomo sections in
`settings/mihomo_settings.rs`, so adding options to one engine cannot change
another engine's tabs or rendering.

## Services used

- [xray-core](../services/xray-core.md) — Xray settings, validation, apply flow,
  config generation.
- [sing-box](../services/sing-box.md) — sing-box settings, validation, apply
  flow, config generation.
- [mihomo](../services/mihomo.md) — mihomo settings, validation, apply flow,
  Clash YAML config generation.
- [proxy-core](../services/proxy-core.md) — restart on apply, TUN permission,
  FakeDNS authorization, engine selection.
- [session-lock](../services/session-lock.md) — restart-after-unlock option.
- [core-management](../services/core-management.md) — core binaries and geo
  assets.
- [proxy-test](../services/proxy-test.md) — test concurrency setting.
- [configuration matrix](../configuration-matrix.md) — which changes restart the
  core.

## Structure

- Switching the selected core resets the active tab to General when the current
  tab belongs to the other engine.
- The hint under the page title names the engine whose settings are being edited
  (or asks the user to select a core).
- The page title and tab bar stay fixed while the active tab's content scrolls,
  so switching tabs never moves the navigation.

## Preferences card

The top of the General tab is the **Preferences** card
(`settings/preferences.rs`):

- Theme and Language are single-choice values rendered as compact selects;
- the subscription update route toggle (**Update through the proxy**);
- the **Primary check interval** numeric field (seconds) that controls how often
  the active failover group's primary is probed;
- the **Network tuning guide** row opens a dialog with Debian commands for
  enabling the `tcp_bbr` module, setting `fq`/`bbr` via `sysctl`, verifying the
  result, and keeping Xray's TCP congestion set to `bbr`.

This replaced the earlier full-width theme and language option lists, so the page
opens with four compact rows instead of several screens of pickers. The card is
followed by the selected engine's General panel; the other tabs keep their own
engine-specific cards. The subscription update route is owned by
[subscription](../services/subscription.md#automatic-subscription-updates); the
primary check interval is owned by [failover](../services/failover.md).

## Xray tabs

When the Xray core is selected, the engine's tabs map to the settings documented
in [xray-core](../services/xray-core.md):

- **General** — log level, mux/XUDP/UDP443, test concurrency, local SOCKS/HTTP
  ports, LAN access and credentials, restart after unlock.
- **Routing** — bypass mainland China/private, ads, QUIC, bypass list, outbound
  rules, domain strategy.
- **DNS** — local/remote DNS, FakeDNS pool and size, IPv6.
- **TUN** — enable, interface name, MTU, gateway, auto route, strict route,
  stack, local DNS, and the **Grant TUN permission** button.
- **Advanced** — sniffing and fragment options.

On Linux the Xray General panel additionally starts with a **FakeDNS** row: it
shows whether the scoped systemd-resolved polkit rule is installed and offers the
one-time **Authorize FakeDNS** button (with a **Remove authorization** button next
to it). Core starts never ask for a password; without the rule they skip the
takeover and show a warning instead. The authorization mechanics are owned by
[proxy-core](../services/proxy-core.md#dns-takeover-on-linux).

The **Grant TUN permission** flow (binary resolution, `setcap`/`pkexec`, success
and failure messages) is owned by
[proxy-core](../services/proxy-core.md#tun-mode-permission-files-on-linux).

## sing-box tabs

When the sing-box core is selected:

- **General** — log level, timestamps, IPv6, mixed port, LAN access/port, LAN
  address readout, LAN credentials.
- **Routing** — routing mode, bypass rules, ads/QUIC, custom rules.
- **DNS** — strategy, local/remote resolvers, FakeDNS pools.
- **TUN** — enable, name, MTU, address, stack, auto route, strict route, auto
  redirect.
- **Advanced** — sniffing, multiplex, TCP Fast Open, cache file.

Defaults, validation rules and the tab-to-config mapping are documented in
[sing-box](../services/sing-box.md#settings).

## mihomo tabs

When the mihomo core is selected the panel mirrors the sing-box layout:

- **General** — log level, IPv6, mixed port, dynamic local ports, LAN
  access/port and LAN address readout.
- **Routing** — routing mode, bypass rules, ads/QUIC, custom rules.
- **DNS** — local/remote resolvers, FakeDNS ranges.
- **TUN** — enable, interface name, MTU, stack, auto route, auto detect
  interface, strict route, and the **Grant TUN permission** button.
- **Advanced** — sniffing and remembering the selected node.

Defaults, validation rules and the tab-to-config mapping are documented in
[mihomo](../services/mihomo.md#settings).

## Saving and feedback

- Controls build a new settings struct on `onchange` and save through the
  engine's own apply path. The full flows are in
  [xray-core](../services/xray-core.md#settings-save-and-apply-flow) and
  [sing-box](../services/sing-box.md#settings-save-and-apply-flow).
- Xray: only `test_concurrency` changes avoid a restart; all other changes to a
  running core restart it with the same subscription and node. sing-box has no
  such exception.
- A failed start restores the previous settings and reports whether the
  restoration succeeded. Turning on TUN rolls back automatically when the
  restart fails because of insufficient permissions.
- Saving sing-box settings while Xray is running stores them without touching the
  running core; they apply at the next sing-box start.

## Core Management

- Install at least one version of the selected engine here before starting a
  core; the page also offers geodata downloads. Main-channel lists put the
  app's pinned built-in default first and select it by default, so the core
  can be rolled back to a known-good release.
- Choosing another engine goes through the same `select_core` path as the Proxies
  header: the running node is stored under the old engine and the process is
  stopped. Core Management does not start the new engine immediately; the Proxies
  header restarts it automatically when a core was running.
- Installations, channels, versions and geo assets are owned by
  [core-management](../services/core-management.md).
