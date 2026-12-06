// Creates the dataset on a fresh upstream (Uptime Kuma 3.0.0-beta.4) through better-auth + socket.io.
// Usage: node setup-upstream.mjs http://localhost:13001   (container started with UK_INITIAL_ADMIN_* = USER)
import { connect } from "./sio.mjs";
import { USER, MONITORS, TAG, PAGE, INCIDENT, MAINT } from "./dataset.mjs";

const base = process.argv[2] ?? "http://localhost:13001";
const ok = (r, what) => {
    if (!r?.ok) {
        throw new Error(what + ": " + JSON.stringify(r));
    }
    return r;
};

const login = await fetch(base + "/api/auth/sign-in/username", {
    method: "POST",
    headers: { "content-type": "application/json", origin: base },
    body: JSON.stringify(USER),
});
if (!login.ok) {
    throw new Error("login " + login.status + " " + (await login.text()));
}
const cookie = login.headers
    .getSetCookie()
    .map((c) => c.split(";")[0])
    .join("; ");
const s = await connect(base, cookie);

const defaults = {
    parent: null,
    method: "GET",
    retryInterval: 60,
    resendInterval: 0,
    maxretries: 0,
    notificationIDList: {},
    ignoreTls: false,
    upsideDown: false,
    expiryNotification: false,
    maxredirects: 10,
    accepted_statuscodes: ["200-299"],
    dns_resolve_type: "A",
    dns_resolve_server: "",
    proxyId: null,
    httpBodyEncoding: "json",
    kafkaProducerBrokers: [],
    kafkaProducerSaslOptions: { mechanism: "None" },
    rabbitmqNodes: [],
    conditions: [],
    config: {},
};
const tag = ok(await s.emit("addTag", TAG), "addTag").tag;
for (const m of MONITORS) {
    const r = ok(
        await s.emit("add", {
            ...defaults,
            name: m.name,
            type: m.type,
            url: m.url ?? "https://",
            interval: m.interval,
            pushToken: m.token ?? null,
            active: m.active ?? true,
        }),
        "add " + m.name
    );
    if (m.tag) {
        ok(await s.emit("addMonitorTag", tag.id, r.monitorID, m.tag), "addMonitorTag");
    }
    console.log("monitor", r.monitorID, m.name);
}

ok(await s.emit("addStatusPage", PAGE.title, PAGE.slug), "addStatusPage");
const config = {
    slug: PAGE.slug,
    title: PAGE.title,
    description: PAGE.description,
    autoRefreshInterval: 300,
    theme: "auto",
    showTags: true,
    footerText: PAGE.footerText,
    customCSS: "body {\n  \n}\n",
    showPoweredBy: true,
    rssTitle: PAGE.rssTitle,
    showOnlyLastHeartbeat: false,
    showCertificateExpiry: true,
    analyticsId: PAGE.analyticsId,
    analyticsScriptUrl: null,
    analyticsType: PAGE.analyticsType,
    domainNameList: [PAGE.domain],
};
const groups = PAGE.groups.map((g) => ({ name: g.name, monitorList: g.monitors.map((id) => ({ id })) }));
ok(await s.emit("saveStatusPage", PAGE.slug, config, "/icon.svg", groups), "saveStatusPage");
ok(await s.emit("postIncident", PAGE.slug, INCIDENT), "postIncident");

const mr = ok(
    await s.emit("addMaintenance", {
        title: MAINT.title,
        description: MAINT.description,
        strategy: "manual",
        active: true,
        intervalDay: 1,
        dateRange: [],
        timeRange: [
            { hours: 2, minutes: 0 },
            { hours: 3, minutes: 0 },
        ],
        weekdays: [],
        daysOfMonth: [],
        timezoneOption: null,
    }),
    "addMaintenance"
);
ok(await s.emit("addMonitorMaintenance", mr.maintenanceID, MAINT.monitors.map((id) => ({ id }))), "addMonitorMaintenance");
ok(await s.emit("addMaintenanceStatusPage", mr.maintenanceID, [{ id: 1 }]), "addMaintenanceStatusPage");

const settings = ok(await s.emit("getSettings"), "getSettings").data;
ok(await s.emit("setSettings", { ...settings, prometheusApiEnabled: true }, ""), "setSettings");
console.log("upstream ready");
s.close();
process.exit(0);
