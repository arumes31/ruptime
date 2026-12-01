# Brief for every agent (read fully before starting)

You are one of 10 agents rewriting upstream in Rust in `D:\BUILD\ruptime` (Windows; use the Bash tool with POSIX
syntax, absolute paths). The orchestrator owns the contracts and reviews your code. Upstream JS/Vue source (the behavior
reference) is in `D:\BUILD\ruptime\upstream` (read-only). Read first: `port/DECISIONS.md`, `port/API.md`,
`port/GLOSSARY.md`, `crates/core/src/lib.rs`, `crates/plugin/src/lib.rs`, `crates/state/src/lib.rs`,
`migrations/20261201000000_init.sql`.

## Rules
1. **Edit only the files you own** (listed in your task). Never edit: root `Cargo.toml`, `Cargo.lock` by hand,
   `crates/core`, `crates/plugin/src/lib.rs`, `crates/state`, `crates/server`, `crates/web/src/app.rs`,
   existing migrations, `port/*.md`, or another agent's files. If you need a contract change (new DTO field, new shared
   type, new route), work around it locally if possible and list the request in your final report.
2. You may add dependencies to **your own crate's** `Cargo.toml` (prefer `{ workspace = true }` deps where they exist).
   Prefer pure-Rust, rustls crates; no OpenSSL; no native C libs unless behind an off-by-default cargo feature.
   Check crate APIs with Context7 (`mcp__context7__resolve-library-id` / `query-docs`) or docs.rs — not from memory.
   Use `cargo add -p <your crate> <dep>` to get current versions.
3. New DB tables/columns: add a new file `migrations/<YYYYMMDDhhmmss>_<your-agent>_<what>.sql` (timestamp after
   20261201000000, unique to you). Never edit existing migrations. Queries: `sqlx::query` / `query_as` / `query_scalar`
   with `.bind()` (runtime-checked, no `query!` macros).
4. Build only your crate, with your own target dir, so agents don't block each other:
   `CARGO_TARGET_DIR=D:/BUILD/ruptime/target-<your-agent> cargo check -p <your crate>` (and `cargo clippy -p <crate>
   -- -D warnings`, `cargo test -p <crate>`). Don't run workspace-wide builds. Web crate: add `--target wasm32-unknown-unknown`.
5. Postgres for tests: `postgres://postgres:ruptime@localhost:55432/<db>`; create your own database named after your agent
   (e.g. `psql` via `docker exec ruptime-pg psql -U postgres -c "CREATE DATABASE agent_api"`), run migrations with
   `ruptime_state::connect`. Never drop other databases.
6. Behavior: port upstream behavior faithfully (messages, defaults, edge cases, error paths) — read the upstream file
   for each unit before writing it. Port the matching upstream tests from `upstream/test/backend-test` where they exist.
   New non-trivial logic gets a Rust test. No `unwrap()`/`expect()`/`panic!` on paths that can fail at runtime; return
   errors. No `unsafe`. Use `#[expect(lint, reason = "...")]` instead of `#[allow]`.
7. Keep it lean: no speculative abstractions, no dead code. Remove the `// STUB` marker only from code you actually
   implemented; leave it on anything still unimplemented so the stub count stays honest.
8. Do not run git commands that change state (no commit, checkout, stash, reset). The orchestrator commits.
9. UI rules (web agents): no external CDNs; bundle assets locally; icon-only buttons get a `title` tooltip; buttons with
   visible text do not. Keep upstream's MIT notice where you copy language files or assets.
10. Security: validate input at the API boundary, never log secrets, constant-time compare for secrets/tokens,
    SSRF is acceptable only where the feature is "fetch this URL" (monitors, notifications).

## Final report (your last message, concise)
- What you implemented (files), what is still `// STUB` and why.
- Commands you ran and their results (check / clippy / tests: pass counts).
- Contract change requests (exact type/field/route), dependency additions, new migrations.
- Known behavior differences from upstream and risks.
