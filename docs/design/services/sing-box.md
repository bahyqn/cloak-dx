# Service: sing-box

sing-box config generation lives in `src/services/sing_box_config.rs`; its
settings structure, validation and persistence live in
`src/services/sing_box_settings.rs`. The core process that runs the generated
config is owned by [proxy-core](proxy-core.md); node keys and subscription
formats come from [subscription](subscription.md).

## Runtime

When `selected_engine = "sing-box"`, `start_subscription_with_engine` uses
`sing_box_config::prepare_with_settings` instead of the Xray generator. The
differences that matter operationally:

- **One mixed inbound.** There is no separate SOCKS/HTTP pair; `mixed` listens on
  the configured loopback port, and the LAN inbound is a second mixed listener
  with optional credentials. Both report the same port through
  `status.socks_port` / `status.http_port`.
- **Every supported node becomes an outbound.** Nodes sing-box cannot dial are
  dropped up front (ShadowsocksR in particular), and a subscription with no
  usable node is rejected with a clear error rather than starting a config that
  cannot route.
- **Current-version compatibility.** `route.default_domain_resolver` is always
  emitted (required since 1.14), and Reality outbounds always carry uTLS
  (default fingerprint `chrome`) because sing-box refuses Reality without it. A
  local resolver addressed by hostname is bootstrapped through a system `local`
  server, since a DNS server cannot resolve its own hostname. Deprecated DNS
  options such as `independent_cache` are not generated. The `sniff` route
  action carries only `timeout`: the old `override_destination` field is
  rejected by 1.14, which always uses the sniffed domain as the destination.
- **Hot switching uses the Clash API.** With an API port, all nodes are wrapped
  in a `selector` group tagged `proxy`, and the Clash API listens on
  `127.0.0.1:<api_port>`. The selected node is applied with
  `PUT /proxies/proxy` and `{"name": "<node tag>"}`, and clicking a node while
  the core runs reuses that call instead of restarting.
- **No full-config passthrough.** JSON, Clash YAML, Xray JSON, and URI-list
  subscriptions are all translated into sing-box outbounds; the subscription's
  own routing, DNS, and inbounds are not copied. The routing/DNS/TUN options come
  entirely from the sing-box settings panel.
- **Traffic statistics come from `GET /connections`.** The `uploadTotal` /
  `downloadTotal` fields are sampled over time; the client also decodes chunked
  responses, since sing-box's Go HTTP server may not set `Content-Length`.
- **Geo data is `.srs`.** `geosite-cn.srs`, `geoip-cn.srs`, and
  `geosite-category-ads-all.srs` are referenced by absolute path and are skipped
  from the rules when missing.
- **Cache file.** When enabled, sing-box writes `runtime/sing-box-cache.db` so
  DNS and selector state survive restarts; it is left in place across stops,
  matching sing-box's own behavior.

The rest of the lifecycle (preflight, port allocation, log tail, system proxy,
TUN permission handling, stop/error handling) is shared with Xray and behaves
the same; see [proxy-core](proxy-core.md).

## Hot switching

sing-box does not have an Xray-style balancer; it uses a **selector** outbound
group:

- Every dialable node becomes an outbound tagged `cloak-node-N` and is listed in
  the `proxy` selector's `outbounds`.
- `default` is the selected node, so the first start needs no API call to route
  correctly.
- While the core is running, a click is applied with:

  ```http
  PUT /proxies/proxy
  {"name": "cloak-node-N"}
  ```

  This switches the selector without restarting the process. The Clash API is
  bound to `127.0.0.1` only and the request uses a short timeout; a failure
  falls back to `reload_running_subscription`.
- Full-config subscriptions have no `HotSwitch` metadata: clicking a node
  restarts the core, same as Xray.

## Settings: save and apply flow

The sing-box panel uses a simpler variant with the same guarantees:

```text
SingBoxSettingsPanel::persist
  └─ sing_box_settings::apply_settings(proxy_core, database, previous, next)

Dashboard TUN / LAN toggle (sing-box)
  └─ sing_box_settings::apply_settings(proxy_core, database, previous, next)
       ├─ next.save(database)          // validate first, then write all 36 keys
       ├─ running engine is sing-box → reload_running_subscription
       │    └─ restart with the same subscription + same selected node
       ├─ running engine is xray or nothing → saved only, message says so
       └─ failure → previous.save + restore, combined error message
```

- The panel only restarts the core when the running engine is sing-box;
  otherwise it saves and reports that the values apply at the next start.
- Saving sing-box settings while Xray is running is safe; they take effect the
  next time sing-box starts.
- There is no `test_concurrency` equivalent, so every sing-box setting change
  restarts a running sing-box core.

## Settings

sing-box options are stored under their own `sing_box_*` keys. They are loaded,
validated, and saved independently of `XraySettings`, so an Xray default or key
can never change a sing-box value and vice versa.

