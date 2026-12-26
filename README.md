<div align="center"><a name="readme-top"></a>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/banner-dark.svg">
  <img alt="ruptime: self-hosted uptime monitoring and status pages, written in Rust" src=".github/assets/banner-light.svg" width="100%">
</picture>

</div>

<div align="center">

[![CI][badge-ci]][link-ci]
[![Security audit][badge-audit]][link-audit]
[![GHCR][badge-ghcr]][link-ghcr]
[![Rust 1.100][badge-rust]][link-rust]
[![License: MIT][badge-license]][link-license]
[![Stars][badge-stars]][link-stars]

</div>

<p align="center">
  <img src=".github/assets/demo.gif" width="100%" alt="ruptime demo: creating the admin account, adding an HTTP monitor, filtering the compact monitor list by status, the monitor going down and recovering with an outage band in the response chart, the dark theme, and the public status page">
</p>


# ruptime

**Self-hosted uptime monitoring and status pages, written in Rust.**

ruptime watches your websites, services and servers, tells you when something goes down, and publishes status pages for your users. It is a Rust rewrite of a popular MIT-licensed Node.js monitor ("upstream" in the docs) on top of PostgreSQL, with a Leptos (WebAssembly) UI. It ships as one server binary and a static UI bundle, or as one container image.

<details><summary>Contents</summary>

