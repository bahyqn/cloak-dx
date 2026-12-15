# Service: service-access

Implementation: `src/services/service_access.rs`. Service Access checks whether
the current exit can reach a set of popular web services. It is consumed by the
Network page, the Dashboard's Test All, and the Failover group test, and it uses
the current core's SOCKS endpoint for every request.

## Watched services

- Supports 8 services: Google, YouTube, Gemini, Netflix, GitHub, ChatGPT,
  Disney+, and Telegram.
- Selection is persisted in the `app_settings` key `service_access`, as a
  comma-separated id string, for example:

  ```text
  google,youtube,netflix
  ```

- The Dashboard uses the same selection, so both sides show and test the same
  services.
- Each service is accessed through the current core's SOCKS endpoint at a fixed
  URL with a 15-second timeout; any 2xx response counts as reachable and records
  the millisecond latency and HTTP status.
- Google Ping executes separately at `https://www.gstatic.com/generate_204`;
  even if Google is not among the four selected services, its result still
  appears.
- All selected services and Google Ping are tested concurrently.

## Selection rules

- Up to 4 services can be selected. The service name is shown beside each
  checkbox in the picker modal; further checkboxes are disabled until one is
  cleared, and the same service cannot be selected twice.
- Selecting appends the service to the end of the list, and clearing one removes
  only its entry and its stored result, so the remaining rows keep their order.
- The picker shows the current count against the limit (`n / 4`) and is disabled
  while a service test is running, so the list cannot change under an in-flight
  run.
- Results are stored in the shared per-node store and surfaced as compact badges
  by the pages that consume them. See [storage](storage.md).

The page-side picker and row rendering are described in
[Network](../pages/network.md#service-access).
