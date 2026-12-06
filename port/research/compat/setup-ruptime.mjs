// Creates the dataset on a fresh ruptime through its REST API (port/API.md).
// Usage: node setup-ruptime.mjs http://localhost:13002
import { USER, MONITORS, TAG, PAGE, INCIDENT, MAINT } from "./dataset.mjs";

const base = process.argv[2] ?? "http://localhost:13002";
let cookie = "";
async function api(method, path, body) {
    const r = await fetch(base + path, {
        method,
        headers: { "content-type": "application/json", cookie, origin: base },
        body: body === undefined ? undefined : JSON.stringify(body),
    });
    const set = r.headers.getSetCookie();
    if (set.length) {
        cookie = set.map((c) => c.split(";")[0]).join("; ");
    }
    const text = await r.text();
    if (!r.ok) {
        throw new Error(`${method} ${path}: ${r.status} ${text}`);
    }
    return text ? JSON.parse(text) : null;
}

await api("GET", "/api/auth/status");
await api("POST", "/api/auth/setup", USER);
const tag = await api("POST", "/api/tags", TAG);
for (const m of MONITORS) {
    const r = await api("POST", "/api/monitors", {
        name: m.name,
        type: m.type,
        url: m.url ?? null,
        interval: m.interval,
        push_token: m.token ?? null,
        active: m.active ?? true,
        config: m.type === "http" ? { method: "GET", maxredirects: 10 } : {},
        tags: m.tag ? [{ tag_id: tag.id, value: m.tag }] : [],
    });
    console.log("monitor", r.id, m.name);
}
await api("POST", "/api/status-pages", { slug: PAGE.slug, title: PAGE.title });
const page = await api("GET", "/api/status-pages/" + PAGE.slug);
await api("PUT", "/api/status-pages/" + PAGE.slug, {
    ...page,
    description: PAGE.description,
    icon: "/icon.svg",
    footer_text: PAGE.footerText,
    custom_css: "body {\n  \n}\n",
    rss_title: PAGE.rssTitle,
    analytics_type: PAGE.analyticsType,
    analytics_id: PAGE.analyticsId,
    domain_names: [PAGE.domain],
    show_tags: true,
    show_powered_by: true,
    show_certificate_expiry: true,
    auto_refresh_interval: 300,
    published: true,
    groups: PAGE.groups.map((g, i) => ({
        name: g.name,
        weight: i + 1,
        monitors: g.monitors.map((id) => ({ monitor_id: id })),
    })),
});
await api("POST", `/api/status-pages/${PAGE.slug}/incidents`, { ...INCIDENT, pin: true });
await api("POST", "/api/maintenance", {
    title: MAINT.title,
    description: MAINT.description,
    strategy: "manual",
    active: true,
    monitor_ids: MAINT.monitors,
    status_page_ids: [page.id],
});
await api("PUT", "/api/settings", { settings: { prometheusApiEnabled: true } });
console.log("ruptime ready");
