# Changelog

All notable changes to this project, grouped by release. Each entry records the release commit key used as the base for the next diff.

## [1.5.2] - 2026-12-26

- **Release commit:** `50fba9b6b31ec12fc94e4d0625c34bb2f81362d6`
- **Previous release commit:** `90d84dc280dc1e4ca1fdbc7ef6dafb4160cd2454`
- **Range:** `90d84dc..50fba9b` (3 commits)
- **Tag:** untagged at generation time

### Added

- Fallible Dioxus signal helpers (`SignalWriteExt::set_if_alive`, `with_mut_if_alive`, `SignalReadExt::get_if_alive`) so background tasks skip UI updates when the owning scope has already been dropped (`src/components/signal_ext.rs`, `src/components/mod.rs`).

### Fixed

- Prevented sudden application exits during testing and node switching caused by `ValueDroppedError` panics when a `spawn_forever` task wrote to a component-scoped signal after its page or card unmounted. Applied across node switching, shared speed and IP-check tests, Network service picker, Proxies engine switching and toasts, Failover group tests, dashboard connection controls and proxy mode settings, and the Xray/sing-box/mihomo settings and core-management pages (`src/components/proxies.rs`, `src/components/network.rs`, `src/components/failover.rs`, `src/components/dashboard/connection_card.rs`, `src/components/dashboard/proxy_modes.rs`, `src/components/settings/core_management.rs`, `src/components/settings/xray_settings.rs`, `src/components/settings/sing_box_settings.rs`, `src/components/settings/mihomo_settings.rs`).
- Added a 5-second SQLite `busy_timeout` in `Database::open` so overlapping application launches wait for the database lock instead of panicking with `DatabaseBusy` during startup schema checks (`src/services/database.rs`).

### Documentation / Tooling

- Recorded the v1.5.1 changelog entry and bumped the crate version to `1.5.1` (`CHANGELOG.md`, `Cargo.toml`, `Cargo.lock`), then bumped the crate version to `1.5.2` in the crash-fix commit (`Cargo.toml`, `Cargo.lock`).
- Reformatted a service category assertion in the test module without changing its behavior (`src/services/service_access.rs`).

### Commits

- `50fba9b` test: add test
- `3987554` fix: prevent dropped-signal panics from background tasks
- `7eb5441` chore(release): v1.5.1

## [1.5.1] - 2026-12-26

- **Release commit:** `90d84dc280dc1e4ca1fdbc7ef6dafb4160cd2454`
- **Previous release commit:** `04b7a49e78f495f4881d8774f29cd710fc629204`
- **Range:** `04b7a49..90d84dc` (2 commits)
- **Tag:** untagged at generation time

### Added

