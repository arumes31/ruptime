# REST API contract

FROZEN CONTRACT between UI and server crates. Changes go through the orchestrator.
Bodies are JSON with the types in `crates/core/src/lib.rs`. Errors: HTTP 4xx/5xx with `ApiError { error }`.
Auth: session cookie `ruptime_session` (HttpOnly, SameSite=Lax), set by login/setup. Every `/api/*` route
below the "Authenticated" heading requires it (extractor `ruptime_auth::AuthUser`), unless the setting
`disableAuth` is true.

## ruptime-auth (crate `auth`)
| Method | Path | Body | Response |
|---|---|---|---|
| GET | /api/auth/status | – | AuthStatus |
| POST | /api/auth/setup | SetupRequest | Me (sets cookie; 409 if a user exists) |
| POST | /api/auth/login | LoginRequest | LoginResponse (sets cookie on `ok`; rate limited) |
| POST | /api/auth/logout | – | 204 |
| GET | /api/auth/me | – | Me |
| POST | /api/auth/password | ChangePasswordRequest | 204 (revokes other sessions) |
| POST | /api/auth/logout-others | – | 204 |
| POST | /api/auth/2fa/prepare | `{password}` | TwoFaSetup |
| POST | /api/auth/2fa/enable | `{password, token}` | 204 |
| POST | /api/auth/2fa/disable | `{password, token}` | 204 |
| POST | /api/auth/2fa/verify | `{token}` | `{valid: bool}` |
| GET | /api/settings | – | JsonMap (all settings, keys upstream camelCase) |
| PUT | /api/settings | `{settings: JsonMap, current_password?: string}` | 204 (password required when changing `disableAuth`) |
| GET | /api/api-keys | – | Vec<ApiKey> |
| POST | /api/api-keys | ApiKey (name, expires) | ApiKey (with `key`, once) |
| POST | /api/api-keys/:id/enable, /disable | – | 204 |
| DELETE | /api/api-keys/:id | – | 204 |

Public helper used by other crates: `ruptime_auth::AuthUser` (axum extractor), `ruptime_auth::verify_api_key(&PgPool, &str) -> Option<i64>`.
Deliberate difference (CSRF): `AuthUser` answers 403 to a non-GET/HEAD/OPTIONS request whose `Sec-Fetch-Site` is present and not `same-origin`/`none` (session cookies are SameSite=Lax, which sibling subdomains pass); API-key routes are unaffected.

