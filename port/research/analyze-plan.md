# Rust migration plan: upstream (TypeScript/JavaScript)

Note (ADR-012): upstream paths that contain the original project name are written with `upstream` or `ruptime` in its place (e.g. `extra/ruptime-pr`, `server/upstream-server.ts`); look them up in the `upstream/` checkout by the rest of the path.

6 packages, 379 source files (39341 lines), 140 test files, 186 UI files, grouped into 48 units.

| Ready | Caution | Blocked | Keep in source language |
| ---: | ---: | ---: | ---: |
| 22 | 17 | 0 | 9 |

## Start here

Best first ports: safe to port (readiness) and worth porting (loops and string work, tests, size).

| # | Unit | Lines | Priority | Readiness | Tests | Bridge | Main risks |
| ---: | --- | ---: | ---: | ---: | ---: | --- | --- |
| 1 | `src/monitor-list-window.ts` | 59 | 83 | 100 | 1 | napi-rs | - |
| 2 | `src/beat-state.ts` | 58 | 76 | 100 | 1 | napi-rs | Insertion-ordered maps and object keys (1); Callback-shaped APIs (1) |
| 3 | `server/analytics/` | 148 | 71 | 93 | 1 | napi-rs | Dynamic typing (3) |
| 4 | `server/modules/ping/lib/` | 131 | 68 | 82 | 1 | napi-rs | String offsets and slicing (1); Regex features the `regex` crate lacks (1); Async and promises (2) |
| 5 | `src/i18n.js` | 94 | 63 | 83 | 0 | napi-rs | String offsets and slicing (1); Dynamic typing (3); Insertion-ordered maps and object keys (1) |
| 6 | `server/util/` | 57 | 60 | 90 | 0 | napi-rs | String offsets and slicing (1); Dynamic typing (1); Async and promises (1) |
| 7 | `src/util.ts` | 419 | 53 | 51 | 33 | napi-rs | String offsets and slicing (7); State outside the arguments (globals, environment) (5); Async and promises (3) |
| 8 | `server/modules/prometheus-api-metrics/` | 444 | 52 | 63 | 0 | napi-rs | String offsets and slicing (1); Regex features the `regex` crate lacks (1); Insertion-ordered maps and object keys (5) |
| 9 | `extra/ruptime-pr/pr-lib.mjs` | 25 | 51 | 95 | 0 | napi-rs | Exceptions (3) |
| 10 | `src/auth-client.ts` | 46 | 51 | 76 | 0 | napi-rs | Async and promises (8); Dynamic typing (1); State outside the arguments (globals, environment) (1) |

### `src/monitor-list-window.ts`

59 lines in 1 file, wave 0, priority 83, readiness 100, bridge **napi-rs**.

- Leaf: imports no other unit.
- 1 test file imports it directly.

### `src/beat-state.ts`

58 lines in 1 file, wave 1, priority 76, readiness 100, bridge **napi-rs**.

- Imports `src/util.ts`: port it first, or port them together.
- 1 test file imports it directly.
- Insertion-ordered maps and object keys x1: `src/beat-state.ts:88`
- Callback-shaped APIs x1: `src/beat-state.ts:9`

### `server/analytics/`

148 lines in 6 files, wave 0, priority 71, readiness 93, bridge **napi-rs**.

- 2 npm dependencies not in the crate table: check them by hand.
- Leaf: imports no other unit.
- 1 test file imports it directly.
- Dynamic typing x3: `server/analytics/analytics.js:41`, `server/analytics/analytics.js:46`

### `server/modules/ping/lib/`

131 lines in 4 files, wave 1, priority 68, readiness 82, bridge **napi-rs**.

- 2 npm dependencies not in the crate table: check them by hand.
- Import cycle with server/modules/ping/lib/parser/: port them together.
- Imports `server/modules/ping/lib/builder/`, `server/modules/ping/lib/parser/`: port them first, or port them together.
- 1 test file imports it directly.
- String offsets and slicing x1: `server/modules/ping/lib/encoding.js:39`
- Regex features the `regex` crate lacks x1: `server/modules/ping/lib/encoding.js:39`
- Async and promises x2: `server/modules/ping/lib/ping-promise.js:40`, `server/modules/ping/lib/ping-promise.js:106`
- Exceptions x3: `server/modules/ping/lib/encoding.js:38`, `server/modules/ping/lib/ping-promise.js:44`, `server/modules/ping/lib/ping-promise.js:102`
- Number semantics x1: `server/modules/ping/lib/utils.js:14`

### `src/i18n.js`

94 lines in 1 file, wave 0, priority 63, readiness 83, bridge **napi-rs**.

- 1 npm dependency not in the crate table: check it by hand.
- 1 import uses aliases or virtual modules and was not followed.
- Leaf: imports no other unit.
- String offsets and slicing x1: `src/i18n.js:92`
- Dynamic typing x3: `src/i18n.js:79`, `src/i18n.js:86`, `src/i18n.js:93`
- Insertion-ordered maps and object keys x1: `src/i18n.js:60`

## Order by package

Packages come after the workspace packages they use. Inside a package, port by wave: a unit's imports are in earlier waves.