- Network header node switch button left of the node selector: switches to the selected node through the same helper as a Proxies card click and is disabled when the selection already matches the node the running core serves (or the subscription's saved selection while stopped) or while switching (`src/components/network.rs`, `src/components/proxies.rs`).
- Node latency in the Network header node selector: each option and the selected trigger show the node's latest latency right-aligned via the new `SelectOption::with_trailing` support in the themed dropdown (`src/components/network.rs`, `src/components/select.rs`, `assets/themes/default.css`, `docs/design/pages/network.md`).
- `ProxyCoreStatus.node_key` exposes the node key the running core is actually serving (`src/services/proxy_core.rs`).

### Changed

- Network header selector now mirrors the Proxy Nodes displayed list in the same order through the shared `displayed_proxy_nodes` / `build_proxy_node_cards` builder, including active-engine filtering, sort mode and Hide Timeout / Hide without exit toggles (`src/components/network.rs`, `src/components/proxies.rs`).
- Node switching logic (live switch, restart fallback, rollback, probing, logs and toasts) extracted into shared `switch_subscription_node`, used by both Proxies card clicks and the Network header button (`src/components/proxies.rs`, `src/components/network.rs`).
- Network header Test button keeps a fixed width between idle and Testing states so the header does not shift (`assets/themes/default.css`, `docs/design/pages/network.md`).

### Documentation / Tooling

- Updated Network and Proxies design docs for the shared selector builder, node switch button, per-node latency, fixed Test button width, and the shared speed/IP-check persistence paths (`docs/design/pages/network.md`, `docs/design/pages/proxies.md`).
- Recorded the v1.4.1 changelog entry and bumped the crate version to `1.4.1` (`CHANGELOG.md`, `Cargo.toml`).

### Commits

- `90d84dc` feat: sync network selector with proxies and show node latency
- `f04928c` chore(release): v1.4.1

## [1.4.1] - 2026-12-25

- **Release commit:** `04b7a49e78f495f4881d8774f29cd710fc629204`
- **Previous release commit:** `f9b225c80edfd99f330fd0bc639ddbe77c852db4`
- **Range:** `f9b225c..04b7a49` (1 commit)
- **Tag:** untagged at generation time

### Changed

- Pinned the built-in default Xray-core release to `v26.12.22` (`src/services/core_manager.rs`).
- Updated Xray design docs for the 26.12 flat outbound format and pinned default (`docs/design/services/xray-core.md`, `docs/design/services/core-management.md`).

### Fixed

- Fixed Xray 26.12.22 startup failure caused by the removed `settings.vnext` field: generated VLESS/VMess outbounds now use flat `settings` (`address`, `port`, user fields directly), and single-endpoint legacy `vnext` outbounds in full Xray JSON configs are migrated automatically; multi-endpoint legacy outbounds are left untouched (`src/services/xray_config.rs`).
- Subscription node parsing and sing-box translation now recognize flat Xray 26.12 VLESS/VMess outbounds while keeping the same node keys (`src/services/subscription_manager.rs`, `src/services/sing_box_config.rs`).

### Commits

- `04b7a49` fix: support Xray 26.12 flat outbound settings

## [1.3.3] - 2026-12-24

- **Release commit:** `f9b225c80edfd99f330fd0bc639ddbe77c852db4`
- **Previous release commit:** `f0c67b79e0884ea1ce4fd08d1e9302f9786fb396`
- **Range:** `f0c67b7..f9b225c` (2 commits)
- **Tag:** untagged at generation time

### Added

- Folder shortcuts in Settings → Core Management: the **Proxy core storage** and **SQLite database** rows now have a folder button that opens the corresponding directory in the desktop file manager (creating the directory first if needed), with `Open folder` Chinese/English labels and hover styling (`src/components/settings/core_management.rs`, `src/i18n/settings.rs`, `assets/themes/default.css`).
- **Network tuning guide** row in Settings → Preferences: opens a dialog with Debian commands for loading `tcp_bbr`, configuring `fq`/`bbr`, verifying the kernel settings, and keeping Xray's TCP congestion set to `bbr` (`src/components/settings/preferences.rs`, `src/i18n/settings.rs`, `assets/themes/default.css`, `docs/design/pages/settings.md`).

### Changed

- Crate version bumped to `1.3.3` (`Cargo.toml`, `Cargo.lock`).
- Refreshed locked transitive dependency versions in `Cargo.lock`.

### Documentation / Tooling

- Recorded the v1.3.2 changelog entry (`0931948`).
- Updated the `git-commit` skill with a direct-commit mode (`d-c` / `c-n`) and simplified the `changelog` skill input to a version string (`.claude/skills/`).
- Added `ui-mockups` to `.gitignore`.

### Commits

- `0931948` docs: add changelog for v1.3.2
- `f9b225c` feat: add folder shortcuts for core storage and database

## [1.3.2] - 2026-12-22

- **Release commit:** `f0c67b79e0884ea1ce4fd08d1e9302f9786fb396`
- **Previous release commit:** `6ac91d9fd4605bb177355e200bf4a1314fe15460`
- **Range:** `6ac91d9..f0c67b7` (2 commits)
- **Tag:** untagged at generation time

### Added

- Built-in pinned default core releases for each engine on the Main channel: Xray-core `v26.11.9`, sing-box `v1.14.10`, and mihomo `v1.19.35` (`src/services/core_manager.rs`). Core Management always keeps the pinned version first in the select, displays it as `vX.Y.Z · Built-in default` without hiding the version, selects it by default, and retains it after release refreshes or offline cache loads so users can roll back to a known-good core (`src/components/settings/core_management.rs`, `src/i18n/settings.rs`).
- Separate Material 3 and Material 4 themes: added `assets/themes/material3.css`, renamed the previous Material sheet to `assets/themes/material4.css`, and split the `Theme::Material` variant into `Theme::Material3` / `Theme::Material4` with `material-3`/`material3` and `material`/`material-4`/`material4` aliases (`src/theme.rs`, `assets/themes/`).

### Changed

- Crate version bumped to `1.3.2` (`Cargo.toml`).
- Minor README wording cleanup (`README.md`).

### Documentation / Tooling

- Updated Core Management and Settings design docs for the pinned default releases and rollback behavior (`docs/design/`).
- Recorded the v1.3.1 changelog entry (`d91fe87`).

### Commits

- `d91fe87` docs: add changelog for v1.3.1
- `f0c67b7` feat: pin default cores and add Material 3 theme

## [1.3.1] - 2026-12-22

- **Release commit:** `6ac91d9fd4605bb177355e200bf4a1314fe15460`
- **Previous release commit:** `6ee89120d5ca4713aef95af63a1a29c419133816`
- **Range:** `6ee8912..6ac91d9` (2 commits)
- **Tag:** untagged at generation time

### Added

- Proxy Nodes header progress toast while a batch test runs, showing `completed / total` where `total` is the active engine's dialable node count, with spacing around the slash; it clears when the run finishes or is cancelled (`src/components/proxies.rs`, `assets/themes/default.css`, `src/app.rs`).

### Fixed

- All-node test memory growth substantially reduced:
  - `NodeProbe` lazily starts one temporary core per node and shares it across cloned Network-pipeline checks, so Test All no longer starts a separate core for each check (`src/components/network.rs`, `src/components/test_suite.rs`).
  - Proxy Nodes caches the selected subscription and parsed node list in memos and shares the subscription through an `Arc`, avoiding database re-queries and full subscription re-parsing on every test result/progress update (`src/components/proxies.rs`).
  - mihomo, sing-box and Xray test-config preparation selects the requested node directly instead of materializing every node candidate, with regression tests for selected-node configs (`src/services/mihomo_config.rs`, `src/services/sing_box_config.rs`, `src/services/xray_config.rs`).
  - Subscription decoding skips base64 copying/decoding for content that does not look like base64 and trims a leading BOM before detection (`src/services/subscription_manager.rs`).
- Stored `core_installs` executable paths are migrated from the legacy `cloak-dx` data directory to `cdx` when the database opens, keeping copied core binaries launchable (`src/services/database.rs`).

### Changed

- Crate version bumped to `1.3.1` (`Cargo.toml`, `Cargo.lock`).

### Documentation / Tooling

- Updated design docs for the shared per-node probe core, memoized subscription parsing, targeted test-config selection, base64 precheck and release behavior (`docs/design/`).
- Recorded the v1.2.2 changelog entry and synced `Cargo.lock` to 1.2.2 while at that release (`46f902c`).

### Commits

- `46f902c` docs: add changelog for v1.2.2
- `6ac91d9` fix: reduce memory use during all-node tests

## [1.2.2] - 2026-12-21

- **Release commit:** `6ee89120d5ca4713aef95af63a1a29c419133816`
- **Previous release commit:** `927105c303e8d990c0e4939c51b07de83d305957`
- **Range:** `927105c..6ee8912` (3 commits)
- **Tag:** untagged at generation time

### Added

- Proxy Nodes batch test selector (`src/components/proxy_test_select.rs`) replacing the separate latency/speed buttons: empty by default, with Test Latency, Speed Test All, IP Check and Test All actions plus running labels (`src/components/proxies.rs`, `src/i18n/proxies.rs`).
- IP Check batch action runs the Network page's IPPure exit-IP check for every node through temporary cores and persists its results per node.
- Shared all-tests runner (`src/components/test_suite.rs`) sequencing the Proxies latency pipeline, the Proxies speed pipeline, and the Network checks (Google exit, IP check, DNS leak, Service Access and Google Ping), intended for reuse by the Network page.
- Human / Bot sort mode on Proxy Nodes, ordering nodes by descending IPPure human share with unknown values last (`src/components/proxies.rs`).

### Changed

- App data is pinned to `~/.local/share/cdx` (`cdx.sqlite3` and `cdx/webview`) instead of `cloak-dx` or a new WebKit `cdx-*` folder per launch (`src/main.rs`, `src/services/database.rs`, `src/services/geo_assets.rs`).
- Core output is captured in memory for the Logs page instead of writing `runtime/<engine>.log`; temporary test cores reuse one fixed config per engine (and one fixed `mihomo-test-home`), serialized by a start lock, and obsolete runtime logs/test files are cleaned up at startup (`src/services/proxy_core.rs`).
- Mihomo test configs disable `store-selected` and `store-fake-ip` (`src/services/mihomo_config.rs`).
- Polkit rule path renamed to `49-cdx-resolved.rules`, removing the legacy `49-cloak-dx-resolved.rules` on install/remove (`src/services/proxy_core.rs`).
- Proxy Nodes header right padding now matches the page's left inset (`assets/themes/default.css`).
- Crate version bumped to `1.2.2` (`Cargo.toml`).

### Documentation / Tooling

- Updated design docs for the fixed `cdx` paths, in-memory core logs, fixed test cores, the batch test selector and all-tests runner, and the Human / Bot sort (`docs/design/`).
- Recorded the v1.2.1 changelog entry and release commit (`c17da23`, `97445c8`).

### Commits

- `6ee8912` feat: add all-tests runner and pin app data to cdx
- `97445c8` chore(release): v1.2.1
- `c17da23` docs: add changelog for v1.2.1

## [1.2.1] - 2026-12-21

- **Release commit:** `927105c303e8d990c0e4939c51b07de83d305957`
- **Previous release commit:** `e358553a5a9cbe1461d1b003afa84509ac8cccbe`
- **Range:** `e358553..927105c` (4 commits)
- **Tag:** untagged at generation time

### Added

- mihomo (Clash Meta) engine support:
  - New `mihomo_*` settings, validation, persistence and apply/rollback flow (`src/services/mihomo_settings.rs`), plus Clash YAML generation (`src/services/mihomo_config.rs`) for proxy URI lists, sing-box/Xray JSON and Clash YAML pass-through, with select proxy groups, rules, DNS/FakeDNS, TUN, LAN mixed listener, hot switching and traffic stats via the Clash API.
  - Core Management downloads and installs the official `MetaCubeX/mihomo` Linux gzip binaries; `core_installs` is migrated to accept `mihomo`; mihomo reuses Xray's `geosite.dat` / `geoip.dat` geodata; subscriptions use the `clash.meta` User-Agent and mihomo protocol filtering (`src/services/core_manager.rs`, `src/services/database.rs`, `src/services/geo_assets.rs`, `src/services/subscription_manager.rs`, `src/services/proxy_core.rs`).
  - Settings tabs and panel, Proxies engine selector, Dashboard TUN/LAN controls and MIXED address chip, sidebar engine label, and Chinese translations (`src/components/settings/mihomo_settings.rs`, `src/components/settings/mod.rs`, `src/components/proxies.rs`, `src/components/dashboard/proxy_modes.rs`, `src/components/layout/sidebar.rs`, `src/i18n/mihomo_settings.rs`).
- Service Access expanded from 8 to 25 services grouped into AI, Streaming, Social, Developer, Gaming and Other category tabs, with per-tab Test all, category headings under All, and a per-service result UI (`src/services/service_access.rs`, `src/components/network.rs`, `src/i18n/network.rs`).

### Changed

- Core switching now checks and grants TUN capabilities for the target binary before stopping the running core, restarts the new core in Core Management when the previous one was running, refreshes payloads the new engine cannot read, and revokes TUN capabilities when an installation is deleted (`src/services/proxy_core.rs`, `src/services/core_manager.rs`, `src/components/settings/core_management.rs`).
- Proxies page corrected the label `Hide no exit` to `Hide without exit` and cleaned up empty-state node-grid markup (`src/components/proxies.rs`).
- Package version bumped to `1.1.6` in the committed range (`Cargo.toml`).

### Fixed

- Material 4 theme Dashboard overflow/scrollbar fixed by falling back to Inter instead of Noto Sans for matching Dark-theme font metrics and loading Roboto weights in the Google Fonts stylesheet (`assets/themes/material.css`, `src/theme.rs`).

### Documentation / Tooling

- Added the mihomo service design document and updated overview, pages, services, configuration matrix and `llms.txt` for mihomo, core switching and service categories (`docs/design/`, `llms.txt`).
- Recorded the v1.1.5 changelog entry (`CHANGELOG.md`).

### Commits

- `927105c` feat: add mihomo (Clash Meta) engine support
- `19771f7` feat: categorize service picker and secure core switching
- `401d71e` fix: stop Dashboard scrolling in Material 4 theme
- `f19b3fb` docs: update changelog

## [1.1.5] - 2026-12-17

- **Release commit:** `e358553a5a9cbe1461d1b003afa84509ac8cccbe`
- **Previous release commit:** `08f3b14d8e8a8ce09980b4e59e17b319f97620e9`
- **Range:** `08f3b14..e358553` (7 commits)
- **Tag:** untagged at generation time

### Added

- Theme set expanded from Dark/GNOME to Dark, GNOME Light, GNOME Dark, Material 4, macOS Light and macOS Dark (`src/theme.rs`, `assets/themes/`); the old `gnome` key maps to GNOME Light, and `material-4`, `macos`, `mac` are accepted aliases.
- Shared speed-test handler `start_speed_test` in `src/components/proxies.rs`: the Proxies card speed icon and the Network Speed Test card now run the same cancellable, provider-aware probe and publish results through the same signals.

### Changed

- Proxies node speed tests now support cancellation and share error/result state with the Network Speed Test card; Network's Start/Re-test uses the same handler (`src/components/network.rs`, `src/components/proxies.rs`).
- The Logs console fills the remaining page height down to the normal bottom inset instead of stopping at a fixed `max-height`.
- Page sections (`.view-section`) lay out as flex columns; each page keeps its own scrolling container (the shared header + scrolling body scaffold was added and reverted within this release).
- Settings tab panels switch immediately instead of fading in, and the theme picker uses a compact fixed-width trigger (`assets/themes/base.css`, `src/components/settings/preferences.rs`).

### Fixed

- sing-box config: removed the `override_destination` field from the `sniff` route action, which newer sing-box versions reject (`src/services/sing_box_config.rs`).
- sing-box config: `tcp_fast_open` and `multiplex` are now written only for outbound types that support TCP dialer options (`vless`, `vmess`, `trojan`, `shadowsocks`, `socks`, `http`), avoiding startup failures for AnyTLS, Hysteria2 and TUIC.

### Removed

- sing-box "Override destination" setting: UI toggle, i18n strings, stored key and generated config field are gone (settings now save 36 keys).
- Proxies card risk-score pill background and border in GNOME Light, Material 4 and macOS Light (`assets/themes/gnome-light.css`, `material.css`, `macos-light.css`).

### Documentation / Tooling

- Updated Network, Proxies and Settings design docs plus the sing-box service doc for the shared speed test and config changes.
- Added the v1.1.3 CHANGELOG entry and bumped the crate version to 1.1.5 with `Cargo.lock` in sync.

### Commits

- `e358553` feat: share speed tests and fix sing-box outbound options
- `d001b55` style: polish logs console height and light-theme risk tags
- `ae420ef` revert: restore per-page layout instead of shared scrolling body
- `2aa6b29` refactor: unify page layout with header + scrollable body
- `c88f141` docs: push cargo.lock
- `24cd64f` feat: add GNOME, Material 4 and macOS themes
- `e66a92c` docs: add changelog for v1.1.3

## [1.1.3] - 2026-12-16

- **Release commit:** `08f3b14d8e8a8ce09980b4e59e17b319f97620e9`
- **Previous release commit:** `1d0b74c28b52e9af9f9140f6bb87990cb35eb9bb`
- **Range:** `1d0b74c..08f3b14` (3 commits)
- **Tag:** untagged at generation time

### Added

- Xray Routing settings: the bypass list and outbound rules now have an **Add rule** button that opens a line-numbered multi-line editor, with per-line green/red validity markers, duplicate detection, and a Save action (`src/components/settings/xray_settings.rs`).
- Read-only example chips under both Xray rule lists, covering domains, CIDRs, GeoIP/GeoSite prefixes, process, port, network, source/local IP, inbound tag, protocol, user and vless route matchers.
- Service Access picker: a **Test all** button in the modal header plus a per-service test icon and result text on the right of each row (`src/components/network.rs`).
- Failover chain: a **Set as primary** action on every backup row that promotes it to the front of the chain (`src/components/failover.rs`).

### Changed

- The bypass list and outbound rules textboxes on the settings page are now read-only; all rules are viewed and edited in the modal dialogs, and service results are merged so a test in either the card or the picker keeps the other services' latest values.
- Service Access card and picker now share one result per service: selecting or deselecting services no longer discards stored results.
- Updated Xray default settings: block ads, fragment, dynamic local ports, FakeDNS, system hosts, TCP Fast Open and BBR congestion control are enabled by default, and the domain strategy defaults to `AsIs` (`src/services/xray_settings.rs`, `src/services/xray_config.rs`).
- Dashboard LAN address row no longer shows the "LAN address" label (`src/components/dashboard/proxy_modes.rs`).

### Documentation / Tooling

- Design documentation was split into `docs/design/` (pages, services, overview, configuration matrix) and `DESIGN.md` was removed; `llms.txt` was refreshed.
- Added changelog and code-audit skills and updated the release-notes workflow.

### Commits

- `08f3b14` chore(release): v1.1.3
- `cae9fee` docs: update docs
- `e306792` docs: added some skills
