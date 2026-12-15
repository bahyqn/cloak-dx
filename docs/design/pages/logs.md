# Page: Logs

The Logs page shows application logs together with the tail of the proxy-core
log.

## Services used

- [logging](../services/logging.md) — application log entries, core log file and
  tail limits.
- [proxy-core](../services/proxy-core.md) — writes `runtime/<engine>.log` and
  truncates it on startup.

## Behavior

- Application entries and the core log are displayed together; application
  entries are categorized by target (for example `Subscriptions`).
- The page reads only the last 500 lines of the core log, and at most 256 KiB.
- The main core truncates its log on startup, so the page shows the current run
  rather than the full history.
- Temporary test-core logs are not shown; they are deleted with their temp
  config.
- Startup errors shown elsewhere include the core log tail with ANSI
  color/control sequences and NUL padding stripped; that behavior is owned by
  [proxy-core](../services/proxy-core.md#stop-and-error-handling).
