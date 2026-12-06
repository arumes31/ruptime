# Decisions (ADRs)

Numbered in order, never renumbered. A changed decision gets a new ADR that supersedes the old one.

## ADR-001: Feature reference is upstream main at 7ad2b5b
Status: accepted (2026-12-01)
Context: The user asked to pull the upstream repository; its main is 3.0.0-beta.4 (commit 7ad2b5b, 2026-12-01).
Decision: `upstream/` (gitignored clone) at 7ad2b5b is the behavior and feature reference.
Consequences: Features added upstream later are out of scope until re-synced.

## ADR-002: Full rewrite, Rust UI included — a redesign, not a faithful port
Status: accepted (2026-12-01)
Context: The user chose to rewrite the UI too and asked for "better tools in Rust".
Decision: Rust everywhere: axum + tokio server, Leptos 0.8 CSR (WASM, built with trunk) UI, shared DTO crate.
The socket.io protocol and better-auth are not reproduced; the UI talks REST (port/API.md) + one WebSocket for live events.
Consequences: rust-anything's front door / fallback rate / lift do not apply (nothing to proxy back to). We use its
MAP/DECISIONS/GLOSSARY/research layout, HTTP record/replay for the public URLs we keep compatible (ADR-006), and unit
record/diff for pure-logic units where the bridge builds. Nothing is reported as "gate passes" unless `rust-anything gate` ran.

## ADR-003: PostgreSQL only, via sqlx, runtime-checked queries
Status: accepted (2026-12-01)
Decision: sqlx 0.9 with Postgres; `sqlx::query`/`query_as` (no compile-time macros, so builds need no database).
Migrations in /migrations (sqlx migrate), run at startup. Type-specific monitor and notification settings live in JSONB `config`.
Consequences: No SQLite/MariaDB. No import from existing upstream databases in this pass (open item in MAP.md);
the JSON backup import covers moving monitors/notifications over.

## ADR-004: Scope is everything upstream ships
Status: accepted (2026-12-01)
Decision: All 34 monitor types and 113 notification providers, status pages, maintenance, incidents, tags, proxies,
docker hosts, remote browsers, API keys, 2FA, badges, Prometheus metrics, push, backup, i18n.
Types that need native client libraries (Oracle) sit behind a cargo feature that is off by default; when off, the check
returns a clear error. Upstream's MCP server router is an open item.

## ADR-005: Auth = argon2 + server-side sessions + TOTP; API keys for /metrics
Status: accepted (2026-12-01)
Decision: argon2id password hashes; random 32-byte session token in an HttpOnly cookie, sha256 stored in `sessions`;
TOTP via totp-rs; login rate limiting; API keys `uk<id>_<secret>` with argon2-hashed secret (upstream format).

## ADR-006: Public URLs stay upstream-compatible
Status: accepted (2026-12-01)
Decision: `/api/push/:token`, `/api/badge/...`, `/api/status-page/...`, `/status/:slug/rss`, `/metrics` keep upstream's
paths, query parameters and response shapes, so existing push scripts, embedded badges and Prometheus scrapes keep working.
These are the surface checked with `rust-anything app record --http` / `app replay` against the original.

## ADR-007: Plugins describe their config as data
Status: accepted (2026-12-01)
Decision: Every monitor type and notification provider declares `fields()` (ruptime_core::Field); the UI renders forms
generically. Config keys keep upstream's camelCase names.

## ADR-008: Pure-Rust, rustls-only dependencies preferred; no CDNs
Status: accepted (2026-12-01)
Decision: rustls everywhere (no OpenSSL), pure-Rust drivers where they exist. UI assets (CSS, icons, fonts) are bundled
locally; no external CDNs. Icon-only buttons get a `title` tooltip.
Nostr (NIP-44/NIP-59, BIP-340) is built on RustCrypto (`k256`, `chacha20`, `hkdf`) instead of the `nostr`/`secp256k1`
crates, which link the C libsecp256k1.

## ADR-009: Checkpoints
Status: accepted (2026-12-01)
Decision: Checkpoint after the parallel build round (all crates compile, clippy clean, tests green against Postgres in
Docker) and after the review/fix round. Commits go on branch `rust-rewrite`; nothing is pushed without the user's approval.