### 1. upstream (`.`, node, 140 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `src/beat-version-throttle.ts` | caution | 22 | 100 | napi-rs | Callback-shaped APIs (1) |
| 0 | `src/dashboard-progress.ts` | caution | 99 | 100 | napi-rs | Callback-shaped APIs (7) |
| 0 | `src/heartbeat-history.ts` | ready | 14 | 100 | napi-rs | - |
| 0 | `src/monitor-list-window.ts` | ready | 59 | 100 | napi-rs | - |
| 0 | `public/` | ready | 30 | 98 | napi-rs | Async and promises (4); Exceptions (1) |
| 0 | `server/analytics/` | ready | 148 | 93 | napi-rs | Dynamic typing (3) |
| 0 | `server/util/` | ready | 57 | 90 | napi-rs | String offsets and slicing (1); Dynamic typing (1) |
| 0 | `src/icon.js` | ready | 100 | 88 | napi-rs | - |
| 0 | `src/i18n.js` | ready | 94 | 83 | napi-rs | String offsets and slicing (1); Dynamic typing (3) |
| 0 | `server/monitor-conditions/` | caution | 298 | 81 | napi-rs | String offsets and slicing (2); Class inheritance (14) |
| 0 | `server/modules/ping/lib/builder/` | ready | 356 | 79 | napi-rs | String offsets and slicing (3); State outside the arguments (globals, environment) (6) |
| 0 | `server/modules/prometheus-api-metrics/` | ready | 444 | 63 | napi-rs | String offsets and slicing (1); Regex features the `regex` crate lacks (1) |
| 0 | `src/util.ts` | ready | 419 | 51 | napi-rs | String offsets and slicing (7); State outside the arguments (globals, environment) (5) |
| 0 | `db/knex_migrations/` | caution | 1351 | 44 | napi-rs | Async and promises (96); Insertion-ordered maps and object keys (3) |
| 0 | `server/modules/axios-ntlm/lib/` | caution | 604 | 43 | napi-rs | String offsets and slicing (14); Regex features the `regex` crate lacks (2) |
| 0 | `extra/release/` | caution | 1174 | 11 | napi-rs | Regex features the `regex` crate lacks (4); Intl and locale-aware strings (2) |
| 1 | `server/utils/knex/lib/dialects/mysql2/schema/` | ready | 13 | 100 | napi-rs | Class inheritance (1) |
| 1 | `src/beat-state.ts` | ready | 58 | 100 | napi-rs | Insertion-ordered maps and object keys (1); Callback-shaped APIs (1) |
| 1 | `db/` | caution | 420 | 83 | napi-rs | Async and promises (36) |
| 1 | `server/modules/ping/lib/` | ready | 131 | 82 | napi-rs | String offsets and slicing (1); Regex features the `regex` crate lacks (1) |
| 1 | `server/modules/ping/lib/parser/` | caution | 379 | 61 | napi-rs | String offsets and slicing (36); Regex features the `regex` crate lacks (6) |
| 2 | `server/modules/ping/` | ready | 3 | 100 | napi-rs | - |
| 2 | `src/auth-client.ts` | ready | 46 | 76 | napi-rs | Async and promises (8); Dynamic typing (1) |
| 2 | `src/util-frontend.ts` | ready | 190 | 52 | napi-rs | Intl and locale-aware strings (4); Date parsing (3) |
| 2 | `src/mixins/` | keep | 773 | 26 | keep | Date parsing (5); String offsets and slicing (1) |
| 3 | `src/App.vue` | keep | 56 | 97 | keep | - |
| 3 | `server/utils/` | caution | 221 | 79 | napi-rs | Insertion-ordered maps and object keys (3); Async and promises (3) |
| 3 | `server/jobs/` | caution | 64 | 75 | napi-rs | String offsets and slicing (5); Async and promises (11) |
| 3 | `src/components/notifications/` | keep | 1536 | 35 | keep | String offsets and slicing (2); Regex features the `regex` crate lacks (1) |
| 3 | `server/socket-handlers/` | caution | 1238 | 18 | napi-rs | String offsets and slicing (12); Async and promises (149) |
| 3 | `server/routers/` | caution | 1151 | 10 | napi-rs | String offsets and slicing (2); Async and promises (100) |
| 3 | `server/` | caution | 6590 | 0 | napi-rs | String offsets and slicing (53); Date parsing (4) |
| 3 | `server/model/` | caution | 2766 | 0 | napi-rs | Date parsing (11); String offsets and slicing (10) |
| 3 | `server/monitor-types/` | caution | 2498 | 0 | napi-rs | String offsets and slicing (14); Regex features the `regex` crate lacks (4) |
| 3 | `server/notification-providers/` | caution | 6524 | 0 | napi-rs | String offsets and slicing (28); Regex features the `regex` crate lacks (14) |
| 3 | `src/components/` | keep | 4470 | 0 | keep | String offsets and slicing (10); Intl and locale-aware strings (4) |
| 4 | `src/layouts/` | keep | 54 | 91 | keep | Dynamic typing (1) |
| 4 | `src/components/settings/` | keep | 508 | 71 | keep | Date parsing (1); Dynamic typing (8) |
| 4 | `extra/` | caution | 992 | 0 | napi-rs | String offsets and slicing (10); Date parsing (2) |
| 4 | `src/pages/` | keep | 2995 | 0 | keep | Date parsing (16); String offsets and slicing (10) |
| 5 | `src/router.js` | keep | 190 | 98 | keep | - |
| 6 | `src/main.js` | keep | 44 | 87 | keep | Dynamic typing (1); State outside the arguments (globals, environment) (1) |

### 2. docker-latest-warning (`extra/docker-latest-warning`, portable, 0 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `extra/docker-latest-warning/docker-latest-warning.js` | ready | 60 | 99 | wasm-bindgen | - |

### 3. ruptime-pr (`extra/ruptime-pr`, node, 0 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `extra/ruptime-pr/pr-lib.mjs` | ready | 25 | 95 | napi-rs | Exceptions (3) |
| 1 | `extra/ruptime-pr/index.mjs` | ready | 22 | 99 | napi-rs | Exceptions (1) |

### 4. extra/push-examples/javascript-fetch (`extra/push-examples/javascript-fetch`, portable, 0 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `extra/push-examples/javascript-fetch/index.js` | ready | 8 | 97 | wasm-bindgen | Async and promises (2) |

### 5. extra/push-examples/typescript-fetch (`extra/push-examples/typescript-fetch`, portable, 0 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `extra/push-examples/typescript-fetch/index.ts` | ready | 8 | 97 | wasm-bindgen | Async and promises (2) |

### 6. extra/upstream-push (`extra/upstream-push`, node, 0 test files)

| Wave | Unit | Status | Lines | Readiness | Bridge | Main risks |
| ---: | --- | --- | ---: | ---: | --- | --- |
| 0 | `extra/upstream-push/build.js` | ready | 39 | 97 | napi-rs | State outside the arguments (globals, environment) (1) |

## npm dependencies

