# Service: network-test

`src/services/network_test.rs` implements the Network page's probes: Google
Exit, IP check (IPPure), and DNS Leak. Service Access is a separate service
([service-access](service-access.md)); latency/speed tests are in
[proxy-test](proxy-test.md). Probe entry points and results are consumed by the
Network page ([Network](../pages/network.md)), the Dashboard's Test All, and the
Failover group test.

All probes connect through the current core's SOCKS endpoint
(`socks5h://127.0.0.1:<port>`): the running core for the active node, or a
temporary core for any other node (see [proxy-core](proxy-core.md)).

`NodeProbe` owns the SOCKS port for a target. A node target starts its
temporary core lazily through an `Arc<OnceLock<...>>`; cloned probes for the same
node share that one core instead of spawning one per check. The core is kept
alive inside the probe until all checks finish, so a Test All run reuses one
temporary core for Google Exit, IP check, DNS leak, Service Access and Google
Ping instead of starting up to five processes for the same node.

## Google Exit

Implementation: `network_test::test_google_exit` → `proxy_test::probe_google_exit`.

- Accesses the selected core through the SOCKS client: the running core for the
  active node, a temporary core for any other node.
- Runs in parallel:
  - Google Search page location footer / "my location" answer card;
  - YouTube page country judgment from Google;
  - Redirected country domain when accessing `https://www.google.com/` (for
    example `google.com.hk`);
  - Cloudflare `cdn-cgi/trace` to obtain the exit IP;
  - `ipwho.is` as a fallback for exit IP and geolocation.
- Country priority: Google redirect country > YouTube country > Search answer
  card.
- City / region is used only when it matches the country determined by Google;
  the region returned by the Google footer is preserved as an exception because
  it reflects Google's own GeoIP result.
- This is a best-effort probe: if geolocation services fail, the latency test
  still returns normally.

Result fields: exit IP, Google country, city/region. Card rendering is described
in [Network](../pages/network.md#google-exit).

## IP check (IPPure)

The detection site is selected in `app_settings.ip_check_provider`. Only
**IPPure** is implemented today; additional sites can be added to
`network_test::IpCheckProvider::ALL` without changing the page layout. The
choice is used by the Network page, the Dashboard's Test All, the Failover
group test, and the Proxy Nodes **IP Check** batch action.

Implementation: `network_test::test_ip_check` → `network_test::test_ippure`.

- First obtains the exit IP via Cloudflare trace.
- Requests IPPure in sequence:
  - `/api/info/ip-basic/<ip>`: ASN, organization, country, city,
    is-residential, etc.;
  - `/api/info/ip-risk/<ip>`: risk score (best effort);
  - `/api/info/asn/botclass/<asn>`: human / bot ratio (best effort).
- IPPure uses a signature challenge:
  - The first request returns response headers `x-k` (signature key) and `x-t`
    (timestamp);
  - The second request sends `x-k` and `x-t: <stamp>-<signature>`;
  - The signature algorithm is HMAC-SHA256(key, `GET-<url>--<stamp>`);
  - The two requests must use the same TCP connection, which is preserved via
    the reqwest connection pool.
- Risk score (0–100):
  - 0–15: extremely clean
  - 16–25: clean
  - 26–40: neutral
  - 41–50: mild risk
  - 51–70: moderate risk
  - 71–100: extremely risky
- IP type:
  - `isp` or residential mark: residential IP
  - `hosting` / `business`: colocation/server IP
  - `enterprise`: business broadband
  - `education`: education IP
  - `government`: government IP
- Address nature: `is_broadcast = true` shows "broadcast IP," otherwise "native
  IP."
- Result fields also include WARP flag, ASN, location, and human/bot ratio.
- The same result is published to the Proxies card's human/bot row and persisted
  in `node_test_results.human_ratio` / `bot_ratio`, and the risk coefficient is
  persisted in `node_test_results.risk_score`, so testing from the Network page
  (or the Dashboard's Test All, a failover group test, the Proxy Nodes IP Check
  batch action, or the background failover cycle) updates the Proxies page
  immediately and survives a restart. See [storage](storage.md).

Card rendering (score meter, badges, detection-site select) is described in
[Network](../pages/network.md#ip-check-ippure).

## DNS Leak

Implementation: `network_test::test_dns_leak`.

- Provides two detection sites:
  - **ipleak.net** (default)
  - **BrowserLeaks**
- All probe domains are resolved through the current core's SOCKS (`socks5h`),
  so the detection sites see the actual resolver being used by that proxy
  connection.
- ipleak.net:
  - Generates a 40-character session;
  - Concurrently requests 3 endpoints: `<session>-<1..3>.ipleak.net/dnsdetection/`;
  - Merges the returned resolvers;
  - Uses `ipleak.net/json/<ip>` to supplement country, location, and
    organization.
- If ipleak.net does not return any resolvers (for example, the resolver returned
  a wildcard cache for `*.ipleak.net`), it falls back to BrowserLeaks and marks
  the result with `fallback = BrowserLeaks`.
- BrowserLeaks:
  - Two random IPv4 subdomains `*.dns4.browserleaks.net`;
  - One random IPv6 subdomain `*.dns6.browserleaks.net`;
  - Aggregates by resolver IP.
- Detection rules depend on the "exit country":
  - Exit country is taken from Google Exit first;
  - next from IPPure;
  - finally inferred from the current node name (flag emoji, region name, or
    country code).
- Result logic:
  - Unknown exit country → `Mixed` (cannot determine);
  - All resolvers lack geolocation → `Mixed`;
  - All resolvers with geolocation match the exit country → `Protected`;
  - Any resolver with geolocation differs from the exit country → `Leaking`.
- The UI displays resolver IP, country, location, organization, and a result
  banner.
- The Dashboard DNS row reads the same result:
  - `Protected` → `Safe (No Leak)` / `Clean`
  - `Mixed` → `Unknown` / `Unknown`
  - `Leaking` → `Leaking` / `Polluted`

Rendering is described in [Network](../pages/network.md#dns-leak).

## Result sharing and concurrency

- Every check's progress is recorded per node in `SharedTestResults::running`;
  the top button combines the selected node's checks into a single "any running"
  state.
- The `run_*` functions use `spawn_forever` and write into the app-scoped
  per-node store, so a finished result is never attributed to the node currently
  on screen by accident: the node key is captured when the check starts.
- Results are retained in memory per node and replaced only when that node's
  next test of the same check completes.
- Result reset logic lives in `src/app.rs` and is triggered by `data_revision`:
  changing the subscription or the active engine clears the store; changing the
  selected node does not.
- The in-memory store and its persistence are documented in
  [storage](storage.md).
