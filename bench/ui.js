// node ui.js <kuma|ruptime>  -> median ms from navigation to the first monitor row rendered, and to network idle (5 cold loads)
const puppeteer = require("puppeteer-core");
const app = process.argv[2];
const K = app === "kuma";
const B = K ? "http://127.0.0.1:3101" : "http://127.0.0.1:3102";
const ROW = K ? ".monitor-list .item" : ".monitor-item";
const med = (a) => a.sort((x, y) => x - y)[a.length >> 1];

(async () => {
  const b = await puppeteer.launch({ executablePath: process.env.CHROME || "C:/Program Files/Google/Chrome/Application/chrome.exe", headless: true, defaultViewport: { width: 1920, height: 1080 } });
  const p = await b.newPage();
  await p.goto(B + (K ? "/dashboard" : "/login"), { waitUntil: "networkidle2" });
  await p.waitForSelector("input[type=password]");
  await p.type("input[type=text], input[name=username], #floatingInput", "admin");
  await p.type("input[type=password]", "benchpass123!");
  await Promise.all([p.waitForSelector(ROW, { timeout: 180000 }), p.keyboard.press("Enter")]);
  const first = [], idle = [];
  for (let i = 0; i < 5; i++) {
    const t = Date.now();
    await p.goto(B + "/dashboard", { waitUntil: "domcontentloaded" });
    await p.waitForSelector(ROW, { timeout: 180000 });
    first.push(Date.now() - t);
    const ok = await p.waitForNetworkIdle({ idleTime: 500, timeout: 180000 }).then(() => true, () => false);
    if (ok) idle.push(Date.now() - t); // a timeout is not a duration
  }
  console.log(JSON.stringify({ app, firstRowMs: med(first), idleMs: idle.length ? med(idle) : null, heapMB: Math.round((await p.metrics()).JSHeapUsedSize / 1e6) }));
  await b.close();
})().catch((e) => { console.error(e); process.exit(1); });