## ruptime-api (crate `api`) — Authenticated
| Method | Path | Body | Response |
|---|---|---|---|
| GET | /api/ws | – | WebSocket, server sends `LiveEvent` JSON text frames |
| GET | /api/server-info | – | ServerInfo |
| GET | /api/monitor-types | – | Vec<MonitorTypeInfo> |
| GET | /api/notification-providers | – | Vec<ProviderInfo> |
| GET | /api/monitors | – | Vec<Monitor> |
| POST | /api/monitors | Monitor | Monitor (engine Restart) |
| GET | /api/monitors/:id | – | Monitor |
| POST | /api/check-domain | Monitor (partial: type, url, hostname, config.grpcUrl) | `{ok: true, domain, tld}` or `{ok: false, msg: <i18n key>, msgi18n: true, meta}` (upstream checkDomain; check results are HTTP 200 either way, auth and malformed requests get the usual 4xx) |
| PUT | /api/monitors/:id | Monitor (replaces tags + notification_ids) | Monitor (engine Restart) |
| DELETE | /api/monitors/:id | – | 204 (engine Stop) |
| POST | /api/monitors/:id/pause, /resume | – | 204 |
| GET | /api/monitors/:id/heartbeats?limit=100&before=<rfc3339> | – | Vec<Heartbeat>, newest first |
| GET | /api/monitors/:id/important-heartbeats?page=1&per_page=25 | – | Page<Heartbeat> |
| GET | /api/heartbeats/latest?limit=100 | – | `{ "<monitor id>": Vec<Heartbeat> }` oldest first |
| DELETE | /api/monitors/:id/heartbeats | – | 204 |
| DELETE | /api/monitors/:id/events | – | 204 (clears `important`) |
| DELETE | /api/statistics | – | 204 (all heartbeats + stats) |
| GET | /api/uptime | – | Vec<UptimeSummary>; with an API key (Authorization header, no session) `{ok, uptime: [{id, name, type, active, pathName, tags, host, status, lastCheck, ping, uptime24h, uptime30d, avgPing24h, certExpiryDays}]}`. `host` is only the host of the monitor URL (or its hostname field), `status` the last heartbeat (0-3, null before the first check). ruptime addition for dashboards, not upstream. |
| GET | /api/monitors/:id/uptime | – | UptimeSummary |
| GET | /api/monitors/:id/domain-info | – | `{expiresOn, daysRemaining}` or `null` (cached domain expiry, never RDAP; upstream `domainInfo` event) |
| GET | /api/monitors/:id/chart?hours=24 | – | Vec<ChartPoint> |
| GET/POST | /api/tags | Tag | Vec<Tag> / Tag |
| PUT/DELETE | /api/tags/:id | Tag | Tag / 204 |
| GET/POST | /api/notifications | Notification | Vec<Notification> / Notification |
| PUT/DELETE | /api/notifications/:id | Notification | Notification / 204 |
| POST | /api/notifications/test | Notification | `{msg}` |
| GET/POST | /api/proxies | Proxy | Vec / Proxy |
| PUT/DELETE | /api/proxies/:id | Proxy | Proxy / 204 |
| GET/POST | /api/docker-hosts | DockerHost | Vec / DockerHost |
| PUT/DELETE | /api/docker-hosts/:id | DockerHost | DockerHost / 204 |
| POST | /api/docker-hosts/test | DockerHost | `{msg}` |
| GET/POST | /api/remote-browsers | RemoteBrowser | Vec / RemoteBrowser |
| PUT/DELETE | /api/remote-browsers/:id | RemoteBrowser | RemoteBrowser / 204 |
| POST | /api/remote-browsers/test | RemoteBrowser | `{msg}` |
| GET/POST | /api/maintenance | Maintenance | Vec / Maintenance |
| GET/PUT/DELETE | /api/maintenance/:id | Maintenance | Maintenance / 204 |
| POST | /api/maintenance/:id/pause, /resume | – | 204 |
| GET/POST | /api/status-pages | `{slug,title}` | Vec<StatusPage> / StatusPage |
| GET/PUT/DELETE | /api/status-pages/:slug | StatusPage (full, with groups) | StatusPage / 204 |
| GET/POST | /api/status-pages/:slug/incidents | Incident | Vec<Incident> / Incident |
| PUT/DELETE | /api/incidents/:id | Incident | Incident / 204 |
| POST | /api/incidents/:id/resolve, /unpin | – | 204 |
| GET | /api/backup/export | – | JSON document (monitors, notifications, tags, proxies, status pages, maintenance) |
| POST | /api/backup/import | `{data, mode: "skip"|"overwrite"}` | 204 |
| GET | /api/database/size | – | `{bytes}` |
| POST | /api/database/shrink | – | 204 |

## ruptime-public (crate `public`) — no auth; upstream-compatible paths
| Method | Path | Response |
|---|---|---|
| GET | /api/entry | `{status_page_slug: string?}` — status page mapped to the request Host |
| GET | /api/status-page/:slug | PublicStatusPage (404 if unpublished) |
| GET | /api/status-page/heartbeat/:slug | StatusPageHeartbeats |
| GET | /api/status-page/:slug/badge?label=&upLabel=... | SVG |
| GET | /api/status-page/:slug/manifest.json | web manifest |
| GET | /status/:slug/rss | RSS 2.0 |
| GET, POST | /api/push/:token?status=up&msg=OK&ping= | `{ok: true}` / `{ok:false,msg}` 404 |
| GET | /api/badge/:id/status, /uptime/:hours, /ping/:hours, /avg-response/:hours, /cert-exp, /response | SVG (shields-style, query params as upstream) |
| GET | /metrics | Prometheus text (HTTP basic auth: any user, password = API key; open if auth disabled) |

## ruptime-engine (crate `engine`) — library API used by api/public
- `ruptime_engine::run(state, rx)` — scheduler task.
- `ruptime_engine::uptime::summary(&PgPool, monitor_id) -> anyhow::Result<UptimeSummary>`; `summary_many(&PgPool, &[i64]) -> anyhow::Result<Vec<Summary>>` (same order; `Summary { uptime, avg_ping_30d, avg_ping_1y }`, one query per bucket table)
- `ruptime_engine::uptime::uptime(&PgPool, monitor_id, hours) -> anyhow::Result<f64>`
- `ruptime_engine::uptime::avg_ping(&PgPool, monitor_id, hours) -> anyhow::Result<Option<f64>>`
- `ruptime_engine::uptime::chart(&PgPool, monitor_id, hours) -> anyhow::Result<Vec<ChartPoint>>`
- `ruptime_engine::maintenance::status(&Maintenance, now) -> String` and `is_under_maintenance(&PgPool, monitor_id) -> anyhow::Result<bool>`
- `ruptime_engine::conditions::evaluate(&Value, &JsonMap) -> anyhow::Result<bool>`
- `ruptime_engine::notify::send(&AppState, &Notification, NotifyContext) -> anyhow::Result<String>`

