# Key code index

| Feature                                                                                 | File                                                                                 |
| --------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| Core lifecycle, engine selection, startup/stop/switching, TUN permission, traffic stats | `src/services/proxy_core.rs`                                                         |
| Xray config generation, routing, DNS, FakeDNS, TUN, balancer                            | `src/services/xray_config.rs`                                                        |
| Settings structure, validation, persistence, restart detection                          | `src/services/xray_settings.rs`                                                      |
| sing-box config generation, selector group, routing, DNS, TUN, `.srs` rules             | `src/services/sing_box_config.rs`                                                    |
| sing-box settings structure, validation, persistence                                    | `src/services/sing_box_settings.rs`                                                  |
| Subscription parsing, node key, base64, country flags                                   | `src/services/subscription_manager.rs`                                               |
| Automatic subscription refresh, due check, failure backoff                              | `src/services/subscription_updater.rs`                                               |
| Core download, version list, geo data                                                   | `src/services/core_manager.rs`, `src/services/geo_assets.rs`                         |
| GNOME system proxy                                                                      | `src/services/system_proxy.rs`                                                       |
| Screen-lock recovery watcher                                                            | `src/services/session_lock.rs`                                                       |
| Latency / speed / Google exit                                                           | `src/services/proxy_test.rs`                                                         |
| DNS Leak, IPPure, IP check-site provider                                                | `src/services/network_test.rs`                                                       |
| Service Access                                                                          | `src/services/service_access.rs`                                                     |
| Database schema, node test results, per-engine node selection                           | `src/services/database.rs`                                                           |
| Network page                                                                            | `src/components/network.rs`                                                          |
| Proxy Nodes page, test scheduling                                                       | `src/components/proxies.rs`                                                          |
| Settings UI, preferences card                                                           | `src/components/settings/xray_settings.rs`, `src/components/settings/preferences.rs` |
| sing-box settings UI                                                                    | `src/components/settings/sing_box_settings.rs`                                       |
| Dashboard connection cards / mode toggles / connectivity tests                          | `src/components/dashboard/`                                                          |
| App-level state and result ownership                                                    | `src/app.rs`                                                                         |
