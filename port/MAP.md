# Port map

Goal: Uptime Kuma (upstream main 7ad2b5b) rewritten in Rust with PostgreSQL and a Leptos UI. See DECISIONS.md (ADR-001..010),
API.md (REST contract), GLOSSARY.md, research/.

States: `open`, `claimed by <agent> <date>`, `done (verified: ...)`, `done (unverified)`, `stub`.
Progress counter: `grep -rl "// STUB" crates | wc -l`.

| Unit | Crate / paths | Upstream reference | State |
|---|---|---|---|
| Contracts (core, plugin, state, schema, server bin, web router) | crates/core, plugin, state, server, web/src/app.rs, migrations/ | – | done (orchestrator; API.md revision 2) |
| Auth, sessions, 2FA, API keys, settings | crates/auth | server/auth.ts, better-auth*, api-key handlers, settings.js | done (verified: clippy, 7 tests, e2e, CodeRabbit round) |
| Admin REST API + /api/ws | crates/api | server/server.js socket events, socket-handlers/* | done (verified: clippy, 18 tests, e2e, CodeRabbit round) |
| Engine: scheduler, beats, notifications, maintenance, uptime, conditions, push | crates/engine | model/monitor.js, uptime-calculator.js, model/maintenance.js, monitor-conditions/, jobs/ | done (verified: clippy, 60 tests incl. ported upstream tests, e2e, CodeRabbit round) |
| Public: status pages, push, badges, metrics, RSS | crates/public | routers/api-router.js, status-page-router.js, prometheus.js | done (verified: clippy, 21 tests, badge output byte-identical to badge-maker, e2e, CodeRabbit round) |
| Monitor types: network (17) | crates/monitors-net | monitor-types/*, model/monitor.js | done (verified: clippy, 66 tests on local servers, CodeRabbit round; SNMP success and gRPC TLS not exercised) |
| Monitor types: services (17) | crates/monitors-svc | monitor-types/*, docker.js, remote-browser.js | done (verified: clippy, 42 unit + 8 service tests against containers, CodeRabbit round; sqlserver, mongodb, kafka, rabbitmq, steam, oracle never run against a real server) |
| Notification providers 46elks..ooredoo (57) + notify_util | crates/notify-a, crates/plugin/src/notify_util.rs | notification-providers/* | done; Nostr in pure Rust (k256/chacha20/hkdf, ADR-008) (verified: clippy, 117 kuma-notify-a tests incl. NIP-44 v2 and BIP-340 vectors and a mock relay, CodeRabbit round; no real provider API calls or real Nostr relay) |
| Notification providers openwa..zoho-cliq (56) | crates/notify-b | notification-providers/* | done (verified: clippy, 142 mock-server tests, CodeRabbit round; no real provider API calls) |
| Domain expiry (RDAP lookup, cache, threshold notifications, checkDomain, edit-form option) | crates/engine/src/domain_expiry.rs, api `/api/check-domain`, web monitor_edit.rs | model/domain_expiry.js, monitor.js, server.js checkDomain | done (verified: clippy, 5 unit tests incl. mock bootstrap + RDAP server, Postgres integration test, api test; not verified: live IANA/RDAP call, the beat_once hook (test calls `handle` directly), check-domain success path over HTTP, the form in a browser; option kept in `config.domainExpiryNotification`; dedupe per monitor in notification_sent_history where upstream is per domain; Details-page domain info not shown; bootstrap not persisted to settings, bundled copy is the fallback) |
| UI core: shell, auth pages, dashboard, monitor detail/edit, live updates, i18n | crates/web (non-admin files) | src/ | done (verified: wasm + host clippy, tests, trunk release build, headless Chrome on real server) |
| UI admin: settings, status pages, maintenance, Web Push subscribe | crates/web/src/pages/{settings,status_page*,manage_status_pages,maintenance*}.rs, components/admin | src/pages, src/components/settings | done (verified: clippy, tests, headless Chrome on real server; Web Push subscribe not exercised) |

rust-anything: `analyze` ran (research/analyze-plan.md). `bridge` refused both pure-logic candidates (uptime-calculator.js
exports no functions; monitor-conditions uses types the bridge cannot see through), so no unit went through
record/diff/gate. Nothing in this repo claims a gate result. Proof is the ported upstream tests plus the end-to-end run.

## Known gaps in the "everything" scope (found in final review)
- Update check (`checkUpdate`, `ServerInfo.latest_version`): not implemented.
- `apiEnabled`, `nscd` settings: saved but not read. Upstream's `apiEnabled` gates API-key access to its REST/MCP API and API-key socket logins; ruptime accepts API keys only on `/metrics`, which upstream gates by `prometheusApiEnabled` (as ruptime does), so there is nothing for it to switch. nscd only matters inside upstream's Docker image.
- Upstream MCP server, cloudflared tunnel, incident history page, status-page JSON field layout (ADR-011).
- Verified 2026-12-01 in Chrome (DevTools): login through the UI form, settings sidebar, monitor form hiding auth fields until a method is chosen (`Field.show_when`), domain expiry checkbox and hint.
- Not verified: Web Push subscribe; running on Linux (the workspace compiles in the rust:1.100 container; tests and the app were only run on Windows).

## Minor findings (CodeRabbit on the fix round, 2026-12-01)
- Fixed: status-page rename locks the row (`FOR UPDATE`), so concurrent renames cannot strand the entryPage setting; group pause/resume reloads all affected monitors in one query; the important-heartbeats test clears far-future beats from earlier runs; failed /metrics logins are counted before the key check (no overshoot under concurrency); badge durations beyond i64 clamp like JS `parseInt` instead of NaN.
- Left: the /metrics limiter scans its map once it holds >10k live IPs (microseconds per request; bounded by the 60 s window).
- engine: the CodeRabbit run on the engine's fix-round diff failed (connection closed) and was not repeated.

## Open questions / out of scope (this pass)
- Nostr: DMs go to the configured relays only (as upstream); NIP-17 inbox routing via the recipient's kind-10050 relay list is not done, so the recipient must read one of those relays.
- `rust-anything app record --http` replay of the compatible public routes against the original (routes and requests listed in research/compat-routes.md).
- Push `status=<unknown>` retries (engine treats any DOWN push as explicit).
- Minute-granularity badge windows (engine uptime API is hourly).
- Upstream MCP server (server/routers/mcp-router.ts).
- Importing an existing Uptime Kuma SQLite/MariaDB database.
- Cloudflared tunnel integration (socket-handlers/cloudflared-socket-handler.js).
- Embedded MariaDB, SQLite (ADR-003).
