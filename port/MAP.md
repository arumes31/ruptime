# Port map

Goal: upstream (upstream main 7ad2b5b) rewritten in Rust with PostgreSQL and a Leptos UI. See DECISIONS.md (ADR-001..010),
API.md (REST contract), GLOSSARY.md, research/.

States: `open`, `claimed by <agent> <date>`, `done (verified: ...)`, `done (unverified)`, `stub`.
Parity audit 2026-12-05: every finding fixed or listed under Known gaps (ADR-013).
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
| Notification providers 46elks..ooredoo (57) + notify_util | crates/notify-a, crates/plugin/src/notify_util.rs | notification-providers/* | done; Nostr in pure Rust (k256/chacha20/hkdf, ADR-008) (verified: clippy, 117 ruptime-notify-a tests incl. NIP-44 v2 and BIP-340 vectors and a mock relay, CodeRabbit round; no real provider API calls or real Nostr relay) |
| Notification providers openwa..zoho-cliq (56) | crates/notify-b | notification-providers/* | done (verified: clippy, 142 mock-server tests, CodeRabbit round; no real provider API calls) |
| Domain expiry (RDAP lookup, cache, threshold notifications, checkDomain, edit-form option) | crates/engine/src/domain_expiry.rs, api `/api/check-domain`, web monitor_edit.rs | model/domain_expiry.js, monitor.js, server.js checkDomain | done (verified: clippy, 5 unit tests incl. mock bootstrap + RDAP server, Postgres integration test, api test; not verified: live IANA/RDAP call, the beat_once hook (test calls `handle` directly), check-domain success path over HTTP, the form in a browser; option kept in `config.domainExpiryNotification`; dedupe per monitor in notification_sent_history where upstream is per domain; Details-page domain info not shown; bootstrap not persisted to settings, bundled copy is the fallback) |
| UI core: shell, auth pages, dashboard, monitor detail/edit, live updates, i18n | crates/web (non-admin files) | src/ | done (verified: wasm + host clippy, tests, trunk release build, headless Chrome on real server) |
| UI admin: settings, status pages, maintenance, Web Push subscribe | crates/web/src/pages/{settings,status_page*,manage_status_pages,maintenance*}.rs, components/admin | src/pages, src/components/settings | done (verified: clippy, tests, headless Chrome on real server; Web Push subscribe not exercised) |

rust-anything: `analyze` ran (research/analyze-plan.md). `bridge` refused both pure-logic candidates (uptime-calculator.js
exports no functions; monitor-conditions uses types the bridge cannot see through), so no unit went through
record/diff/gate. Nothing in this repo claims a gate result. Proof is the ported upstream tests plus the end-to-end run.

## Known gaps (after the parity audit fix round, 2026-12-05, ADR-013)
- Not ported: update check (`checkUpdate`), upstream MCP server, cloudflared tunnel, incident history page and route, `window.preloadData` in server-rendered status pages.
- Kafka SASL `aws` (rskafka limitation); GameDig token not sent; remote browsers need CDP endpoints.
- `show_when` takes one key: three upstream two-key form conditions are approximated (amoot line number, SMSEagle v1 options, webhook custom body under GET).
- Liquid: no `json` filter; a missing key on a `for` loop variable or a scalar still errors (LiquidJS renders empty).
- 360messenger: group IDs are typed (no live group picker); PM2 process picker needs `pm2` on the server.
- `nscd` setting is saved but not read (only meaningful in upstream's Docker image).
- Not verified at runtime: NTLM against a real IIS server, HTTPS listener and graceful shutdown, drag and drop / favicon badge / mobile layout in a browser, real provider APIs.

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
- Importing an existing upstream SQLite/MariaDB database.
- Cloudflared tunnel integration (socket-handlers/cloudflared-socket-handler.js).
- Embedded MariaDB, SQLite (ADR-003).