## Revision 2 (2026-12-01, after the build round)
Additions agreed after the agents' contract requests:
- ruptime-auth: unchanged routes. Password is required only when switching `disableAuth` false -> true (upstream).
- ruptime-api:
  - `DELETE /api/monitors/:id?delete_children=true` (upstream deleteChildren).
  - `GET /api/important-heartbeats?page=1&per_page=25` -> Page<Heartbeat> across all monitors, newest first.
  - `GET /api/webpush/vapid-public-key` -> `{key}`; generates and stores `webpushPublicVapidKey`/`webpushPrivateVapidKey` on first use (`ruptime_notify_b::webpush::generate_vapid_keys`).
  - Backup document also has `docker_hosts`, `remote_browsers`.
  - Pause/resume/delete of a group applies to its descendants (engine Stop/Restart per monitor).
  - `Monitor.path_name` is filled on every read; `ServerInfo.is_container` from `/.dockerenv` or env `RUPTIME_CONTAINER`.
  - Path/query extraction errors also return `ApiError` JSON.
  - `/api/ws` closes a socket whose session is no longer valid; `LoggedOut` is never broadcast to everyone.
- ruptime-public: `GET /api/entry-page` -> `{type, statusPageSlug | entryPage}` (upstream). `/metrics` is 404 unless setting `prometheusApiEnabled` is true. Push goes through `ruptime_engine::process_push`.
- ruptime-engine:
  - `ruptime_engine::process_push(&AppState, monitor_id, Status, msg: String, ping: Option<f64>) -> anyhow::Result<PushOutcome>` owns push beats (stats, important flags, notifications, live events).
  - Persists `CheckResult.state` per monitor and passes it back as `CheckContext.state`; fills `child_names`, `settings`.
  - Fills `NotifyContext.timezone`/`last_down_time`; copies the VAPID settings into the config of `Webpush` notifications before sending; honours env `NOTIFICATION_PROXY` for the notification HTTP client.
  - Conditions: an array-valued variable passes when any element matches; failure messages per type as upstream.
- MonitorTypeInfo.common may also contain "docker_host", "remote_browser".

## Revision 3 (2026-12-05, parity audit fix round)
New core fields (see `crates/core/src/lib.rs`): `Heartbeat.response`, `Proxy.active`, `StatusPage.analytics_id/analytics_type/analytics_script_url/rss_title/show_only_last_heartbeat` (replaces `google_analytics_id`), `StatusPageMonitor.custom_url/type/cert_valid`, `Maintenance.created_at/timeslots/timezone_offset/duration_minutes`, `UptimeSummary.cert_chain` (`CertInfo`). Plugin: `TlsInfo.fingerprint256/chain`, `CheckResult.response`, `CheckFailure` (error with response/TLS info), `CheckContext.children_paused/data_dir`. Schema: `migrations/20261205000000_fix_round_contracts.sql`.

- ruptime-auth:
  - `GET/PUT /api/settings` only expose and accept upstream's "general" keys (allow-list); internal keys (`jwtSecret`, VAPID keys, `apiKeysEnabled`, `initServerTimezone`, ...) are neither returned nor writable. PUT validates `serverTimezone` (IANA name) and revokes other sessions when auth is switched back on.
  - Setup is refused 10 minutes after the first `GET /api/auth/status` that reported `setup_required` ("Setup has expired. Please restart the server").
  - Passwords are checked against Have I Been Pwned (k-anonymity range API) on setup and password change unless env `RUPTIME_DISABLE_LEAK_PWD_CHECK=1`; a failed lookup does not block.
  - Session cookie is `Secure` when `RUPTIME_COOKIE_SECURE` is set or the request arrived over HTTPS (`X-Forwarded-Proto: https` with setting `trustProxy`, or an https `Origin`).
  - API keys: a past `expires` is dropped on creation (upstream).
  - Library: `ruptime_auth::ensure_initial_admin(&PgPool) -> anyhow::Result<()>` (env `RUPTIME_INITIAL_ADMIN_USERNAME` / `RUPTIME_INITIAL_ADMIN_PASSWORD`, only when no user exists), `ruptime_auth::reset_password(&PgPool, username: Option<&str>, new_password: &str) -> anyhow::Result<String>` (returns the username; revokes sessions), `ruptime_auth::remove_2fa(&PgPool, username: Option<&str>) -> anyhow::Result<String>`, `ruptime_auth::verify_password(&PgPool, username: &str, password: &str) -> anyhow::Result<bool>` (for /metrics basic auth; same rate limiting rules as login apply at the caller).
