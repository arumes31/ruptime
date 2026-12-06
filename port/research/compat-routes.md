# Upstream-compatible public routes (ADR-006)

Crate `ruptime-public` (`crates/public`). Every route below needs no session. Use the example requests with
`rust-anything app record --http` against the original (upstream 7ad2b5b on :3001), then `app replay` against ruptime.
Placeholders: `$BASE` = server origin, `$TOKEN` = push token of an active push monitor, `$ID` = monitor id in a public
status page group, `$SLUG` = published status page slug.

Upstream errors use `sendHttpError`: `{"status":"fail","msg":...}`, 404 when the message contains "not found", else 403.

## Push
| Request | Expected |
|---|---|
| `GET $BASE/api/push/$TOKEN` | 200 `{"ok":true}`, beat UP, msg "OK" |
| `GET $BASE/api/push/$TOKEN?status=down&msg=boom&ping=12.5` | 200 `{"ok":true}`, beat DOWN (explicit down skips retries) |
| `POST $BASE/api/push/$TOKEN?status=up&msg=FIRST&msg=SECOND` | 200, stored msg "FIRST" (first repeated key wins) |
| `GET $BASE/api/push/unknown-token` | 404 `{"ok":false,"msg":"Monitor not found or not active."}` |
| `GET $BASE/api/push/$TOKEN?ping=-1` | 404 `{"ok":false,"msg":"Invalid ping value. Must be between 0 and 100000000000 ms."}` |

Any method is accepted (upstream `router.all`). ruptime also accepts a trailing slash (upstream sends GET to the SPA and 404s other methods; harmless superset). Beats go through
`ruptime_engine::process_push_with` (retries, notifications, stats, `{"ok":true,"msg":"ping was not saved"}` inside the
same interval); as upstream, only `status=down` skips the retries, any other non-up status is a normal down result.
Known differences: ruptime also requires `type = 'push'`; internal errors answer
`{"ok":false,"msg":"Internal server error"}`.