| Package | Units | Rust | Fit | Note |
| --- | ---: | --- | --- | --- |
| `redbean-node` | 8 | ? | unknown |  |
| `better-auth` | 4 | ? | unknown |  |
| `@better-auth/api-key` | 2 | ? | unknown |  |
| `args-parser` | 2 | ? | unknown |  |
| `command-exists` | 2 | ? | unknown |  |
| `croner` | 2 | ? | unknown |  |
| `gamedig` | 2 | ? | unknown |  |
| `http-cookie-agent` | 2 | ? | unknown |  |
| `http-proxy-agent` | 2 | ? | unknown |  |
| `https-proxy-agent` | 2 | ? | unknown |  |
| `jsesc` | 2 | ? | unknown |  |
| `nodemailer` | 2 | ? | unknown |  |
| `prom-client` | 2 | ? | unknown |  |
| `qs` | 2 | ? | unknown |  |
| `socks-proxy-agent` | 2 | ? | unknown |  |
| `tar` | 2 | ? | unknown |  |
| `tldts` | 2 | ? | unknown |  |
| `tough-cookie` | 2 | ? | unknown |  |
| `web-push` | 2 | ? | unknown |  |
| `@actions/github` | 1 | ? | unknown |  |
| `@fortawesome/fontawesome-svg-core` | 1 | ? | unknown |  |
| `@fortawesome/free-solid-svg-icons` | 1 | ? | unknown |  |
| `@fortawesome/vue-fontawesome` | 1 | ? | unknown |  |
| `@grpc/grpc-js` | 1 | ? | unknown |  |
| `@inquirer/core` | 1 | ? | unknown |  |
| `@inquirer/prompts` | 1 | ? | unknown |  |
| `@modelcontextprotocol/node` | 1 | ? | unknown |  |
| `@modelcontextprotocol/server` | 1 | ? | unknown |  |
| `@scalar/express-api-reference` | 1 | ? | unknown |  |
| `@vvo/tzdb` | 1 | ? | unknown |  |
| `aedes` | 1 | ? | unknown |  |
| `badge-maker` | 1 | ? | unknown |  |
| `chardet` | 1 | ? | unknown |  |
| `chroma-js` | 1 | ? | unknown |  |
| `compare-versions` | 1 | ? | unknown |  |
| `dev-null` | 1 | ? | unknown |  |
| `dns2` | 1 | ? | unknown |  |
| `esbuild` | 1 | ? | unknown |  |
| `express-basic-auth` | 1 | ? | unknown |  |
| `express-static-gzip` | 1 | ? | unknown |  |
| `feed` | 1 | ? | unknown |  |
| `form-data` | 1 | ? | unknown |  |
| `globalping` | 1 | ? | unknown |  |
| `html-escaper` | 1 | ? | unknown |  |
| `http-cache-semantics` | 1 | ? | unknown |  |
| `http-graceful-shutdown` | 1 | ? | unknown |  |
| `iconv-lite` | 1 | ? | unknown |  |
| `is-url` | 1 | ? | unknown |  |
| `isomorphic-ws` | 1 | ? | unknown |  |
| `js-md4` | 1 | ? | unknown |  |
| `kafkajs` | 1 | ? | unknown |  |
| `limiter` | 1 | ? | unknown |  |
| `liquidjs` | 1 | ? | unknown |  |
| `mongodb` | 1 | ? | unknown |  |
| `monocart-coverage-reports` | 1 | ? | unknown |  |
| `mqtt` | 1 | ? | unknown |  |
| `ms` | 1 | ? | unknown |  |
| `mssql` | 1 | ? | unknown |  |
| `net-snmp` | 1 | ? | unknown |  |
| `node-cloudflared-tunnel` | 1 | ? | unknown |  |
| `node-radius-utils` | 1 | ? | unknown |  |
| `node-ssh` | 1 | ? | unknown |  |
| `nostr-tools` | 1 | ? | unknown |  |
| `openid-client` | 1 | ? | unknown |  |
| `oracledb` | 1 | ? | unknown |  |
| `password-hash` | 1 | ? | unknown |  |
| `pg-connection-string` | 1 | ? | unknown |  |
| `protobufjs` | 1 | ? | unknown |  |
| `radius` | 1 | ? | unknown |  |
| `sqlstring` | 1 | ? | unknown |  |
| `ssh2-sftp-client` | 1 | ? | unknown |  |
| `tcp-ping` | 1 | ? | unknown |  |
| `unlimited-timeout` | 1 | ? | unknown |  |
| `vue-i18n` | 1 | ? | unknown |  |
| `vue-toastification` | 1 | ? | unknown |  |
| `zod-openapi` | 1 | ? | unknown |  |
| `dayjs` | 10 | jiff | partial | Format tokens, lenient non-ISO parsing, locales and (moment, dayjs) mutability differ from jiff: port the calls you use and test them. |
| `express` | 3 | axum | partial | Middleware ports by hand. |
| `knex` | 2 | sqlx, diesel, sea-orm | partial | an ORM's dynamic queries need redesign |
| `mysql2` | 2 | mysql_async, sqlx | partial |  |
| `socket.io` | 2 | socketioxide | partial |  |
| `zod` | 2 | serde, garde | partial | Schemas become types plus validation; error messages will differ. |
| `cheerio` | 1 | scraper | partial |  |
| `marked` | 1 | pulldown-cmark, comrak | partial | The HTML differs by flavour and plugins: compare on your own documents. |
| `playwright-core` | 1 | chromiumoxide | partial | drives Chrome over CDP; the page API differs |
| `axios` | 5 | reqwest | good |  |
| `bcryptjs` | 2 | argon2, bcrypt | good |  |
| `better-sqlite3` | 2 | rusqlite | good |  |
| `semver` | 2 | node-semver | good | Use node-semver, not semver: npm range syntax differs from Cargo's. |
| `dotenv` | 1 | dotenvy | good |  |
| `nanoid` | 1 | uuid, nanoid | good |  |
| `pg` | 1 | tokio-postgres, sqlx | good |  |
| `redis` | 1 | redis | good |  |
| `ws` | 1 | tokio-tungstenite | good |  |

## Risk guide

- **String offsets and slicing** (High): Rust slices strings at UTF-8 byte offsets that fall on character boundaries. Convert offsets from the source's indexing units as needed and test with non-ASCII text.
- **Regex features the `regex` crate lacks** (High): Lookaround, backreferences and the `y` flag are not in the `regex` crate. Use `fancy-regex` for those patterns, or rewrite them, and test them on non-ASCII text: `\w`, `\b` and case-insensitive matching differ between engines even where a pattern compiles. JS `/i` without `u` never matches a non-ASCII letter to an ASCII one, Rust `(?i)` does (`ſ` matches `s`, the Kelvin sign `K` matches `k`): write `(?i-u)` or compare with `eq_ignore_ascii_case`.
- **Regexes built at runtime** (High): Patterns come from data or config, in the original language's regex syntax. Rust regex syntax differs, so user-visible behavior can change. Pin it with tests on real patterns.
- **Dynamic typing** (Medium): Values whose shape is checked at runtime need an explicit Rust enum or `serde_json::Value`.
- **Insertion-ordered maps and object keys** (Medium): JS Map, Set and object keys keep insertion order. `HashMap` does not: use `indexmap` wherever order reaches output. With serde_json's `preserve_order`, `Map::remove` swaps the last key into the hole: use `shift_remove` for JS `delete`. Sort with `js::sort` when a comparator can return NaN: the order then depends on V8's algorithm.
- **Exceptions** (Low): Represent source exceptions with `Result`. Preserve the original exception type and message when errors cross the bridge.
- **Async and promises** (Medium): Promises become futures. Bridge with napi-rs `async fn` or `wasm-bindgen-futures`, or keep the async shell in JS and port the sync core.
- **Class inheritance** (Medium): Class hierarchies become traits plus composition; `instanceof` checks become enums.
- **Reflection and prototypes** (Medium): Proxy, Reflect, Symbol and prototype tricks need a redesign, not a translation.
- **Callback-shaped APIs** (Medium): Function-typed parameters and methods cross the bridge on every call. Keep boundaries coarse: pass data in, get data out.
- **Number semantics** (Low): JS numbers are f64; bitwise ops truncate to i32; parseInt is lenient. Pick Rust integer types deliberately. Printing differs: `${n}` gives `1e+21`, `1e-7` and `0` for -0 where Rust's `{}` does not, so use `js::number_to_string`. `Math.round` rounds halves up (-2.5 gives -2), Rust's `round` away from zero: use `js::math_round`. `toFixed` rounds exact halves up ((2.5).toFixed(0) is "3"), Rust's `{:.0}` to even.
- **JSON round-trips** (Low): JSON.stringify key order and number formatting must match `serde_json` output if the result is user-visible.
- **Clock and random numbers** (Low): Results that depend on the time or on random numbers differ on every run, so a plain recording cannot pin them down. Record with `record --pin-clock` (TS/JS with the napi bridge, Python): `Date.now()`, `new Date()` and `Math.random` (`time.time`, `datetime.now` and `random`) then return fixed values during record, diff and gate, and the port reads the same ones from `src/port/pinned.rs` (`now_ms()`, `random()`, a documented mulberry32). Or pass the time and the seed in as parameters.
- **Intl and locale-aware strings** (High): `Intl.Segmenter`, `Intl.Collator`, `normalize` and the `toLocale*` methods run on the engine's ICU data. ICU4X (`icu_segmenter`, `icu_collator`, `icu_normalizer`) covers them, but engines still differ at the edges: V8 splits a katakana compound such as "ドラゴンクエスト" with its CJK dictionary where ICU4X keeps it whole. Record CJK, Thai and accented inputs, and list a difference you accept in `known-diffs.jsonl`.
- **Date parsing** (High): `Date.parse` and `new Date(string)` accept implementation-defined formats: V8 takes `Wed, 25 Nov 2026 10:00:00 GMT`, `May 1, 21` and `Wed Sep 1 2021 08:43:51 (Coordinated Universal Time)`, rolls `2026-02-30` over to 2 March, and reads a date-time without a zone in local time. No crate parses the same set. Port the formats the data really holds, and test them with a generator of date strings, not only the recorded cases: dates inside other encodings rarely come out of `record` or `fuzz`.
- **URL and encoding APIs** (Medium): `new URL` and `URLSearchParams` follow the WHATWG URL standard: the `url` crate does too (`host` with a default port dropped, IDNA to Punycode, `query_pairs` for `searchParams`). `atob` validates its input before decoding, `TextDecoder` replaces bad UTF-8 and drops a leading BOM, `btoa` takes Latin-1: port each exactly, and record malformed inputs.
- **State outside the arguments (globals, environment)** (Medium): A function that reads or changes a module, package or global variable, or reads the environment, does not depend on its arguments alone: a port owns a second copy of the variable (other code of the source module no longer sees its changes) and a recording holds this machine's value. `bridge` keeps such an export in the source language; port it together with the state, or pass the state in as a parameter.

