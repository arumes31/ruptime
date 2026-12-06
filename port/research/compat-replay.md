# Compat replay: public routes, upstream vs ruptime

MAP.md open item "replay the compatible public routes against the original". Routes from
`port/research/compat-routes.md`, requested in the same order on both servers with the same data, and diffed.

## Method

- **Upstream**: official image `louislam/uptime-kuma:3.0.0-beta.4` (image `sha256:cbd5af9b…`, built
  2026-12-01T06:59Z; `upstream/package.json` is `3.0.0-beta.4`, reference commit 7ad2b5b is the Weblate commit 8 min
  later, no server code change). SQLite (`UPTIME_KUMA_DB_TYPE=sqlite`), `TZ=UTC`, admin from `UK_INITIAL_ADMIN_*`,
  port 13001.
- **ruptime**: `git archive` of HEAD **2c3395b** built with `cargo build -p ruptime-server`
  (`CARGO_TARGET_DIR=target-compat`), web dist from `trunk build` (trunk 0.22.2) of `crates/web`, fresh Postgres DB
  `agent_compat` in `ruptime-pg`, `TZ=UTC`, port 13002. An earlier run on df92259 gave the same result except the
  points marked "since df92259" below.
- **Data** (`compat/dataset.mjs`, created in the same order so ids match): tag `env`; monitors 1 Push Up (push,
  tag `prod`), 2 Push Down (push), 3 Example HTTPS (http `https://example.com/`, 300 s, tag `edge`), 4 Push Maint
  (push, in maintenance), 5 Hidden Push (push, on no status page), 6 Paused Push (push, inactive); push interval 3600 s
  so no timeout beat lands during the replay. Status page `compat` (description, footer, RSS title, Google analytics
  id, icon `/icon.svg`, domain `status.compat.test`, groups Services [1, 3] and Other [2, 4]), one pinned incident,
  one manual maintenance on monitor 4 and the page; `prometheusApiEnabled` on. Upstream through better-auth sign-in +
  socket.io (`compat/setup-upstream.mjs`, minimal socket.io client in `compat/sio.mjs`), ruptime through its REST API
  (`compat/setup-ruptime.mjs`). Upstream is then restarted once, because it registers tag names as Prometheus labels
  only at startup.
- **Replay** (`compat/replay.mjs`, Node built-ins only, `node:http` so a custom `Host` header goes through): push
  requests first (17; they produce the heartbeats: up, same-window, explicit down, repeated `msg`, non-up status, ping 0,
  maintenance, paused, unknown token, ping -1 / too big / NaN, PUT, DELETE, empty status, empty token, trailing
  slashes), 5 s settle, then 92 reads: every badge kind with defaults, all parameters, every style, invalid styles,
  every duration unit, every limit and error; status page JSON / heartbeat / badge / manifest / RSS / HTML (also
  missing and upper-case slugs, `/status`, `/status-page`); incident history; entry page and `/` with and without the
  mapped `Host`; change-password; robots.txt; SPA path; `/upload`; `/metrics` without, with wrong and with correct
  Basic credentials.
- **Diff** (`compat/normalise.mjs`): status code, `content-type`, `cache-control`, `access-control-allow-origin`,
  `location`, `www-authenticate`, `x-frame-options`, and the body after removing what must differ: timestamps,
  measured pings (number vs null kept), latency/day digits in ping/response/cert badges, host:port in RSS, metric
  values; `; charset=utf-8` on JSON. Documented contract shapes are compared by meaning: status page JSON projected to
  config/groups/monitors/tags/incidents/maintenance, heartbeats to upstream's `toPublicJSON` fields; HTML to the head's
  page-specific tags (title, meta, link, analytics scripts) without each app's own shell tags (charset, viewport,
  theme-color, bundles).
- Rerun: `cd port/research/compat && sh reset.sh && node replay.mjs http://localhost:13001 http://localhost:13002 <out>`,
  then `node show.mjs <out>/results.json [regex] [--raw]` for the diffs and `node table.mjs <out>/results.json` for the
  table below. Run 4 output: `target-compat/results-2c3395b.json`.

## Result

