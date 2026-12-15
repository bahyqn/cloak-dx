# Service: core-management

Implementation: `src/services/core_manager.rs` and
`src/services/geo_assets.rs`. The Settings → Core Management page drives it; see
[Settings](../pages/settings.md#core-management).

## Core binaries

- The app does not embed either engine; it downloads the official **Xray-core**
  or **sing-box** binary from GitHub Releases and runs it as a child process.
- Installed binaries live under
  `$XDG_DATA_HOME/cloak-dx/cores/<engine>/<channel>/<version>/<binary>`, organized
  by engine / channel / version (see the
  [overview](../overview.md#data-directory)).
- At least one version of the selected engine must be installed before a core can
  start. The core resolves the selected installation of that engine, otherwise
  its first installation.
- The Proxies header only offers engines that have an installed binary, because
  selecting one without a binary could not start a core.

## Geo assets

- Shared geodata lives under `$XDG_DATA_HOME/cloak-dx/geo/`.
- Xray reads the `.dat` files through `XRAY_LOCATION_ASSET`; sing-box reads the
  SagerNet `.srs` rule-sets by absolute path from the generated config. Each
  engine ignores the other engine's files.
- Downloads are optional. When the relevant files are missing, rules that depend
  on geodata are skipped automatically instead of causing the core to fail to
  start. This is a known limitation (see [limitations](../limitations.md)).

The start flow that consumes these binaries is in
[proxy-core](proxy-core.md#startup-entry-and-full-flow).
