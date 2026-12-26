<div align="center"><a name="readme-top"></a>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../.github/assets/banner-dark.svg">
  <img alt="ruptime: self-hosted uptime monitoring and status pages, written in Rust" src="../.github/assets/banner-light.svg" width="100%">
</picture>

</div>

<div align="center">

[![CI][badge-ci]][link-ci]
[![Security audit][badge-audit]][link-audit]
[![GHCR][badge-ghcr]][link-ghcr]
[![License: MIT][badge-license]][link-license]
[![Stars][badge-stars]][link-stars]

</div>

<p align="center">
  <img src="../.github/assets/demo.gif" width="100%" alt="ruptime demo: creating the admin account, adding an HTTP monitor, filtering the compact monitor list by status, the monitor going down and recovering with an outage band in the response chart, the dark theme, and the public status page">
</p>


# ruptime

**Self-hosted uptime monitoring and status pages, written in Rust.**

ruptime watches your websites, services and servers, tells you when something goes down, and publishes status pages for your users. It is a Rust rewrite of a popular MIT-licensed Node.js monitor ("upstream" in the docs) on top of PostgreSQL, with a Leptos (WebAssembly) UI. It ships as one server binary and a static UI bundle, or as one container image.

<details>
<summary><b>Table of contents</b></summary>

