# Service: session-lock

Implementation: `src/services/session_lock.rs`.

**Restart after unlock** (default off) is stored as `xray_restart_on_unlock`.
The app-side watcher in `src/services/session_lock.rs` polls the session's
`LockedHint` through `loginctl show-session <id> -p LockedHint --value`, falling
back to GNOME ScreenSaver's `GetActive` D-Bus method. On a locked → unlocked
transition, if the option is on and the running engine is Xray, it reloads the
core with the same subscription and node (`reload_running_subscription`), so the
TUN device, routes and listeners are rebuilt. It never starts a stopped core and
never touches sing-box. The option is not part of the generated config, so
toggling it does not restart the core.

The options table entry lives in [xray-core](xray-core.md#general); the
persistence/restart classification is in the
[configuration matrix](../configuration-matrix.md). The UI toggle is on the
Settings page ([Settings](../pages/settings.md)).
