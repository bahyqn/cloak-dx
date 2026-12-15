# Page: Subscribes

The Subscribes page manages subscriptions: adding and editing them, automatic and
manual refresh, node counts, and traffic information.

## Services used

- [subscription](../services/subscription.md) — parsing, refresh identity,
  automatic refresh loop, update-through-proxy preference.
- [storage](../services/storage.md) — subscription rows and `data_revision`.
- [core-management](../services/core-management.md) — engine installations
  required before a subscription can run.

## Behavior

- Subscriptions added, edited, or deleted here are picked up by the background
  updater without restarting the app, because the loop re-reads the database on
  every pass.
- **Update Now** performs the same `refresh_subscription` as the automatic loop.
- `auto_update` is on by default for a new subscription. A subscription is due
  when it is enabled, has a URL, and `last_updated` is missing, unparseable, or at
  least `update_interval` hours old. A failed attempt leaves `last_updated`
  unchanged and is retried after 5 minutes instead of every minute.
- A successful refresh bumps `data_revision`, so the Subscribes, Proxies and
  Dashboard pages reload the new node list immediately.
- Refreshing only rewrites `raw_config`, traffic metadata and node counts in
  SQLite. It never regenerates or restarts the running core and never touches the
  system proxy, so the node carrying the current connections keeps working. New
  nodes become selectable right away; a node the provider removed stays connected
  until the user switches away.
- The page reports node counts and traffic metadata from the subscription. The
  refresh results and failures are written to the app log under the
  `Subscriptions` target (see [logging](../services/logging.md)).

## Update through the proxy

Settings → General → **Preferences** holds the **Update through the proxy**
switch (`app_settings.subscription_update_via_proxy`, unset means on). When it is
on and a core is running, both the automatic loop and the manual refresh use the
core's SOCKS port (`socks5h://127.0.0.1:<socks_port>`); when the core is stopped
or the switch is off, the download goes out directly.
