# Known limitations and current implementation status

1. **Only one main core can run at a time.** Starting a new subscription stops
   the old core first.
2. **`tun_stack` is saved but not written to the Xray config.** Xray TUN
   currently uses the built-in network stack.
3. **Full Xray JSON subscriptions do not support hot-switching.** Clicking a node
   card restarts the core, but the config contents do not change.
4. **Speed-test results are persisted per site.** Download / upload (MiB/s) and
   Cloudflare's AIM grades live in `node_speed_results`, keyed by node, engine
   and provider; a failed run removes only that provider's row. The IPPure
   human/bot ratios stay in `node_test_results`.
5. **System proxy support is Linux + GNOME only.**
6. **Geo rules depend on manually downloaded geodata.** When the relevant files
   are missing (`geosite.dat` / `geoip.dat` for Xray and mihomo,
   `geosite-cn.srs` and friends for sing-box), those rules are skipped instead
   of erroring.
7. **TUN capability is tied to the specific binary file.** After updating the
   core, the permission must be re-granted.
8. **DNS Leak detection is heuristic**: it compares resolver country to exit
   country; when geolocation is unknown, only `Mixed` can be reported.
9. **Network checks depend on third-party services** (Google, Cloudflare,
   ipwho.is, IPPure, ipleak.net, BrowserLeaks). If those services are
   unreachable, the checks fail but the proxy itself is unaffected.
10. **The temp core for full JSON subscriptions only rebinds ports** (Xray only).
    If the subscription itself includes TUN or other special inbounds, the temp
    core may require extra conditions; it does not remove those inbounds
    automatically.
11. **Mux / fragment logic is still appended for full Xray JSON subscriptions**,
    but the subscription's own `dialerProxy` takes precedence.
12. **Port settings are preferred values**; the actual startup port may change
    if blocked, and the UI and system proxy always use the actual port.
13. **Each engine keeps its own last node.** Switching engines saves the running
    node under the old engine and restores the new engine's saved node, falling
    back to the legacy selection and then to the first node that engine can
    dial. Changing a subscription URL clears both engine selections.
