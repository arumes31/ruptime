// Replays the upstream-compatible public routes against upstream and ruptime and diffs them.
// Usage: node replay.mjs <upstream base> <ruptime base> <out dir>
// Writes <out>/results.json (raw + normalised per case) and prints one line per case.
import { writeFileSync, mkdirSync } from "node:fs";
import http from "node:http";
import { TOKENS, USER, PAGE } from "./dataset.mjs";
import { normalise } from "./normalise.mjs";

const [U, R, OUT = "out"] = process.argv.slice(2);
mkdirSync(OUT, { recursive: true });
const HEADERS = [
    "content-type",
    "cache-control",
    "access-control-allow-origin",
    "location",
    "www-authenticate",
    "x-frame-options",
    "content-disposition",
];
const basic = (u, p) => "Basic " + Buffer.from(u + ":" + p).toString("base64");

// [name, method, path, headers] -- order matters (pushes first, then reads; upstream caches GETs 1-5 min).
const push = [
    ["push up default", "GET", `/api/push/${TOKENS.up}`],
    ["push up same window", "GET", `/api/push/${TOKENS.up}?status=up&msg=again&ping=5`],
    ["push down explicit", "GET", `/api/push/${TOKENS.down}?status=down&msg=boom&ping=12.5`],
    ["push POST repeated msg", "POST", `/api/push/${TOKENS.down}?status=up&msg=FIRST&msg=SECOND`],
    ["push status=bogus (non-up)", "GET", `/api/push/${TOKENS.down}?status=bogus&msg=weird`],
    ["push ping=0", "GET", `/api/push/${TOKENS.hidden}?ping=0`],
    ["push maintenance monitor", "GET", `/api/push/${TOKENS.maint}?msg=m`],
    ["push paused monitor", "GET", `/api/push/${TOKENS.paused}`],
    ["push unknown token", "GET", "/api/push/unknown-token"],
    ["push ping=-1", "GET", `/api/push/${TOKENS.up}?ping=-1`],
    ["push ping too big", "GET", `/api/push/${TOKENS.up}?ping=100000000001`],
    ["push ping=abc", "GET", `/api/push/${TOKENS.up}?ping=abc&status=down&msg=nan`],
    ["push PUT method", "PUT", `/api/push/${TOKENS.up}?status=up&msg=put`],
    ["push DELETE method, empty status", "DELETE", `/api/push/${TOKENS.up}?status=`],
    ["push empty token", "GET", "/api/push/"],
    ["push GET trailing slash (unknown token)", "GET", "/api/push/unknown-token/"],
    ["push POST trailing slash (unknown token)", "POST", "/api/push/unknown-token/"],
];

const badgeParams =
    "label=L&upLabel=UP!&downLabel=DN&pendingLabel=PD&maintenanceLabel=MT&upColor=%23123456&downColor=red&pendingColor=abc&maintenanceColor=rgb(1,2,3)";