- ruptime-api:
  - Pause/resume of a group only changes the group's own `active` (children keep theirs; the engine stops/starts descendants). Supersedes Revision 2.
  - `GET /api/monitors/:id/heartbeats?hours=N` -> every beat of the last N hours, oldest first (upstream getMonitorBeats); without `hours` unchanged.
  - `GET /api/monitors/:id/screenshot` -> image/png of the last real-browser screenshot (404 when none).
  - `GET /api/monitors/:id/push-example?language=<id>` -> `{code}`; `GET /api/push-examples` -> `[{id, name}]` (upstream getPushExample, texts from upstream `extra/push-examples`).
  - `GET /api/pm2-processes` -> `Vec<String>`; `GET /api/apprise` -> `{installed: bool}`; `POST /api/chrome/test` `{executable}` -> `{msg}` (version string).
  - `PUT /api/tags/:id/monitors` `{monitor_ids: [..], value?: string}` -> 204 (assign a tag to exactly these monitors; upstream TagEditDialog). `GET /api/tags` items carry `monitor_count` is NOT added; the UI counts from the monitor list.
  - `POST /api/status-pages/:slug/incidents/unpin` -> 204 unpins every pinned incident of the page (upstream unpinIncident); the per-id route stays.
  - Incident create/edit: a missing `pin` means pinned (upstream).
  - Maintenance reads fill `created_at`, `timeslots`, `timezone_offset`, `duration_minutes`. `POST /api/maintenance` ignores them.
  - Proxies: `active` is stored; inactive proxies are not used by checks.
  - Docker host test, remote browser test, chrome test and PM2 list call `ruptime_monitors_svc` (below).
  - First login adopts the browser timezone: `POST /api/server-timezone/init` `{timezone}` -> 204, sets `serverTimezone` only if unset and `initServerTimezone` not yet done.
- ruptime-monitors-svc (library API for ruptime-api):
  - `ruptime_monitors_svc::docker::test_host(host: &DockerHost, data_dir: &str) -> anyhow::Result<String>` (client-certificate TLS as in checks).
  - `ruptime_monitors_svc::real_browser::test_remote(url: &str) -> anyhow::Result<String>` (connects and returns the browser version), `ruptime_monitors_svc::real_browser::test_chrome(executable: &str) -> anyhow::Result<String>`.
  - `ruptime_monitors_svc::pm2::process_list() -> anyhow::Result<Vec<String>>`.
- ruptime-engine (library API):
  - `ruptime_engine::server_timezone(&PgPool) -> String`: the one resolver (env `TZ`, then setting `serverTimezone`, then "UTC"), used by engine, api and public alike.
  - `ruptime_engine::maintenance::status(&Maintenance, now, server_tz: &str) -> String` (signature change), `ruptime_engine::maintenance::timeslots(&Maintenance, now, server_tz: &str) -> Vec<MaintenanceTimeslot>`, `ruptime_engine::maintenance::describe(&mut Maintenance, now, server_tz: &str)` fills status, timeslots, timezone_offset, duration_minutes.
  - `uptime::summary` fills `cert_chain`.
- ruptime-public:
  - `/metrics`: Basic auth with username + password while setting `apiKeysEnabled` is not true, API key as password once it is (upstream `apiAuth`).
  - `GET /status/:slug`, `/status`, `/status-page` (slug `default`): server-rendered `index.html` with `<title>`, description and Open Graph meta, favicon, manifest link and the analytics script of the page; HTTP 404 (same HTML) for unknown or unpublished slugs. `GET /`: mapped domain -> that status page's HTML; else 302 to `/status/<entryPage slug>` or `/dashboard`.
  - `GET /.well-known/change-password` -> 302 `/settings/security`.
  - `ruptime_public::spa_index(State<AppState>) -> Response`: plain `index.html` for the SPA fallback (used by the server crate).
  - Uptime/ping badge durations beyond upstream's limits (720h, 1440m, 365d) return upstream's error; heartbeat route answers 200 with empty lists for an unknown slug; RSS honours `rss_title`.
