# Changelog

All notable changes are recorded here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Changed
- Monitor list: a "Select" button next to the search enters selection mode with nothing selected, for bulk pause, resume, delete or tagging of chosen monitors; the list keeps its scroll position after a delete or an edit instead of jumping to the top.
- Dashboard list: pending pills are blue like maintenance; drop a monitor on a group to move it in, on another row to move it into that row's group (or the top level), or on empty list space to move it to the top level.
- README: new demo GIF of the compact list, filters, an outage and the dark theme (`bench/record-demo.js` records it).
- Dashboard list: compact one-line rows with status-icon uptime pills, tags beside the name, filter chips coloured by status (down red, pending and maintenance blue) and quick filter tokens; dark mode uses the Night Signal palette. The "Remove from group" drop zone is gone: set the group in the monitor settings.
- The interface, status page default accent and notification emails use the logo green (`#0b7a2a`, with a lighter `#4cc06a` for green text in dark mode).

### Added
- Dockerfile `FEATURES` build argument, e.g. `--build-arg FEATURES=ruptime-monitors-svc/oracle` for Oracle monitoring.
- `bench/`: resource and dashboard-load comparison with Uptime Kuma; results in the README.
- Multi-arch container image: `ghcr.io/arumes31/ruptime` is published for `linux/amd64` and `linux/arm64`.
- Alerting: per-link delay and escalation, recoveries only to channels that got the DOWN alert, channel tag and active-hour rules, template preview, SMTP certificate expiry.

### Fixed
- DKIM signatures of alert mails with an HTML part (the normal case) verify again; before, the signature did not match the `Content-Type` header.
- Remote browsers behind `wss://` or `https://` connect again; a dependency update had switched off TLS in the browser client.
- The container health check uses HTTPS when `RUPTIME_SSL_KEY` and `RUPTIME_SSL_CERT` are set in the container environment (not only in a mounted `.env`); such containers were always reported unhealthy.
- RADIUS monitors send a Message-Authenticator (RFC 3579): FreeRADIUS 3.2.5+ (BlastRADIUS fix) dropped every request without it, so checks timed out.
- Real-browser monitors work in the container: the image ships Chromium (and fonts) and launches it without Chrome's own sandbox there.
- Alert emails show the "Open target" button only for a real web address; push monitors that kept the bare `https://` from the form no longer get an empty button.
- Push monitors no longer send a second DOWN alert when a DOWN push is followed by a timeout.
- HTTP checks read at most 10 MB of a response body; `/api/heartbeats/latest` returns at most 100 beats per monitor; push messages are cut to 1000 characters.
- Nightly data cleanup deletes per monitor and in batches instead of one huge statement; the shared HTTP client cache is bounded and no longer keys on the proxy password in plain text.
- A monitor keeps its beat and its DOWN alert when the target answers with NUL characters, and is reported DOWN instead of silently stopping when its check crashes; beat messages are cut to 10000 characters and SMTP replies to 64 KiB.

### Security
- Known vulnerabilities in dependencies are gone: MQTT monitors use the maintained `rumqttc-v4-next` instead of `rumqttc` (rustls-webpki 0.102), and DKIM signatures of the SMTP notification no longer need `rsa` 0.9 (Marvin attack, RUSTSEC-2023-0071).
- Chromium in the container is confined with Landlock: a page that takes over the browser can no longer read the server's database password, memory or data directory. Needs Linux 5.13 or newer; older kernels log a warning.
- The screenshot of a real-browser monitor can no longer be loaded with an `<img>` tag, so the analytics script of a status page cannot read it.
- Status pages with analytics get a browser policy that keeps the analytics script away from the admin API and other windows of a logged-in admin. Analytics now runs only when a status page is opened directly, not when it is reached from another page on the same address.
- Password and 2FA re-checks of signed-in users are rate limited, 2FA codes used to enable or disable 2FA cannot be replayed, enabling 2FA signs out other sessions, logout refuses cross-site requests, and API keys on the OpenAPI and docs pages go through the API rate limit and scope check.
- SFTP host key pinning, no push tokens over MCP, password re-check and audit for backups, redacted monitor URLs, security headers, 2FA-safe `/metrics`.
- MCP: secrets inside structured settings (imported Kafka SASL options, RabbitMQ node URLs) are masked, and a monitor cannot be pointed at another server, proxy or probe while it keeps masked secrets. A push monitor copied through MCP gets its own token; if one still has the push URL `/api/push/********`, reset its token.
- The limits per address (login, 2FA at login, API keys, `/metrics`) and the account lockout count an IPv6 /64 network as one client; pause links from alert mails appear in the audit log and their pages are not cached; status pages no longer publish the login of a monitor URL.
- Webhooks and templates no longer get the SASL secrets of Kafka monitors or RabbitMQ node URLs with a login, and notification providers get a monitor URL without its login and query (before, these contained the login: expiry notices, Mattermost, ntfy, 360messenger, FlashDuty, PagerDuty, Splunk and Trigv).