const uptimeParams = "labelPrefix=pre&label=Up&labelSuffix=hrs&prefix=%3E&suffix=pct&color=purple&labelColor=%23333";
const reads = [
    // status badges
    ["badge status up", "GET", "/api/badge/1/status"],
    ["badge status down", "GET", "/api/badge/2/status"],
    ["badge status http", "GET", "/api/badge/3/status"],
    ["badge status maintenance", "GET", "/api/badge/4/status"],
    ["badge status not public", "GET", "/api/badge/5/status"],
    ["badge status paused, not public", "GET", "/api/badge/6/status"],
    ["badge status unknown id", "GET", "/api/badge/999/status"],
    ["badge status id abc", "GET", "/api/badge/abc/status"],
    ["badge status all params", "GET", `/api/badge/1/status?${badgeParams}`],
    ["badge status down all params", "GET", `/api/badge/2/status?${badgeParams}`],
    ["badge status maint all params", "GET", `/api/badge/4/status?${badgeParams}`],
    ["badge status value override", "GET", "/api/badge/1/status?value=Custom"],
    ["badge status style flat-square", "GET", "/api/badge/1/status?style=flat-square"],
    ["badge status style plastic", "GET", "/api/badge/1/status?style=plastic"],
    ["badge status style for-the-badge", "GET", "/api/badge/1/status?style=for-the-badge"],
    ["badge status style social", "GET", "/api/badge/1/status?style=social"],
    ["badge status style bogus", "GET", "/api/badge/1/status?style=bogus"],
    ["badge status trailing slash", "GET", "/api/badge/2/status/"],
    // uptime
    ["badge uptime", "GET", "/api/badge/1/uptime"],
    ["badge uptime 24", "GET", "/api/badge/1/uptime/24"],
    ["badge uptime 30d", "GET", "/api/badge/1/uptime/30d"],
    ["badge uptime 1w", "GET", "/api/badge/2/uptime/1w"],
    ["badge uptime 1M", "GET", "/api/badge/2/uptime/1M"],
    ["badge uptime 1y", "GET", "/api/badge/2/uptime/1y"],
    ["badge uptime 90m", "GET", "/api/badge/2/uptime/90m"],
    ["badge uptime 720h", "GET", "/api/badge/2/uptime/720h"],
    ["badge uptime 721h", "GET", "/api/badge/2/uptime/721h"],
    ["badge uptime 1441m", "GET", "/api/badge/2/uptime/1441m"],
    ["badge uptime 366d", "GET", "/api/badge/2/uptime/366d"],
    ["badge uptime 2y", "GET", "/api/badge/2/uptime/2y"],
    ["badge uptime 5x", "GET", "/api/badge/2/uptime/5x"],
    ["badge uptime abc", "GET", "/api/badge/2/uptime/abc"],
    ["badge uptime 0", "GET", "/api/badge/2/uptime/0"],
    ["badge uptime params", "GET", `/api/badge/2/uptime/24?${uptimeParams}`],
    ["badge uptime down monitor", "GET", "/api/badge/2/uptime"],
    ["badge uptime maint monitor", "GET", "/api/badge/4/uptime"],
    ["badge uptime not public", "GET", "/api/badge/5/uptime"],
    ["badge uptime value", "GET", "/api/badge/1/uptime?value=99"],
    // ping
    ["badge ping", "GET", "/api/badge/1/ping"],
    ["badge ping 720", "GET", "/api/badge/1/ping/720"],
    ["badge ping down monitor", "GET", "/api/badge/2/ping"],
    ["badge ping params", "GET", `/api/badge/2/ping/48?${uptimeParams}`],
    ["badge ping 721", "GET", "/api/badge/2/ping/721"],
    ["badge ping not public", "GET", "/api/badge/5/ping"],
    // avg-response
    ["badge avg-response", "GET", "/api/badge/2/avg-response"],
    ["badge avg-response 48", "GET", "/api/badge/2/avg-response/48"],
    ["badge avg-response 1000 (capped)", "GET", "/api/badge/2/avg-response/1000"],
    ["badge avg-response abc", "GET", "/api/badge/2/avg-response/abc"],
    ["badge avg-response no ping", "GET", "/api/badge/4/avg-response"],
    ["badge avg-response params", "GET", `/api/badge/2/avg-response/24?${uptimeParams}`],
    // cert-exp
    ["badge cert-exp no cert", "GET", "/api/badge/1/cert-exp"],
    ["badge cert-exp no cert date", "GET", "/api/badge/1/cert-exp?date=1"],
    ["badge cert-exp https", "GET", "/api/badge/3/cert-exp"],
    ["badge cert-exp https date", "GET", "/api/badge/3/cert-exp?date=1"],
    ["badge cert-exp https warnDays", "GET", "/api/badge/3/cert-exp?warnDays=9999&downDays=2&warnColor=orange"],
    ["badge cert-exp https downDays", "GET", "/api/badge/3/cert-exp?downDays=9999&downColor=black&upLabel=x"],
    ["badge cert-exp not public", "GET", "/api/badge/5/cert-exp"],
    // response
    ["badge response push", "GET", "/api/badge/2/response"],
    ["badge response no ping", "GET", "/api/badge/4/response"],
    ["badge response params", "GET", `/api/badge/2/response?${uptimeParams}`],
    ["badge response http", "GET", "/api/badge/3/response"],
    ["badge response not public", "GET", "/api/badge/5/response"],
    // status pages
    ["status page json", "GET", `/api/status-page/${PAGE.slug}`],
    ["status page json missing", "GET", "/api/status-page/missing"],
    ["status page json uppercase slug", "GET", "/api/status-page/COMPAT"],
    ["status page html uppercase slug", "GET", "/status/Compat"],
    ["status page rss uppercase slug", "GET", "/status/COMPAT/rss"],
    ["status page heartbeat", "GET", `/api/status-page/heartbeat/${PAGE.slug}`],
    ["status page heartbeat missing", "GET", "/api/status-page/heartbeat/missing"],
    ["status page badge", "GET", `/api/status-page/${PAGE.slug}/badge`],
    [
        "status page badge params",
        "GET",
        `/api/status-page/${PAGE.slug}/badge?label=Site&upColor=green&downColor=red&partialColor=yellow&maintenanceColor=blue&style=flat-square&upLabel=Fine&downLabel=Bad&partialLabel=Meh&maintenanceLabel=Work`,
    ],
    ["status page badge missing", "GET", "/api/status-page/missing/badge"],
    ["status page manifest", "GET", `/api/status-page/${PAGE.slug}/manifest.json`],
    ["status page manifest missing", "GET", "/api/status-page/missing/manifest.json"],
    ["status page rss", "GET", `/status/${PAGE.slug}/rss`],
    ["status page rss missing", "GET", "/status/missing/rss"],
    ["status page html", "GET", `/status/${PAGE.slug}`],
    ["status page html missing", "GET", "/status/missing"],
    ["status html /status (default)", "GET", "/status"],
    ["status html /status-page (default)", "GET", "/status-page"],
    ["incident-history (not ported)", "GET", `/api/status-page/${PAGE.slug}/incident-history`],
    // entry
    ["entry page", "GET", "/api/entry-page"],
    ["entry page mapped host", "GET", "/api/entry-page", { host: PAGE.domain }],
    ["root", "GET", "/"],
    ["root mapped host", "GET", "/", { host: PAGE.domain }],
    ["change-password", "GET", "/.well-known/change-password"],
    ["robots.txt", "GET", "/robots.txt"],
    ["dashboard SPA path", "GET", "/dashboard"],
    ["unknown upload", "GET", "/upload/nothing.png"],
    // metrics
    ["metrics no auth", "GET", "/metrics"],
    ["metrics wrong password", "GET", "/metrics", { authorization: basic(USER.username, "wrong") }],
    ["metrics basic auth", "GET", "/metrics", { authorization: basic(USER.username, USER.password) }],
];