## Whole app

Shape: **server**.

| Entry point | Kind | Found from |
| --- | --- | --- |
| `extra/ruptime-pr/index.mjs` | cli | `#!/usr/bin/env node` at extra/ruptime-pr/index.mjs:1 |
| `extra/simple-dns-server.js` | server | `createServer(` at extra/simple-dns-server.js:9 |
| `extra/simple-mqtt-server.js` | server | `createServer(` at extra/simple-mqtt-server.js:8 |
| `server/routers/mcp-router.ts` | server | `createServer(` at server/routers/mcp-router.ts:41 |
| `server/server.js` | server | `.listen(` at server/server.js:1460 |
| `server/setup-database.js` | server | `express()` at server/setup-database.js:138 |
| `server/upstream-server.ts` | server | `express()` at server/upstream-server.ts:81 |
| `server/utils/simple-migration-server.js` | server | `express()` at server/utils/simple-migration-server.js:36 |
| `src/components/notifications/Webhook.vue` | server | `$_POST[` at src/components/notifications/Webhook.vue:49 |

### Every dependency

| Dependency | Declared | Used by | Rust | Fit | Note |
| --- | --- | --- | --- | --- | --- |
| `tsx` | yes | 0 | - | none | Loads TS/JS config or plugins at runtime. Keep loading in JS and pass data to Rust. |
| `redbean-node` | yes | 8 | ? | unknown |  |
| `vue-toastification` | no | 5 | ? | unknown |  |
| `better-auth` | yes | 4 | ? | unknown |  |
| `vue-multiselect` | no | 3 | ? | unknown |  |
| `@better-auth/api-key` | yes | 2 | ? | unknown |  |
| `@vuepic/vue-datepicker` | no | 2 | ? | unknown |  |
| `args-parser` | yes | 2 | ? | unknown |  |
| `bootstrap` | no | 2 | ? | unknown |  |
| `command-exists` | yes | 2 | ? | unknown |  |
| `compare-versions` | yes | 2 | ? | unknown |  |
| `croner` | yes | 2 | ? | unknown |  |
| `dompurify` | no | 2 | ? | unknown |  |
| `favico.js` | no | 2 | ? | unknown |  |
| `gamedig` | yes | 2 | ? | unknown |  |
| `http-cookie-agent` | yes | 2 | ? | unknown |  |
| `http-proxy-agent` | yes | 2 | ? | unknown |  |
| `https-proxy-agent` | yes | 2 | ? | unknown |  |
| `jsesc` | yes | 2 | ? | unknown |  |
| `nodemailer` | yes | 2 | ? | unknown |  |
| `prom-client` | yes | 2 | ? | unknown |  |
| `qs` | yes | 2 | ? | unknown |  |
| `socks-proxy-agent` | yes | 2 | ? | unknown |  |
| `tar` | yes | 2 | ? | unknown |  |
| `tldts` | yes | 2 | ? | unknown |  |
| `tough-cookie` | yes | 2 | ? | unknown |  |
| `web-push` | yes | 2 | ? | unknown |  |
| `@actions/github` | no | 1 | ? | unknown |  |
| `@fortawesome/fontawesome-svg-core` | no | 1 | ? | unknown |  |
| `@fortawesome/free-solid-svg-icons` | no | 1 | ? | unknown |  |
| `@fortawesome/vue-fontawesome` | no | 1 | ? | unknown |  |
| `@grpc/grpc-js` | yes | 1 | ? | unknown |  |
| `@inquirer/core` | yes | 1 | ? | unknown |  |
| `@inquirer/prompts` | yes | 1 | ? | unknown |  |
| `@modelcontextprotocol/node` | yes | 1 | ? | unknown |  |
| `@modelcontextprotocol/server` | yes | 1 | ? | unknown |  |
| `@scalar/express-api-reference` | yes | 1 | ? | unknown |  |
| `@vvo/tzdb` | yes | 1 | ? | unknown |  |
| `aedes` | no | 1 | ? | unknown |  |
| `badge-maker` | yes | 1 | ? | unknown |  |
| `chardet` | yes | 1 | ? | unknown |  |
| `chart.js` | no | 1 | ? | unknown |  |
| `chartjs-adapter-dayjs-4` | no | 1 | ? | unknown |  |
| `chroma-js` | yes | 1 | ? | unknown |  |
| `country-flag-emoji-polyfill` | yes | 1 | ? | unknown |  |
| `cronstrue` | no | 1 | ? | unknown |  |
| `dev-null` | yes | 1 | ? | unknown |  |
| `dns2` | no | 1 | ? | unknown |  |
| `esbuild` | no | 1 | ? | unknown |  |
| `express-basic-auth` | yes | 1 | ? | unknown |  |
| `express-static-gzip` | yes | 1 | ? | unknown |  |
| `feed` | yes | 1 | ? | unknown |  |
| `form-data` | yes | 1 | ? | unknown |  |
| `globalping` | yes | 1 | ? | unknown |  |
| `html-escaper` | yes | 1 | ? | unknown |  |
| `http-cache-semantics` | yes | 1 | ? | unknown |  |
| `http-graceful-shutdown` | yes | 1 | ? | unknown |  |
| `iconv-lite` | yes | 1 | ? | unknown |  |
| `is-url` | yes | 1 | ? | unknown |  |
| `isomorphic-ws` | yes | 1 | ? | unknown |  |
| `js-md4` | yes | 1 | ? | unknown |  |
| `kafkajs` | yes | 1 | ? | unknown |  |
| `limiter` | yes | 1 | ? | unknown |  |
| `liquidjs` | yes | 1 | ? | unknown |  |
| `mitt` | yes | 1 | ? | unknown |  |
| `mongodb` | yes | 1 | ? | unknown |  |
| `monocart-coverage-reports` | no | 1 | ? | unknown |  |
| `mqtt` | yes | 1 | ? | unknown |  |
| `ms` | yes | 1 | ? | unknown |  |
| `mssql` | yes | 1 | ? | unknown |  |
| `net-snmp` | yes | 1 | ? | unknown |  |
| `node-cloudflared-tunnel` | yes | 1 | ? | unknown |  |
| `node-radius-utils` | yes | 1 | ? | unknown |  |
| `node-ssh` | no | 1 | ? | unknown |  |
| `nostr-tools` | yes | 1 | ? | unknown |  |
| `openid-client` | yes | 1 | ? | unknown |  |
| `oracledb` | yes | 1 | ? | unknown |  |
| `password-hash` | yes | 1 | ? | unknown |  |
| `pg-connection-string` | yes | 1 | ? | unknown |  |
| `prismjs` | no | 1 | ? | unknown |  |
| `protobufjs` | yes | 1 | ? | unknown |  |
| `radius` | yes | 1 | ? | unknown |  |
| `sqlstring` | yes | 1 | ? | unknown |  |
| `ssh2-sftp-client` | yes | 1 | ? | unknown |  |
| `tcp-ping` | yes | 1 | ? | unknown |  |
| `unlimited-timeout` | yes | 1 | ? | unknown |  |
| `v-pagination-3` | no | 1 | ? | unknown |  |
| `validator` | yes | 1 | ? | unknown |  |
| `vue-chartjs` | no | 1 | ? | unknown |  |
| `vue-contenteditable` | no | 1 | ? | unknown |  |
| `vue-i18n` | no | 1 | ? | unknown |  |
| `vue-image-crop-upload` | no | 1 | ? | unknown |  |
| `vue-prism-editor` | no | 1 | ? | unknown |  |
| `vue-qrcode` | no | 1 | ? | unknown |  |
| `vuedraggable` | no | 1 | ? | unknown |  |
| `whatwg-url` | no | 1 | ? | unknown |  |
| `zod-openapi` | yes | 1 | ? | unknown |  |
| `jsonata` | yes | 0 | ? | unknown |  |
| `dayjs` | yes | 14 | jiff | partial | Format tokens, lenient non-ISO parsing, locales and (moment, dayjs) mutability differ from jiff: port the calls you use and test them. |
| `express` | yes | 3 | axum | partial | Middleware ports by hand. |
| `marked` | yes | 3 | pulldown-cmark, comrak | partial | The HTML differs by flavour and plugins: compare on your own documents. |
| `socket.io` (also `socket.io-client`) | yes | 3 | socketioxide | partial |  |
| `knex` | yes | 2 | sqlx, diesel, sea-orm | partial | an ORM's dynamic queries need redesign |
| `mysql2` | yes | 2 | mysql_async, sqlx | partial |  |
| `zod` | yes | 2 | serde, garde | partial | Schemas become types plus validation; error messages will differ. |
| `cheerio` | yes | 1 | scraper | partial |  |
| `playwright-core` | yes | 1 | chromiumoxide | partial | drives Chrome over CDP; the page API differs |
| `axios` | yes | 8 | reqwest | good |  |
| `bcryptjs` | yes | 2 | argon2, bcrypt | good |  |
| `better-sqlite3` | yes | 2 | rusqlite | good |  |
| `semver` | yes | 2 | node-semver | good | Use node-semver, not semver: npm range syntax differs from Cargo's. |
| `dotenv` | no | 1 | dotenvy | good |  |
| `nanoid` | yes | 1 | uuid, nanoid | good |  |
| `pg` | yes | 1 | tokio-postgres, sqlx | good |  |
| `redis` | yes | 1 | redis | good |  |
| `ws` | yes | 1 | tokio-tungstenite | good |  |