- ruptime-server (binary): `ruptime reset-password [--username U] --new-password P`, `ruptime remove-2fa [--username U]`; env `RUPTIME_SSL_KEY` / `RUPTIME_SSL_CERT` (PEM paths) switch the listener to HTTPS; `X-Frame-Options: SAMEORIGIN` on every response unless `RUPTIME_DISABLE_FRAME_SAMEORIGIN=1`; `/api/ws` rejects a foreign `Origin` unless `RUPTIME_WS_ORIGIN_CHECK=bypass`; graceful shutdown on SIGINT/SIGTERM; `.env` in the working directory is loaded.

## Revision 4 (2026-12-06, MAP gaps round)
- core: `Field.and_when: Vec<FieldCond>` (skipped when empty) and `Field::and_when(key, values)`; a field shows only
  when `show_when` and every `and_when` hold.
- auth: `verify_secret` also accepts upstream bcrypt (`$2a$/$2b$/$2y$`) and better-auth scrypt (`salt:hexkey`, NFKC,
  N=16384 r=16 p=1 dkLen=64); a successful login rehashes them to argon2. Update check: while `checkUpdate` is not
  false, `info.latest_version` comes from GitHub `releases/latest` of this repo (boot + every 48 h, and on saving the
  setting).
- api, public REST API (upstream `requireApiKey`; errors `{ok:false,msg}`; order: `apiEnabled` 403 "The API is
  disabled" → shared 60/min limiter 429 "Too frequently, try again later." → 401 "Missing API key" / "Invalid API key";
  the key is the last word of `Authorization`, cookies never count). Deliberate difference: an IP with 30 failed key checks
  in the last minute gets the same 429 before the shared bucket, so junk keys cannot drain it for everyone:
  - `GET /api/info` (API key only) → `{ok, info:{primaryBaseURL, serverTimezone, serverTimezoneOffset, version,
    latestVersion, isContainer, dbType:"postgres", runtime:{platform, arch}}}`.
  - `GET /api/monitors` with `Authorization` and no session cookie → `{ok, monitors:[{id, name, type, active, parent,
    childrenIDs, tags, path, pathName, interval, weight}]}`; session requests keep `Vec<Monitor>`.
  - `GET /api/openapi.json` (OpenAPI 3.1; session or API key; `apiEnabled`), `GET /api/docs` (self-contained HTML).
    Deliberate difference: both have a per-IP limit of 60/min (429), checked after `apiEnabled`, since a key check
    can cost an argon2 hash. auth also verifies upstream 1.x `password-hash` SHA-1 hashes.
  - `POST /mcp`: MCP Streamable HTTP, stateless JSON responses; revisions 2025-11-25 (and older initialize-era
    versions) and 2026-07-28 (`server/discover`, `_meta` protocol version, header validation). Tools `get_info`,
    `get_monitors`. Origin must match Host; other methods 405.
- api, cloudflared: `GET /api/cloudflared` → `{installed, running, token, message, errorMessage}`;
  `POST /api/cloudflared/start {token}`; `POST /api/cloudflared/stop {currentPassword}` (400
  `{error:"Incorrect current password"}` unless auth is disabled); `DELETE /api/cloudflared/token` (204). Setting
  `cloudflaredTunnelToken` is not in the generic settings routes. Env `RUPTIME_CLOUDFLARED_TOKEN` (fallback
  `UPTIME_KUMA_CLOUDFLARED_TOKEN`) overrides it and autostarts.
- public: `GET /api/status-page/{slug}/incident-history?cursor=` → `{ok, incidents:[Incident], total, nextCursor,
  hasMore}` (10 per page, newest first; 404 unknown slug, 403 "Invalid cursor"). Server-rendered status pages carry
  `<script id="preload-data">window.preloadData = <GET /api/status-page/{slug} JSON></script>`. Monitor badges send
  `Access-Control-Allow-Origin: *` on errors too; `/api/push/` answers like an unknown token.
- engine: `uptime::uptime` / `avg_ping` read hourly buckets (max 720 h, upstream's error text).
- import (new crate): `ruptime_import::import_upstream(pool, source, &ImportOptions) -> ImportReport`; server
  subcommand `ruptime import-upstream <kuma.db | mysql://…> [--auth-secret <s>]`.
