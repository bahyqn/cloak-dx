# Cloak DX Design Documentation

This directory contains the project design documentation, split according to the
rules in `llms.txt` §0.1 ("About Docs"). The former root-level `DESIGN.md` was
retired so that every design document lives under `docs/`.

> This documentation describes only the actual behavior of the code as
> implemented, including known limitations. When referring to code locations,
> repository-relative paths are used for direct navigation.

## Layout

| Location | Contents |
| --- | --- |
| `docs/design/` | System-level design: overview, configuration matrix, limitations, code index |
| `docs/design/services/` | One document per service: functional internals and flows |
| `docs/design/pages/` | One document per page: UI behavior and the service capabilities it consumes |

Page documents describe pages only. They reference the services they use and
must not restate service internals. Service and system documents are the single
source of truth for behavior, architecture, and flows.

## System documents

- [Overview](overview.md) — tech stack, process model, data directory, page structure
- [Configuration matrix](configuration-matrix.md) — what is saved, what restarts the core
- [Known limitations](limitations.md) — current implementation status
- [Code index](code-index.md) — feature-to-file ownership

## Services

- [proxy-core](services/proxy-core.md) — core lifecycle, engine selection, ports, stop/error handling, hot-switch orchestration, traffic stats, TUN permissions, temporary cores
- [xray-core](services/xray-core.md) — Xray config generation, settings, routing/DNS/TUN, full JSON subscriptions, test config
- [sing-box](services/sing-box.md) — sing-box runtime, selector hot switching, settings, test config
- [subscription](services/subscription.md) — subscription formats, node keys, automatic updates
- [network-test](services/network-test.md) — Google Exit, IPPure, DNS Leak probes
- [service-access](services/service-access.md) — watched-service reachability checks
- [proxy-test](services/proxy-test.md) — latency and download/upload tests
- [failover](services/failover.md) — application-level primary/backup groups
- [system-proxy](services/system-proxy.md) — GNOME system proxy integration
- [session-lock](services/session-lock.md) — restart-after-unlock watcher
- [storage](services/storage.md) — SQLite tables and persistence
- [core-management](services/core-management.md) — core binaries and geo assets
- [logging](services/logging.md) — application and proxy-core logging

## Pages

- [Dashboard](pages/dashboard.md)
- [Proxy Nodes](pages/proxies.md)
- [Failover](pages/failover.md)
- [Subscribes](pages/subscriptions.md)
- [Network](pages/network.md)
- [Logs](pages/logs.md)
- [Settings](pages/settings.md)
