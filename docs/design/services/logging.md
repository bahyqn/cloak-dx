# Service: logging

Implementation: `src/services/app_log.rs` for application logging; proxy-core
logs are captured by [proxy-core](proxy-core.md).

## Application logging

- The app writes categorized log entries to the app log, with targets such as
  `Subscriptions` (automatic and manual refresh results). The Logs page shows
  them together with the core log tail; see [Logs](../pages/logs.md).
- Application logging is independent of proxy-core logging.

## Proxy-core logging

- Proxy core stdout/stderr is captured in memory by `CoreLog`; no log file is
  created under `runtime/`. The main core's buffer is retained after it stops
  so the Logs page can still show its last output.
- The Logs page reads only the last 500 lines, capped at 256 KiB.
- On startup failure, the app reads the tail of the captured output, strips ANSI
  color/control sequences and NUL padding, and attaches it to the error
  (see [proxy-core](proxy-core.md#stop-and-error-handling)).
- Temporary test cores use the same in-memory capture, so they create no test
  log files either.
- On startup, obsolete `runtime/<engine>.log` files and unique
  `runtime/*-test-<pid>-...` files left by older builds are removed; the fixed
  reusable test configs are not touched.

The data directory layout is in the [overview](../overview.md#data-directory).