## ADR-010: Fix upstream bugs found in review, as deliberate differences
Status: accepted (2026-12-01)
Context: The review round (CodeRabbit + orchestrator) found bugs that upstream itself has. Porting them faithfully would ship known crashes, security holes or notifications that never reach anyone.
Decision: Fix security, crash, resource-leak and "feature can never work" bugs even where upstream has them; keep upstream behaviour everywhere else (deliberate choices, retired endpoints, ASCII-only SMS, ...). Each fix is listed here:
- auth: rate limit keys on the last X-Forwarded-For entry (proxy-added), across repeated header lines.
- public: internal error text is not returned to anonymous callers; /metrics limits failed Basic-auth attempts (60/min/IP).
- api: /api/ws never broadcasts LoggedOut; sockets re-validate their own session.
- monitors-net: DNS queries always go to the configured resolver (no local loopback/localhost short-circuit); OAuth token cache keyed by credentials.
- monitors-svc: real-browser gets a fresh profile per launch and always closes its tab; chromeExecutable must be on upstream's allow-list; RADIUS verifies the Response Authenticator; MQTT reports a rejected SUBACK; `systemctl is-active -- <name>`; Kafka honours disabled auto-topic-creation.
- notify-a: Apprise errors omit the command line (credentials); Aliyun SMS over HTTPS; AlertNow and GoAlert use a stable per-monitor id so recoveries close incidents; DingDing mentions are sent; Mattermost honours the channel for test/cert messages; Octopush v1 falls back to the shared keys; Nostr does not echo the sender nsec in errors, counts an unreachable relay as failed instead of aborting the send, and skips blank relay/recipient lines (the `N/M relays connected.` total counts non-blank lines).
- notify-b: Telegram MarkdownV2 escapes backticks; SMSEagle APIv1 honours unicode/priority; SMSC URL-encodes credentials; SMS Gateway continues after one recipient fails; YZJ keeps existing query strings; SMTP drops a user-supplied Content-Transfer-Encoding header (lettre would panic).
Consequences: Replays against the original can differ on exactly these paths; nowhere else on purpose.

## ADR-011: Narrow the compatibility promise of ADR-006
Status: accepted (2026-12-01), amends ADR-006
Context: The status-page routes return `PublicStatusPage` (`config.groups`, `maintenance`) and snake_case heartbeat fields, while upstream returns `publicGroupList`/`maintenanceList` and its own heartbeat shape. `rust-anything app record --http` replay against the original was not run.
Decision: The compatibility promise covers push (`/api/push/:token`), badges (`/api/badge/...`, byte-identical to badge-maker in tests), RSS and `/metrics` (checked against prom-client output). Status-page JSON keeps upstream's paths only. Public heartbeats expose status, time and ping only (msg hidden, as upstream `toPublicJSON`).
Consequences: Third-party tools that scrape upstream's status-page JSON need adjusting. A replay against the original remains an open item in MAP.md.

## ADR-012: Own name and logo; the upstream name only where third parties require it
Status: accepted (2026-12-01)
Context: The user asked to remove every mention of the upstream project name and replace the logo.
Decision: User-facing text, notification titles and sender names, the TOTP issuer, the HTTP/Kafka/MQTT client
ids, crate names (`ruptime-*`), env vars (`RUPTIME_*`), the session cookie (`ruptime_session`) and the cache-buster
parameter (`ruptime_cachebuster`) use "ruptime"; comments and docs say "upstream". New logo (`crates/web/assets/icon.svg`,
rendered to `icon.png` and `favicon.ico`). Notification avatars use `<Primary Base URL>/icon.png` and are left out
without a base URL. Kept because a third party defines them: Keep `/alerts/event/uptimekuma`, OpsiMate
`/api/v1/alerts/custom/uptimekuma`, Pinglet `rewrite=uptimekuma`, the HaloPSA payload field `uptime_kuma_version`,
the sms.ir template parameter `uptkumaalert`, Flowtriq's `source` value (its receiver may route on it), 360messenger's docs URL, and the PagerTree/FlashDuty setup texts (`wayToGetPagerTreeIntegrationURL`, `wayToGetFlashDutyKey`), which name the integration as those services label it. The MIT copyright notice is kept in
`LICENSE-THIRD-PARTY` and `crates/web/assets/LICENSE-third-party.txt` without the project name.
Consequences: Existing upstream push URLs, badges and metrics are unaffected (their paths never contained the name).
Users moving over must rename env vars; sms.ir and the listed integrations keep working unchanged. Correlation ids that contained the name changed (GoAlert dedup, PagerDuty dedup_key, Splunk entity_id, AlertNow event_id, SIGNL4 external id): an incident opened by the original app is not closed by ruptime's recovery notification, so resolve open incidents before switching.

## ADR-013: Parity audit fix round (2026-12-05)
Status: accepted (2026-12-06)
Context: A read-only audit of every crate against upstream 7ad2b5b found one security defect (monitor
secrets in notification payloads), behavioural differences and missing features. All were fixed; API
contract revision 3 in API.md lists the new fields and routes.
Decision: Port upstream behaviour, with these deliberate differences:
- notify: notification payloads strip upstream's sensitive monitor keys (as upstream) and also omit
  `pushToken`; DKIM always signs with sha256 (lettre has no other hash), another configured hash logs a
  warning; an empty enabled template is an error with our own text.
