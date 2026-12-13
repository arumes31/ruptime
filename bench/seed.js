// node seed.js <kuma|ruptime> <total>  -> tops the app up to <total> HTTP monitors (60 s interval, nginx target)
const [app, totalArg] = process.argv.slice(2);
const total = +totalArg;
const U = "admin", P = "benchpass123!";

async function pool(n, conc, fn) {
  let i = 0;
  await Promise.all(Array.from({ length: conc }, async () => { while (i < n) await fn(i++); }));
}

async function kuma() {
  const { io } = require("socket.io-client");
  const s = io("http://127.0.0.1:3101", { transports: ["websocket"] });
  const emit = (ev, ...a) => new Promise((r) => s.emit(ev, ...a, r));
  await new Promise((r) => s.once("info", r)); // Kuma registers its handlers before it sends "info"
  const list = new Promise((r) => s.once("monitorList", r));
  await emit("setup", U, P); // fails harmlessly once set up
  const l = await emit("login", { username: U, password: P, token: "" });
  if (!l.ok) throw new Error("login: " + l.msg);
  const have = Object.keys(await list).length;
  let fail = 0;
  await pool(total - have, 8, async (i) => {
    const r = await emit("add", {
      type: "http", name: `m${have + i}`, url: "http://target/", method: "GET", interval: 60, retryInterval: 60,
      resendInterval: 0, maxretries: 0, timeout: 48, maxredirects: 10, accepted_statuscodes: ["200-299"],
      notificationIDList: {}, ignoreTls: false, upsideDown: false, expiryNotification: false, packetSize: 56,
      dns_resolve_type: "A", dns_resolve_server: "1.1.1.1", docker_container: "", docker_host: null, proxyId: null,
      mqttUsername: "", mqttPassword: "", mqttTopic: "", mqttSuccessMessage: "", authMethod: null,
      httpBodyEncoding: "json", kafkaProducerBrokers: [], kafkaProducerSaslOptions: { mechanism: "None" },
      kafkaProducerSsl: false, kafkaProducerAllowAutoTopicCreation: false, gamedigGivenPortOnly: true,
      rabbitmqNodes: [], conditions: [], accepted_statuscodes_json: undefined,
    });
    if (!r.ok && fail++ < 3) console.error("add:", r.msg);
  });
  console.log(`kuma: had ${have}, now ${total}, failures ${fail}`);
  if (fail) process.exit(1); // an incomplete seed would skew every number after it
  s.close();
}

async function ruptime() {
  const B = "http://127.0.0.1:3102";
  const lr = await fetch(B + "/api/auth/login", { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ username: U, password: P }) });
  if (!lr.ok) throw new Error("login " + lr.status + " " + (await lr.text()));
  const cookie = lr.headers.getSetCookie().map((c) => c.split(";")[0]).join("; ");
  const h = { "content-type": "application/json", cookie };
  const have = (await (await fetch(B + "/api/monitors", { headers: h })).json()).length;
  let fail = 0;
  await pool(total - have, 16, async (i) => {
    const r = await fetch(B + "/api/monitors", { method: "POST", headers: h, body: JSON.stringify({ name: `m${have + i}`, type: "http", url: "http://target/", interval: 60, active: true }) });
    if (!r.ok && fail++ < 3) console.error("add:", r.status, await r.text());
  });
  console.log(`ruptime: had ${have}, now ${total}, failures ${fail}`);
  if (fail) process.exit(1); // an incomplete seed would skew every number after it
}

(app === "kuma" ? kuma() : ruptime()).catch((e) => { console.error(e); process.exit(1); });