### Pieces, in port order

- wave 0: `db/knex_migrations/` (1351 lines)
- wave 0: `extra/docker-latest-warning/docker-latest-warning.js` (60 lines)
- wave 0: `extra/ruptime-pr/pr-lib.mjs` (25 lines)
- wave 0: `extra/push-examples/javascript-fetch/index.js` (8 lines)
- wave 0: `extra/push-examples/typescript-fetch/index.ts` (8 lines)
- wave 0: `extra/release/` (1174 lines)
- wave 0: `extra/upstream-push/build.js` (39 lines)
- wave 0: `public/` (30 lines)
- wave 0: `server/analytics/` (148 lines)
- wave 0: `server/modules/axios-ntlm/lib/` (604 lines)
- wave 0: `server/modules/ping/lib/builder/` (356 lines)
- wave 0: `server/modules/prometheus-api-metrics/` (444 lines)
- wave 0: `server/monitor-conditions/` (298 lines)
- wave 0: `server/util/` (57 lines)
- wave 0: `src/beat-version-throttle.ts` (22 lines)
- wave 0: `src/dashboard-progress.ts` (99 lines)
- wave 0: `src/heartbeat-history.ts` (14 lines)
- wave 0: `src/i18n.js` (94 lines)
- wave 0: `src/icon.js` (100 lines)
- wave 0: `src/monitor-list-window.ts` (59 lines)
- wave 0: `src/util.ts` (419 lines)
- wave 1: `db/` (420 lines)
- wave 1: `extra/ruptime-pr/index.mjs` (22 lines)
- wave 1: `server/modules/ping/lib/`, `server/modules/ping/lib/parser/`, tangled: one piece (510 lines)
- wave 1: `server/utils/knex/lib/dialects/mysql2/schema/` (13 lines)
- wave 1: `src/beat-state.ts` (58 lines)
- wave 2: `server/modules/ping/` (3 lines)
- wave 2: `src/auth-client.ts` (46 lines)
- wave 2: `src/util-frontend.ts` (190 lines)
- wave 3: `server/`, `server/jobs/`, `server/model/`, `server/monitor-types/`, `server/notification-providers/`, `server/routers/`, `server/socket-handlers/`, `server/utils/`, tangled: one piece (21052 lines)
- wave 4: `extra/` (992 lines)

