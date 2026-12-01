# ruptime

A Rust rewrite of [Uptime Kuma](https://github.com/louislam/uptime-kuma) (MIT) with PostgreSQL and a Leptos (WASM) UI.

Feature reference: upstream `main` at 7ad2b5b (3.0.0-beta.4). 34 monitor types, 113 notification providers, status
pages, maintenance, incidents, certificate and domain (RDAP) expiry notifications, tags, proxies, Docker hosts, remote browsers, API keys, TOTP 2FA, badges, Prometheus
metrics, push, backup/restore and 49 UI languages. See `port/MAP.md` for the state of every unit, `port/DECISIONS.md`
for the design and every deliberate difference from upstream (ADR-010), and `port/API.md` for the REST contract.

Push URLs, badges, RSS and `/metrics` keep upstream's paths and shapes, so existing push scripts, embedded badges and
Prometheus scrapes keep working. The status-page JSON routes keep upstream's paths but not its exact field layout
(see ADR-011); nothing outside the bundled UI is expected to read them. Moving data from an existing Uptime Kuma install is done through
the JSON backup; importing its SQLite/MariaDB database directly is not supported.

## Layout
- `crates/core` shared types (server + UI) · `crates/plugin` monitor/notifier traits · `crates/state` app state + DB
- `crates/auth`, `crates/api`, `crates/engine`, `crates/public` server parts · `crates/server` the `ruptime` binary
- `crates/monitors-*`, `crates/notify-*` monitor types and notification providers · `crates/web` UI
- `migrations/` PostgreSQL schema

## Run (dev)
```sh
docker run -d --name ruptime-pg -e POSTGRES_PASSWORD=kuma -p 55432:5432 postgres:18 -c max_connections=300
rustup target add wasm32-unknown-unknown && cargo install trunk --locked
cd crates/web && trunk build --release && cd ../..
DATABASE_URL=postgres://postgres:kuma@localhost:55432/postgres KUMA_WEB_DIR=crates/web/dist cargo run
```
Open http://localhost:3001 and create the first user.

Environment: `DATABASE_URL` (required), `KUMA_HOST` (0.0.0.0), `KUMA_PORT` (3001), `KUMA_WEB_DIR` (./web),
`KUMA_DATA_DIR` (./data), `KUMA_COOKIE_SECURE` (set `true` behind HTTPS), `NOTIFICATION_PROXY`, `RUST_LOG`.

The release UI build skips `wasm-opt` so it works offline; with binaryen installed, run `wasm-opt -Oz` on
`crates/web/dist/*.wasm` for a smaller bundle. Oracle monitoring needs `cargo build --features kuma-monitors-svc/oracle`
and the Oracle client libraries; without it the Oracle monitor reports that support is not compiled in.

## Test
```sh
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p kuma-web --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
```
Integration tests use the Postgres above (databases `agent_*`, created by hand: `CREATE DATABASE agent_engine;` etc.);
the parallel suites need `max_connections` well above the default 100. Tests marked `#[ignore]` in `monitors-svc` need
real Redis/MariaDB/Mosquitto/SFTP servers (see the header of `crates/monitors-svc/tests/services.rs`).

## License
MIT. Contains material derived from Uptime Kuma, Copyright (c) 2021 Louis Lam (MIT).
