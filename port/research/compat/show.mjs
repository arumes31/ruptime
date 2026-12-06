// Prints the differing cases of a results.json: node show.mjs <results.json> [name filter regex] [--raw]
import { readFileSync } from "node:fs";

const [file, filter = ".", raw] = process.argv.slice(2);
const cut = (s) => (typeof s === "string" ? s : JSON.stringify(s)).slice(0, Number(process.env.CUT ?? 700));
for (const r of JSON.parse(readFileSync(file, "utf8"))) {
    if ((r.same && !raw) || !new RegExp(filter).test(r.name)) {
        continue;
    }
    const [a, b] = raw ? [r.upstream, r.ruptime] : [r.nu, r.nr];
    console.log(`=== ${r.name}: ${r.method} ${r.path}`);
    for (const k of ["status", "headers"]) {
        if (JSON.stringify(a[k]) !== JSON.stringify(b[k])) {
            console.log(`  ${k}: U=${JSON.stringify(a[k])}\n  ${" ".repeat(k.length)}  R=${JSON.stringify(b[k])}`);
        }
    }
    if (JSON.stringify(a.body) !== JSON.stringify(b.body)) {
        console.log(`  body U: ${cut(a.body)}\n  body R: ${cut(b.body)}`);
    }
}