`ProxyCoreService` uses them whenever sing-box is the selected engine:
`sing_box_config::prepare_with_settings` turns the subscription plus these values
into `runtime/sing-box-config.json`. Saving a change while sing-box is running
restarts it with the same subscription and node; saving while Xray is running (or
nothing is running) stores the values without touching the current core, and
they apply at the next sing-box start. The panel hint and the status message say
which of those happened, and the header reads "sing-box settings apply
immediately to the running core."

How the tabs map to the generated config:

| Tab      | Generated config                                                                                                                                                                                                                                                                                             |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| General  | `log`, the loopback `mixed` inbound, the LAN `mixed` inbound with optional auth; IPv6 affects DNS strategy and AAAA handling                                                                                                                                                                                 |
| Routing  | `route.rules` + the final outbound: `rules` / `global` / `direct`, CN and ad rule-sets, reject actions for ads and QUIC, custom rules, and the `selector` node group. `route.default_domain_resolver` always points at the local resolver so outbound server names resolve without looping through the proxy |
| DNS      | `dns.servers`, `dns.final`, `dns.strategy`, the `fakeip` server and its ranges, plus a `local` bootstrap server when the local resolver is a hostname                                                                                                                                                        |
| TUN      | a `tun` inbound with `address`, `mtu`, `stack`, `auto_route`, `strict_route`, `auto_redirect`                                                                                                                                                                                                                |
| Advanced | the `sniff` route action, outbound `multiplex` and `tcp_fast_open`, `experimental.cache_file`                                                                                                                                                                             |

| Tab      | Options                                                                                                                      |
| -------- | ---------------------------------------------------------------------------------------------------------------------------- |
| General  | Log level, log timestamps, IPv6, mixed (SOCKS+HTTP) port, LAN access, LAN port, LAN address readout, LAN username/password   |
| Routing  | Routing mode (`rules` / `global` / `direct`), bypass mainland China, bypass LAN/private, block ads, block QUIC, custom rules |
| DNS      | DNS strategy, local resolver, remote resolver, FakeDNS with IPv4/IPv6 pools                                                  |
| TUN      | Enable TUN, interface name, MTU, IPv4 address, stack, auto route, strict route, auto redirect                                |
| Advanced | Sniffing, multiplex protocol / max connections / padding, TCP Fast Open, cache file                                         |

Defaults: `info` logs with timestamps; IPv6 on; mixed port `2080`; LAN off at
`2090`; routing mode `rules`; bypass China and private networks on; ads and QUIC
off; no custom rules; DNS strategy `prefer_ipv4` with empty resolvers; FakeDNS
off (`198.18.0.0/15`, `fc00::/18`); TUN off (`cloak0`, MTU `1500`,
`172.19.0.1/30`, stack `mixed`, auto route on, strict route and auto redirect
off); sniffing on; mux off (`h2mux`, 4 connections, padding off);
TCP Fast Open and cache file off.

With LAN access enabled, the General tab also shows a read-only **LAN address**
row directly below the port field: a single `MIXED <LAN IP>:<port>` chip. While
sing-box is running it shows the port the core actually bound
(`ProxyCoreStatus.lan_socks_port`), which can differ from the configured value
when the preferred port was busy; while the core is stopped it shows the
configured `lan_port`. If the machine's LAN address cannot be detected, the chip
shows "LAN IP" and a hint asks for its network IP instead.

Validation runs before any write:

- log level and routing mode must be one of the listed values;
- mixed and LAN ports must be non-zero and different;
- custom rules are `<domain-or-ip> <direct|proxy|block>`, one per line, with `#`
  comments allowed;
- DNS strategy must be listed, and a non-empty resolver must be an IP, `IP:port`,
  or a supported DNS URL;
- with FakeDNS enabled, both pools must be IPv4/IPv6 CIDR respectively;
- with TUN enabled, the name must have no spaces, MTU must be 576–9000, the
  address must be an IPv4 CIDR, and the stack must be listed;
- the multiplex protocol must be listed and the connection count must be
  1–1024.

`save` validates first and then writes all 36 keys, so a partially saved state is
impossible. `load` filters corrupt stored values back to their defaults instead
of failing. The panel rebuilds `SingBoxSettings` on each `onchange`, saves it,
and reports a status message: "Saved and applied" when a running sing-box core
was restarted, "Saved" when the values will apply at the next start, and the
restore outcome when a restart failed.

## Test config

For sing-box, `sing_box_config::prepare_for_test` builds a minimal config instead
of reusing the runtime one:

- only the tested node is emitted (tagged `proxy`) plus a `direct` outbound; the
  requested node is selected directly from the subscription (falling back to the
  first supported node when no node is specified) without materializing every
  candidate outbound;
- one `mixed` inbound on the temp port, with `route.final = proxy`;
- DNS is reduced to a single `local` server, and TUN, LAN, routing rules,
  sniffing, and the Clash API are not generated;
- the outbound options that change the real connection are still applied: TCP
  Fast Open and mux, only on the TCP outbound types that accept them (AnyTLS
  rejects `tcp_fast_open`, and Hysteria2/TUIC are QUIC-based).

This keeps a 30-way concurrent test from each loading geo rule-sets or requiring
TUN privileges, while still failing on nodes whose real handshake or mux settings
do not work.
