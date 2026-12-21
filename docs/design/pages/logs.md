# Page: Logs

The Logs page shows application logs together with the tail of the proxy-core
log.

## Services used

- [logging](../services/logging.md) — application log entries, in-memory core
  log and tail limits.
- [proxy-core](../services/proxy-core.md) — captures core stdout/stderr in
  memory; no core log file is written.

## Behavior

- Application entries and the core log are displayed together; application
  entries are categorized by target (for example `Subscriptions`).
- The page reads only the last 500 lines of the core log, and at most 256 KiB.
- The core log is the in-memory capture of the current run (or the last run
  before the core stopped), so the page shows the current session rather than
  history from previous launches.
- Temporary test-core output is captured in memory only and is not shown.
- Startup errors shown elsewhere include the core log tail with ANSI
  color/control sequences and NUL padding stripped; that behavior is owned by
  [proxy-core](../services/proxy-core.md#stop-and-error-handling).
