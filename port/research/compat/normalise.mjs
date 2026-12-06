// Normalises a response so that values which must differ (timestamps, measured pings, asset hashes,
// versions, documented shape differences) do not count as differences. Returns {status, headers, body}.
const ISO = /\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:?\d{2})?/g;
const RFC822 = /\w{3}, \d{2} \w{3} \d{4} \d{2}:\d{2}:\d{2} (GMT|[+-]\d{4})/g;

function json(v) {
    if (Array.isArray(v)) {
        return v.map(json);
    }
    if (v && typeof v === "object") {
        return Object.fromEntries(
            Object.keys(v)
                .sort()
                .map((k) => [k, k === "ping" && typeof v[k] === "number" ? "<num>" : json(v[k])])
        );
    }
    return typeof v === "string" ? v.replace(ISO, "<time>") : v;
}

const camel = (k) => k.replace(/_([a-z])/g, (_, c) => c.toUpperCase());
const CONFIG_KEYS = [
    "slug", "title", "description", "icon", "theme", "published", "showTags", "footerText", "customCss",
    "showPoweredBy", "rssTitle", "showOnlyLastHeartbeat", "showCertificateExpiry", "analyticsId",
    "analyticsScriptUrl", "analyticsType", "autoRefreshInterval",
];

// ADR/contract: ruptime's PublicStatusPage is {config{..., groups}, incidents, maintenance} in snake_case;
// upstream is {config, incidents, publicGroupList, maintenanceList} in camelCase. Compare the meaning.
function statusPage(b, side) {
    const c = Object.fromEntries(Object.entries(b.config).map(([k, v]) => [camel(k).replace("customCSS", "customCss"), v]));
    const groups = side === "upstream" ? b.publicGroupList : b.config.groups;
    return {
        config: Object.fromEntries(CONFIG_KEYS.map((k) => [k, c[k] ?? null])),
        groups: groups.map((g) => ({
            name: g.name,
            weight: g.weight,
            monitors: (g.monitorList ?? g.monitors).map((m) => ({
                id: m.id ?? m.monitor_id,
                name: m.name,
                type: m.type,
                sendUrl: Boolean(m.sendUrl ?? m.send_url),
                validCert: m.validCert ?? m.cert_valid,
                certDays: (m.certExpiryDaysRemaining ?? m.cert_expiry_days) === "" ? null : (m.certExpiryDaysRemaining ?? m.cert_expiry_days),
                tags: m.tags.map((t) => [t.name, t.value, t.color]),
            })),
        })),
        incidents: b.incidents.map((i) => ({
            id: i.id,
            title: i.title,
            content: i.content,
            style: i.style,
            pin: Boolean(i.pin),
            created: (i.createdDate ?? i.created_date) ? "<time>" : null,
            updated: i.lastUpdatedDate ?? i.last_updated_date ?? null,
        })),
        maintenance: (b.maintenanceList ?? b.maintenance).map((m) => ({
            id: m.id,
            title: m.title,
            description: m.description,
            strategy: m.strategy,
            status: m.status,
            active: m.active,
        })),
    };
}

// Contract: ruptime beats use the Heartbeat shape (extra zeroed fields); compare upstream's toPublicJSON fields.
function heartbeats(b) {
    const list = Object.fromEntries(
        Object.entries(b.heartbeatList).map(([id, beats]) => [
            id,
            beats.map((x) => ({ status: x.status, msg: x.msg, ping: typeof x.ping === "number" ? "<num>" : x.ping, time: "<time>" })),
        ])
    );
    return { heartbeatList: list, uptimeList: b.uptimeList };
}

function headBits(html) {
    const head = (html.match(/<head>([\s\S]*?)<\/head>/i) ?? [, ""])[1];
    // Bundler script/style/preload tags differ by design; keep page-specific meta/link/title and analytics scripts.
    const tags = head.match(/<(title|meta|link)\b[^>]*>(?:[^<]*<\/title>)?|<script\b(?![^>]*type="module")(?![^>]*preload-data)[^>]*>[\s\S]*?<\/script>/gi) ?? [];
    return tags
        // charset/viewport/theme-color come from each app's own index.html shell, not from the status page.
        .filter((t) => !/rel="(modulepreload|preload|stylesheet)"|data-trunk|integrity=|<meta charset|name="viewport"|name="theme-color"/i.test(t))
        .map((t) =>
            t
                .replace(/\s+/g, " ")
                .replace(/ id="ruptime-analytics"/, "")
                .replace(/ async=""/, " async")
                .replace(/\s*\/>$/, ">")
                .trim()
        )
        .sort();
}

function metrics(text) {
    return text
        .split("\n")
        .filter((l) => /^(# (HELP|TYPE) )?monitor_/.test(l))
        .map((l) => l.replace(/ -?[\d.e+-]+$|NaN$/, " <v>"))
        .sort();
}

export function normalise(name, res, side) {
    const ct = res.headers["content-type"] ?? "";
    let body = res.body;
    if (/json/.test(ct)) {
        try {
            body = JSON.parse(body);
            if (name.startsWith("status page json") && res.status === 200) {
                body = statusPage(body, side);
            } else if (name === "status page heartbeat" && res.status === 200) {
                body = heartbeats(body);
            }
            body = json(body);
        } catch {
            /* keep text */
        }
    } else if (/html/.test(ct)) {
        body = headBits(body);
    } else if (/rss|xml/.test(ct) && !/svg/.test(ct)) {
        body = body
            .replace(RFC822, "<date>")
            .replace(ISO, "<time>")
            .replace(/localhost:1300[12]/g, "<host>");
    } else if (name.startsWith("metrics") && res.status === 200) {
        body = metrics(body);
    } else if (/svg/.test(ct) && /ping|response|avg-response|cert-exp https/.test(name)) {
        // measured latency / days left vary between servers: compare the layout with digits masked
        body = body.replace(/\d+(\.\d+)?/g, "9");
    }
    const headers = { ...res.headers };
    if (headers["content-type"]) {
        // JSON is UTF-8 by definition (RFC 8259): express's "; charset=utf-8" on JSON is not a difference.
        headers["content-type"] = headers["content-type"]
            .toLowerCase()
            .replace(/\s/g, "")
            .replace(/^application\/json;charset=utf-8$/, "application/json");
    }
    return { status: res.status, headers, body };
}