- [Technology stack](#technology-stack)
- [Project architecture](#project-architecture)
- [Getting started](#getting-started): [Docker](#run-with-docker), [configuration](#configuration), [command line](#command-line), [reverse proxy](#behind-a-reverse-proxy), [moving from upstream](#moving-from-upstream)
- [Project structure](#project-structure)
- [Key features](#key-features) · [Performance compared with Uptime Kuma](#performance-compared-with-uptime-kuma)
- [Development workflow](#development-workflow) · [Coding standards](#coding-standards) · [Testing](#testing)
- [Contributing](#contributing) · [Support and security](#support-and-security) · [Star history](#star-history) · [License](#license)

</details>

## Technology stack

| Layer | Technology |
|---|---|
| Language | Rust 1.100 (edition 2024, pinned in [`rust-toolchain.toml`](../rust-toolchain.toml)) |
| HTTP server | [axum](https://github.com/tokio-rs/axum) 0.8 on tokio 1.x, tower-http (compression, static files), rustls for native HTTPS |
| Database | PostgreSQL 18 through [sqlx](https://github.com/launchbadge/sqlx) 0.9; schema in [`migrations/`](../migrations), applied at startup |
| UI | [Leptos](https://leptos.dev) 0.8 (client-side rendering) compiled to WebAssembly with [trunk](https://trunkrs.dev) |
| Outgoing checks | reqwest 0.13 (rustls), russh (SFTP), lettre (SMTP), native drivers for MySQL, SQL Server, MongoDB, Redis, Kafka, MQTT, … |
| Packaging | multi-stage [`Dockerfile`](../Dockerfile) (cargo-chef build, `debian:bookworm-slim` runtime, non-root user) |
| Tooling | rustfmt, clippy, cargo-deny, CodeQL, gitleaks, Dependabot |

## Project architecture

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../.github/assets/how-it-works-dark.svg">
  <img alt="How ruptime works: check each monitor, decide its state, store the beat in PostgreSQL, notify" src="../.github/assets/how-it-works-light.svg" width="100%">
</picture>
</p>

<p align="center">
  <img src="../assets/readme/architecture.svg" width="100%" alt="How ruptime works: monitor types and maintenance windows feed the engine, which stores beats in PostgreSQL and fans out to notifications, status pages, badges and metrics, and the web UI">
</p>

- **One process.** `ruptime` serves the REST API, the WebSocket live feed, public pages and the UI bundle, and runs the monitoring engine.
- **Engine.** One task per active monitor runs its check, stores a heartbeat, works out state changes (with retries, flap detection and maintenance), and sends notifications. Failed sends go to a retry queue.
- **Plugins.** Monitor types implement `MonitorType` and notification providers implement `Notifier` ([`crates/plugin`](../crates/plugin)); registries collect them at startup.
- **Storage.** Everything lives in PostgreSQL: monitors, heartbeats, hourly and daily statistics, settings, sessions, the audit log. A retention job prunes old data.
- **UI.** A Leptos single-page app talks to `/api/*` and listens on `/api/ws` for live updates. Status pages are rendered on the server for link previews.

## Getting started

### Prerequisites

- Docker (or Rust 1.100 with the `wasm32-unknown-unknown` target and trunk to build from source)
- PostgreSQL 18 (the examples start one)

### Run with Docker

The image is `ghcr.io/arumes31/ruptime` (multi-arch: `linux/amd64` and `linux/arm64`). Download [`docker-compose.yml`](../docker-compose.yml) and [`.env.example`](../.env.example), then:

```sh
cp .env.example .env && sed -i.bak "s/^DB_PASSWORD=.*/DB_PASSWORD=$(openssl rand -hex 24)/" .env && rm .env.bak
docker compose up -d
```

<details>
<summary>docker-compose.yml</summary>

```yaml
# docker compose up -d   (after: cp .env.example .env and setting DB_PASSWORD)
services:
  db:
    image: postgres:18
    environment:
      POSTGRES_USER: ruptime
      POSTGRES_DB: ruptime
      POSTGRES_PASSWORD: ${DB_PASSWORD:?set DB_PASSWORD in .env, e.g. openssl rand -hex 24}
    volumes: [db:/var/lib/postgresql]          # database files
    healthcheck:                               # over TCP: the first start runs a socket-only temporary server
      test: ["CMD-SHELL", "pg_isready -h 127.0.0.1 -U ruptime -d ruptime"]
      interval: 10s
      retries: 5
    restart: unless-stopped
  ruptime:
    image: ghcr.io/arumes31/ruptime:latest     # pin sha-<short> or X.Y.Z in production
    container_name: ruptime
    depends_on:
      db: { condition: service_healthy }       # wait until PostgreSQL accepts connections
    ports: ["127.0.0.1:3001:3001"]             # loopback until the first user exists
    environment:
      DATABASE_URL: postgres://ruptime:${DB_PASSWORD}@db:5432/ruptime
      RUPTIME_INITIAL_ADMIN_USERNAME: ${RUPTIME_INITIAL_ADMIN_USERNAME:-}   # optional, skips the setup page
      RUPTIME_INITIAL_ADMIN_PASSWORD: ${RUPTIME_INITIAL_ADMIN_PASSWORD:-}
      TZ: ${TZ:-Etc/UTC}
    volumes: [data:/app/data]                  # screenshots, Docker client certificates
    restart: unless-stopped                    # the image has its own HEALTHCHECK on /healthz
    read_only: true                            # the app writes only to /app/data and /tmp
    tmpfs: [/tmp]
volumes: { db: {}, data: {} }
```
</details>

Open <http://localhost:3001> and create the first user within 10 minutes of the server start; whoever reaches the setup page first becomes the admin, so do not expose a fresh install. If you miss that window, restart the container. You can also provision the admin up front with `RUPTIME_INITIAL_ADMIN_USERNAME` / `RUPTIME_INITIAL_ADMIN_PASSWORD`, which skips the setup page entirely.

<details>
<summary>docker run instead of compose</summary>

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
</details>

| Tag | Built from |
|---|---|
| `latest` | the newest commit on `main` |
| `X.Y.Z`, `X.Y` | release tags `vX.Y.Z`; pin one in production |
| `sha-<short>` | one exact commit |

**Update:** back up the database first (Settings → Backup exports only the configuration), then `docker compose pull && docker compose up -d`. Migrations run at startup.

```sh
docker compose exec db pg_dump -U ruptime --clean --if-exists -f /tmp/ruptime.sql ruptime
docker compose cp db:/tmp/ruptime.sql ruptime.sql
```

The dump is written inside the container and copied out as a file: redirecting it with `>` in Windows PowerShell 5.1 re-encodes it as UTF-16, which `psql` cannot read.

<details>
<summary>Restore a database backup</summary>

Restoring drops the tables named in the dump and recreates them as saved. Restore with the ruptime version that wrote the dump (or into an empty database), then update.

```sh
docker compose stop ruptime
docker compose cp ruptime.sql db:/tmp/ruptime.sql
docker compose exec db psql -U ruptime -d ruptime -v ON_ERROR_STOP=1 --single-transaction -f /tmp/ruptime.sql
docker compose start ruptime
```
</details>

<details>
<summary>Troubleshooting</summary>

- **`denied` when pulling:** check the image name is lowercase (`ghcr.io/arumes31/ruptime`); log out of `ghcr.io` if stale credentials are cached (`docker logout ghcr.io`).
- **Apple Silicon / ARM:** the image is published for `linux/amd64` and `linux/arm64` (Raspberry Pi 4/5 with a 64-bit OS, Apple Silicon, Graviton). 32-bit ARM is not published; build the image yourself there.
- **Permission errors on `/app/data`:** the container runs as the non-root `ruptime` user; a bind mount must be writable by UID 10001 (`sudo chown -R 10001 <dir>`). Named volumes work as is.
- **Docker container monitors say `Permission denied`:** the non-root `ruptime` user cannot open a mounted `/var/run/docker.sock`. Add the socket's group to the service: `group_add: ["<gid>"]`, where `<gid>` is the output of `stat -c %g /var/run/docker.sock` on the host (`0` on Docker Desktop).
- **Logs:** `docker logs -f ruptime`.
</details>

`GET /healthz` answers 200 while the database responds and the monitoring engine is running, 503 otherwise; the image's health check uses it.

### Chromium in the container

Docker's default seccomp profile blocks Chromium's own sandbox. ruptime confines Chromium with [Landlock](https://docs.kernel.org/userspace-api/landlock.html) instead: it can create and change files only in its temporary profile and `/dev/shm`, and it cannot read `/app/data`, a mounted `.env` file, or the memory and environment (database password) of the server. It can still change the permissions of files in `/app/data`, which Landlock does not cover. This needs Linux 5.13 or newer with Landlock switched on; otherwise the log says `This kernel has no Landlock` and Chromium runs unconfined. Before Linux 6.2 Chromium can also empty files in `/app/data`, and before 6.12 it can stop the server.

A mounted `/var/run/docker.sock` stays reachable for Chromium. If you mount it and real-browser monitors open pages you do not trust, use a remote browser (Settings → Remote Browsers).

### Analytics on status pages

The analytics script runs on the address of the status page. If the admin interface has the same address, the script could use the session of a logged-in admin, so pages with analytics get a browser policy: the script cannot call the admin API, open frames, start workers or submit forms. Windows it opens are cut off as well, but browsers do this only over HTTPS (or on `localhost`), so serve such pages over HTTPS. Analytics is left out, and the visit not counted, when the page is opened from a page on the same address, by IPv6 address, or by a host name with `_`.

The policy cannot stop a fake login form on the page itself, and it does not help when the analytics tool runs in a subfolder of the same address. The safest setup is a separate domain for such status pages (Domain Names in the status page editor) that you never use to log in.

### Configuration

| Variable | Default | Purpose |
|---|---|---|
| `DATABASE_URL` | – (required) | PostgreSQL connection string |
| `RUPTIME_HOST` / `RUPTIME_PORT` | `0.0.0.0` / `3001` | Listen address (`HOST` / `PORT` are honoured as fallbacks, except in the image, which sets both) |
| `RUPTIME_DATA_DIR` | `./data` | Screenshots, Docker client certificates (`docker-tls/<host>/`) |
| `RUPTIME_WEB_DIR` | `./web` | Built UI (`crates/web/dist`) |
| `RUPTIME_SSL_KEY` / `RUPTIME_SSL_CERT` | – | PEM files; serve HTTPS directly |
| `RUPTIME_COOKIE_SECURE` | auto | `true` forces `Secure` session cookies (detected automatically over HTTPS) |
| `RUPTIME_INITIAL_ADMIN_USERNAME` / `_PASSWORD` | – | Create the first user at startup |
| `RUPTIME_DB_POOL_MAX_CONNECTIONS` | `50` | Database pool size |
| `RUPTIME_DISABLE_FRAME_SAMEORIGIN` | – | `1` allows embedding the UI in frames on other sites |
| `RUPTIME_WS_ORIGIN_CHECK` | – | `bypass` disables the WebSocket Origin check |
| `RUPTIME_DISABLE_LEAK_PWD_CHECK` | – | `1` skips the Have I Been Pwned password check |
| `RUPTIME_ALLOW_ALL_CHROME_EXEC` | – | `1` allows any Chrome executable path for real-browser monitors |
| `RUPTIME_CONTAINER` | set in the image | Marks a container: Chromium runs without its own sandbox and is confined by ruptime instead (see [Chromium in the container](#chromium-in-the-container)) |
| `DOCKER_TLS_DIR_PATH` | `<data>/docker-tls` | Client certificates for TCP Docker hosts |
| `RUPTIME_CLOUDFLARED_TOKEN` | – | Start a Cloudflare Tunnel with this token at boot (`UPTIME_KUMA_CLOUDFLARED_TOKEN` is honoured as a fallback) |
| `NOTIFICATION_PROXY` | – | Proxy for outgoing notifications |
| `TZ` | – | Server timezone; overrides the setting in the UI |
| `RUST_LOG` | `info` | Log filter |

A `.env` file in the working directory is loaded at startup. Variables that are already set win.

### Command line

```sh
ruptime                                      # run the server
ruptime reset-password --new-password '…'    # [--username NAME], signs out every session
ruptime remove-2fa                           # [--username NAME]
ruptime import-upstream <kuma.db|mysql://…>  # [--auth-secret S], into an empty database
```

`--auth-secret` decrypts upstream 2FA secrets. Without it the importer uses the `UPTIME_KUMA_AUTH_SECRET` variable, then `authSecret` in `db-config.json`.

### Behind a reverse proxy

With `RUPTIME_SSL_KEY` / `RUPTIME_SSL_CERT` set, ruptime serves HTTP/2 and HTTP/1.1 itself (ALPN). Behind a proxy that terminates TLS, leave those unset (the proxy talks plain HTTP to ruptime), forward port 3001 and WebSocket upgrades for `/api/ws` (the `Upgrade` and `Connection` headers). Then turn on **Trust Proxy** in Settings → Reverse Proxy, so client IPs and the HTTPS scheme come from `X-Forwarded-*`. Set **Primary Base URL** in Settings → General, so notifications link back to the dashboard.

### Microsoft Entra ID sign-in

Optional single sign-on with Microsoft Entra ID (OpenID Connect, authorization code flow with PKCE), configured only through the environment. Without it the routes stay off and the login page shows no Microsoft button.

| Variable | Purpose |
|---|---|
| `ENTRA_ENABLED` | `true` turns on the "Sign in with Microsoft" button and `/auth/entra/login`, `/auth/entra/callback` |
| `ENTRA_TENANT_ID` / `ENTRA_CLIENT_ID` | App registration; the tenant ID is the directory GUID, not a domain (single tenant, checked on every sign-in) |
| `ENTRA_REDIRECT_URL` | Must match the registration, e.g. `https://status.example.com/auth/entra/callback` |
| `ENTRA_CLIENT_SECRET_FILE` | Path to a mounted file with the client secret (never in the environment or database) |
| `ENTRA_SCOPES` | Default `openid profile email` |
| `ENTRA_ADMIN_APP_ROLE` | App Role value required to sign in, default `Ruptime.Admin` |
| `ENTRA_AUTO_PROVISION` | Start value of the provisioning switch in Settings → Security |

Sign-in needs the App Role in the ID token's `roles` claim: create it in the app registration and assign users or groups to it in the Enterprise Application. ruptime has no roles of its own, so every Entra user gets full access. Settings → Security switches between **existing accounts only** (the account whose username equals the Microsoft user name binds to the Entra identity on first sign-in) and **create accounts automatically** (new accounts have no local password). Accounts are matched by `preferred_username` (never by the unverified `email` claim), and an account with two-factor authentication is never linked automatically. A bound account keeps its local password, if it had one, so you can still sign in when Entra is unavailable; this also means that removing a user in Entra does not lock their local password out, and existing ruptime sessions stay valid until they expire or are logged out. ruptime stores only the tenant and object id of the binding, never Microsoft's tokens; Microsoft handles MFA for Entra sign-ins.

### Moving from upstream

Push URLs, badges, RSS, `/metrics`, the public REST API and `/mcp` keep upstream's paths, query parameters and output, so push scripts, embedded badges, Prometheus scrapes and API clients keep working (checked by replaying 109 requests against upstream, see [`port/research/compat-replay.md`](../port/research/compat-replay.md)).

Import a **consistent copy** of the upstream SQLite or MariaDB database into an empty ruptime database. The importer writes its destination in one transaction, but reads the source in separate queries. Importing from a database that is changing can skip links between monitors and notifications.

- **SQLite:** Stop upstream for the final copy or use the [SQLite Online Backup API](https://www.sqlite.org/backup.html), for example the SQLite shell's `.backup` command, to make a consistent database snapshot. Do not copy only a running `kuma.db` with a filesystem copy: recent writes may still be in the WAL. Keep the matching `upload/` directory and, if needed, `db-config.json` next to the snapshot for logos and better-auth 2FA.
- **MariaDB:** Restore a consistent database backup to an isolated instance, then point the importer at the restored copy. Do not point the command at a live source that can change during import.

```sh
ruptime import-upstream /path/to/snapshot/kuma.db       # or mysql://user:pass@isolated-host/db
ruptime import-upstream /path/to/snapshot/kuma.db --auth-secret '…'
```

Monitors, notifications, tags, proxies, Docker hosts, status pages, incidents, maintenance, statistics, the last 24 h of heartbeats and users come along; upstream passwords keep working and are upgraded on first login. Direct database import preserves monitor IDs and push tokens. Native ruptime JSON restores can reassign monitor IDs, so check existing numeric badge links after a JSON restore.

Supported legacy and better-auth API keys are imported where possible. Check the report for skipped keys, for example if an owner was not imported, and recreate those keys as needed. Before switching traffic, review the import warnings, check representative notification links, badge URLs and push clients, and avoid sending notifications from both installations. Resolve existing upstream incidents in PagerDuty, Opsgenie, SIGNL4 and similar tools before switching, because their correlation IDs differ.

## Project structure

```text
crates/
  core/          shared types for server and UI
  plugin/        MonitorType and Notifier traits, check and notify helpers
  state/         app state, settings, database connection and migrations
  auth/          login, sessions, 2FA, API keys, audit log, rate limits
  api/           authenticated REST API, backup, MCP server
  engine/        monitor loops, statistics, notifications, retry queue, retention
  public/        status pages, badges, push, RSS, /metrics, /healthz
  import/        importer for upstream SQLite / MariaDB databases
  monitors-net/  network and web monitor types (HTTP, DNS, ping, SNMP, ...)
  monitors-svc/  service monitor types (databases, brokers, Docker, SFTP, ...)
  notify-a/, notify-b/  notification providers
  server/        the ruptime binary: config, router, CLI commands
  web/           Leptos UI (assets/lang holds the translations)
migrations/      PostgreSQL schema (sqlx, LF line endings required)
port/            design notes: REST contract, decisions, unit map
```

## Key features

<p align="center">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="../.github/assets/features-dark.svg">
  <img alt="ruptime features: 30+ monitor types, 113 notification providers, status pages, maintenance windows, badges and API, upstream import" src="../.github/assets/features-light.svg" width="100%">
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
- **Single sign-on**: optional Microsoft Entra ID sign-in gated by an App Role (see [Microsoft Entra ID sign-in](#microsoft-entra-id-sign-in)).
- **Security**: backup export and import (Settings → Backup) ask for your password again and are audited; push tokens are never shown to MCP clients; monitor URLs in notifications and `/metrics` drop credentials and query strings; `/metrics` refuses password logins for accounts with 2FA (use an API key). Also: account lockout after 10 failed logins for one username from one IP (15 minutes), a list of your signed-in devices with "log out", and an audit log (Settings → Audit log) of logins, settings changes, API keys, sessions and changes made through MCP, kept for a year.
- **Cloudflare Tunnel**: paste a tunnel token in Settings → Reverse Proxy (needs `cloudflared` on the server) to publish ruptime without opening ports.

### Known limits

- PostgreSQL only; no SQLite or embedded MariaDB storage (upstream databases can be imported).
- Remote browsers must be Chrome DevTools (CDP) endpoints, for example browserless or `chrome --remote-debugging-port`. Playwright server endpoints are not supported.
- Kafka AWS IAM uses MSK's OAUTHBEARER token (enable Kafka SSL, port 9098).

## Performance compared with Uptime Kuma

Both apps ran in Docker on the same machine (Windows 11, Docker Desktop with 12 CPUs), one at a time. Every monitor was an HTTP check every 60 seconds against a local nginx container. The versions were Uptime Kuma 2.5.13 with its default embedded SQLite, and ruptime `latest` with PostgreSQL 18. CPU and RAM were sampled with `docker stats` for 72 seconds, after every monitor had run at least twice. CPU is a percentage of one core. The dashboard time runs from opening the page (already logged in) to the first monitor row appearing in headless Chrome, as the median of 5 loads.

| Monitors | Uptime Kuma CPU | Uptime Kuma RAM | ruptime CPU (+ PostgreSQL) | ruptime RAM (+ PostgreSQL) | Uptime Kuma dashboard | ruptime dashboard |
|---:|---:|---:|---:|---:|---:|---:|
| 100 | 6.0 % | 160 MiB | 0.8 % (+ 6.0 %) | 46 MiB (+ 184 MiB) | 1.9 s | 0.19 s |
| 200 | 8.1 % | 174 MiB | 1.8 % (+ 6.0 %) | 95 MiB (+ 206 MiB) | 2.6 s | 0.18 s |
| 500 | 14.6 % | 194 MiB | 1.0 % (+ 1.7 %) | 123 MiB (+ 219 MiB) | 7.8 s | 0.22 s |
| 10,000 | did not get there¹ | | 70 % (+ 54 %) | 232 MiB (+ 272 MiB) | did not load¹ | 0.85 s |

¹ Adding monitors to Uptime Kuma slowed to about 4 a minute at around 3,900, so 10,000 would have taken more than a day. At the 3,940 it reached, it used one full CPU core (101 %) and 554 MiB, and its dashboard did not show a monitor within 3 minutes. ruptime added the last 9,500 (from 500 to 10,000) through its API in 22 seconds.

ruptime needs its own PostgreSQL. Uptime Kuma keeps its SQLite database in the same process, so its numbers already include the database. These figures come from one machine and are a guide, not a guarantee. To repeat the run, see [`bench/`](../bench/) (`npm install`, then `bash run.sh ruptime` and `bash run.sh kuma`; each run uses its own compose project and writes to `bench/results/`).

## Development workflow

```sh
rustup target add wasm32-unknown-unknown && cargo install trunk --locked
(cd crates/web && trunk build --release)
cargo build --release -p ruptime-server
DATABASE_URL=postgres://… RUPTIME_WEB_DIR=crates/web/dist ./target/release/ruptime
```

The image is built from the [`Dockerfile`](../Dockerfile): `docker build -t ruptime .`. For Oracle monitoring, build with `--build-arg FEATURES=ruptime-monitors-svc/oracle` and add [Oracle Instant Client](https://www.oracle.com/database/technologies/instant-client.html) (Basic Light) to the image, registered with `ldconfig`.

- **Branches.** Nothing is committed to `main` directly: work happens on topic branches and lands through pull requests, squash-merged once CI is green and review findings are fixed.
- **CI** runs on every pull request:

| Workflow | What it does |
|---|---|
| `ci.yml` | `cargo fmt`, clippy (server and WASM UI), the full test suite against PostgreSQL, and a release build of the UI |
| `audit.yml` | `cargo deny`: RustSec advisories, licenses, crate sources; weekly and on dependency changes |
| `codeql.yml`, `secret-scan.yml`, `dependency-review.yml` | Static analysis, gitleaks secret scanning, dependency review |
| `docker.yml` | Builds the image on pull requests; publishes `ghcr.io/arumes31/ruptime` from `main` (`latest`, `sha-…`) and `v*` tags |
| `release.yml` | On `v*` tags: Linux binary and UI bundle attached to a GitHub release |
| Dependabot | Weekly updates for Cargo, GitHub Actions and the Docker base images |

## Coding standards

- `cargo fmt` and `cargo clippy -- -D warnings` (for the server and for the WASM UI) must pass; CI enforces both.
- No `unwrap()` / `expect()` in server code paths outside tests; errors carry context and are logged once where they are handled.
- Database access goes through sqlx with bound parameters; schema changes are new files in `migrations/` (never edit an applied one, keep LF line endings).
- Upstream compatibility is a feature: paths, query parameters and payloads of push URLs, badges, `/metrics` and the public API stay as upstream defines them. Deliberate differences are recorded in [`port/DECISIONS.md`](../port/DECISIONS.md).
- Every UI string goes through `t()`, with English and German (`de-DE`, `de-CH`) translations in [`crates/web/assets/lang`](../crates/web/assets/lang); a test fails when a German key is missing.
- Assets are hosted locally (no CDNs); icon-only buttons get a tooltip.

## Testing

```sh
docker run -d --name ruptime-pg -e POSTGRES_PASSWORD=ruptime -p 55432:5432 postgres:18 -c max_connections=300
for db in agent_api agent_auth agent_domexp agent_engine agent_engine_run agent_import agent_monsvc agent_public; do
  docker exec ruptime-pg psql -U postgres -c "CREATE DATABASE $db"; done
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p ruptime-web --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
cargo deny check
```

- Unit tests sit next to the code (`#[cfg(test)]`); integration tests in each crate's `tests/` run against a real PostgreSQL database, one database per suite.
- Per-suite overrides: `DATABASE_URL` (api, public), `AUTH_TEST_DATABASE_URL`, `TEST_DATABASE_BASE` (engine), `TEST_DATABASE_URL` (import), `RUPTIME_TEST_PG` (monitors-svc).
- Tests marked `#[ignore]` need real services (see the comments in the tests):
  - `monitors-svc`: PostgreSQL, Redis, MariaDB (`RUPTIME_TEST_MYSQL`), Mosquitto, SFTP, Docker (`RUPTIME_TEST_DIND_CERTS` for the TLS test) and Chrome.
  - `import`: MariaDB (`TEST_MYSQL_URL`).
  - `monitors-net`: the NTLM server in `crates/monitors-net/tests/ntlm_server.py` (`RUPTIME_TEST_NTLM`).
- Upstream compatibility was checked by replaying 109 requests against upstream ([`port/research/compat-replay.md`](../port/research/compat-replay.md)).

## Contributing

Read [`CONTRIBUTING.md`](../CONTRIBUTING.md), pick a [good first issue](https://github.com/arumes31/ruptime/labels/good%20first%20issue), and run the checks under [Testing](#testing) before pushing. Everyone taking part follows the [Code of Conduct](../CODE_OF_CONDUCT.md). Changes are listed in [`CHANGELOG.md`](../CHANGELOG.md); more docs are in [`docs/`](../docs/README.md).

<a href="https://github.com/arumes31/ruptime/graphs/contributors"><img alt="Contributors" src="https://contrib.rocks/image?repo=arumes31/ruptime"></a>

## Support and security

Ask questions and report bugs in [issues](https://github.com/arumes31/ruptime/issues/new/choose). Report vulnerabilities privately as described in [`SECURITY.md`](../SECURITY.md).

## Star history

<a href="https://star-history.com/#arumes31/ruptime&Date">
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=arumes31/ruptime&type=Date&theme=dark">
  <img alt="Star history chart" src="https://api.star-history.com/svg?repos=arumes31/ruptime&type=Date" width="600">
</picture>
</a>

## License

MIT, see [`LICENSE`](../LICENSE). Contains code and translations derived from MIT-licensed work, Copyright (c) 2021 Louis Lam; see [`LICENSE-THIRD-PARTY`](../LICENSE-THIRD-PARTY).

[badge-ci]: https://img.shields.io/github/actions/workflow/status/arumes31/ruptime/ci.yml?branch=main&style=flat-square&labelColor=black&logo=githubactions&label=CI
[link-ci]: https://github.com/arumes31/ruptime/actions/workflows/ci.yml
[badge-audit]: https://img.shields.io/github/actions/workflow/status/arumes31/ruptime/audit.yml?branch=main&style=flat-square&labelColor=black&logo=rust&label=audit
[link-audit]: https://github.com/arumes31/ruptime/actions/workflows/audit.yml
[badge-ghcr]: https://img.shields.io/badge/ghcr.io-arumes31%2Fruptime-blue?style=flat-square&labelColor=black&logo=docker
[link-ghcr]: https://github.com/arumes31/ruptime/pkgs/container/ruptime
[badge-license]: https://img.shields.io/badge/license-MIT-blue?style=flat-square&labelColor=black
[link-license]: ../LICENSE
[badge-stars]: https://img.shields.io/github/stars/arumes31/ruptime?style=flat-square&labelColor=black&logo=github
[link-stars]: https://github.com/arumes31/ruptime
