# Service: system-proxy

Implementation: `src/services/system_proxy.rs`.

- Enabled by default (`system_proxy = true` in `ProxyCoreService::new`), and it
  is **not persisted**; after app restart, it returns to enabled.
- When the core starts, if the system proxy toggle is on and **TUN is off**, the
  app modifies GNOME `gsettings`:
  - `org.gnome.system.proxy mode = manual`
  - `use-same-proxy = false`
  - HTTP / HTTPS / FTP point to `127.0.0.1:<http_port>`
  - SOCKS points to `127.0.0.1:<socks_port>`
- Before modifying them, the original values are saved to
  `runtime/system-proxy-backup.json`; if writing fails, the app immediately
  tries to restore them.
- When the core stops, the window closes, or the core process exits on its own,
  it tries to restore the backup and delete the backup file.
- TUN mode does not set the system proxy because TUN already takes over system
  traffic; stacking them would add an extra hop.
- Only Linux + GNOME is supported at the moment. Other platforms return an
  error.
- System proxy failures do not cause the core startup to fail; the error is
  shown as `ProxyCoreStatus.warning` on the Dashboard.

The core lifecycle that calls this is documented in [proxy-core](proxy-core.md).
The toggle is surfaced by the Dashboard ([Dashboard](../pages/dashboard.md)) and
applied immediately through `set_system_proxy_enabled`; it is not part of the
engine settings and does not restart the core (see the
[configuration matrix](../configuration-matrix.md)).