### Decisions for the user

**D1** (shape): The app is a server, entered through extra/ruptime-pr/index.mjs, extra/simple-dns-server.js, extra/simple-mqtt-server.js, server/routers/mcp-router.ts, server/server.js, server/setup-database.js, server/upstream-server.ts, server/utils/simple-migration-server.js, src/components/notifications/Webhook.vue. Port every entry point, in that shape?

> Yes: an axum front door (`app front-door`) takes the server over first

**D2** (keep src/App.vue): src/App.vue stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D3** (keep src/components/): src/components/ stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D4** (keep src/components/notifications/): src/components/notifications/ stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D5** (keep src/components/settings/): src/components/settings/ stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D6** (keep src/layouts/): src/layouts/ stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D7** (keep src/main.js): src/main.js stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D8** (keep src/mixins/): src/mixins/ stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D9** (keep src/pages/): src/pages/ stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D10** (keep src/router.js): src/router.js stays in the source language (UI code: keep in the original language). What replaces it in the Rust app, or does it stay outside?

> Keep it outside the Rust app, behind the front door, and decide its replacement once the rest is Rust

**D11** (dependency tsx): No crate does what tsx does (declared, no unit imports it; Loads TS/JS config or plugins at runtime. Keep loading in JS and pass data to Rust). Reimplement what the app uses, or drop the feature?

> Reimplement only the part the app uses, proved by its recorded cases

**D12** (dependency redbean-node): Which crate replaces redbean-node (used by 8 units)?

> Research it against primary sources into rust/research/redbean-node.md before porting what uses it

**D13** (dependency vue-toastification): Which crate replaces vue-toastification (used by 5 units)?

> Research it against primary sources into rust/research/vue-toastification.md before porting what uses it

**D14** (dependency better-auth): Which crate replaces better-auth (used by 4 units)?

> Research it against primary sources into rust/research/better-auth.md before porting what uses it

**D15** (dependency vue-multiselect): Which crate replaces vue-multiselect (used by 3 units)?

> Research it against primary sources into rust/research/vue-multiselect.md before porting what uses it

**D16** (dependency @better-auth/api-key): Which crate replaces @better-auth/api-key (used by 2 units)?

> Research it against primary sources into rust/research/@better-auth-api-key.md before porting what uses it

**D17** (dependency @vuepic/vue-datepicker): Which crate replaces @vuepic/vue-datepicker (used by 2 units)?

> Research it against primary sources into rust/research/@vuepic-vue-datepicker.md before porting what uses it

**D18** (dependency args-parser): Which crate replaces args-parser (used by 2 units)?

> Research it against primary sources into rust/research/args-parser.md before porting what uses it

**D19** (dependency bootstrap): Which crate replaces bootstrap (used by 2 units)?

> Research it against primary sources into rust/research/bootstrap.md before porting what uses it

**D20** (dependency command-exists): Which crate replaces command-exists (used by 2 units)?

> Research it against primary sources into rust/research/command-exists.md before porting what uses it

**D21** (dependency compare-versions): Which crate replaces compare-versions (used by 2 units)?

> Research it against primary sources into rust/research/compare-versions.md before porting what uses it

**D22** (dependency croner): Which crate replaces croner (used by 2 units)?

> Research it against primary sources into rust/research/croner.md before porting what uses it

**D23** (dependency dompurify): Which crate replaces dompurify (used by 2 units)?

> Research it against primary sources into rust/research/dompurify.md before porting what uses it

**D24** (dependency favico.js): Which crate replaces favico.js (used by 2 units)?

> Research it against primary sources into rust/research/favico.js.md before porting what uses it

**D25** (dependency gamedig): Which crate replaces gamedig (used by 2 units)?

> Research it against primary sources into rust/research/gamedig.md before porting what uses it

**D26** (dependency http-cookie-agent): Which crate replaces http-cookie-agent (used by 2 units)?

> Research it against primary sources into rust/research/http-cookie-agent.md before porting what uses it

**D27** (dependency http-proxy-agent): Which crate replaces http-proxy-agent (used by 2 units)?

> Research it against primary sources into rust/research/http-proxy-agent.md before porting what uses it

**D28** (dependency https-proxy-agent): Which crate replaces https-proxy-agent (used by 2 units)?

> Research it against primary sources into rust/research/https-proxy-agent.md before porting what uses it

**D29** (dependency jsesc): Which crate replaces jsesc (used by 2 units)?

> Research it against primary sources into rust/research/jsesc.md before porting what uses it

**D30** (dependency nodemailer): Which crate replaces nodemailer (used by 2 units)?

> Research it against primary sources into rust/research/nodemailer.md before porting what uses it

**D31** (dependency prom-client): Which crate replaces prom-client (used by 2 units)?

> Research it against primary sources into rust/research/prom-client.md before porting what uses it

**D32** (dependency qs): Which crate replaces qs (used by 2 units)?

> Research it against primary sources into rust/research/qs.md before porting what uses it

**D33** (dependency socks-proxy-agent): Which crate replaces socks-proxy-agent (used by 2 units)?

> Research it against primary sources into rust/research/socks-proxy-agent.md before porting what uses it

**D34** (dependency tar): Which crate replaces tar (used by 2 units)?

> Research it against primary sources into rust/research/tar.md before porting what uses it

**D35** (dependency tldts): Which crate replaces tldts (used by 2 units)?

> Research it against primary sources into rust/research/tldts.md before porting what uses it

**D36** (dependency tough-cookie): Which crate replaces tough-cookie (used by 2 units)?

> Research it against primary sources into rust/research/tough-cookie.md before porting what uses it

**D37** (dependency web-push): Which crate replaces web-push (used by 2 units)?

> Research it against primary sources into rust/research/web-push.md before porting what uses it

**D38** (dependency @actions/github): Which crate replaces @actions/github (used by 1 unit)?

> Research it against primary sources into rust/research/@actions-github.md before porting what uses it

**D39** (dependency @fortawesome/fontawesome-svg-core): Which crate replaces @fortawesome/fontawesome-svg-core (used by 1 unit)?

> Research it against primary sources into rust/research/@fortawesome-fontawesome-svg-core.md before porting what uses it

**D40** (dependency @fortawesome/free-solid-svg-icons): Which crate replaces @fortawesome/free-solid-svg-icons (used by 1 unit)?

> Research it against primary sources into rust/research/@fortawesome-free-solid-svg-icons.md before porting what uses it

**D41** (dependency @fortawesome/vue-fontawesome): Which crate replaces @fortawesome/vue-fontawesome (used by 1 unit)?

> Research it against primary sources into rust/research/@fortawesome-vue-fontawesome.md before porting what uses it

**D42** (dependency @grpc/grpc-js): Which crate replaces @grpc/grpc-js (used by 1 unit)?

