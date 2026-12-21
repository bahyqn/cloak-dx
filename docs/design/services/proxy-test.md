# Service: proxy-test

`src/services/proxy_test.rs` implements latency, Google-exit probing, download
speed, and node-switch reachability probes. Every latency/speed test starts a
temporary core per node through [proxy-core](proxy-core.md); the generated test
config is engine-specific and documented in
[xray-core](xray-core.md#test-config), [sing-box](sing-box.md#test-config) and
[mihomo](mihomo.md#test-config).

## Latency test

`proxy_test::test_latency`:

1. Starts a temporary core for that node.
2. Creates a reqwest client with `socks5h://127.0.0.1:<temp_socks>`, with a
   per-node timeout of 10 seconds.
3. Starts a Google Exit probe at the same time (to save one core startup while
   doing the latency request in parallel).
4. Sends **4** sequential `GET https://www.gstatic.com/generate_204` requests:
   - Each single request has a 4-second timeout;
   - Only successful responses with status code 2xx are counted in the sample;
   - The time of each request is recorded.
5. Calculates:
   - `milliseconds` = average of successful samples (integer milliseconds);
   - `packet_loss_percent` = `(4 - success_count) * 100 / 4`;
   - If all 4 requests fail, it returns the last error.
6. The Google Exit result is returned together as
   `LatencyTestResult.google_exit`; a failed exit probe does not affect the
   latency result.
7. The temporary core is dropped at the end of the function, and the process is
   cleaned up.

Why `gstatic` 204: it is much faster than the Google home page, which may exceed
10 seconds on some nodes.

## Download-speed test

`proxy_test::test_speed`:

1. Starts a temporary core for that node.
2. Creates a SOCKS client with a total timeout of 30 seconds.
3. Requests:

   ```text
   https://speed.cloudflare.com/__down?bytes=26214400
   ```

4. Streams the response chunks and stops when any condition is met:
   - **8 seconds** of sampling time has elapsed;
   - **25 MiB** has been downloaded;
   - The server finishes the response;
   - A read error occurs (if data has already been read, the downloaded amount
     is preserved).
5. Calculates the download rate:

   ```text
   download_MiB_per_s = downloaded_bytes / 1_048_576 / elapsed_seconds
   ```

6. Upload test (best effort):
   - `POST https://speed.cloudflare.com/__up`;
   - Request body is 1 MiB of zero bytes;
   - Reads the full response;
   - Calculates MiB/s.
   - If upload fails, `upload_mbps = None` and the whole speed test does not
     fail.
7. IPPure classification (best effort), through the same temporary core:
   - `network_test::test_ippure(socks_port)` resolves the exit IP, its ASN and
     the ASN's human/bot traffic split;
   - it runs after the throughput samples so its traffic cannot skew them;
   - a failure leaves `human_ratio` / `bot_ratio` / `risk_score` empty and does
     not fail the speed test.
8. Quality grades (both sites, best effort):
   - before the throughput phase, sends 10 zero-byte probes, 50 ms apart, for
     idle latency and jitter (mean absolute consecutive difference);
   - while download/upload run, side probes every 100 ms measure loaded latency;
     `loadedLatencyIncrease = max(0, median(loaded) - median(idle))`;
   - Cloudflare probes `https://speed.cloudflare.com/__down?bytes=0`;
     Speedtest.net probes `size=0` on the selected server's `/download` endpoint;
   - **Cloudflare** applies its AIM thresholds and point values to produce
     **streaming**, **gaming** and **RTC** grades;
   - **Speedtest.net** produces four grades — **Browsing**, **Gaming**,
     **Streaming** and **Video call** — using the same
     latency/jitter/loaded-latency/download/upload point values. Because Ookla
     does not publish an open scoring algorithm, the sum thresholds are:
     Browsing `[20,35,50,70]`, Gaming `[10,20,35,45]`, Streaming `[15,30,50,65]`,
     Video call `[20,35,50,70]` (Bad/Poor/Average/Good/Great);
   - packet loss is not measured over HTTP and contributes 0 points; a missing
     upload also contributes 0 to the video-call score;
   - the grades live in `SpeedTestResult.quality` as a site-tagged enum, and the
     Network Speed Test card renders three (Cloudflare) or four (Speedtest.net)
     5-star rows.
9. The temporary core is cleaned up after `Drop`.

Design intent:

- It does not use "download the full 25 MiB" as the success condition, because
  slow nodes would time out before reporting anything;
- A fixed 8-second sampling window still yields meaningful throughput on slow
  nodes;
- The 25 MiB cap prevents extremely fast nodes from downloading too much data
  within 8 seconds.

## Switch reachability probe

`proxy_test::probe_switched_node` runs after a live node switch through the
running core's SOCKS inbound: two requests to
`https://www.gstatic.com/generate_204`, four seconds each. It measures the
connection the user actually gets, unlike the temporary-core tests on the node
cards. The switch flow that consumes it is documented in
[proxy-core](proxy-core.md#switching-when-the-user-clicks-a-node).

## Speed-test concurrency control

Setting: **Node Testing → Test concurrency**

- Default: 15;
- Range: 1–30;
- Read once at the start of each run;
- `worker_count = min(node_count, concurrency).max(1)`;
- Each worker is a separate OS thread, and internally creates
  `tokio::runtime::Builder::new_current_thread()`;
- All workers take nodes from a shared `VecDeque`;
- Results are sent back to the UI thread through an `std::sync::mpsc` channel;
- Each node under test still starts its own temporary core, so concurrency
  directly determines the number of core processes that exist simultaneously;
  this is the main memory bound during an all-nodes run. Network-page checks on
  the same node share one probe core through `NodeProbe` rather than starting
  another process per check.

This setting does **not** enter the generated core config, so saving it does not
restart the main core (see the [configuration matrix](../configuration-matrix.md)).

## Result persistence

Persistence and display rules for latency, speed and exit results are documented
in [storage](storage.md) and [Proxy Nodes](../pages/proxies.md#result-display).