## Monitor badges (SVG, `image/svg+xml; charset=utf-8`, CORS `*`)
| Request | Query params (upstream names and defaults) |
|---|---|
| `GET $BASE/api/badge/$ID/status` | `label`(Status) `upLabel`(Up) `downLabel`(Down) `pendingLabel`(Pending) `maintenanceLabel`(Maintenance) `upColor`(#66c20a) `downColor`(#c2290a) `pendingColor`(#f8a306) `maintenanceColor`(#1747f5) `style`(flat) `value` |
| `GET $BASE/api/badge/$ID/uptime` / `.../uptime/24` / `.../uptime/30d` | `label` `labelPrefix` `labelSuffix`(h) `prefix` `suffix`(%) `color`(by uptime) `labelColor` `style` `value` |
| `GET $BASE/api/badge/$ID/ping` / `.../ping/720` | same as uptime, `suffix`(ms), `color`(blue) |
| `GET $BASE/api/badge/$ID/avg-response` / `.../avg-response/48` | `label` `labelPrefix` `labelSuffix` `prefix` `suffix`(ms) `color`(blue) `labelColor` `style` `value` (hours capped at 720) |
| `GET $BASE/api/badge/$ID/cert-exp?date=1` | `upColor` `warnColor`(#eed202) `downColor` `warnDays`(14) `downDays`(7) `suffix`(" days", "" with date) ... |
| `GET $BASE/api/badge/$ID/response` | `label`(Response) `suffix`(ms) `color`(blue) ... |
| `GET $BASE/api/badge/abc/status` | 403 `{"status":"fail","msg":"Invalid monitor ID"}` |
| `GET $BASE/api/badge/$ID/status?style=bogus` | 403 (badge-maker validation message) |
| `GET $BASE/api/badge/$ID/uptime/5x` | 403 `Unsupported unit (x) for badge duration 5x` |
| `GET $BASE/api/badge/$ID/uptime/721h` (`1441m`, `366d`, `2y`) | 403 `The maximum number of hours is 720` (minutes 1440, days 365) |
| `GET $BASE/api/badge/$ID/avg-response/abc` | 403 `Invalid duration: NaNh` |

Styles: flat, flat-square, plastic, for-the-badge, social (badge-maker 3.3.1 port, byte-identical on the fixture
cases in `crates/public/tests/fixtures/badges.json`). Durations use upstream's units and bucket tiers (`m` minutes,
`h` hours, `d`/`w`/`M`/`y` days). Badge and status page routes answer `cache-control: no-store` like upstream's
response cache. Known differences: no server-side response cache; `hsl()` and space-separated `rgb()` colors count as
invalid; a public monitor without beats gets "N/A" on `/status` (upstream: 403 TypeError). As upstream, a monitor
counts as public when it sits in a public group of any status page, published or not. Trailing slashes are accepted.

## Status pages
| Request | Expected |
|---|---|
| `GET $BASE/api/status-page/$SLUG` | 200 `PublicStatusPage` `{config, incidents, maintenance}` |
| `GET $BASE/api/status-page/heartbeat/$SLUG` | 200 `{"heartbeatList":{"<id>":[...100 oldest first]},"uptimeList":{"<id>_24":0.99}}` |
| `GET $BASE/api/status-page/$SLUG/badge?label=Site&upColor=green&style=flat` | SVG Up / Degraded / Down / Maintenance / N/A (`partialColor` #F6BE00, `maintenanceColor` #808080) |
| `GET $BASE/api/status-page/$SLUG/manifest.json` | `{"name","start_url":"/status/$SLUG","display":"standalone","icons":[{"src","sizes":"128x128","type":"image/png"}]}` |
| `GET $BASE/status/$SLUG/rss` | RSS 2.0 (`application/rss+xml`), layout of the `feed` package |
| `GET $BASE/api/status-page/missing` | 404 `{"status":"fail","msg":"Status Page Not Found"}` |
| `GET $BASE/api/status-page/heartbeat/missing` | 200 `{"heartbeatList":{},"uptimeList":{}}` |
| `GET $BASE/status/$SLUG` (`/status`, `/status-page` = slug `default`) | `index.html` with the page's title, description, Open Graph meta, icon, manifest link and analytics script; unknown slug: plain `index.html`, 404 |
| `GET $BASE/` | mapped domain: that status page's HTML; else 302 `/status/<slug>` (entryPage `statusPage-<slug>`) or `/dashboard` |
| `GET $BASE/.well-known/change-password` | 302 `/settings/security` (deliberate: upstream redirects to its wiki page about the CLI reset; the well-known URL is meant to open the change-password page, ADR-014) |
| `GET $BASE/api/entry-page` (Host: mapped domain) | `{"type":"statusPageMatchedDomain","statusPageSlug":"..."}` else `{"type":"entryPage","entryPage":"dashboard"}` |
| `GET $BASE/api/entry` | ruptime-only (port/API.md): `{"status_page_slug": "..."|null}` |

Known shape differences (frozen contract wins): the status page JSON is `{config, incidents, maintenance}` with
groups under `config.groups` (upstream: `{config, incidents, publicGroupList, maintenanceList}` with camelCase keys);
heartbeats use the `Heartbeat` shape in snake_case but only `monitor_id`, `status`, `time` and `ping` are filled, `msg`
is empty (upstream `toPublicJSON`: status, time, msg "", ping). The server-rendered HTML has no `window.preloadData`.
Unpublished pages return 404 on all slug routes (upstream serves them) and an N/A badge. RSS down items use
`<monitor id>-<time>` guids (upstream prints `undefined-<time>`). Not ported: `/api/status-page/:slug/incident-history`.

## Prometheus
| Request | Expected |
|---|---|
| `GET $BASE/metrics` with setting `prometheusApiEnabled` not `true` | 404 "Not Found" |
| `GET $BASE/metrics` without credentials | 401, `WWW-Authenticate: Basic` |
| `GET $BASE/metrics` with `Authorization: Basic base64(user:password)` (setting `apiKeysEnabled` not true) | 200 `text/plain; version=0.0.4; charset=utf-8` |
| `GET $BASE/metrics` with `Authorization: Basic base64(any:uk1_secret)` (`apiKeysEnabled` true) | 200 |
| same, setting `disableAuth` true | 200 without credentials |

Metrics (prom-client 13 layout): `monitor_cert_days_remaining`, `monitor_cert_is_valid`, `monitor_uptime_ratio{window=1d|30d|365d}`,
`monitor_response_time_seconds{window}`, `monitor_response_time` (-1 without ping), `monitor_status`. Labels: sanitized
tag names (values sorted, comma-joined), `monitor_id`, `monitor_name`, `monitor_type`, `monitor_url`,
`monitor_hostname`, `monitor_port` (`"null"` when unset). Differences: no Node process / HTTP metrics; values are
computed per scrape for active monitors that have a beat.