> Research it against primary sources into rust/research/@grpc-grpc-js.md before porting what uses it

**D43** (dependency @inquirer/core): Which crate replaces @inquirer/core (used by 1 unit)?

> Research it against primary sources into rust/research/@inquirer-core.md before porting what uses it

**D44** (dependency @inquirer/prompts): Which crate replaces @inquirer/prompts (used by 1 unit)?

> Research it against primary sources into rust/research/@inquirer-prompts.md before porting what uses it

**D45** (dependency @modelcontextprotocol/node): Which crate replaces @modelcontextprotocol/node (used by 1 unit)?

> Research it against primary sources into rust/research/@modelcontextprotocol-node.md before porting what uses it

**D46** (dependency @modelcontextprotocol/server): Which crate replaces @modelcontextprotocol/server (used by 1 unit)?

> Research it against primary sources into rust/research/@modelcontextprotocol-server.md before porting what uses it

**D47** (dependency @scalar/express-api-reference): Which crate replaces @scalar/express-api-reference (used by 1 unit)?

> Research it against primary sources into rust/research/@scalar-express-api-reference.md before porting what uses it

**D48** (dependency @vvo/tzdb): Which crate replaces @vvo/tzdb (used by 1 unit)?

> Research it against primary sources into rust/research/@vvo-tzdb.md before porting what uses it

**D49** (dependency aedes): Which crate replaces aedes (used by 1 unit)?

> Research it against primary sources into rust/research/aedes.md before porting what uses it

**D50** (dependency badge-maker): Which crate replaces badge-maker (used by 1 unit)?

> Research it against primary sources into rust/research/badge-maker.md before porting what uses it

**D51** (dependency chardet): Which crate replaces chardet (used by 1 unit)?

> Research it against primary sources into rust/research/chardet.md before porting what uses it

**D52** (dependency chart.js): Which crate replaces chart.js (used by 1 unit)?

> Research it against primary sources into rust/research/chart.js.md before porting what uses it

**D53** (dependency chartjs-adapter-dayjs-4): Which crate replaces chartjs-adapter-dayjs-4 (used by 1 unit)?

> Research it against primary sources into rust/research/chartjs-adapter-dayjs-4.md before porting what uses it

**D54** (dependency chroma-js): Which crate replaces chroma-js (used by 1 unit)?

> Research it against primary sources into rust/research/chroma-js.md before porting what uses it

**D55** (dependency country-flag-emoji-polyfill): Which crate replaces country-flag-emoji-polyfill (used by 1 unit)?

> Research it against primary sources into rust/research/country-flag-emoji-polyfill.md before porting what uses it

**D56** (dependency cronstrue): Which crate replaces cronstrue (used by 1 unit)?

> Research it against primary sources into rust/research/cronstrue.md before porting what uses it

**D57** (dependency dev-null): Which crate replaces dev-null (used by 1 unit)?

> Research it against primary sources into rust/research/dev-null.md before porting what uses it

**D58** (dependency dns2): Which crate replaces dns2 (used by 1 unit)?

> Research it against primary sources into rust/research/dns2.md before porting what uses it

**D59** (dependency esbuild): Which crate replaces esbuild (used by 1 unit)?

> Research it against primary sources into rust/research/esbuild.md before porting what uses it

**D60** (dependency express-basic-auth): Which crate replaces express-basic-auth (used by 1 unit)?

> Research it against primary sources into rust/research/express-basic-auth.md before porting what uses it

**D61** (dependency express-static-gzip): Which crate replaces express-static-gzip (used by 1 unit)?

> Research it against primary sources into rust/research/express-static-gzip.md before porting what uses it

**D62** (dependency feed): Which crate replaces feed (used by 1 unit)?

> Research it against primary sources into rust/research/feed.md before porting what uses it

**D63** (dependency form-data): Which crate replaces form-data (used by 1 unit)?

> Research it against primary sources into rust/research/form-data.md before porting what uses it

**D64** (dependency globalping): Which crate replaces globalping (used by 1 unit)?

> Research it against primary sources into rust/research/globalping.md before porting what uses it

**D65** (dependency html-escaper): Which crate replaces html-escaper (used by 1 unit)?

> Research it against primary sources into rust/research/html-escaper.md before porting what uses it

**D66** (dependency http-cache-semantics): Which crate replaces http-cache-semantics (used by 1 unit)?

> Research it against primary sources into rust/research/http-cache-semantics.md before porting what uses it

**D67** (dependency http-graceful-shutdown): Which crate replaces http-graceful-shutdown (used by 1 unit)?

> Research it against primary sources into rust/research/http-graceful-shutdown.md before porting what uses it

**D68** (dependency iconv-lite): Which crate replaces iconv-lite (used by 1 unit)?

> Research it against primary sources into rust/research/iconv-lite.md before porting what uses it

**D69** (dependency is-url): Which crate replaces is-url (used by 1 unit)?

> Research it against primary sources into rust/research/is-url.md before porting what uses it

**D70** (dependency isomorphic-ws): Which crate replaces isomorphic-ws (used by 1 unit)?

> Research it against primary sources into rust/research/isomorphic-ws.md before porting what uses it

**D71** (dependency js-md4): Which crate replaces js-md4 (used by 1 unit)?

> Research it against primary sources into rust/research/js-md4.md before porting what uses it

**D72** (dependency kafkajs): Which crate replaces kafkajs (used by 1 unit)?

> Research it against primary sources into rust/research/kafkajs.md before porting what uses it

**D73** (dependency limiter): Which crate replaces limiter (used by 1 unit)?

> Research it against primary sources into rust/research/limiter.md before porting what uses it

**D74** (dependency liquidjs): Which crate replaces liquidjs (used by 1 unit)?

> Research it against primary sources into rust/research/liquidjs.md before porting what uses it

**D75** (dependency mitt): Which crate replaces mitt (used by 1 unit)?

> Research it against primary sources into rust/research/mitt.md before porting what uses it

**D76** (dependency mongodb): Which crate replaces mongodb (used by 1 unit)?

> Research it against primary sources into rust/research/mongodb.md before porting what uses it

**D77** (dependency monocart-coverage-reports): Which crate replaces monocart-coverage-reports (used by 1 unit)?

> Research it against primary sources into rust/research/monocart-coverage-reports.md before porting what uses it

**D78** (dependency mqtt): Which crate replaces mqtt (used by 1 unit)?

> Research it against primary sources into rust/research/mqtt.md before porting what uses it

**D79** (dependency ms): Which crate replaces ms (used by 1 unit)?

> Research it against primary sources into rust/research/ms.md before porting what uses it

**D80** (dependency mssql): Which crate replaces mssql (used by 1 unit)?

> Research it against primary sources into rust/research/mssql.md before porting what uses it

**D81** (dependency net-snmp): Which crate replaces net-snmp (used by 1 unit)?

> Research it against primary sources into rust/research/net-snmp.md before porting what uses it

**D82** (dependency node-cloudflared-tunnel): Which crate replaces node-cloudflared-tunnel (used by 1 unit)?

