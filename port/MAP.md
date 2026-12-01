# Port map

Goal: Uptime Kuma (upstream main 7ad2b5b) rewritten in Rust with PostgreSQL and a Leptos UI. See DECISIONS.md (ADR-001..009),
API.md (REST contract), GLOSSARY.md, research/.

States: `open`, `claimed by <agent> <date>`, `done (verified: ...)`, `done (unverified)`, `stub`.
Progress counter: `grep -rl "// STUB" crates | wc -l`.

| Unit | Crate / paths | Upstream reference | State |
|---|---|---|---|
| Contracts (core, plugin, state, schema, server bin, web router) | crates/core, plugin, state, server, web/src/app.rs, migrations/20261201000000_init.sql | – | done (orchestrator) |
| Auth, sessions, 2FA, API keys, settings | crates/auth | server/auth.ts, better-auth*, socket-handlers/api-key*, settings.js | claimed by agent-auth 2026-12-01 |
| Admin REST API + /api/ws | crates/api | server/server.js socket events, socket-handlers/* | claimed by agent-api 2026-12-01 |
| Engine: scheduler, beats, notifications, maintenance, uptime, conditions | crates/engine | server/model/monitor.js, uptime-calculator.js, model/maintenance.js, monitor-conditions/, jobs/ | claimed by agent-engine 2026-12-01 |
| Public: status pages, push, badges, metrics, RSS | crates/public | routers/api-router.js, routers/status-page-router.js, prometheus.js | claimed by agent-public 2026-12-01 |
| Monitor types: network (17) | crates/monitors-net | server/monitor-types/*, model/monitor.js | claimed by agent-mon-net 2026-12-01 |
| Monitor types: services (17) | crates/monitors-svc | server/monitor-types/*, docker.js, remote-browser.js | claimed by agent-mon-svc 2026-12-01 |
| Notification providers 46elks..ooredoo (57) + notify_util | crates/notify-a, crates/plugin/src/notify_util.rs | server/notification-providers/* | claimed by agent-notify-a 2026-12-01 |
| Notification providers openwa..zoho-cliq (56) | crates/notify-b | server/notification-providers/* | claimed by agent-notify-b 2026-12-01 |
| UI core: shell, auth pages, dashboard, monitor detail/edit, live updates, i18n | crates/web (non-admin files) | src/ | claimed by agent-web-core 2026-12-01 |
| UI admin: settings, status pages, maintenance | crates/web/src/pages/{settings,status_page*,manage_status_pages,maintenance*}.rs, components/admin | src/pages, src/components/settings | claimed by agent-web-admin 2026-12-01 |

## Open questions / out of scope (this pass)
- Upstream MCP server (server/routers/mcp-router.ts).
- Importing an existing Uptime Kuma SQLite/MariaDB database.
- Cloudflared tunnel integration (socket-handlers/cloudflared-socket-handler.js).
- Embedded MariaDB, SQLite (ADR-003).
