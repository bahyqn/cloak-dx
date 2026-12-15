# Service: logging

Implementation: `src/services/app_log.rs` for application logging; proxy-core
logs are captured by [proxy-core](proxy-core.md).

## Application logging

- The app writes categorized log entries to the app log, with targets such as
  `Subscriptions` (automatic and manual refresh results). The Logs page shows
  them together with the core log tail; see [Logs](../pages/logs.md).
- Application logging is independent of proxy-core logging.

## Proxy-core logging

- The main core's stdout/stderr is redirected to
  `runtime/<engine>.log` (`xray.log` or `sing-box.log`), and the core truncates
  that file on startup.
- The Logs page reads only the last 500 lines, capped at 256 KiB.
- On startup failure, the app reads the tail of the engine log, strips ANSI
  color/control sequences and NUL padding, and attaches it to the error
  (see [proxy-core](proxy-core.md#stop-and-error-handling)).
- Temporary test cores write their own
  `runtime/<engine>-test-<pid>-<nanos>-<seq>.log` files, which are deleted with
  the temp config.

The data directory layout is in the [overview](../overview.md#data-directory).
