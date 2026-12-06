// Prints the per-route markdown table for compat-replay.md: node table.mjs <results.json>
// Verdicts for differing cases come from NOTES (keyed by case name); a DIFF without a note prints "UNREVIEWED".
import { readFileSync } from "node:fs";

const NOTES = {
    "push empty token": "BUG-5 (low): upstream answers the push JSON 404, ruptime the generic API 404",
    "push GET trailing slash (unknown token)": "expected: ruptime accepts a trailing slash, upstream does not (GET falls to its SPA, 200 HTML)",
    "push POST trailing slash (unknown token)": "expected: as above (upstream: express 404 HTML)",
    "badge status id abc": "BUG-2: same status/body, no `access-control-allow-origin: *` on the error",
    "badge status style bogus": "BUG-2",
    "badge status trailing slash": "expected: trailing slash accepted by ruptime (upstream: SPA HTML)",
    "badge uptime 721h": "BUG-2",
    "badge uptime 1441m": "BUG-2",
    "badge uptime 366d": "BUG-2",
    "badge uptime 2y": "BUG-2",
    "badge uptime 5x": "BUG-2",
    "badge uptime abc": "BUG-2",
    "badge ping 721": "BUG-2",
    "badge avg-response abc": "BUG-2",
    "badge uptime value": "BUG-1: colour for out-of-range values (`#c2290a` vs upstream `#0a0a0a`)",
    "status page heartbeat": "expected: timing only (upstream's HTTP monitor beat once more after the container restart); all push beats, statuses, pings and uptimes identical",
    "status page rss": "expected: down-item guid `2-<time>` vs upstream `undefined-<time>` (documented)",
    "status page rss uppercase slug": "expected: same guid difference",
    "status page rss missing": "BUG-4 (low): 404 both, upstream body is the SPA index.html, ruptime `text/plain` \"Not Found\"",
    "status page html missing": "expected: 404 both; app shell (index.html) differs by design",
    "status html /status (default)": "expected: 404 both (no `default` slug); app shell differs",
    "status html /status-page (default)": "expected: as above",
    "incident-history (not ported)": "expected: ported since df92259; same envelope, incidents in ruptime's `Incident` shape (snake_case, `resolved` instead of `active`), like the status page JSON",
    "entry page": "expected: upstream `entryPage` is null/absent until the setting is saved, ruptime fills the default `dashboard`",
    root: "trivial: same 302 Location; upstream adds a `text/plain` \"Found. Redirecting\" body",
    "root mapped host": "trivial: same status page HTML; ruptime adds `cache-control: no-store`",
    "change-password": "BUG-3 (decide): upstream 7ad2b5b redirects to the GitHub wiki reset page, ruptime to `/settings/security`",
    "robots.txt": "trivial: same body; `text/plain` without `; charset=utf-8`",
    "dashboard SPA path": "expected: app shell differs by design",
    "unknown upload": "expected (design): ruptime stores logos inline as data URLs and has no `/upload`; upstream 404 \"File not found.\", ruptime SPA 200",
    "metrics no auth": "trivial: 401 + `WWW-Authenticate: Basic` both; upstream body \"Unauthorized\" (text/html), ruptime empty",
    "metrics wrong password": "trivial: as above",
    "metrics basic auth": "expected: every series upstream has is identical in labels (incl. tag label `env`) and value except measured ping and the push monitors' `monitor_url` (setup artefact: upstream UI stores `https://`, ruptime null); ruptime also emits `monitor_uptime_ratio`/`monitor_response_time_seconds` for push monitors (upstream only for monitors with a stats cache entry)",
};

const rows = JSON.parse(readFileSync(process.argv[2], "utf8"));
console.log("| # | Request | Case | Status U / R | Result |");
console.log("|---|---|---|---|---|");
rows.forEach((r, i) => {
    const hdr = Object.entries(r.reqHeaders)
        .map(([k, v]) => ` (${k}: ${k === "authorization" ? "Basic …" : v})`)
        .join("");
    const verdict = r.same ? "identical" : NOTES[r.name] ?? "UNREVIEWED";
    console.log(`| ${i + 1} | \`${r.method} ${r.path.replace(/\|/g, "%7C")}\`${hdr} | ${r.name} | ${r.upstream.status} / ${r.ruptime.status} | ${verdict} |`);
});