109 cases: **76 identical** after normalisation, 19 expected or trivial differences, 5 bugs (14 cases; BUG-2 alone
is 10). All push results (status, body, and the beats they leave: statuses, pings, uptime ratios,
RSS items, metrics) match, including the same-window "ping was not saved", explicit down without retries,
`ping=0` as null and the maintenance beat (the stored `msg`, e.g. first-wins for a repeated key, is not visible on public routes and was not checked). All badges are byte-identical (ping, response and cert badges with their measured digits masked; all five styles,
all parameters, every duration unit and every error message) apart from BUG-1/BUG-2. Status page JSON, heartbeat
statuses/uptimes, status badge, manifest and the status page HTML head (title, description, Open Graph, icon,
manifest link, Google analytics scripts) are identical in meaning.

| # | Request | Case | Status U / R | Result |
|---|---|---|---|---|
| 1 | `GET /api/push/compatUpToken000000000000000001` | push up default | 200 / 200 | identical |
| 2 | `GET /api/push/compatUpToken000000000000000001?status=up&msg=again&ping=5` | push up same window | 200 / 200 | identical |
| 3 | `GET /api/push/compatDownToken00000000000000001?status=down&msg=boom&ping=12.5` | push down explicit | 200 / 200 | identical |
| 4 | `POST /api/push/compatDownToken00000000000000001?status=up&msg=FIRST&msg=SECOND` | push POST repeated msg | 200 / 200 | identical |
| 5 | `GET /api/push/compatDownToken00000000000000001?status=bogus&msg=weird` | push status=bogus (non-up) | 200 / 200 | identical |
| 6 | `GET /api/push/compatHiddenToken000000000000001?ping=0` | push ping=0 | 200 / 200 | identical |
| 7 | `GET /api/push/compatMaintToken0000000000000001?msg=m` | push maintenance monitor | 200 / 200 | identical |
| 8 | `GET /api/push/compatPausedToken000000000000001` | push paused monitor | 404 / 404 | identical |
| 9 | `GET /api/push/unknown-token` | push unknown token | 404 / 404 | identical |
| 10 | `GET /api/push/compatUpToken000000000000000001?ping=-1` | push ping=-1 | 404 / 404 | identical |
| 11 | `GET /api/push/compatUpToken000000000000000001?ping=100000000001` | push ping too big | 404 / 404 | identical |
| 12 | `GET /api/push/compatUpToken000000000000000001?ping=abc&status=down&msg=nan` | push ping=abc | 200 / 200 | identical |
| 13 | `PUT /api/push/compatUpToken000000000000000001?status=up&msg=put` | push PUT method | 200 / 200 | identical |
| 14 | `DELETE /api/push/compatUpToken000000000000000001?status=` | push DELETE method, empty status | 200 / 200 | identical |
| 15 | `GET /api/push/` | push empty token | 404 / 404 | BUG-5 (low): upstream answers the push JSON 404, ruptime the generic API 404 |
| 16 | `GET /api/push/unknown-token/` | push GET trailing slash (unknown token) | 200 / 404 | expected: ruptime accepts a trailing slash, upstream does not (GET falls to its SPA, 200 HTML) |
| 17 | `POST /api/push/unknown-token/` | push POST trailing slash (unknown token) | 404 / 404 | expected: as above (upstream: express 404 HTML) |
| 18 | `GET /api/badge/1/status` | badge status up | 200 / 200 | identical |
| 19 | `GET /api/badge/2/status` | badge status down | 200 / 200 | identical |
| 20 | `GET /api/badge/3/status` | badge status http | 200 / 200 | identical |
| 21 | `GET /api/badge/4/status` | badge status maintenance | 200 / 200 | identical |
| 22 | `GET /api/badge/5/status` | badge status not public | 200 / 200 | identical |
| 23 | `GET /api/badge/6/status` | badge status paused, not public | 200 / 200 | identical |
| 24 | `GET /api/badge/999/status` | badge status unknown id | 200 / 200 | identical |
| 25 | `GET /api/badge/abc/status` | badge status id abc | 403 / 403 | BUG-2: same status/body, no `access-control-allow-origin: *` on the error |
| 26 | `GET /api/badge/1/status?label=L&upLabel=UP!&downLabel=DN&pendingLabel=PD&maintenanceLabel=MT&upColor=%23123456&downColor=red&pendingColor=abc&maintenanceColor=rgb(1,2,3)` | badge status all params | 200 / 200 | identical |
| 27 | `GET /api/badge/2/status?label=L&upLabel=UP!&downLabel=DN&pendingLabel=PD&maintenanceLabel=MT&upColor=%23123456&downColor=red&pendingColor=abc&maintenanceColor=rgb(1,2,3)` | badge status down all params | 200 / 200 | identical |
| 28 | `GET /api/badge/4/status?label=L&upLabel=UP!&downLabel=DN&pendingLabel=PD&maintenanceLabel=MT&upColor=%23123456&downColor=red&pendingColor=abc&maintenanceColor=rgb(1,2,3)` | badge status maint all params | 200 / 200 | identical |
| 29 | `GET /api/badge/1/status?value=Custom` | badge status value override | 200 / 200 | identical |
| 30 | `GET /api/badge/1/status?style=flat-square` | badge status style flat-square | 200 / 200 | identical |
| 31 | `GET /api/badge/1/status?style=plastic` | badge status style plastic | 200 / 200 | identical |
| 32 | `GET /api/badge/1/status?style=for-the-badge` | badge status style for-the-badge | 200 / 200 | identical |
| 33 | `GET /api/badge/1/status?style=social` | badge status style social | 200 / 200 | identical |
| 34 | `GET /api/badge/1/status?style=bogus` | badge status style bogus | 403 / 403 | BUG-2 |
| 35 | `GET /api/badge/2/status/` | badge status trailing slash | 200 / 200 | expected: trailing slash accepted by ruptime (upstream: SPA HTML) |
| 36 | `GET /api/badge/1/uptime` | badge uptime | 200 / 200 | identical |
| 37 | `GET /api/badge/1/uptime/24` | badge uptime 24 | 200 / 200 | identical |
| 38 | `GET /api/badge/1/uptime/30d` | badge uptime 30d | 200 / 200 | identical |
| 39 | `GET /api/badge/2/uptime/1w` | badge uptime 1w | 200 / 200 | identical |
| 40 | `GET /api/badge/2/uptime/1M` | badge uptime 1M | 200 / 200 | identical |
| 41 | `GET /api/badge/2/uptime/1y` | badge uptime 1y | 200 / 200 | identical |
| 42 | `GET /api/badge/2/uptime/90m` | badge uptime 90m | 200 / 200 | identical |
| 43 | `GET /api/badge/2/uptime/720h` | badge uptime 720h | 200 / 200 | identical |
| 44 | `GET /api/badge/2/uptime/721h` | badge uptime 721h | 403 / 403 | BUG-2 |
| 45 | `GET /api/badge/2/uptime/1441m` | badge uptime 1441m | 403 / 403 | BUG-2 |
| 46 | `GET /api/badge/2/uptime/366d` | badge uptime 366d | 403 / 403 | BUG-2 |
| 47 | `GET /api/badge/2/uptime/2y` | badge uptime 2y | 403 / 403 | BUG-2 |
| 48 | `GET /api/badge/2/uptime/5x` | badge uptime 5x | 403 / 403 | BUG-2 |
| 49 | `GET /api/badge/2/uptime/abc` | badge uptime abc | 403 / 403 | BUG-2 |
| 50 | `GET /api/badge/2/uptime/0` | badge uptime 0 | 200 / 200 | identical |
| 51 | `GET /api/badge/2/uptime/24?labelPrefix=pre&label=Up&labelSuffix=hrs&prefix=%3E&suffix=pct&color=purple&labelColor=%23333` | badge uptime params | 200 / 200 | identical |
| 52 | `GET /api/badge/2/uptime` | badge uptime down monitor | 200 / 200 | identical |
| 53 | `GET /api/badge/4/uptime` | badge uptime maint monitor | 200 / 200 | identical |
| 54 | `GET /api/badge/5/uptime` | badge uptime not public | 200 / 200 | identical |
| 55 | `GET /api/badge/1/uptime?value=99` | badge uptime value | 200 / 200 | BUG-1: colour for out-of-range values (`#c2290a` vs upstream `#0a0a0a`) |
| 56 | `GET /api/badge/1/ping` | badge ping | 200 / 200 | identical |
| 57 | `GET /api/badge/1/ping/720` | badge ping 720 | 200 / 200 | identical |
| 58 | `GET /api/badge/2/ping` | badge ping down monitor | 200 / 200 | identical |
| 59 | `GET /api/badge/2/ping/48?labelPrefix=pre&label=Up&labelSuffix=hrs&prefix=%3E&suffix=pct&color=purple&labelColor=%23333` | badge ping params | 200 / 200 | identical |
| 60 | `GET /api/badge/2/ping/721` | badge ping 721 | 403 / 403 | BUG-2 |
| 61 | `GET /api/badge/5/ping` | badge ping not public | 200 / 200 | identical |
| 62 | `GET /api/badge/2/avg-response` | badge avg-response | 200 / 200 | identical |
| 63 | `GET /api/badge/2/avg-response/48` | badge avg-response 48 | 200 / 200 | identical |
| 64 | `GET /api/badge/2/avg-response/1000` | badge avg-response 1000 (capped) | 200 / 200 | identical |
| 65 | `GET /api/badge/2/avg-response/abc` | badge avg-response abc | 403 / 403 | BUG-2 |
| 66 | `GET /api/badge/4/avg-response` | badge avg-response no ping | 200 / 200 | identical |
| 67 | `GET /api/badge/2/avg-response/24?labelPrefix=pre&label=Up&labelSuffix=hrs&prefix=%3E&suffix=pct&color=purple&labelColor=%23333` | badge avg-response params | 200 / 200 | identical |
| 68 | `GET /api/badge/1/cert-exp` | badge cert-exp no cert | 200 / 200 | identical |
| 69 | `GET /api/badge/1/cert-exp?date=1` | badge cert-exp no cert date | 200 / 200 | identical |
| 70 | `GET /api/badge/3/cert-exp` | badge cert-exp https | 200 / 200 | identical |
| 71 | `GET /api/badge/3/cert-exp?date=1` | badge cert-exp https date | 200 / 200 | identical |
| 72 | `GET /api/badge/3/cert-exp?warnDays=9999&downDays=2&warnColor=orange` | badge cert-exp https warnDays | 200 / 200 | identical |
| 73 | `GET /api/badge/3/cert-exp?downDays=9999&downColor=black&upLabel=x` | badge cert-exp https downDays | 200 / 200 | identical |
| 74 | `GET /api/badge/5/cert-exp` | badge cert-exp not public | 200 / 200 | identical |
| 75 | `GET /api/badge/2/response` | badge response push | 200 / 200 | identical |
| 76 | `GET /api/badge/4/response` | badge response no ping | 200 / 200 | identical |
| 77 | `GET /api/badge/2/response?labelPrefix=pre&label=Up&labelSuffix=hrs&prefix=%3E&suffix=pct&color=purple&labelColor=%23333` | badge response params | 200 / 200 | identical |
| 78 | `GET /api/badge/3/response` | badge response http | 200 / 200 | identical |
| 79 | `GET /api/badge/5/response` | badge response not public | 200 / 200 | identical |
| 80 | `GET /api/status-page/compat` | status page json | 200 / 200 | identical |
| 81 | `GET /api/status-page/missing` | status page json missing | 404 / 404 | identical |
| 82 | `GET /api/status-page/COMPAT` | status page json uppercase slug | 200 / 200 | identical |
| 83 | `GET /status/Compat` | status page html uppercase slug | 200 / 200 | identical |
| 84 | `GET /status/COMPAT/rss` | status page rss uppercase slug | 200 / 200 | expected: same guid difference |
| 85 | `GET /api/status-page/heartbeat/compat` | status page heartbeat | 200 / 200 | expected: timing only (upstream's HTTP monitor beat once more after the container restart); all push beats, statuses, pings and uptimes identical |
| 86 | `GET /api/status-page/heartbeat/missing` | status page heartbeat missing | 200 / 200 | identical |
| 87 | `GET /api/status-page/compat/badge` | status page badge | 200 / 200 | identical |
| 88 | `GET /api/status-page/compat/badge?label=Site&upColor=green&downColor=red&partialColor=yellow&maintenanceColor=blue&style=flat-square&upLabel=Fine&downLabel=Bad&partialLabel=Meh&maintenanceLabel=Work` | status page badge params | 200 / 200 | identical |
| 89 | `GET /api/status-page/missing/badge` | status page badge missing | 200 / 200 | identical |
| 90 | `GET /api/status-page/compat/manifest.json` | status page manifest | 200 / 200 | identical |
| 91 | `GET /api/status-page/missing/manifest.json` | status page manifest missing | 404 / 404 | identical |
| 92 | `GET /status/compat/rss` | status page rss | 200 / 200 | expected: down-item guid `2-<time>` vs upstream `undefined-<time>` (documented) |
| 93 | `GET /status/missing/rss` | status page rss missing | 404 / 404 | BUG-4 (low): 404 both, upstream body is the SPA index.html, ruptime `text/plain` "Not Found" |
| 94 | `GET /status/compat` | status page html | 200 / 200 | identical |
| 95 | `GET /status/missing` | status page html missing | 404 / 404 | expected: 404 both; app shell (index.html) differs by design |
| 96 | `GET /status` | status html /status (default) | 404 / 404 | expected: 404 both (no `default` slug); app shell differs |
| 97 | `GET /status-page` | status html /status-page (default) | 404 / 404 | expected: as above |
| 98 | `GET /api/status-page/compat/incident-history` | incident-history (not ported) | 200 / 200 | expected: ported since df92259; same envelope, incidents in ruptime's `Incident` shape (snake_case, `resolved` instead of `active`), like the status page JSON |
| 99 | `GET /api/entry-page` | entry page | 200 / 200 | expected: upstream `entryPage` is null/absent until the setting is saved, ruptime fills the default `dashboard` |
| 100 | `GET /api/entry-page` (host: status.compat.test) | entry page mapped host | 200 / 200 | identical |
| 101 | `GET /` | root | 302 / 302 | trivial: same 302 Location; upstream adds a `text/plain` "Found. Redirecting" body |
| 102 | `GET /` (host: status.compat.test) | root mapped host | 200 / 200 | trivial: same status page HTML; ruptime adds `cache-control: no-store` |
| 103 | `GET /.well-known/change-password` | change-password | 302 / 302 | BUG-3 (decide): upstream 7ad2b5b redirects to the GitHub wiki reset page, ruptime to `/settings/security` |
| 104 | `GET /robots.txt` | robots.txt | 200 / 200 | trivial: same body; `text/plain` without `; charset=utf-8` |
| 105 | `GET /dashboard` | dashboard SPA path | 200 / 200 | expected: app shell differs by design |
| 106 | `GET /upload/nothing.png` | unknown upload | 404 / 200 | expected (design): ruptime stores logos inline as data URLs and has no `/upload`; upstream 404 "File not found.", ruptime SPA 200 |
| 107 | `GET /metrics` | metrics no auth | 401 / 401 | trivial: 401 + `WWW-Authenticate: Basic` both; upstream body "Unauthorized" (text/html), ruptime empty |
| 108 | `GET /metrics` (authorization: Basic …) | metrics wrong password | 401 / 401 | trivial: as above |
| 109 | `GET /metrics` (authorization: Basic …) | metrics basic auth | 200 / 200 | expected: every series upstream has is identical in labels (incl. tag label `env`) and value except measured ping and the push monitors' `monitor_url` (setup artefact: upstream UI stores `https://`, ruptime null); ruptime also emits `monitor_uptime_ratio`/`monitor_response_time_seconds` for push monitors (upstream only for monitors with a stats cache entry) |

## BUGs

### BUG-1 (low): uptime badge colour for an out-of-range value

`GET /api/badge/1/uptime?value=99`

- upstream: 200 SVG, message `9900%`, value colour `fill="#0a0a0a"`
- ruptime: 200 SVG, message `9900%`, value colour `fill="#c2290a"`

Upstream `percentageToColor` passes `hsl(p*80+10, 90%, 40%)` to chroma-js, whose `hsl2rgb` corrects each channel by
±1 only once (no full modulo), so hues above 360 (or below 0) come out as near-black/odd colours. ruptime's
`crates/public/src/badge.rs` `percentage_to_color` wraps with `rem_euclid(360.0)` / `rem_euclid(1.0)`. Only reachable
with the `value` override (upstream: "for demo purpose only") or a negative value; real uptimes (0..1) agree. Fix:
compute `t = h/360 ± 1/3` and apply a single `if t < 0 { t += 1 } if t > 1 { t -= 1 }` like chroma.

### BUG-2 (low): badge error responses lack `Access-Control-Allow-Origin: *`

Every `/api/badge/:id/*` error, e.g. `GET /api/badge/2/uptime/5x`:

- upstream: 403, `content-type: application/json; charset=utf-8`, `access-control-allow-origin: *`,
  `{"status":"fail","msg":"Unsupported unit (x) for badge duration 5x"}`
- ruptime: 403, `content-type: application/json`, **no** `access-control-allow-origin`, same body

Same for `/api/badge/abc/status`, `?style=bogus`, `uptime/721h|1441m|366d|2y|abc`, `ping/721`, `avg-response/abc`.
Upstream calls `allowAllOrigin(response)` before the `try`, so errors carry it; ruptime adds it only on the SVG path
(`crates/public/src/badges.rs:64`), while `Fail::into_response` (`crates/public/src/lib.rs:102`) has no CORS header.
A cross-origin `fetch` of a badge cannot read the error message.

### BUG-3 (decide): `/.well-known/change-password` target

`GET /.well-known/change-password`

- upstream 7ad2b5b: 302 `Location: https://github.com/louislam/uptime-kuma/wiki/Reset-Password-via-CLI`
  (`server/server.js`)
- ruptime: 302 `Location: /settings/security`

compat-routes.md lists `/settings/security` as the upstream behaviour, which it is not (any more). Keep it as a
deliberate difference (ruptime has a password page; the well-known URL is meant to open one) and fix the doc, or
follow upstream.

### BUG-4 (low): RSS of an unknown slug

`GET /status/missing/rss`

- upstream: 404, `text/html`, the SPA `index.html` (`handleStatusPageRSSResponse`)
- ruptime: 404, `text/plain; charset=utf-8`, `Not Found`

A browser opening a mistyped feed link gets ruptime's bare text instead of the app (which then shows its own
not-found page). `/status/missing` already answers the 404 index.html on both.

