// Records the README demo: frames are captured only while `rec` is on, so waits are cut out.
const puppeteer = require("puppeteer-core");
const { execFileSync } = require("child_process");
const fs = require("fs");
const path = require("path");
// Own port, project and frames folder: a ruptime on the default 3001 or another container called
// "shop" on this machine is never driven, stopped or overwritten.
const B = "http://127.0.0.1:" + (process.env.DEMO_PORT || 3111);
const PROJECT = process.env.DEMO_PROJECT || "ruptime-demo";
const OUT = path.join(__dirname, "frames");
const shop = (cmd) => execFileSync("docker", ["compose", "-p", PROJECT, "-f", "demo-compose.yml", cmd, "shop"], { cwd: __dirname });
fs.rmSync(OUT, { recursive: true, force: true });
fs.mkdirSync(OUT);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let rec = false, n = 0, page;

async function capture() {
  while (true) {
    if (rec && page) {
      try { await page.screenshot({ path: `${OUT}/f${String(n).padStart(5, "0")}.png` }); n++; } catch {}
    }
    await sleep(200); // ~4 fps with screenshot time
  }
}
async function hold(ms) { rec = true; await sleep(ms); }
async function type(sel, text) { await page.click(sel); await page.type(sel, text, { delay: 45 }); }

(async () => {
  const b = await puppeteer.launch({ executablePath: process.env.CHROME || "C:/Program Files/Google/Chrome/Application/chrome.exe", headless: true, defaultViewport: { width: 1920, height: 1080 } });
  page = await b.newPage();
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: "light" }]);
  capture();

  // wait until ruptime answers (the stack may still be starting)
  for (let i = 0; ; i++) {
    try { if ((await fetch(B + "/")).ok) break; } catch {}
    if (i > 90) throw new Error("ruptime did not start at " + B);
    await sleep(2000);
  }

  // 1. setup
  await page.goto(B + "/setup", { waitUntil: "networkidle2" });
  await hold(1500);
  const inputs = await page.$$("input");
  await inputs[0].type("admin", { delay: 60 });
  const pw = await page.$$("input[type=password]");
  await pw[0].type("demo-password-1", { delay: 40 });
  await pw[1].type("demo-password-1", { delay: 40 });
  await hold(500);
  await Promise.all([page.waitForNavigation({ waitUntil: "networkidle2" }).catch(() => {}), page.keyboard.press("Enter")]);
  await hold(1500);

  // seed a few monitors with tags (not recorded) so the list has something to show
  rec = false;
  const cookies = (await page.cookies()).map((c) => `${c.name}=${c.value}`).join("; ");
  const h = { "content-type": "application/json", cookie: cookies };
  const post = async (u, body, m = "POST") => { const t = await (await fetch(B + u, { method: m, headers: h, body: JSON.stringify(body) })).text(); try { return JSON.parse(t); } catch { return {}; } };
  const prod = await post("/api/tags", { name: "prod", color: "#1747f5" });
  const edge = await post("/api/tags", { name: "edge", color: "#7a4f00" });
  const ids = [];
  for (const [name, url, tags] of [["Checkout API", "http://api/", [prod]], ["CDN edge", "http://api/", [edge]], ["Payments gateway", "http://api/missing", [prod]], ["Docs site", "http://api/", []]]) {
    const m = await post("/api/monitors", { name, type: "http", url, interval: 20, active: true });
    ids.push(m.id);
    for (const t of tags) await post(`/api/tags/${t.id}/monitors`, { monitor_ids: [m.id], add: true }, "PUT");
  }

  // 2. add the "Web shop" monitor through the form
  await page.goto(B + "/add", { waitUntil: "networkidle2" });
  await hold(800);
  await type("input#name", "Web shop");
  await page.$eval("input#url", (e) => e.select());
  await page.type("input#url", "http://shop/", { delay: 45 });
  await page.$eval("input#interval", (e) => { e.select(); });
  await page.type("input#interval", "20", { delay: 60 });
  await hold(600);
  await page.evaluate(() => [...document.querySelectorAll("button")].find((b) => /save/i.test(b.textContent))?.click());
  await sleep(1500);
  rec = false;
  const webId = (await (await fetch(B + "/api/monitors", { headers: h })).json()).find((m) => m.name === "Web shop").id;
  await sleep(25000); // first checks of every monitor
  await page.goto(B + "/dashboard", { waitUntil: "networkidle2" });
  await hold(2500);

  // 3. filter panel and status chips
  await page.click("button[title='Filter']");
  await hold(1500);
  await page.evaluate(() => [...document.querySelectorAll(".facet.st-down")][0]?.click());
  await hold(2000);
  await page.evaluate(() => [...document.querySelectorAll(".facet.st-down")][0]?.click());
  await page.click("button[title='Filter']");
  await hold(1000);

  // 4. outage: open Web shop, stop and start nginx
  await page.evaluate(() => [...document.querySelectorAll(".monitor-name")].find((e) => e.textContent === "Web shop")?.click());
  await hold(2500);
  shop("stop");
  rec = false;
  for (let i = 0; i < 12; i++) { await sleep(5000); await page.screenshot({ path: `${OUT}/f${String(n++).padStart(5, "0")}.png` }); }
  shop("start");
  for (let i = 0; i < 10; i++) { await sleep(5000); await page.screenshot({ path: `${OUT}/f${String(n++).padStart(5, "0")}.png` }); }
  await hold(2500);

  // 5. dark mode dashboard
  rec = false;
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: "dark" }]);
  await page.goto(B + "/dashboard", { waitUntil: "networkidle2" });
  await hold(3000);

  // 6. public status page
  rec = false;
  await post("/api/status-pages", { slug: "shop", title: "Web shop status" });
  const full = await (await fetch(B + "/api/status-pages/shop", { headers: h })).json();
  full.groups = [{ id: 0, name: "Services", weight: 0, monitors: [ids[0], ids[1], ids[3], webId].map((id) => ({ monitor_id: id })) }];
  await fetch(B + "/api/status-pages/shop", { method: "PUT", headers: h, body: JSON.stringify(full) });
  await page.emulateMediaFeatures([{ name: "prefers-color-scheme", value: "light" }]);
  await page.goto(B + "/status/shop", { waitUntil: "networkidle2" });
  await hold(3500);
  rec = false;
  await sleep(500);
  console.log("frames", n);
  await b.close();
  process.exit(0);
})().catch((e) => { console.error(e); process.exit(1); });
