# Service: mihomo

mihomo config generation lives in `src/services/mihomo_config.rs`; its
settings structure, validation and persistence live in
`src/services/mihomo_settings.rs`. The core process that runs the generated
config is owned by [proxy-core](proxy-core.md); node keys and subscription
formats come from [subscription](subscription.md).

## Runtime

When `selected_engine = "mihomo"`, `start_subscription_with_engine` uses
`mihomo_config::prepare_with_settings` and writes a Clash YAML config to
`runtime/mihomo-config.yaml`. The core is started as:

```text
mihomo -d <data>/geo -f runtime/mihomo-config.yaml
```

`-d` points at the shared geodata folder so the V2Fly `geosite.dat` /
`geoip.dat` files downloaded from Core Management are used with
`geodata-mode: true`. Because mihomo looks for `GeoIP.dat` / `GeoSite.dat` on
case-sensitive filesystems, the start creates capitalized aliases (symlinks on
Unix) next to the lowercase files when they are missing. Temporary test cores
reuse one fixed `runtime/mihomo-test-home/` directory so repeated tests do not
create a growing set of `mihomo-home-*` directories. Legacy per-run test files
are cleaned on startup.

Operational differences from the other engines:

- **One mixed inbound.** `mixed-port` listens on `127.0.0.1`; LAN access is a
  second `mixed` listener in `listeners` bound to `0.0.0.0` on the configured
  LAN port. Both ports are reported through `ProxyStatus` the same way sing-box
  reports its mixed ports.
- **Clash-first subscription handling.** Clash YAML `proxies:` entries are
  passed through as-is (with the `name` replaced by the internal tag); proxy
  URI lists and JSON configs are translated into Clash proxy entries. Nodes
  mihomo cannot dial from those formats are filtered out by
  `filter_nodes_for_engine` and skipped by the builder.
- **Hot switching uses the Clash API.** With an API port, every node is emitted
  as a proxy tagged `cloak-node-N` inside the `proxy` select group. The group's
  member list starts with the selected node, and after the API port is up the
  start applies the same node with `PUT /proxies/proxy` so a cached
  `store-selected` choice cannot override the app's persisted selection. Later
  clicks reuse that call. The Clash API listens on `127.0.0.1:<api_port>`
  (`external-controller`).
- **Traffic statistics come from `GET /connections`.** `uploadTotal` /
  `downloadTotal` are sampled over time by the shared compact HTTP client,
  which also unwraps chunked responses.
- **Rules always run in Clash `rule` mode.** The app's `rule` / `global` /
  `direct` routing mode is expressed through the generated rules list
  (`MATCH,proxy` or `MATCH,DIRECT`) so the `proxy` select group stays in charge
  and hot switching keeps working in every mode.
- **Sniffer, DNS and TUN** are optional config blocks driven by the mihomo
  settings panel. Geo rules (`GEOSITE`/`GEOIP`, ad blocking) are emitted only
  when the corresponding `.dat` files exist.
- **No full-config passthrough.** YAML `proxy-groups`, `rules`, `dns` and `tun`
  from the subscription are not copied; routing/DNS/TUN come from
  `MihomoSettings`.

## Settings

mihomo options are stored under their own `mihomo_*` keys and are independent
of `XraySettings` and `SingBoxSettings`. Saving changes restarts a running
mihomo core through `mihomo_settings::apply_settings`; saving while another
engine (or nothing) is running stores the values for the next mihomo start.

| Tab      | Generated config                                                                                                                                                                                        |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| General  | `log-level`, `ipv6`, `mixed-port`, `listeners` (LAN mixed inbound)                                                                                                                                      |
| Routing  | `rules` built from the routing mode, bypass China/private, ad and QUIC blocking, custom rules; `proxy-groups` selector                              |
| DNS      | `dns.enable`, `enhanced-mode` (`fake-ip`/`redir-host`), `fake-ip-range`, `nameserver`, `proxy-server-nameserver`, `nameserver-policy`              |
| TUN      | `tun.enable`, `stack`, `device`, `mtu`, `auto-route`, `auto-detect-interface`, `strict-route`, `dns-hijack`                                                                                         |
| Advanced | `sniffer`, `profile.store-selected`                                                                                                                                                                    |

Defaults: `info` logs; IPv6 on; mixed port `2080`; LAN off at `2090`; routing
mode `rule`; bypass China and private networks on; ads and QUIC off; no custom
rules; empty DNS resolvers (system); FakeDNS off (`198.18.0.0/15`, `fc00::/18`);
TUN off (`cloak0`, MTU `1500`, stack `mixed`, auto route and auto detect
interface on, strict route off); sniffing on; store-selected off.

Validation mirrors sing-box: listed log level/routing mode/stack, non-zero and
distinct ports when LAN is enabled, custom-rule syntax, DNS server syntax,
CIDR pools when FakeDNS is enabled, TUN name/MTU/stack when TUN is enabled.

## Test config

`mihomo_config::prepare_for_test` emits only the tested proxy named `proxy`, a
minimal system DNS section, `profile.store-selected/store-fake-ip` disabled,
and `MATCH,proxy`. TUN, LAN, rules, sniffer and the Clash API are omitted. The
requested node is selected directly (falling back to the first supported node
when no node is specified) without building every candidate proxy.