- [Quick start](#quick-start)
- [Key features](#key-features)
- [How it works](#how-it-works)
- [Installation and operations](#installation-and-operations)
- [Contributing](#contributing)

</details>

## Quick start

### Prerequisites

- Docker (or Rust 1.100 with the `wasm32-unknown-unknown` target and trunk to build from source)
- PostgreSQL 18 (the examples start one)

### Run the published image

`ghcr.io/arumes31/ruptime` is public and multi-arch (`linux/amd64` and `linux/arm64`). Start it with a PostgreSQL container, in a Linux or macOS terminal, WSL or Git Bash (not PowerShell):

```sh
DB_PASSWORD=$(openssl rand -hex 24)
docker network create ruptime
docker run -d --name ruptime-db --network ruptime --restart unless-stopped \
  -e POSTGRES_USER=ruptime -e POSTGRES_DB=ruptime -e POSTGRES_PASSWORD=$DB_PASSWORD \
  -v ruptime-db:/var/lib/postgresql postgres:18
docker run -d --name ruptime --network ruptime --restart unless-stopped -p 127.0.0.1:3001:3001 \
  -e DATABASE_URL=postgres://ruptime:$DB_PASSWORD@ruptime-db:5432/ruptime \
  -v ruptime-data:/app/data ghcr.io/arumes31/ruptime:latest
```

### Or with Docker Compose

Better for a permanent installation: the database password stays in `.env`, and `docker compose pull && docker compose up -d` updates ruptime ([back up the database](docs/deployment-reference.md#run-with-docker) first). If you ran the commands above, remove those containers with `docker rm -f ruptime ruptime-db`; monitors you created there are not carried over.

This downloads [`docker-compose.yml`](docker-compose.yml), which uses the same image:

```sh
mkdir ruptime && cd ruptime \
  && curl -fsSLO https://raw.githubusercontent.com/arumes31/ruptime/main/docker-compose.yml \
  && echo "DB_PASSWORD=$(openssl rand -hex 24)" > .env \
  && docker compose up -d
```

### First login

Open <http://localhost:3001> and create the first user within ten minutes of server start. Keep a fresh instance bound to localhost until the first administrator exists. To skip the setup page, set `RUPTIME_INITIAL_ADMIN_USERNAME` and `RUPTIME_INITIAL_ADMIN_PASSWORD` before the first start: as `-e` options of the second `docker run`, or in `.env` with Compose. See [the full Docker setup](docs/deployment-reference.md#run-with-docker).

## Key features

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/features-dark.svg">
  <img alt="ruptime features: 30+ monitor types, 113 notification providers, status pages, maintenance windows, badges and API, upstream import" src=".github/assets/features-light.svg" width="100%">
</picture>
</p>

### What it monitors

| Area | Monitor types |
|---|---|
| Web | HTTP(s), HTTP keyword, HTTP JSON query (JSONata), real browser (bundled Chromium, or a remote Chrome over CDP), WebSocket upgrade, gRPC keyword |
| Network | ping, TCP port, DNS, SMTP, SNMP, NTP, SIP OPTIONS, Tailscale ping, Globalping (ping, HTTP and DNS from probes worldwide) |
| Services | PostgreSQL, MySQL/MariaDB, SQL Server, MongoDB, Redis, Oracle (opt-in build feature), MQTT, RabbitMQ, Kafka producer, RADIUS, SFTP |
| Hosts | Docker container, PM2 process, system service (systemd / Windows), game servers (GameDig), Steam |
| Passive | push (your cron jobs call a URL), group (status of its children), manual |

HTTP monitors support basic, bearer, OAuth2 client credentials, NTLM and mTLS authentication, proxies (HTTP, HTTPS, SOCKS), accepted status codes, redirect limits, custom bodies and headers, saved response bodies, and certificate expiry warnings for every certificate in the chain (also for SMTP monitors using SMTPS or STARTTLS). Every monitor has an interval, retries before DOWN, a resend interval, upside-down mode, tags and parent groups. Some types also support conditions, for example DNS records or database query results. SFTP monitors pin the server's host key: set its SHA-256 fingerprint (`ssh-keygen -lf <host key>.pub`); until then the check fails and shows the fingerprint the server offered, so credentials never go to an unverified server.

### What happens when something breaks

- **Notifications** through 113 providers, including Slack, Microsoft Teams, Discord, Telegram, email (SMTP with DKIM; an HTML alert with a plain-text part showing status colours, error hints, recent response times, outage duration, the certificate chain on expiry, links to the monitor and its status pages, and a choice of subject formats). Optional notices: a warning at the first failed check while retries remain, slow-response alerts above a per-monitor limit, and maintenance windows announced before they start (with an .ics invite) and when they end. DOWN mails carry a single-use link to silence the monitor for 1 or 4 hours or pause it; recovery mails after 30+ minutes link to an incident draft, webhooks, ntfy, Gotify, Pushover, PagerDuty, Opsgenie, Matrix, Signal, Home Assistant, Web Push and many SMS gateways. Messages are customisable with Liquid templates. Monitor credentials are never included in notification payloads. Each monitor/channel link can wait until the monitor has been down for N minutes (escalation: a second channel with a longer delay), and recoveries go only to channels that got the DOWN alert. Each channel can be limited to monitors with given tags and to active hours (server time), and the channel dialog previews its message templates with a sample outage. Failed sends are retried with backoff for up to a day.
- **Status pages** with groups, incidents, maintenance notices, custom CSS and footer (Markdown), light, dark, high-contrast or automatic theme with an accent colour and a live preview in the editor, custom domains, RSS, a status badge, and Google, Umami, Plausible, Matomo or Rybbit analytics. Pages are rendered on the server for link previews.
- **Interface**: English and German (server error messages included), optional date and number formatting in the interface language (Settings → General), bulk pause, resume, delete and tagging in the monitor list, response charts with a median line and 5th–95th percentile band, drag to zoom and a last-week overlay, a certificate chain view and a click-to-open card for each heartbeat, a dashboard with status trends, flapping monitors, certificates and domains expiring soon and filterable events, engine health (checks per minute, database write time, retry queue) in the header, a search syntax (`status:down tag:prod type:http latency>800 uptime<99`, with suggestions) and filter counts, a compact monitor list with status-icon uptime pills, tags beside the name, filter chips coloured by status and drag and drop into and out of groups, pinned monitors, a 24 h / 30 d / 1 y uptime switch and hover actions in the list, a dark theme, and an optional language picker for visitors of each status page (off by default).
- **Maintenance windows** pause alerting: manual, single window, cron, every N days, weekdays or days of the month, each in its own timezone.
- **Badges and metrics**: SVG badges (`/api/badge/:id/status`, uptime, ping, certificate expiry, …) and a Prometheus endpoint at `/metrics`.
- **API**: with "API" enabled in Settings → General (off by default), API keys read `/api/info`, `/api/monitors` and `/api/uptime` (every monitor with the host it checks, its last status, ping and 24 h/30 d uptime, for dashboards such as [rdash](https://github.com/arumes31/rdash)); both lists take `limit`, `offset`, `tag`, `type` and `active` (and `status` for `/api/uptime`) and return `total`. The reference is at `/api/docs`.
- **MCP**: AI assistants connect to the MCP server at `/mcp` (Streamable HTTP, `Authorization: Bearer <API key>`). It has its own switch in Settings → MCP, on by default and independent of the API switch; every request still needs an API key. Each key has its own permissions (REST API read, MCP read, MCP changes; new keys are read-only and expire after 90 days unless you choose otherwise). They can read monitors, their configuration, check results and uptime, and look up monitor types and notification channels. They can also read maintenance windows, status pages and incidents, read monitors and status pages as MCP resources (`ruptime://monitor/{id}`, `ruptime://status-page/{slug}`, …), and use two prompts (`triage_down_monitors`, `uptime_report`). With **Allow changes** switched on as well, they can create, change, pause, resume and delete monitors and maintenance windows, and post and resolve incidents. The tools mask password fields, secret-like keys and credentials in URLs and connection strings, and refuse to point a monitor at another server while it keeps masked secrets. Other free text, such as request bodies, headers or scripts, is returned as stored, so keep secrets out of it when you connect an assistant.
- **Single sign-on**: optional Microsoft Entra ID sign-in gated by an App Role (see [Microsoft Entra ID sign-in](docs/deployment-reference.md#microsoft-entra-id-sign-in)).
- **Security**: backup export and import (Settings → Backup) ask for your password again and are audited; push tokens are never shown to MCP clients; monitor URLs in notifications and `/metrics` drop credentials and query strings; `/metrics` refuses password logins for accounts with 2FA (use an API key). Also: account lockout after 10 failed logins for one username from one IP (15 minutes), a list of your signed-in devices with "log out", and an audit log (Settings → Audit log) of logins, settings changes, API keys, sessions and changes made through MCP, kept for a year.
- **Cloudflare Tunnel**: paste a tunnel token in Settings → Reverse Proxy (needs `cloudflared` on the server) to publish ruptime without opening ports.

### Known limits

- PostgreSQL only; no SQLite or embedded MariaDB storage (upstream databases can be imported).
- Remote browsers must be Chrome DevTools (CDP) endpoints, for example browserless or `chrome --remote-debugging-port`. Playwright server endpoints are not supported.
- Kafka AWS IAM uses MSK's OAUTHBEARER token (enable Kafka SSL, port 9098).

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset=".github/assets/how-it-works-dark.svg">
  <img alt="Monitor checks feed the engine, which stores observations and sends notifications" src=".github/assets/how-it-works-light.svg" width="100%">
</picture>

Monitor tasks check your endpoints and record heartbeats in PostgreSQL. The engine applies retry and maintenance rules before notifying; the same process serves the UI and status pages.

## Installation and operations

- [Inline Compose example, image tags and updates](docs/deployment-reference.md#run-with-docker).
- [Configuration, reverse proxy, and migration from upstream](docs/deployment-reference.md#configuration).
- [Backup and restore](docs/deployment-reference.md#run-with-docker): back up the database before pulling an update. The Settings export covers configuration, not monitor history.
- [Project architecture](docs/deployment-reference.md#project-architecture), [development and tests](docs/deployment-reference.md#development-workflow), and [documentation index](docs/README.md).

## Contributing

Read [`CONTRIBUTING.md`](CONTRIBUTING.md), pick a [good first issue](https://github.com/arumes31/ruptime/labels/good%20first%20issue), and run the checks under [Testing](docs/deployment-reference.md#testing) before pushing. Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md). Changes are listed in [`CHANGELOG.md`](CHANGELOG.md); more docs are in [`docs/`](docs/README.md).

<a href="https://github.com/arumes31/ruptime/graphs/contributors"><img alt="Contributors" src="https://contrib.rocks/image?repo=arumes31/ruptime"></a>

## Support and security

Ask questions and report bugs in [issues](https://github.com/arumes31/ruptime/issues/new/choose). Report vulnerabilities privately as described in [`SECURITY.md`](SECURITY.md).

## Star history

<a href="https://star-history.com/#arumes31/ruptime&Date">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=arumes31/ruptime&type=Date&theme=dark">
  <img alt="Star history chart" src="https://api.star-history.com/svg?repos=arumes31/ruptime&type=Date" width="600">
</picture>
</a>

## License

MIT, see [`LICENSE`](LICENSE). Contains code and translations derived from MIT-licensed work, Copyright (c) 2021 Louis Lam; see [`LICENSE-THIRD-PARTY`](LICENSE-THIRD-PARTY).

[badge-ci]: https://img.shields.io/github/actions/workflow/status/arumes31/ruptime/ci.yml?branch=main&style=flat-square&labelColor=black&logo=githubactions&label=CI
[link-ci]: https://github.com/arumes31/ruptime/actions/workflows/ci.yml
[badge-audit]: https://img.shields.io/github/actions/workflow/status/arumes31/ruptime/audit.yml?branch=main&style=flat-square&labelColor=black&logo=rust&label=audit
[link-audit]: https://github.com/arumes31/ruptime/actions/workflows/audit.yml
[badge-ghcr]: https://img.shields.io/badge/ghcr.io-arumes31%2Fruptime-blue?style=flat-square&labelColor=black&logo=docker
[link-ghcr]: https://github.com/arumes31/ruptime/pkgs/container/ruptime
[badge-rust]: https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Farumes31%2Fruptime%2Fmain%2Frust-toolchain.toml&query=%24.toolchain.channel&label=Rust&color=orange&style=flat-square&labelColor=black&logo=rust
[link-rust]: rust-toolchain.toml
[badge-license]: https://img.shields.io/badge/license-MIT-blue?style=flat-square&labelColor=black
[link-license]: LICENSE
[badge-stars]: https://img.shields.io/github/stars/arumes31/ruptime?style=flat-square&labelColor=black&logo=github
[link-stars]: https://github.com/arumes31/ruptime
