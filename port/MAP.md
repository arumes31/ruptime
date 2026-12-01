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
| Notification providers 46elks..ooredoo (57) + notify_util | crates/notify-a, crates/plugin/src/notify_util.rs | notification-providers/* | done except Nostr (stub: Rust nostr crates need C libsecp256k1, ADR-008) (verified: clippy, 117 mock-server tests, CodeRabbit round; no real provider API calls) |
| Notification providers openwa..zoho-cliq (56) | crates/notify-b | notification-providers/* | done (verified: clippy, 142 mock-server tests, CodeRabbit round; no real provider API calls) |
| UI core: shell, auth pages, dashboard, monitor detail/edit, live updates, i18n | crates/web (non-admin files) | src/ | done (verified: wasm + host clippy, tests, trunk release build, headless Chrome on real server) |
| UI admin: settings, status pages, maintenance, Web Push subscribe | crates/web/src/pages/{settings,status_page*,manage_status_pages,maintenance*}.rs, components/admin | src/pages, src/components/settings | done (verified: clippy, tests, headless Chrome on real server; Web Push subscribe not exercised) |

rust-anything: `analyze` ran (research/analyze-plan.md). `bridge` refused both pure-logic candidates (uptime-calculator.js
exports no functions; monitor-conditions uses types the bridge cannot see through), so no unit went through
record/diff/gate. Nothing in this repo claims a gate result. Proof is the ported upstream tests plus the end-to-end run.

## Known gaps in the "everything" scope (found in final review)
- Domain expiry monitoring (upstream WHOIS-based domain expiry notifications): not implemented; table `domain_expiry` and setting `domainExpiryNotifyDays` exist but nothing reads them.
- Update check (`checkUpdate`, `ServerInfo.latest_version`): not implemented.
- `apiEnabled`, `nscd` settings: saved but not read (nscd only matters inside upstream's Docker image).
- Upstream MCP server, cloudflared tunnel, incident history page, status-page JSON field layout (ADR-011).
- Settings page: the section menu renders as a plain list above the form instead of a sidebar (cosmetic).
- Not verified: a login driven through the UI form in a real browser; Web Push subscribe; running on Linux (the workspace compiles in the rust:1.100 container; tests and the app were only run on Windows).

## Minor findings left open (CodeRabbit on the fix round, 2026-12-01)
- api: concurrent status-page renames can race on the entryPage move (READ COMMITTED); group pause with ~1000 descendants re-reads the tree per child; a backup test fixture can collide when re-run within a minute.
- public: concurrent failed /metrics logins can slightly exceed the 60/min limit (check and record are separate steps); limiter map scan after >10k distinct IPs; badge durations above i64 report NaN instead of a cap.
- engine: the CodeRabbit run on the engine's fix-round diff failed (connection closed) and was not repeated.

## Open questions / out of scope (this pass)
- Nostr notifications (needs a pure-Rust secp256k1 path).
- `rust-anything app record --http` replay of the compatible public routes against the original (routes and requests listed in research/compat-routes.md).
- Push `status=<unknown>` retries (engine treats any DOWN push as explicit).
- Minute-granularity badge windows (engine uptime API is hourly).
- Upstream MCP server (server/routers/mcp-router.ts).
- Importing an existing Uptime Kuma SQLite/MariaDB database.
- Cloudflared tunnel integration (socket-handlers/cloudflared-socket-handler.js).
- Embedded MariaDB, SQLite (ADR-003).