// node:http instead of fetch: fetch drops a custom Host header (needed for the domain mapping cases).
function hit(base, [, method, path, headers = {}]) {
    return new Promise((resolve, reject) => {
        const req = http.request(base + path, { method, headers }, (res) => {
            const chunks = [];
            res.on("data", (c) => chunks.push(c));
            res.on("end", () => {
                const h = {};
                for (const k of HEADERS) {
                    if (res.headers[k] !== undefined) {
                        h[k] = String(res.headers[k]);
                    }
                }
                resolve({ status: res.statusCode, headers: h, body: Buffer.concat(chunks).toString("utf8") });
            });
        });
        req.on("error", reject);
        req.end();
    });
}

const results = [];
async function run(cases) {
    for (const c of cases) {
        const [u, r] = [await hit(U, c), await hit(R, c)];
        const nu = normalise(c[0], u, "upstream");
        const nr = normalise(c[0], r, "ruptime");
        const same = JSON.stringify(nu) === JSON.stringify(nr);
        results.push({ name: c[0], method: c[1], path: c[2], reqHeaders: c[3] ?? {}, same, upstream: u, ruptime: r, nu, nr });
        console.log(`${same ? "SAME" : "DIFF"}  ${c[1]} ${c[2]}  -- ${c[0]}`);
    }
}

await run(push);
// let the HTTP monitor beat and maintenance state settle on both
await new Promise((res) => setTimeout(res, Number(process.env.SETTLE_MS ?? 3000)));
await run(reads);
writeFileSync(OUT + "/results.json", JSON.stringify(results, null, 1));
console.log(`${results.filter((x) => x.same).length}/${results.length} identical after normalisation`);