> Research it against primary sources into rust/research/node-cloudflared-tunnel.md before porting what uses it

**D83** (dependency node-radius-utils): Which crate replaces node-radius-utils (used by 1 unit)?

> Research it against primary sources into rust/research/node-radius-utils.md before porting what uses it

**D84** (dependency node-ssh): Which crate replaces node-ssh (used by 1 unit)?

> Research it against primary sources into rust/research/node-ssh.md before porting what uses it

**D85** (dependency nostr-tools): Which crate replaces nostr-tools (used by 1 unit)?

> Research it against primary sources into rust/research/nostr-tools.md before porting what uses it

**D86** (dependency openid-client): Which crate replaces openid-client (used by 1 unit)?

> Research it against primary sources into rust/research/openid-client.md before porting what uses it

**D87** (dependency oracledb): Which crate replaces oracledb (used by 1 unit)?

> Research it against primary sources into rust/research/oracledb.md before porting what uses it

**D88** (dependency password-hash): Which crate replaces password-hash (used by 1 unit)?

> Research it against primary sources into rust/research/password-hash.md before porting what uses it

**D89** (dependency pg-connection-string): Which crate replaces pg-connection-string (used by 1 unit)?

> Research it against primary sources into rust/research/pg-connection-string.md before porting what uses it

**D90** (dependency prismjs): Which crate replaces prismjs (used by 1 unit)?

> Research it against primary sources into rust/research/prismjs.md before porting what uses it

**D91** (dependency protobufjs): Which crate replaces protobufjs (used by 1 unit)?

> Research it against primary sources into rust/research/protobufjs.md before porting what uses it

**D92** (dependency radius): Which crate replaces radius (used by 1 unit)?

> Research it against primary sources into rust/research/radius.md before porting what uses it

**D93** (dependency sqlstring): Which crate replaces sqlstring (used by 1 unit)?

> Research it against primary sources into rust/research/sqlstring.md before porting what uses it

**D94** (dependency ssh2-sftp-client): Which crate replaces ssh2-sftp-client (used by 1 unit)?

> Research it against primary sources into rust/research/ssh2-sftp-client.md before porting what uses it

**D95** (dependency tcp-ping): Which crate replaces tcp-ping (used by 1 unit)?

> Research it against primary sources into rust/research/tcp-ping.md before porting what uses it

**D96** (dependency unlimited-timeout): Which crate replaces unlimited-timeout (used by 1 unit)?

> Research it against primary sources into rust/research/unlimited-timeout.md before porting what uses it

**D97** (dependency v-pagination-3): Which crate replaces v-pagination-3 (used by 1 unit)?

> Research it against primary sources into rust/research/v-pagination-3.md before porting what uses it

**D98** (dependency validator): Which crate replaces validator (used by 1 unit)?

> Research it against primary sources into rust/research/validator.md before porting what uses it

**D99** (dependency vue-chartjs): Which crate replaces vue-chartjs (used by 1 unit)?

> Research it against primary sources into rust/research/vue-chartjs.md before porting what uses it

**D100** (dependency vue-contenteditable): Which crate replaces vue-contenteditable (used by 1 unit)?

> Research it against primary sources into rust/research/vue-contenteditable.md before porting what uses it

**D101** (dependency vue-i18n): Which crate replaces vue-i18n (used by 1 unit)?

> Research it against primary sources into rust/research/vue-i18n.md before porting what uses it

**D102** (dependency vue-image-crop-upload): Which crate replaces vue-image-crop-upload (used by 1 unit)?

> Research it against primary sources into rust/research/vue-image-crop-upload.md before porting what uses it

**D103** (dependency vue-prism-editor): Which crate replaces vue-prism-editor (used by 1 unit)?

> Research it against primary sources into rust/research/vue-prism-editor.md before porting what uses it

**D104** (dependency vue-qrcode): Which crate replaces vue-qrcode (used by 1 unit)?

> Research it against primary sources into rust/research/vue-qrcode.md before porting what uses it

**D105** (dependency vuedraggable): Which crate replaces vuedraggable (used by 1 unit)?

> Research it against primary sources into rust/research/vuedraggable.md before porting what uses it

**D106** (dependency whatwg-url): Which crate replaces whatwg-url (used by 1 unit)?

> Research it against primary sources into rust/research/whatwg-url.md before porting what uses it

**D107** (dependency zod-openapi): Which crate replaces zod-openapi (used by 1 unit)?

> Research it against primary sources into rust/research/zod-openapi.md before porting what uses it

**D108** (dependency jsonata): Which crate replaces jsonata (declared, no unit imports it)?

> Research it against primary sources into rust/research/jsonata.md before porting what uses it

**D109** (dependency dayjs): dayjs maps to jiff only in part (used by 14 units; Format tokens, lenient non-ISO parsing, locales and (moment, dayjs) mutability differ from jiff: port the calls you use and test them). Use it?

> Use jiff, and record cases for the behavior it does not cover

**D110** (dependency express): express maps to axum only in part (used by 3 units; Middleware ports by hand). Use it?

> Use axum, and record cases for the behavior it does not cover

**D111** (dependency marked): marked maps to pulldown-cmark, comrak only in part (used by 3 units; The HTML differs by flavour and plugins: compare on your own documents). Use it?

> Use pulldown-cmark, comrak, and record cases for the behavior it does not cover

**D112** (dependency socket.io): socket.io maps to socketioxide only in part (used by 3 units). Use it?

> Use socketioxide, and record cases for the behavior it does not cover

**D113** (dependency knex): knex maps to sqlx, diesel, sea-orm only in part (used by 2 units; an ORM's dynamic queries need redesign). Use it?

> Use sqlx, diesel, sea-orm, and record cases for the behavior it does not cover

**D114** (dependency mysql2): mysql2 maps to mysql_async, sqlx only in part (used by 2 units). Use it?

> Use mysql_async, sqlx, and record cases for the behavior it does not cover

**D115** (dependency zod): zod maps to serde, garde only in part (used by 2 units; Schemas become types plus validation; error messages will differ). Use it?

> Use serde, garde, and record cases for the behavior it does not cover

**D116** (dependency cheerio): cheerio maps to scraper only in part (used by 1 unit). Use it?

> Use scraper, and record cases for the behavior it does not cover

**D117** (dependency playwright-core): playwright-core maps to chromiumoxide only in part (used by 1 unit; drives Chrome over CDP; the page API differs). Use it?

> Use chromiumoxide, and record cases for the behavior it does not cover

**D118** (tangled units): server/modules/ping/lib/, server/modules/ping/lib/parser/ import each other (510 lines). Port them as one piece?

> Yes: one piece in wave 1, no glue between its parts

**D119** (tangled units): server/, server/jobs/, server/model/, server/monitor-types/, server/notification-providers/, server/routers/, server/socket-handlers/, server/utils/ import each other (21052 lines). Port them as one piece?

> Yes: one piece in wave 3, no glue between its parts

