# Service: proxy-core

`ProxyCoreService` (`src/services/proxy_core.rs`) owns the main proxy core
process, engine selection, port allocation, hot-switch orchestration, traffic
sampling, temporary test cores, and Linux TUN permission handling. Engine
specific config generation lives in [xray-core](xray-core.md),
[sing-box](sing-box.md) and [mihomo](mihomo.md); system proxy integration lives
in [system-proxy](system-proxy.md).

## Engine selection

The engine is chosen in **Settings → Core Management** (`xray`, `sing-box` or
`mihomo`), or from the core selector in the Proxies page header, and stored in
`app_settings.selected_engine`. That single choice drives four things:

- which binary `ProxyCoreService` resolves and launches;
- which protocols the Proxies page lists (sing-box can dial more than Xray);
- which engine runs the temporary cores for latency/speed tests;
- which per-engine node selection is restored on startup.

The Proxies header offers one entry per installed engine. Choosing another
engine goes through the same `select_core` path as Core Management: the node the
running core serves is stored under that engine, the process is stopped, and the
other engine becomes selected. If a core was running, the Proxies page starts it
again on the new engine immediately; otherwise the choice applies the next time
a subscription starts. Engines without an installed binary are not offered,
because selecting one could not start a core.

Sections below describe the Xray path; the operational differences under
sing-box are in [sing-box](sing-box.md#runtime) and under mihomo in
[mihomo](mihomo.md#runtime).

## Prerequisites

1. Install at least one version of the selected engine in **Settings → Core
   Management** (see [core-management](core-management.md)).
2. Add and refresh a subscription in **Subscribes**, then select one.
3. (Optional) Download geodata in Core Management: `.dat` files for Xray and
   mihomo, `.srs` rule-sets for sing-box. When they are missing, the rules that
   depend on geodata are skipped automatically instead of causing the core to
   fail to start.

Subscription formats and refresh/User-Agent behavior are documented in
[subscription](subscription.md).

## Startup entry and full flow

Entry point: Dashboard Start button → `ProxyCoreService::start_selected_subscription`
→ `start_subscription`.

Flow (`src/services/proxy_core.rs`):

```text
Start
 └─ Read selected_engine (defaults to xray)
 └─ Load the currently selected subscription from the database (error if none)
 └─ effective_node_key: the node saved for this engine, otherwise the legacy
    last-selected node, otherwise the first node this engine can dial
 └─ resolve the executable: the selected installation of that engine,
    otherwise its first installation
 └─ Check that the subscription raw_config is not empty
 └─ Load + validate that engine's settings
    (XraySettings / SingBoxSettings / MihomoSettings)
 └─ prepare_runtime(...) preflight
      · Build a config using the configured loopback ports and default LAN ports
      · No process is launched here; only the config generation is validated
 └─ TUN enabled → ensure the binary has CAP_NET_ADMIN/CAP_NET_RAW
      · getcap says they are present → continue without prompting
      · missing → pkexec setcap (desktop asks for the password once per binary)
 └─ stop() stop old core (and restore system proxy)
 └─ Allocate actual ports
 └─ prepare_runtime(...) generate the final config
 └─ Write runtime/<engine>-config.json (or .yaml for mihomo)
 └─ Start xray run -c <config>, sing-box run -c <config>, or
    mihomo -d <data>/geo -f <config>
      · Xray gets XRAY_LOCATION_ASSET=<data>/geo
      · sing-box reads .srs rule-sets by absolute path
      · mihomo reads geosite.dat/geoip.dat from its -d home directory
      · stdout/stderr is captured in memory (no runtime/<engine>.log file)
 └─ wait_until_running: process must not exit within 300ms
 └─ wait_for_listening: wait up to 10s for each required listening port
      · SOCKS / mixed port
      · LAN port (if enabled)
      · API port (if enabled)
 └─ Point the engine at the selected node
      · Xray: xray api bo ... cloak-node-N
      · mihomo: PUT /proxies/proxy with the node tag (guards against a
        cached store-selected choice)
      · sing-box: already starts its selector on the node tag
 └─ Persist effective_node_key under this engine (engine_node_selection)
 └─ If system proxy is enabled and TUN is off, write GNOME system proxy settings
 └─ Return ProxyCoreStatus
```

Key points:

- **Validate first, then stop the old core**. A preflight failure does not
  interrupt the current connection.
- Ports are allocated after preflight because preflight only needs to confirm the
  config structure is valid; the final ports may change if they are occupied.
- The config is not modified incrementally; instead, it is **regenerated from
  scratch on every start using the subscription source + all current settings**.
- When starting the main core, hot-switching is enabled as much as possible
  (see [Hot update](#hot-update-for-node-switching)), so an extra loopback API
  port is allocated.
- The effective node is resolved with the same protocol filter the Proxies page
  uses, so switching to an engine that cannot dial the previously selected node
  falls back to the first node it can dial instead of failing.

## Port allocation

Defaults (`src/services/xray_settings.rs`):

| Purpose     | Default   | Listen address |
| ----------- | --------- | -------------- |
| Local SOCKS | `2080`    | `127.0.0.1`    |
| Local HTTP  | `2081`    | `127.0.0.1`    |
| LAN SOCKS   | `2090`    | `0.0.0.0`      |
| LAN HTTP    | `2091`    | `0.0.0.0`      |
| Xray API    | temp port | `127.0.0.1`    |

sing-box and mihomo use a different port model
(`src/services/sing_box_settings.rs`, `src/services/mihomo_settings.rs`): one
**mixed** inbound serves both SOCKS and HTTP on the same loopback port (default
`2080`), and the LAN side has its own single mixed port (default `2090`,
configurable as `sing_box_lan_port` / `mihomo_lan_port`); sing-box also has
optional username/password. Their Clash API port is allocated per start like
the Xray API port. The actual ports are exposed in `ProxyCoreStatus` as
`socks_port` / `http_port`, both pointing at the mixed port, so the system
proxy and the Network checks work unchanged. The LAN port is reported the same
way: `lan_socks_port` and `lan_http_port` both carry the LAN mixed port, so all
three engines expose a single LAN endpoint to the UI.

Allocation rules (`available_port` / `available_lan_port`):

1. Prefer the configured port first. Xray has no LAN port setting, so its LAN
   side starts at the fixed defaults 2090/2091; sing-box and mihomo use their
   `*_lan_port` setting (default 2090) for the single LAN mixed inbound.
2. If it is occupied, bind port `0` on loopback or on `0.0.0.0`, retrying up to
   20 times.
3. All assigned ports avoid each other (SOCKS, HTTP, LAN SOCKS, LAN HTTP, API).
4. LAN ports must be bindable on `0.0.0.0`; loopback-only availability does not
   count.
5. The actual used ports are written to `ProxyCoreStatus`, and both the system
   proxy and UI read the actual values.

Note: the SOCKS/HTTP port settings are only "preferred values." If they are
occupied at startup, the core will switch to another port; on the next startup
it will retry the user-configured values again.

## Proxy entry after the core starts

After a successful start, the same Xray process provides:

- Local SOCKS5 (including UDP) on `127.0.0.1:<socks_port>`;
- Local HTTP on `127.0.0.1:<http_port>`;
- Optional LAN SOCKS/HTTP on `0.0.0.0:<lan_port>`;
- Optional TUN interface;
- Loopback API (`dokodemo-door`, used only for `xray api` and statistics).

All of the app's network checks (Network page, latency/speed tests, Service
Access) connect through the local SOCKS entry using
`socks5h://127.0.0.1:<port>`, so DNS is resolved by the node side and the
observed behavior reflects what the site sees after going through the proxy.

## Stop and error handling

- `stop()`:
  - asks the main core process to exit (`SIGTERM` on Unix) and waits up to
    `STOP_GRACE` (5 s) for it to shut down;
  - kills it (`SIGKILL`, or `Child::kill` on other platforms) only if it is
    still alive after that grace period;
  - deletes the runtime config of the active engine;
  - clears traffic sampling baselines;
  - restores the original settings if the system proxy was written by the app.
- Graceful termination is required, not cosmetic: with TUN enabled the core owns
  a TUN interface, routes and (with `auto_route` / `auto_redirect`)
  policy-routing and nftables entries that only the core itself can
  remove. A `SIGKILL` skips that cleanup and leaves redirect rules pointing at a
  process that no longer exists, which takes the whole machine offline.
  `terminate_core` is therefore shared by `stop()`, the startup-failure paths and
  the port-wait timeout.
- Temporary test cores still use a hard kill: their generated configs never
  contain TUN, routing or DNS, so there is nothing to clean up, and batch tests
  should not spend the grace period per node.
- If the status poll detects the child process has exited:
  - cleans the runtime state and config file;
  - restores the system proxy if it was applied;
  - returns the Dashboard to the not-running state.
- On window close, `use_wry_event_handler` calls `stop()` before the event loop
  exits to prevent stale system proxy settings.
- Before spawning, `foreign_core` scans `/proc/*/cmdline` for a process started
  with this data directory's `runtime/<engine>-config.json` (or
  `runtime/mihomo-config.yaml`). Such a core
  (another app window, or one left behind by a window that crashed) already owns
  the TUN device, the sing-box cache file and the core log, so a second core can
  only wait for those locks and die. The start is refused with the running
  engine and pid, and this window's own core is left untouched. The check is
  Linux-only, matching the shared-runtime TUN path.
- On startup failure:
  - reads the tail of the engine log, strips ANSI color/control sequences and
    NUL padding, and attaches it to the error;
  - terminates the half-started core through the same graceful path, then
    deletes the temp config;
  - if it is a TUN permission error, replaces it with a user-actionable hint
    (see [TUN permissions](#tun-mode-permission-files-on-linux)).
- After spawning, the app waits up to `PORT_WAIT_TIMEOUT` (10 s) for every port
  the config says the core will open. The wait is per port, retries a loopback
  TCP connect every 50 ms, and fails early if the child exits. It logs the
  core's tail when the deadline passes, so a core stuck before its inbounds
  start (for example on leftover TUN/nftables state) is distinguishable from one
  that started and then died. Temporary test cores share this wait, and with
  batch tests starting dozens at once the longer deadline matters.

## Hot update for node switching

The goal of hot update is: switch nodes without restarting the core process or
disconnecting existing connections. The generated balancer/selector config is
engine-specific and documented in [xray-core](xray-core.md#hot-switch-config),
[sing-box](sing-box.md#hot-switching) and [mihomo](mihomo.md#runtime).

### Pointing the balancer to the selected node at startup

The startup flow executes this after the API port begins listening:

```bash
xray api bo -s 127.0.0.1:<api_port> -b cloak-balancer cloak-node-N
```

This corresponds to `override_balancer`. If this step fails, the entire startup
fails and the child process is killed, because the user-selected node was not
applied and continuing would route traffic to the wrong exit.

### Switching when the user clicks a node

Flow (`src/components/proxies.rs` + `src/services/proxy_core.rs`):

1. Clicking a node card first calls
   `select_subscription_node(subscription_id, node_key)` to write to the
   database.
2. If the main core is running and the subscription currently being served is
   the same subscription as the card, it then calls `switch_to_node` in the
   background.
3. `switch_to_node` first tries `switch_running_node`:
   - Reads `HotSwitch` metadata from runtime state (API port, balancer name, node
     tag list);
   - Finds the target tag by key;
   - If the target tag is already the current tag, it returns immediately
     without executing a command;
   - Otherwise it runs:

     ```bash
     xray api bo -s 127.0.0.1:<api_port> -b cloak-balancer cloak-node-N
     ```

   - On success, it updates the in-memory `selected_tag` and `node_name` without
     restarting the process.
4. If hot-switching is not possible, it calls `reload_running_subscription`:
   - Rebuilds the config using the same subscription and the newly selected
     node;
   - Stops the old process and starts a new one;
   - Returns `restarted = true`.
5. The UI shows different toast messages based on `restarted`:
   - `Node switched.`: hot update succeeded;
   - `Node switched. This subscription format restarts the core.`: fallback
     restart path was used.

   After a live switch the app also probes the new node through the running
   core's SOCKS inbound (`proxy_test::probe_switched_node`): two requests to
   `https://www.gstatic.com/generate_204`, four seconds each, so one dropped
   connection does not count. The probe measures the connection the user
   actually gets, unlike the temporary-core tests on the node cards. When both
   attempts fail and the node is still the selected one, the switch is logged as
   an error and the toast says `The node does not answer. Choose another node.`
   instead of leaving the user on a silent exit.

6. When a restart is used for a node the running config does not contain,
   `prepare_with_settings` still falls back to the first runnable node so the
   core does not stay down. That fallback is no longer silent:
   `start_subscription_with_engine` reads the tag the prepared config actually
   points at (`runtime_node_key`), persists that node as the engine selection
   and returns a warning
   (`The selected node cannot be run by Xray-core. The core is using <node> instead.`).
   The Proxies page logs the warning as an error, shows it as the toast and
   refreshes the node list, so the highlighted card matches the node serving
   traffic instead of staying on the clicked one.
7. Temporary test cores never substitute a node either. `select_proxy_uri`
   returns `The selected node cannot be run by Xray-core.` when the requested
   key is absent from the subscription, so a card can no longer show
   measurements that belong to a different node.

### When hot-switching is not possible

The following conditions trigger the restart fallback or make the action
unavailable:

- The subscription is a full Xray JSON config (no `HotSwitch`).
- The running config has no API port.
- The clicked node is not in the `hot.nodes` list (for example, it was filtered
  out by `outbound_is_unbuildable`, or the protocol cannot be converted to an
  outbound).
- The core is not running.
- The core is running a different subscription (`switch_to_node` returns
  `The proxy core is running a different subscription.`).

## Traffic statistics

- The main core always requests an API at startup (for node-link
  subscriptions).
- Xray: the Dashboard traffic cards read cumulative counters via
  `xray api statsquery -s 127.0.0.1:<api_port>`, counting only
  `inbound>>>...>>>traffic>>>uplink/downlink` and excluding the `api` inbound
  itself.
- sing-box and mihomo: the cards read
  `GET http://127.0.0.1:<api_port>/connections` and accumulate `uploadTotal` /
  `downloadTotal`, including when the response is chunked.
- The difference between two samples divided by time yields B/s; the first
  sample only establishes a baseline and is displayed as 0.
- If there is no API (for example, when a full JSON config conflicts), the
  traffic cards show idle.

## Temporary test cores

Latency and speed tests do not go through the main core; for each node under
test they start a **temporary instance of the selected engine**. This:

- does not interfere with the running proxy;
- allows multiple nodes to be tested concurrently;
- gives each node an independent real config, so results are closer to actual
  usage;
- keeps the tested protocol set matched to what the active engine can dial.

### Creating the temporary core

`ProxyCoreService::start_temporary_core`:

1. Resolves the selected binary for the active engine.
2. Checks the subscription raw text is not empty.
3. Allocates a temporary loopback proxy port (Xray additionally gets a separate
   SOCKS and HTTP port; sing-box and mihomo use one mixed port).
4. Reads the active engine's settings and calls its `prepare_for_test`.
   Test-config preparation selects the requested node directly instead of
   building candidate configs for every node in the subscription, so a batch
   test does not repeatedly allocate the whole node list per temporary core.
5. Writes one fixed config file per engine, reused across runs:

   ```text
   runtime/xray-test.json
   runtime/sing-box-test.json
   runtime/mihomo-test.yaml
   runtime/mihomo-test-home/
   ```

   A start lock serializes the config write/spawn/listen window so concurrent
   tests cannot overwrite the file before the previous core has parsed it;
   afterward the tested cores run concurrently as usual. Test stdout/stderr is
   captured in memory and no test log files are created.
6. Starts `xray run -c <test-config>` (with `XRAY_LOCATION_ASSET`),
   `sing-box run -c <test-config>` or `mihomo -d <runtime>/mihomo-test-home -f
   <test-config>`.
7. Waits for the process to stabilize and for the proxy port to begin
   listening.
8. Returns `TemporaryCore`; its `Drop` kills and reaps the process. The fixed
   test config/home remains as one reusable copy under `runtime/`.

### Test config versus main config

The shared principle is the same for all engines: keep what affects
reachability (protocol, TLS, mux, sniffing), and drop what only adds overhead or
privilege requirements (routing, DNS, FakeDNS, TUN, LAN, API/balancer).
Engine-specific derivations are documented in
[xray-core](xray-core.md#test-config), [sing-box](sing-box.md#test-config) and
[mihomo](mihomo.md#test-config).

## TUN mode permission files on Linux

### What permissions are needed

A TUN inbound requires:

- `CAP_NET_ADMIN`: create TUN interfaces, add routes, and take over system
  DNS/routing;
- `CAP_NET_RAW`: needed by auto-routing (Xray binds outbound traffic to the
  physical interface) and by sing-box's auto-redirect mode.

Setting only `CAP_NET_ADMIN` is not enough; both must be granted together.

### How to grant the permission

The app does not run as root as a whole; instead, it sets Linux file
capabilities on the **selected engine's binary**:

```bash
setcap cap_net_admin,cap_net_raw+ep /path/to/xray
setcap cap_net_admin,cap_net_raw+ep /path/to/sing-box
setcap cap_net_admin,cap_net_raw+ep /path/to/mihomo
```

- `+ep` means effective + permitted.
- The permission is stored in the file's extended attribute
  `security.capability`, not in a standalone config file.
- Because of this, it follows the **specific file path**: after updating or
  reinstalling the core, the new file has no capability and must be re-granted.
- It remains valid after app restart because the binary itself has not changed.

Granting is automatic: right before every start with TUN enabled,
`ensure_tun_capabilities` runs `getcap` on the selected binary. If both
capabilities are present with the effective bit, startup continues silently.
Otherwise it runs the same `pkexec setcap` command the button uses, so Debian
shows the administrator prompt the first time that binary is used and again
after a core upgrade (the new version is a different file). Cancelling the
prompt or failing to grant aborts the start before the old core is stopped, and
the error includes the manual `sudo setcap` command. The manual **Grant TUN
permission** button remains available and skips the prompt when the capabilities
are already set.

The same capabilities are what let the core remove its own network state on
exit: the TUN interface, the routes, and with sing-box's `auto_redirect` the
nftables redirect rules. That is why the app asks the core to stop with
`SIGTERM` and waits before resorting to a kill (see
[Stop and error handling](#stop-and-error-handling)). Killing a TUN-enabled core
skips that cleanup; the leftover redirect rules point at a closed port and the
machine loses all network connectivity until the rules are removed.

### UI flow

Settings → TUN → **Grant TUN permission**:

1. `resolve_core_executable` finds the currently selected binary for the active
   engine.
2. It looks for `setcap`, `getcap`, and `pkexec` under `/usr/sbin`, `/sbin`,
   `/usr/bin`, and `/bin`, so a desktop session with a minimal `PATH` still
   works.
   - If `setcap` is missing, it returns:
     `setcap was not found. Install the libcap2-bin package first.`
3. It runs:

   ```bash
   pkexec /usr/sbin/setcap cap_net_admin,cap_net_raw+ep <engine-binary>
   ```

4. `pkexec` triggers the desktop polkit agent's administrator prompt; the app
   itself does not need root.
   - The project does not install a custom polkit `.policy` file; it relies on
     `pkexec`'s default `org.freedesktop.policykit.exec` action. FakeDNS may
     additionally install the scoped systemd-resolved rules file described in
     [DNS takeover](#dns-takeover-on-linux), which does not authorize arbitrary
     programs.
   - Therefore the system must have a usable polkit agent (GNOME, KDE, etc.,
     typically provide one).
5. On success, the UI shows:
   `TUN permissions granted. Enable TUN mode if needed, then start the core.`
6. On failure, it returns the `pkexec` / `setcap` stderr to the user.
7. If `pkexec` does not exist, it instructs the user to run manually:

   ```bash
   sudo setcap cap_net_admin,cap_net_raw+ep <engine-binary>
   ```

### Verifying after granting

Users can check manually:

```bash
getcap /path/to/xray      # or /path/to/sing-box
```

The expected output contains:

```text
cap_net_admin,cap_net_raw+ep
```

Some libcap versions print the same set as `cap_net_admin,cap_net_raw=ep`; both
are accepted by the automatic check.

### Startup failure message

When the active engine lacks the required capabilities, it usually only reports
`operation not permitted` and does not explicitly say the issue is TUN
permissions. The app detects:

- the platform is Linux;
- `tun_enabled = true` in settings;
- the error text contains `operation not permitted`.

It then replaces it with a clearer message:

```text
TUN mode needs the CAP_NET_ADMIN and CAP_NET_RAW capabilities. Open Settings → TUN
and click "Grant TUN permission", or run `sudo setcap cap_net_admin,cap_net_raw+ep <path>`.
```

The message names the engine's settings tab and the binary that was launched.

### Auto-rollback when settings save fails

Turning on TUN in the TUN page immediately saves the settings:

- If the main core is running, it restarts the core to apply TUN.
- If the restart fails because of insufficient permissions:
  - `apply_settings` writes the previous settings back to the database;
  - it restarts the old config (without TUN) to restore the original connection;
  - the UI shows an error and restores the old values.

This prevents a failed TUN attempt from leaving the user in a state where the
setting appears enabled but the core cannot start.

### DNS takeover on Linux

FakeDNS only sees a query when the packet reaches the TUN inbound. The system
resolver usually lives on loopback (systemd-resolved's stub) or on the LAN
router, and both are reached through routes that are more specific than the TUN's
default routes, so their queries bypass the tunnel.

The app points systemd-resolved at the TUN link itself:

- after the core has started and the TUN device exists, it runs one privileged
  command:
  `resolvectl dns <tun> <target> && resolvectl domain <tun> ~. && resolvectl default-route <tun> true`;
- the target is the gateway's neighbour address (for a `10.0.0.1/16` gateway,
  `10.0.0.2`): the gateway itself is a local address, so a query to it never
  enters the tunnel. A `/32` gateway has no neighbour and is not used;
- authorization is explicit: Settings → General has an **Authorize FakeDNS**
  button that installs `/etc/polkit-1/rules.d/49-cdx-resolved.rules` behind
  one `pkexec` prompt. The rules directory is not traversable by a normal user,
  so the app records a successful install with a `fake-dns-authorized` marker in
  its own data directory. Core starts never prompt: when the marker exists they
  call `resolvectl` directly; otherwise the takeover is skipped and the status
  warning says where to enable it. The **Remove authorization** button to its
  left deletes the rule and the marker (one prompt); restarting the core then
  restores the normal DNS. The button stays available and re-installs the rule
  (and rewrites the marker) if it was removed. The rule authorizes the desktop
  user (or an active local session when the name cannot be read) for resolved's
  set-dns-servers, set-domains and set-default-route actions only;
- Xray's own `autoSystemDnsToGateway` is deliberately not used: each `resolvectl`
  call from a non-root core goes through polkit and can block forever when no
  agent answers, and the revert Xray performs at shutdown can block the graceful
  stop;
- nothing has to be reverted: deleting the TUN device also removes the link's
  per-link resolver configuration;
- if authorization is missing or the takeover fails, the core keeps running and
  the UI shows a warning; FakeDNS then does not capture system DNS. The warning
  tells the user to authorize it in Settings → General.
- systems that do not use systemd-resolved are not taken over at all; the core
  still runs and FakeDNS simply does not capture the system resolver's queries.

Because the system resolver now queries the TUN, the Xray DNS section must not
fall back to the system resolver (`localhost`): that would query itself. While
FakeDNS is active, the generated DNS section therefore uses an explicit
resolver:

- the scoped resolver for bypassed domains and the final fallback use the user's
  **Local DNS** when it is an IP-based address outside the TUN prefix;
- otherwise they use the resolver the system would have used:
  systemd-resolved's uplink servers from `/run/systemd/resolve/resolv.conf` when
  the active `/etc/resolv.conf` points at `127.0.0.53`, or the
  `/etc/resolv.conf` nameservers themselves;
- loopback, link-local, scoped and TUN-side addresses are skipped because Xray
  cannot use them without going back through the tunnel (a leftover takeover can
  leave the gateway address first in the uplink file).

If no explicit resolver can be found (for example while offline), the takeover
is skipped and the DNS section keeps `localhost`, so the core still starts;
FakeDNS then simply does not capture system DNS. The takeover is only attempted
on Linux with TUN and FakeDNS enabled, and only when the app installed its own
DNS section (a subscription providing its own `dns` may use `localhost`).

In the sing-box and mihomo configs, DNS takeover is expressed differently:
the TUN stack receives DNS queries because of the TUN route itself, and their
generated configs hijack DNS into the core's own DNS tab settings.
