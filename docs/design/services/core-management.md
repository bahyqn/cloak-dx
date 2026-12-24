# Service: core-management

Implementation: `src/services/core_manager.rs` and
`src/services/geo_assets.rs`. The Settings → Core Management page drives it; see
[Settings](../pages/settings.md#core-management).

## Core binaries

- The app does not embed any engine; it downloads the official **Xray-core**,
  **sing-box** or **mihomo** binary from GitHub Releases and runs it as a child
  process. Xray and sing-box ship `.zip` / `.tar.gz` archives; mihomo publishes a
  single gzip-compressed executable (`mihomo-linux-<arch>-<tag>.gz`).
- Installed binaries live under
  `$XDG_DATA_HOME/cdx/cores/<engine>/<channel>/<version>/<binary>`, organized
  by engine / channel / version (see the
  [overview](../overview.md#data-directory)).
- At least one version of the selected engine must be installed before a core can
  start. The core resolves the selected installation of that engine, otherwise
  its first installation.
- The Proxies header only offers engines that have an installed binary, because
  selecting one without a binary could not start a core.
- Main-channel downloads always include one app-pinned **built-in default** per
  engine — Xray-core `v26.12.22`, sing-box `v1.14.10`, and mihomo `v1.19.35` — at
  the top of the version list (displayed in the select as
  `vX.Y.Z · Built-in default`, keeping the version visible). The pinned URL is
  synthesized from the same official asset naming rules as
  dynamic releases and is retained even when GitHub returns newer versions, an
  offline cache is loaded, or a refresh fails. It is selected by default so a
  known-good release can always be installed to roll back from an upstream
  update that no longer starts. Preview releases have no pinned default.

## Geo assets

- Shared geodata lives under `$XDG_DATA_HOME/cdx/geo/`.
- Xray reads the `.dat` files through `XRAY_LOCATION_ASSET`; sing-box reads the
  SagerNet `.srs` rule-sets by absolute path from the generated config; mihomo
  uses the same `geosite.dat` / `geoip.dat` files as Xray through its `-d`
  home directory with `geodata-mode: true` (startup creates `GeoIP.dat` /
  `GeoSite.dat` aliases for case-sensitive filesystems). Each engine ignores the
  other engine's files.
- Downloads are optional. When the relevant files are missing, rules that depend
  on geodata are skipped automatically instead of causing the core to fail to
  start. This is a known limitation (see [limitations](../limitations.md)).

The start flow that consumes these binaries is in
[proxy-core](proxy-core.md#startup-entry-and-full-flow).
