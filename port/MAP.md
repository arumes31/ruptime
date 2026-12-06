# Port map

Goal: upstream (upstream main 7ad2b5b) rewritten in Rust with PostgreSQL and a Leptos UI. See DECISIONS.md (ADR-001..010),
API.md (REST contract), GLOSSARY.md, research/.

States: `open`, `claimed by <agent> <date>`, `done (verified: ...)`, `done (unverified)`, `stub`.
Parity audit 2026-12-05 (ADR-013) and MAP gaps round 2026-12-06 (ADR-014): every open item closed; what remains
cannot be verified without third-party accounts or hardware (see below).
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
| Public REST API, MCP, OpenAPI docs, cloudflared, update check | crates/api/src/{public_api,cloudflared}.rs, crates/auth/src/update_check.rs | routers/api-router.js, mcp-router.ts, cloudflared-socket-handler.js, check-version.js | done (verified: clippy, api tests incl. both MCP revisions; cloudflared only without the binary) |
| Upstream database import | crates/import, `ruptime import-upstream` | db/knex_migrations | done (verified: upstream's real 3.0.0-beta.4 schema as fixture, logins with bcrypt/better-auth hashes and decrypted 2FA, MariaDB test) |
| Compat replay against upstream | port/research/compat-replay.md, port/research/compat/ | – | done (109 requests vs uptime-kuma 3.0.0-beta.4: 76 identical, rest expected or fixed) |

rust-anything: `analyze` ran (research/analyze-plan.md). `bridge` refused both pure-logic candidates (uptime-calculator.js
exports no functions; monitor-conditions uses types the bridge cannot see through), so no unit went through
record/diff/gate. Nothing in this repo claims a gate result. Proof is the ported upstream tests plus the end-to-end run.

## Remaining limits (2026-12-06, ADR-014)
- Not verifiable here: real provider APIs (113 notifiers), a real AWS MSK cluster, a real IIS server (NTLM verified
  against pyspnego), hawakening.com, a running cloudflared tunnel, Web Push delivery.
- Liquid: objects copied by `assign`/`capture` come out of `json` in hash order (liquid's `set_global` only takes its
  own HashMap value); everything else matches LiquidJS 10.30 on a 28-template table test.
- Remote browsers must be CDP endpoints (no Playwright client in Rust) — not planned.
- Embedded MariaDB / SQLite storage (ADR-003) — not planned; `ruptime import-upstream` covers migration.
- `nscd` setting is saved but not read (it only configures upstream's own Docker image).
- better-auth secrets rotated with the `$ba$<v>$` envelope: only the one secret given to the import is tried.
- Cloudflared: only the not-installed path runs here (no binary); the tunnel token is passed as `TUNNEL_TOKEN`.

## Closed in the MAP gaps round (2026-12-06)
Update check; MCP server (2025-11-25 and 2026-07-28) with the public REST API and docs; cloudflared tunnel; incident
history route and page; `window.preloadData`; Kafka SASL `aws` (MSK IAM token); GameDig token games; two-key form
conditions (`Field.and_when`); Liquid `json` filter and missing keys; 360messenger group picker; NTLM handshake at
runtime; HTTPS listener and graceful shutdown; drag and drop, favicon badge, mobile layout, toasts in a browser;
Nostr NIP-17 inbox relays (public addresses only, max 3); push `status=<unknown>` (already as upstream); hour/minute badge windows; /metrics limiter
pruning; upstream SQLite/MariaDB import incl. users, 2FA and API keys; compat replay; engine re-review (see PR).
