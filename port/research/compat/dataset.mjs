// The objects both servers get, created in this order so ids match (1..6).
export const USER = { username: "admin", password: "Compat-Replay-Pass-2026!x" };
export const TOKENS = {
    up: "compatUpToken000000000000000001",
    down: "compatDownToken00000000000000001",
    maint: "compatMaintToken0000000000000001",
    hidden: "compatHiddenToken000000000000001",
    paused: "compatPausedToken000000000000001",
};
// Push monitors use a long interval so no "no heartbeat" beat lands during a replay.
export const MONITORS = [
    { name: "Push Up", type: "push", token: TOKENS.up, interval: 3600, tag: "prod" },
    { name: "Push Down", type: "push", token: TOKENS.down, interval: 3600 },
    { name: "Example HTTPS", type: "http", url: "https://example.com/", interval: 300, tag: "edge" },
    { name: "Push Maint", type: "push", token: TOKENS.maint, interval: 3600 },
    { name: "Hidden Push", type: "push", token: TOKENS.hidden, interval: 3600 },
    { name: "Paused Push", type: "push", token: TOKENS.paused, interval: 3600, active: false },
];
export const TAG = { name: "env", color: "#059669" };
export const PAGE = {
    slug: "compat",
    title: "Compat Page",
    description: "Compat description",
    footerText: "Compat footer",
    rssTitle: "Compat RSS",
    analyticsType: "google",
    analyticsId: "G-COMPAT123",
    domain: "status.compat.test",
    groups: [
        { name: "Services", monitors: [1, 3] },
        { name: "Other", monitors: [2, 4] },
    ],
};
export const INCIDENT = { title: "Compat incident", content: "Something **is** off", style: "warning" };
export const MAINT = { title: "Compat maintenance", description: "Manual window", monitors: [4] };
