# Service: Xray-core

Xray config generation lives in `src/services/xray_config.rs`; its settings
structure, validation and persistence live in `src/services/xray_settings.rs`.
The core process that runs the generated config is owned by
[proxy-core](proxy-core.md); node keys and subscription formats come from
[subscription](subscription.md).

## TUN mode

TUN is an Xray inbound, not an application-layer proxy:

- When enabled, the `base_config` adds a TUN inbound with tag `"cloak-tun-in"`.
- It adds a `dns-out` outbound (`protocol: "dns"`) and a routing rule: TUN
  inbound port 53 → `dns-out`.
- It may optionally add system DNS takeover, FakeDNS, IPv6 gateway, and routing.
- TUN mode does not write the system proxy. The DNS takeover / FakeDNS
  authorization flow is owned by [proxy-core](proxy-core.md#dns-takeover-on-linux).

See [TUN settings](#tun) for the actual field mapping.

## Full Xray JSON subscriptions

When the subscription is a full Xray JSON config, the app does not parse
individual nodes; it uses the entire config as the base:

- Force `log.loglevel` to the configured log level.
- If the config already has `inbounds`:
  - Keep the subscription's own inbound and ports;
  - Read the SOCKS / HTTP ports from it for status display and system proxy;
  - If LAN is enabled, append a pair of `0.0.0.0` LAN SOCKS/HTTP inbounds at the
    end.
- If the config has no `inbounds`:
  - Insert the app-generated loopback SOCKS/HTTP inbounds (and optional LAN
    inbounds).
- If TUN is enabled: append the TUN inbound, `dns-out`, and DNS 53 rule; only
  append the app-generated DNS/FakeDNS when the subscription has no `dns`
  section of its own.
- If Mux is enabled: add mux to outbound entries whose protocol is a proxy
  protocol and that do not already contain `mux`.
- If fragmentation is enabled: add `dialerProxy` to proxy outbounds and append a
  `cloak-fragment` outbound at the end.
- If the config has no `api` section and does not already use the `api` tag:
  append the API inbound, API outbound, routing rules, `stats`, and stats
  policy.
- **No balancer is generated, and hot-switching is not enabled.**
- Legacy `settings.vnext` VLESS/VMess outbounds with one endpoint and one user
  are rewritten to the flat `settings` shape required since Xray 26.12; other
  legacy shapes are left untouched.
- The subscription's own routing, DNS, outbound config, and ports remain
  unchanged.

Therefore, for full JSON subscriptions:

- Traffic statistics are available if there is no API conflict.
- The "switch node" action in the node cards does not truly change the selected
  outbound within the subscription; clicking a node triggers a restart fallback,
  but the same JSON config is still used after restart.
- The temp core for latency/speed tests only rebinds inbound ports and does not
  change the subscription's own routing/DNS/outbound.

Important: if the full JSON already contains `inbounds` but has no SOCKS or HTTP
inbound, then `PreparedConfig.socks_port` / `http_port` becomes `None`. In that
case:

- The Network page treats it as "no usable SOCKS port," and all checks are
  unavailable;
- The system proxy still writes the default `2080` / `2081`, but the
  subscription may not actually be listening on those ports;
- The app's own probes also cannot work through a SOCKS entry.

Such subscriptions should either provide a local SOCKS/HTTP inbound themselves
or be converted to the node-link-list format.

## Hot-switch config

Hot-switch config is generated only for subscriptions in the **node-link list**
format and only when an API port is passed at startup
(`src/services/xray_config.rs`). The runtime switching flow is in
[proxy-core](proxy-core.md#switching-when-the-user-clicks-a-node).

- Each buildable node generates an outbound with tag:

  ```text
  cloak-node-0
  cloak-node-1
  ...
  ```

- All nodes share one balancer:

  ```json
  {
    "tag": "cloak-balancer",
    "selector": ["cloak-node-"]
  }
  ```

- A fallback route is added so that all unmatched TCP/UDP traffic is sent to the
  balancer:

  ```json
  {
    "type": "field",
    "network": "tcp,udp",
    "balancerTag": "cloak-balancer"
  }
  ```

- A loopback API inbound is added:

  ```json
  {
    "tag": "api",
    "listen": "127.0.0.1",
    "port": <api_port>,
    "protocol": "dokodemo-door",
    "settings": {"address": "127.0.0.1"}
  }
  ```

- The `api` outbound, `api` routing rules, `api.services`, `stats`, and
  `policy.system` statistics counters are added.

- Outbound filtering: `outbound_is_unbuildable` skips the following nodes to
  avoid one broken node preventing the entire config from starting:
  - `streamSettings.network` is `quic` or `http` (Xray 26 removed these
    transports);
  - `security = reality` but no `publicKey`;
  - `vless` / `trojan` has no TLS/Reality and the server address is a public IP.

## Settings: save and apply flow

Each control in the settings panel builds a new `XraySettings` on `onchange` and
then calls:

```text
XraySettingsPanel::persist
  └─ ProxyCoreService::apply_settings(database, previous, next)
       ├─ next.save(database)          // validate first, then write all 41 keys
       ├─ no running core → return “take effect on next start”
       ├─ only test_concurrency changes → return “take effect on next test,” no restart
       └─ other changes while the core is running
            ├─ reload_running_subscription
            │    └─ restart with the same subscription + same selected node
            └─ failure → previous.save + restart with the old config
```

Key points:

- `save` writes **all** setting keys, not just changed entries, to avoid leaving
  the database in a partially updated state.
- `validate` runs before any write; invalid values are not saved.
- `requires_core_restart` compares fields individually but normalizes
  `test_concurrency`, so changing it does not restart the main core.
- Restarting disconnects all established proxy connections, because Xray reads
  config only at startup.
- If starting the new config fails, the old settings are restored and the app
  retries starting the old configuration; the error message states whether the
  restoration succeeded.
- The system proxy toggle is not part of `XraySettings`; it is applied
  immediately through `set_system_proxy_enabled` and does not require a core
  restart.

## Setting keys overview

Keys in `app_settings`:

```text
xray_log_level
xray_domain_strategy
xray_bypass_cn
xray_bypass_private
xray_block_ads
xray_block_quic
xray_bypass_list
xray_outbound_rules
xray_sniffing_enabled
xray_sniff_http
xray_sniff_tls
xray_sniff_quic
xray_sniff_route_only
xray_fragment_enabled
xray_fragment_packets
xray_fragment_length
xray_fragment_interval
xray_mux_enabled
xray_mux_concurrency
xray_mux_xudp_concurrency
xray_mux_proxy_udp443
xray_local_socks_port
xray_local_http_port
xray_test_concurrency
xray_ipv6_enabled
xray_local_dns
xray_remote_dns
xray_fake_dns_enabled
xray_fake_dns_pool
xray_fake_dns_pool_size
xray_tun_enabled
xray_tun_name
xray_tun_mtu
xray_tun_gateway
xray_tun_auto_route
xray_tun_strict_route
xray_tun_stack
xray_lan_enabled
xray_lan_username
xray_lan_password
xray_restart_on_unlock
```

## General

| Setting                 | Default   | Writes to Xray config                     | Notes                                                                       |
| ----------------------- | --------- | ----------------------------------------- | --------------------------------------------------------------------------- |
| Log level               | `warning` | `log.loglevel`                            | Both generated config and full JSON subscriptions are forced to override it |
| Mux                     | Off       | `mux` on proxy outbounds                  | See below                                                                   |
| Mux concurrency         | `8`       | `mux.concurrency`                         | 1–1024                                                                      |
| XUDP concurrency        | `16`      | `mux.xudpConcurrency`                     | 0 means do not write the XUDP field                                         |
| QUIC (UDP 443) via mux  | `reject`  | `mux.xudpProxyUDP443`                     | `reject` / `allow` / `skip`                                                 |
| Test concurrency        | `15`      | **Not written**                           | Only controls test process count; saving does not restart the core          |
| SOCKS port              | `2080`    | Local SOCKS inbound `port`                | Preferred value; another free port is used if occupied                      |
| HTTP port               | `2081`    | Local HTTP inbound `port`                 | Must differ from SOCKS                                                      |
| Dynamic local ports     | On        | Local SOCKS/HTTP inbound `port`           | Pick fresh random loopback ports on every core start                        |
| TCP Fast Open           | On        | `streamSettings.sockopt.tcpFastOpen`      | Proxy outbounds only                                                        |
| TCP congestion          | `bbr`     | `streamSettings.sockopt.tcpcongestion`    | Empty leaves it unset                                                       |
| Allow LAN               | Off       | Appends `0.0.0.0` LAN SOCKS/HTTP inbounds | Default ports 2090/2091                                                     |
| LAN username / password | Empty     | LAN inbound `accounts`                    | Both must be non-empty to enable auth; setting only one disables auth       |
| Restart after unlock    | Off       | **Not written**                           | Linux/GNOME only. Restarts a running Xray core after the session unlocks     |

The LAN ports are display-only in the Xray panel. Once **Allow LAN** is on, the
**LAN proxy ports** row renders two read-only chips, `<LAN IP>:<SOCKS port>` and
`<LAN IP>:<HTTP port>`, using the ports the running core actually bound and
falling back to the 2090/2091 defaults while it is stopped. Both chips share the
width of the wider one instead of each hugging its own label, so the two values
line up. When the machine's LAN address cannot be detected, the chip shows "LAN
IP" and a hint asks for its network IP instead.

**Restart after unlock** (default off) is stored as `xray_restart_on_unlock`. The
app-side watcher in `src/services/session_lock.rs` is documented in
[session-lock](session-lock.md). The option is not part of the generated config,
so toggling it does not restart the core.

Mux generation format:

```json
"mux": {
  "enabled": true,
  "concurrency": 8,
  "xudpConcurrency": 16,
  "xudpProxyUDP443": "reject"
}
```

- Node-link subscriptions: applied to the selected node outbound and to every
  node outbound in the hot-switch config.
- Full JSON subscriptions: applied only to outbounds whose protocol is `vless` /
  `vmess` / `trojan` / `shadowsocks` / `socks` / `http` and that do not already
  contain `mux`.

## Routing

| Setting               | Default        | Write location                                | Notes                                                  |
| --------------------- | -------------- | --------------------------------------------- | ------------------------------------------------------ |
| Bypass mainland China | On             | `routing.rules` `direct` rules                | Depends on `geosite.dat` / `geoip.dat`                 |
| Bypass LAN/private    | On             | Same                                          | Depends on geodata                                     |
| Block ads             | On             | `geosite:category-ads-all` → `block`          | Depends on `geosite.dat`                               |
| Block QUIC (UDP 443)  | Off            | `network: udp`, `port: 443` → `block`         | Intended to run after ad rules and before direct rules |
| Bypass list           | Empty          | `routing.rules` `domain` / `ip` array         | Parsed line by line                                    |
| Outbound rules        | Empty          | `routing.rules`, before the auto-bypass rules | Each line is `<domain-or-ip> <direct\|proxy\|block>`   |
| Domain strategy       | `AsIs`         | `routing.domainStrategy`                      | Forced to `AsIs` when FakeDNS is active                |

Custom bypass list syntax:

- Regular domain → `domain:<domain>` (suffix match);
- `*.example.com` / `.example.com` → `domain:example.com`;
- IP or CIDR → inserted directly into `ip`;
- `geosite:` / `domain:` / `full:` / `keyword:` / `regexp:` / `geoip:` → passed
  through as-is;
- Lines starting with `#` or empty lines are ignored.

Outbound rules example:

```text
example.com block
10.0.0.0/8 direct
geosite:google proxy
```

- User rules are placed before auto-bypass rules, so they can override behavior
  like "bypass mainland China."
- `proxy` target:
  - Non-hot-switch config → `outboundTag: "proxy"`;
  - Hot-switch config → `balancerTag: "cloak-balancer"`.

Actual routing rule order (when API is present):

```text
1. API inbound → api outbound
2. TUN inbound port 53 → dns-out (TUN only)
3. User outbound rules
4. Block ads
5. Block QUIC
6. Direct domain
7. Direct IP
8. Fallback: all TCP/UDP → cloak-balancer (hot-switch only)
```

The `bypass_cn` / `bypass_private` / `block_ads` rules are generated only when
corresponding geodata files exist; otherwise they are skipped automatically to
avoid Xray failing to start because `geosite.dat` / `geoip.dat` cannot be found.

## DNS

| Setting      | Default         | Write location                                              | Notes                                            |
| ------------ | --------------- | ----------------------------------------------------------- | ------------------------------------------------ |
| Local DNS    | Empty           | scoped resolver in `dns.servers`                            | If empty, `localhost` (system resolver); while FakeDNS is active the system's explicit upstream is used instead (see [proxy-core](proxy-core.md#dns-takeover-on-linux)) |
| Remote DNS   | Empty           | `dns.servers`                                               | Supports IP, IP:port, `tcp://`, `https://`, etc. |
| Fake DNS     | On              | `fakedns` + `dns.servers`                                   | Only truly active when TUN is enabled            |
| Fake IP pool | `198.18.0.0/15` | `fakedns[].ipPool`                                          | IPv4 CIDR                                        |
| Pool size    | `65535`         | `fakedns[].poolSize`                                        | Cache mapping limit                              |
| IPv6         | On              | DNS `queryStrategy`, TUN gateway/routing, FakeDNS IPv6 pool | If off, `UseIPv4`; if on, `UseIP`                |

### When the `dns` section is generated

Rules for `dns_config`:

- If both local DNS and remote DNS are empty, FakeDNS is inactive, Use system
  hosts is off, and IPv6 is enabled → **do not generate a `dns` section**; Xray
  uses the system default behavior (both address families).
- Otherwise, generate:

  ```json
  {
    "servers": [...],
    "queryStrategy": "UseIP" | "UseIPv4"
  }
  ```

### Order of `servers`

1. **Compute scoped local resolver**:
   - If `local_dns` is set and (FakeDNS is inactive or `local_dns` is IP-based),
     use it;
   - Else if FakeDNS is enabled, use the explicit system resolver selected for
     the takeover (Local DNS when IP-based, otherwise resolved's uplink or the
     `/etc/resolv.conf` nameservers), falling back to `"localhost"` only when no
     explicit resolver exists and the takeover is therefore not requested;
   - Else if `remote_dns` is set, use `"localhost"`;
   - Else `None`.
2. **Add local resolver**:
   - If bypass domains exist (`bypass_domains` not empty), add the scoped
     resolver as a server with `domains` and `skipFallback: true`;
   - If there are no bypass domains, no remote DNS, and a scoped resolver
     exists, add it as a regular server.
3. **Add proxy-domain resolver**:
   - FakeDNS active → append `"fakedns"`;
   - Else if `remote_dns` is set → append it.
4. **Final fallback**:
   - If no remote DNS, or FakeDNS is active → append the same explicit resolver
     used in step 1 (the system resolver's explicit address when FakeDNS is
     active);
   - If remote DNS is set and FakeDNS is inactive → do not append a fallback, to
     avoid leaking proxy-domain queries to the ISP.

Typical combinations:

| local_dns | remote_dns | bypass domains      | `servers`                                                              |
| --------- | ---------- | ------------------- | ---------------------------------------------------------------------- |
| yes       | no         | no                  | `[local, "localhost"]`                                                 |
| yes       | no         | yes                 | `[{address: local, domains: [...], skipFallback: true}, "localhost"]`  |
| yes       | yes        | no                  | `[remote]`                                                             |
| yes       | yes        | yes                 | `[{address: local, domains: [...], skipFallback: true}, remote]`       |
| no        | yes        | yes                 | `[{address: "localhost", domains: [...], skipFallback: true}, remote]` |
| no        | no         | no, IPv6 off        | `["localhost"]`                                                        |
| any       | no         | any, FakeDNS active | `[explicit, "fakedns", explicit]` (plus local scoped if bypass domains exist) |

Note: when remote DNS is set and there are no bypass domains, `local_dns` does
not appear in `servers` because it is only meant to answer bypassed domains.

Design goals:

- Bypassed domains (mainland China, private networks, custom direct connections)
  are answered by the local resolver to avoid returning an exit-region address;
- Domains sent through the proxy are answered by FakeDNS or the remote resolver
  to keep them consistent with the exit region;
- Proxy-domain queries do not fall back to the system DNS.

### FakeDNS

FakeDNS is activated only when:

```text
tun_enabled = true && fake_dns_enabled = true
```

Generated config:

```json
"fakedns": [
  {"ipPool": "198.18.0.0/15", "poolSize": 65535},
  {"ipPool": "2001:2::/48", "poolSize": 65535}
]
```

- If IPv6 is off, only the IPv4 pool is generated;
- If IPv6 is on, it adds `2001:2::/48`;
- TUN inbound sniffing forcibly includes `fakedns` even if global sniffing is
  disabled, or else fake addresses cannot be mapped back to domain names;
- With FakeDNS active on Linux, the app points systemd-resolved at the TUN link
  after the core starts (see [proxy-core](proxy-core.md#dns-takeover-on-linux));
  the DNS section never falls back to `localhost` in that case, because it would
  query the taken-over resolver.

## TUN

| Setting        | Default       | Writes to `inbounds[].settings`                    | Notes                                                                                                |
| -------------- | ------------- | -------------------------------------------------- | ---------------------------------------------------------------------------------------------------- |
| Enable TUN     | Off           | Controls the entire TUN inbound                    |                                                                                                      |
| Interface name | `cloak0`      | `name`                                             | If empty, Xray chooses it                                                                            |
| MTU            | `1500`        | `mtu`                                              | 576–9000                                                                                             |
| IPv4 gateway   | `10.0.0.1/16` | `gateway[0]`                                       | Must be an IPv4 CIDR                                                                                 |
| IPv6           | On            | `gateway` adds `fc00::1/64`; routing adds IPv6     |                                                                                                      |
| Auto route     | On            | `autoSystemRoutingTable`, `autoOutboundsInterface` |                                                                                                      |
| Strict route   | On            | Splits the default route                           | Only effective when Auto route is enabled                                                            |
| Stack          | `mixed`       | **Not written**                                    | Xray TUN currently has one built-in stack; the value is only reserved for future/other core versions |
| Local DNS      | Empty         | TUN `dns`                                          | Written when it is an IP literal; mainly relevant on Windows. The Linux FakeDNS takeover sets the resolver per link, not through this field |

TUN inbound structure:

```json
{
  "tag": "cloak-tun-in",
  "protocol": "tun",
  "settings": {
    "name": "cloak0",
    "mtu": 1500,
    "gateway": ["10.0.0.1/16", "fc00::1/64"],
    "autoSystemRoutingTable": ["0.0.0.0/1", "128.0.0.0/1", "::/1", "8000::/1"],
    "autoOutboundsInterface": "auto"
  },
  "sniffing": {
    "enabled": true,
    "destOverride": ["http", "tls", "quic", "fakedns"],
    "metadataOnly": false
  }
}
```

Routing:

- Auto route off: do not write `autoSystemRoutingTable` or
  `autoOutboundsInterface`.
- With FakeDNS active, the app points systemd-resolved at the TUN link (see
  [proxy-core](proxy-core.md#dns-takeover-on-linux)); the DNS section never
  contains `localhost` in that case, or the taken-over resolver would query
  itself.
- Strict route on:
  - IPv4: `0.0.0.0/1` + `128.0.0.0/1`;
  - IPv6: `::/1` + `8000::/1`.
- Strict route off:
  - IPv4: `0.0.0.0/0`;
  - IPv6: `::/0`.
- Splitting the default route is more specific than the existing `0.0.0.0/0`, so
  it is not affected by the original route metric and it avoids traffic
  bypassing TUN.
- `autoOutboundsInterface: "auto"` prevents Xray's own outbound traffic from
  being re-routed back into TUN and creating a loop.

TUN routing rule:

```json
{
  "type": "field",
  "inboundTag": ["cloak-tun-in"],
  "port": 53,
  "outboundTag": "dns-out"
}
```

## Advanced

### Sniffing

| Setting         | Default | Writes                                      |
| --------------- | ------- | ------------------------------------------- |
| Enable sniffing | On      | `sniffing` on local SOCKS/HTTP/LAN inbounds |
| HTTP            | On      | `destOverride` includes `http`              |
| TLS             | On      | `destOverride` includes `tls`               |
| QUIC            | On      | `destOverride` includes `quic`              |
| Route only      | Off     | `sniffing.routeOnly = true`                 |

Generated form:

```json
"sniffing": {
  "enabled": true,
  "destOverride": ["http", "tls", "quic"],
  "metadataOnly": false
}
```

- `sniffing` is written only when sniffing is enabled.
- When TUN is active and FakeDNS is enabled, sniffing is forced on and `fakedns`
  is appended to `destOverride`.
- Full JSON subscriptions do not automatically get sniffing appended to their
  inbounds; only the app-generated TUN inbound does.

### Fragment

| Setting         | Default    | Writes                                                               |
| --------------- | ---------- | -------------------------------------------------------------------- |
| Enable fragment | On         | `sockopt.dialerProxy` on proxy outbounds + trailing freedom outbound |
| Packets         | `tlshello` | `fragment.packets`                                                   |
| Length          | `100-200`  | `fragment.length`                                                    |
| Interval        | `10-20`    | `fragment.interval`                                                  |

Generation flow:

1. For all outbounds whose protocol is `vless` / `vmess` / `trojan` /
   `shadowsocks` / `socks` / `http`:
   - If `streamSettings.sockopt.dialerProxy` already exists, keep the
     subscription's own value;
   - Otherwise write `"dialerProxy": "cloak-fragment"`.
2. Append at the end of the outbound array:

   ```json
   {
     "tag": "cloak-fragment",
     "protocol": "freedom",
     "settings": {
       "fragment": {
         "packets": "tlshello",
         "length": "100-200",
         "interval": "10-20"
       }
     }
   }
   ```

- It is placed at the end so it never becomes the default outbound; it can only
  be called via `dialerProxy`.
- Full JSON subscriptions also receive the same fragmentation logic.

## Mapping matrix for full JSON subscriptions

| Setting / capability                           | Full JSON subscription                                                         |
| ---------------------------------------------- | ------------------------------------------------------------------------------ |
| Log level                                      | Forced application                                                             |
| Local ports                                    | Keep the subscription's inbound ports; generate them only if no inbound exists |
| LAN                                            | Append a pair of LAN inbounds                                                  |
| TUN                                            | Append the TUN inbound, `dns-out`, and DNS 53 rule                             |
| DNS / FakeDNS                                  | Append only when the subscription has no `dns` section                         |
| Mux                                            | Append to proxy outbounds without `mux`                                        |
| Fragment                                       | Append                                                                         |
| Routing / bypass / block ads / domain strategy | Keep the subscription's own routing without overriding                         |
| Hot switch                                     | Not generated                                                                  |
| Stats API                                      | Appended if there is no `api` conflict                                         |
| Test core                                      | Only rebinds inbound ports                                                     |

## Test config

For Xray node-link subscriptions, `prepare_for_test` derives a `test_settings`
configuration. When a node is selected, the URI scan stops at the matching node
and builds its outbound directly instead of collecting every node link first.

| Option                                  | Test core behavior                                |
| --------------------------------------- | ------------------------------------------------- |
| mux                                     | Kept (must fail if the node does not support mux) |
| fragment                                | Kept (DPI evasion is part of the real connection) |
| sniffing                                | Kept                                              |
| Local / remote DNS                      | Cleared                                           |
| FakeDNS                                 | Off                                               |
| Custom bypass list                      | Cleared                                           |
| Bypass mainland China / private network | Off                                               |
| TUN                                     | Off                                               |
| LAN                                     | Off                                               |
| API / balancer                          | Not generated                                     |
| Routing                                 | Fixed to empty rules + `domainStrategy: AsIs`     |

Why:

- The test only cares about latency and throughput, not georouting;
- Loading geosite/geoip for each test core would consume a large amount of
  memory when up to 30 temp cores are running simultaneously;
- TUN requires extra permissions, which tests should not depend on;
- Keeping mux / fragment / sniffing avoids false positives such as "the test is
  fast, but the main core cannot actually connect."

On Linux the test config also binds the proxy outbound to the interface that
carries the default route (`streamSettings.sockopt.interface`). While the main
core runs with TUN, its default routes capture every process, including a
temporary core's connection to its node; without the binding that dial enters the
main TUN and every latency/speed test fails until the main core is stopped. The
binding mirrors the main core's `autoOutboundsInterface` and is applied to both
node-link and full JSON test configs; a subscription-provided `interface` is left
untouched.

The same branch resolves each proxy node hostname before writing the test config,
using a small direct UDP A/AAAA query to the private system upstream. With
FakeDNS active, the test core would otherwise ask the taken-over resolver for its
own node and receive a synthetic address, then dial something that only exists
inside the main TUN. TLS/Reality server names stay hostnames, so certificate
verification is unchanged. Public upstreams are skipped because the app's own
query would be captured by the TUN; those setups rely on the main core's scoped
DNS for node hostnames.

For full Xray JSON subscriptions, `prepare_test_config` only rebinds ports:

- The first SOCKS inbound is changed to a temp SOCKS port;
- The first HTTP inbound is changed to a temp HTTP port;
- Other inbounds with ports are changed to random free ports;
- If there is no SOCKS/HTTP inbound, one is added;
- The subscription's own routing, DNS, and outbound remain unchanged.
