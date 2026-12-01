# ruptime

Self-hosted uptime monitoring written in Rust, with PostgreSQL and a Leptos (WASM) UI.

A redesign of an MIT-licensed Node.js monitor ("upstream" in the docs; feature reference: its `main` at 7ad2b5b). 34 monitor types, 113 notification providers, status
pages, maintenance, incidents, certificate and domain (RDAP) expiry notifications, tags, proxies, Docker hosts, remote browsers, API keys, TOTP 2FA, badges, Prometheus
metrics, push, backup/restore and 49 UI languages. See `port/MAP.md` for the state of every unit, `port/DECISIONS.md`
for the design and every deliberate difference from upstream (ADR-010), and `port/API.md` for the REST contract.

Push URLs, badges, RSS and `/metrics` keep upstream's paths and shapes, so existing push scripts, embedded badges and
Prometheus scrapes keep working. The status-page JSON routes keep upstream's paths but not its exact field layout
(see ADR-011); nothing outside the bundled UI is expected to read them. Moving data from an existing upstream install is done through
the JSON backup; importing its SQLite/MariaDB database directly is not supported.

## Layout
- `crates/core` shared types (server + UI) · `crates/plugin` monitor/notifier traits · `crates/state` app state + DB
- `crates/auth`, `crates/api`, `crates/engine`, `crates/public` server parts · `crates/server` the `ruptime` binary
- `crates/monitors-*`, `crates/notify-*` monitor types and notification providers · `crates/web` UI
- `migrations/` PostgreSQL schema

## Run (dev)
```sh
docker run -d --name ruptime-pg -e POSTGRES_PASSWORD=ruptime -p 55432:5432 postgres:18 -c max_connections=300
rustup target add wasm32-unknown-unknown && cargo install trunk --locked
cd crates/web && trunk build --release && cd ../..
DATABASE_URL=postgres://postgres:ruptime@localhost:55432/postgres RUPTIME_WEB_DIR=crates/web/dist cargo run
```
Open http://localhost:3001 and create the first user.

Environment: `DATABASE_URL` (required), `RUPTIME_HOST` (0.0.0.0), `RUPTIME_PORT` (3001), `RUPTIME_WEB_DIR` (./web),
`RUPTIME_DATA_DIR` (./data), `RUPTIME_COOKIE_SECURE` (set `true` behind HTTPS), `NOTIFICATION_PROXY`, `RUST_LOG`.

The release UI build skips `wasm-opt` so it works offline; with binaryen installed, run `wasm-opt -Oz` on
`crates/web/dist/*.wasm` for a smaller bundle. Oracle monitoring needs `cargo build --features ruptime-monitors-svc/oracle`
and the Oracle client libraries; without it the Oracle monitor reports that support is not compiled in.

## Test
```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p ruptime-web --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
```
Integration tests use the Postgres above (override per suite: `DATABASE_URL` for api/public, `AUTH_TEST_DATABASE_URL`, `TEST_DATABASE_BASE` for engine, `RUPTIME_TEST_PG` for monitors-svc) (databases `agent_*`, created by hand: `CREATE DATABASE agent_engine;` etc.);
the parallel suites need `max_connections` well above the default 100. Tests marked `#[ignore]` in `monitors-svc` need
real Redis/MariaDB/Mosquitto/SFTP servers (see the header of `crates/monitors-svc/tests/services.rs`).

## Reverse proxy
Put any reverse proxy (nginx, Caddy, Traefik, Apache) in front of port 3001 and forward WebSocket upgrades for
`/api/ws` (`Upgrade` and `Connection` headers). Behind HTTPS set `RUPTIME_COOKIE_SECURE=true`, and enable
"Trust Proxy" in Settings > Reverse Proxy so client IPs come from `X-Forwarded-For`. Set "Primary Base URL" in
Settings > General so notifications link back to the dashboard and show the ruptime icon.

## License
MIT, see `LICENSE`. Contains code and translations derived from MIT-licensed work, Copyright (c) 2021 Louis Lam;
see `LICENSE-THIRD-PARTY`.
