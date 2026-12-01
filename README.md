# ruptime

A Rust rewrite of [Uptime Kuma](https://github.com/louislam/uptime-kuma) (MIT) with PostgreSQL and a Leptos (WASM) UI.

Work in progress — see `port/MAP.md` for the state of every unit and `port/DECISIONS.md` for the design.

## Layout
- `crates/core` shared types (server + UI) · `crates/plugin` monitor/notifier traits · `crates/state` app state + DB
- `crates/auth`, `crates/api`, `crates/engine`, `crates/public` server parts · `crates/server` the `ruptime` binary
- `crates/monitors-*`, `crates/notify-*` monitor types and notification providers · `crates/web` UI
- `migrations/` PostgreSQL schema

## Run (dev)
```sh
docker run -d --name ruptime-pg -e POSTGRES_PASSWORD=kuma -p 55432:5432 postgres:18
cd crates/web && trunk build --release && cd ../..
DATABASE_URL=postgres://postgres:kuma@localhost:55432/postgres KUMA_WEB_DIR=crates/web/dist cargo run
```

## License
MIT. Contains material derived from Uptime Kuma, Copyright (c) 2021 Louis Lam (MIT).
