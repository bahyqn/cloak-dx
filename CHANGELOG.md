# Changelog

All notable changes to this project, grouped by release. Each entry records the release commit key used as the base for the next diff.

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
