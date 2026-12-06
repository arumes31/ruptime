// Minimal socket.io v4 client over Node's built-in WebSocket (no deps): connect, emit with ack, wait for event.
export async function connect(base, cookie) {
    const url = base.replace(/^http/, "ws") + "/socket.io/?EIO=4&transport=websocket";
    const ws = new WebSocket(url, { headers: cookie ? { cookie } : {} });
    const acks = new Map();
    const listeners = [];
    let nextId = 1;
    await new Promise((resolve, reject) => {
        ws.onerror = (e) => reject(new Error("socket error " + (e.message ?? "")));
        ws.onmessage = (ev) => {
            const m = String(ev.data);
            if (m === "2") {
                ws.send("3");
            } else if (m.startsWith("0")) {
                ws.send("40");
            } else if (m.startsWith("40")) {
                resolve();
            } else if (m.startsWith("43")) {
                const [, id, rest] = m.match(/^43(\d+)(.*)$/s);
                acks.get(Number(id))?.(JSON.parse(rest)[0]);
                acks.delete(Number(id));
            } else if (m.startsWith("42")) {
                const [ev2, ...args] = JSON.parse(m.slice(2));
                for (const l of listeners) {
                    l(ev2, args);
                }
            }
        };
    });
    return {
        emit(event, ...args) {
            const id = nextId++;
            ws.send("42" + id + JSON.stringify([event, ...args]));
            return new Promise((resolve, reject) => {
                const t = setTimeout(() => reject(new Error("ack timeout " + event)), 30000);
                acks.set(id, (r) => {
                    clearTimeout(t);
                    resolve(r);
                });
            });
        },
        waitFor(event, timeout = 15000) {
            return new Promise((resolve, reject) => {
                const t = setTimeout(() => reject(new Error("timeout waiting " + event)), timeout);
                listeners.push((e, args) => {
                    if (e === event) {
                        clearTimeout(t);
                        resolve(args);
                    }
                });
            });
        },
        close: () => ws.close(),
    };
}
