# Save, restart, and effective matrix

| Setting category                                 | Save to DB | Requires core restart to take effect | Notes                                                                                                                   |
| ------------------------------------------------ | ---------- | ------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| Log level                                        | Yes        | Yes                                  | All engines read config only at startup                                                                                 |
| Mux / XUDP / UDP443                              | Yes        | Yes                                  | Xray: mux / XUDP / UDP443; sing-box: multiplex / TFO                                                                    |
| Test concurrency                                 | Yes        | **No**                               | Xray only; not part of the Xray config                                                                                  |
| Local SOCKS/HTTP ports                           | Yes        | Yes                                  | Xray uses a SOCKS+HTTP pair; sing-box and mihomo use one mixed port. Preferred on next startup; a free port is chosen if occupied |
| LAN on/off / credentials                         | Yes        | Yes                                  |                                                                                                                         |
| Routing / bypass / ads / QUIC                    | Yes        | Yes                                  |                                                                                                                         |
| Domain strategy                                  | Yes        | Yes                                  |                                                                                                                         |
| Local / remote DNS                               | Yes        | Yes                                  |                                                                                                                         |
| FakeDNS                                          | Yes        | Yes                                  | Only effective when TUN is enabled                                                                                      |
| IPv6                                             | Yes        | Yes                                  |                                                                                                                         |
| TUN on/off and parameters                        | Yes        | Yes                                  | Auto-rollback on failure                                                                                                |
| Sniffing                                         | Yes        | Yes                                  |                                                                                                                         |
| Fragment                                         | Yes        | Yes                                  |                                                                                                                         |
| TUN permission                                   | No         | No                                   | Directly modifies binary capabilities                                                                                   |
| System proxy toggle                              | No         | No                                   | Updates GNOME settings immediately                                                                                      |
| Theme / language / Service Access / IP check site / Hide Timeout / Restart after unlock | Yes        | No                                   | UI preferences                                                                                                          |
| Subscription update via proxy                    | Yes        | No                                   | Only changes the download route; auto refresh never restarts the core                                                   |

When the core is not running: all settings are saved only; no core startup
occurs.

sing-box and mihomo follow the same rule with one difference: there is no
test-concurrency exception, so every saved change restarts a running sing-box
or mihomo core. Saving one engine's settings while another is running stores
them only, and selecting a different engine stops the running core, so the
panels never apply changes to each other's process. Switching the engine in
Core Management stops the current core and saves its node under that engine,
but does not start the other engine until the user presses Start; the
equivalent selector in the Proxies header restarts it automatically when a
core was running.

The per-engine save/apply flows are documented in
[xray-core](services/xray-core.md), [sing-box](services/sing-box.md) and
[mihomo](services/mihomo.md); the settings page is documented in
[Settings](pages/settings.md).