- monitors-net: NTLMv2 is implemented natively (supersedes the ADR-010 note that removed it).
- monitors-svc: remote browsers must be Chrome DevTools (CDP) endpoints, not Playwright servers (no
  Playwright client exists in Rust); Kafka SASL `aws` and the GameDig token were first left out (superseded by ADR-014); Docker TLS client
  certificates as upstream.
- engine: saved responses are stored as plain text (upstream brotli+base64); the outer check guard is
  `2 * max(timeout, 0.8 * interval) + 70 s` so it never fires before a type's own limit; certificate
  expiry walks the presented chain up to the first root CA instead of a Node root store.
- api: the WebSocket Origin check compares `X-Forwarded-Host` behind a trusted proxy (upstream compares
  `X-Forwarded-For`, which holds no host).
- server: loading `.env` uses `std::env::set_var` in one `unsafe` block, run in synchronous `main` before
  the async runtime or any other thread exists (the only exception to the no-unsafe rule).
- public: status page HTML is rendered on the server without upstream's `window.preloadData`; badge and
  status-page routes send `Cache-Control: no-store` instead of keeping a server-side response cache.
Consequences: MAP.md "Known gaps" lists what is still open.

## ADR-014: MAP gaps round (2026-12-06)
Status: accepted (2026-12-06)
Context: Closing every open item in MAP.md after ADR-013. API contract revision 4 lists the new routes and fields.
Decision:
- Kafka SASL `aws`: sends an AWS MSK IAM token over OAUTHBEARER (SigV4 presign as aws-msk-iam-sasl-signer) instead of
  kafkajs's raw "AWS" mechanism, which MSK does not accept; optional region field, else taken from the broker host.
- GameDig token: the four token games of gamedig 5.3.2 (Terraria, Hawakening, Farming Simulator 19/22/25,
  Satisfactory) are implemented in ruptime, since rust-gamedig has none. Hawakening takes the server GUID as hostname
  (upstream never passes a server id, so it cannot succeed there).
- Remote browsers stay CDP-only: there is no Playwright wire-protocol client in Rust, and browserless/Chrome CDP
  endpoints cover the use case. Not planned.
- Embedded MariaDB and SQLite storage stay out (ADR-003); upstream databases come in through `ruptime import-upstream`.
- Import: SQLite through sqlx statically links C SQLite (no pure-Rust driver); confined to crates/import. Users and
  their bcrypt / better-auth hashes are imported and upgraded to argon2 on first login.
- Public REST API + MCP: MCP answers JSON only (no SSE) and supports the stateless 2026-07-28 revision next to the
  initialize-era ones. `/api/docs` is a self-contained page (upstream loads a CDN API reference).
- `/.well-known/change-password` keeps redirecting to `/settings/security` (upstream: its wiki page about the CLI
  reset); the well-known URL exists to open the change-password page.
- Cloudflared state is polled by the UI (GET every 3 s on the settings tab) instead of pushed over the socket.
- Update check reads this repository's GitHub releases (upstream's version endpoint describes upstream releases).
- Nostr DMs go only to the recipient's signed kind-10050 inbox relays (NIP-17 MUST), configured relays as fallback.
- Liquid: LiquidJS 10.30 behaviour (lax variables and filters, `json`, `size`, value printing, vendored lax `for` and
  `tablerow`), checked on a 28-template table recorded from LiquidJS. One limit stays: objects copied by
  `assign`/`capture` come out of `json` in hash order, because liquid's `set_global` only takes its own HashMap value.
- Domain expiry: the Details page reads the cached expiry over `GET /api/monitors/:id/domain-info` (upstream pushes a
  `domainInfo` socket event). Threshold notifications are deduplicated per monitor (`notification_sent_history`)
  where upstream keeps one `lastExpiryNotificationSent` per domain, so a second monitor on the same domain still warns
  its own notification list. The RDAP bootstrap file is fetched per lookup with the bundled copy as fallback, not
  stored in settings.
- Import: one better-auth secret is tried (`--auth-secret`, `UPTIME_KUMA_AUTH_SECRET` or the source's db-config), as
  upstream configures exactly one (`getAuthSecret`); `$ba$<v>$` envelopes are unwrapped but rotated secret lists do
  not occur in upstream installs.
- `nscd` is stored like upstream but not read: upstream only uses it to start nscd inside its own Docker image.
- Cloudflared: no `LiveEvent` for tunnel state; the settings tab polls (see above), which is enough for one admin page.
Consequences: MAP.md lists only what cannot be verified without third-party accounts or hardware.
