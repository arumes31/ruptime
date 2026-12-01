// Service worker for Web Push notifications (provider "Webpush"). Payload: {"title", "body"}. OWNER: web-admin agent.
self.addEventListener("push", (event) => {
    let data = {};
    try {
        data = event.data ? event.data.json() : {};
    } catch (e) {
        data = { body: event.data ? event.data.text() : "" };
    }
    event.waitUntil(
        self.registration.showNotification(data.title || "Uptime Kuma", {
            body: data.body || "",
            icon: "/icon.svg",
        })
    );
});

self.addEventListener("notificationclick", (event) => {
    event.notification.close();
    event.waitUntil(self.clients.openWindow("/"));
});