### BUG-5 (low): push with an empty token

`GET /api/push/`

- upstream: 404 `{"ok":false,"msg":"Monitor not found or not active."}` (the push route matches with an empty token)
- ruptime: 404 `{"error":"Not found"}` (the generic unknown-API answer)

Push clients that parse `msg` see a different error.

## Expected differences and doc corrections

- **Trailing slash**: compat-routes.md says upstream accepts `/api/push/:token/` and badge URLs with a trailing slash.
  It does not: GET falls through to the SPA (200 HTML), POST gets express's 404 HTML. ruptime accepting them is a
  harmless superset; the doc should say "ruptime also accepts".
- **incident-history** is ported since df92259 (compat-routes.md still says "Not ported"); incidents use ruptime's
  `Incident` shape like the status page JSON.
- **Status page HTML** carries `window.preloadData` since df92259 (compat-routes.md still says it has none); its JSON
  is ruptime's `PublicStatusPage` shape.
- **Metrics**: ruptime shows tag labels without a restart (upstream needs one) and window gauges for push monitors.
- **Entry page**: upstream sends `entryPage: null` (or omits it) until the setting is saved; ruptime sends `dashboard`.
- **Logos**: ruptime keeps uploaded logos inline as data URLs (no `/upload` route); an imported upstream backup whose
  `icon` is `/upload/logoN.png` will point at a missing file (SPA answer) unless the import converts it.
- **charset**: upstream adds `; charset=utf-8` to JSON and `text/plain`; ruptime omits it on JSON and robots.txt.

## Build note for the orchestrator

The first build used the working tree while other agents were mid-edit; Cargo then reused their newer object files
for the `git archive` copy too (archive mtimes are older), giving a mixed binary in which `/metrics` and
`/api/badge/2/uptime/0` failed with `403 {"status":"fail","msg":"Internal server error"}` (log: "The maximum number
of hours is 720"; `uptime::avg_ping(…, 8760)` after the engine change to hourly buckets). HEAD 2c3395b already calls
`avg_ping_days` in metrics and `hours.max(1)` in the badges, and the clean build passes both cases. When building
an archived tree into a shared target dir, `touch` the files first.
