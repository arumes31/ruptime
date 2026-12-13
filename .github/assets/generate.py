"""Writes the README SVGs in this folder (light and dark). Run: python .github/assets/generate.py"""
import base64
from pathlib import Path

OUT = Path(__file__).parent
FONT = "system-ui, -apple-system, 'Segoe UI', Roboto, sans-serif"
# Brand colours from assets/readme/logo.png: green bracket and pulse, dark red "r".
TEAL, BLUE = "#1f8a3c", "#7a1410"
THEMES = {
    "light": dict(bg1="#eef6ff", bg2="#e6fbf8", text="#0b1220", sub="#334155", card="#ffffff", line="#cbd5e1"),
    "dark": dict(bg1="#0b1220", bg2="#0f1b33", text="#f8fafc", sub="#94a3b8", card="#111c33", line="#1e2b47"),
}
REDUCE = "@media (prefers-reduced-motion: reduce){*{animation:none!important}}"
LOGO_PNG = base64.b64encode((OUT.parent.parent / "assets/readme/logo.png").read_bytes()).decode()


def banner(t):
    tagline = "Self-hosted checks, alerts and status pages."
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 320" width="1280" height="320" role="img" aria-label="ruptime: uptime monitoring in Rust. {tagline}">
<style>
.shift{{animation:shift 8s ease-in-out infinite alternate}}
.blob1{{animation:drift 11s ease-in-out infinite alternate}}
.blob2{{animation:drift 9s ease-in-out -4s infinite alternate-reverse}}
.name{{opacity:0;transform:translateY(16px);animation:up .6s .8s ease-out forwards}}
.type{{transform:scaleX(0);animation:type 2.2s 1.4s steps(28) forwards}}
.caret{{animation:blink 1s step-end infinite}}
.chip{{animation:bob 6s ease-in-out infinite alternate}}
.chip2{{animation:bob 7s ease-in-out -3s infinite alternate}}
@keyframes shift{{to{{transform:translateX(-320px)}}}}
@keyframes drift{{to{{transform:translate(60px,20px)}}}}
@keyframes up{{to{{opacity:1;transform:none}}}}
@keyframes type{{to{{transform:scaleX(1)}}}}
@keyframes blink{{50%{{opacity:0}}}}
@keyframes bob{{to{{transform:translateY(-4px)}}}}
{REDUCE}
@media (prefers-reduced-motion: reduce){{.name{{opacity:1;transform:none}}.type{{transform:none}}}}
</style>
<defs>
<linearGradient id="bg" x1="0" x2="1"><stop offset="0" stop-color="{t['bg1']}"/><stop offset=".5" stop-color="{t['bg2']}"/><stop offset="1" stop-color="{t['bg1']}"/></linearGradient>
<linearGradient id="logo" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{TEAL}"/><stop offset="1" stop-color="{BLUE}"/></linearGradient>
<filter id="blur"><feGaussianBlur stdDeviation="50"/></filter>
<pattern id="dots" width="24" height="24" patternUnits="userSpaceOnUse"><circle cx="2" cy="2" r="1.5" fill="{t['text']}"/></pattern>
<clipPath id="reveal"><rect class="type" x="390" y="172" width="560" height="44" style="transform-origin:390px 0"/></clipPath>
<clipPath id="frame"><rect width="1280" height="320" rx="24"/></clipPath>
</defs>
<g clip-path="url(#frame)">
<rect class="shift" width="1600" height="320" fill="url(#bg)"/>
<g filter="url(#blur)" opacity=".35"><circle class="blob1" cx="1000" cy="60" r="140" fill="{TEAL}"/><circle class="blob2" cx="1180" cy="280" r="120" fill="{BLUE}"/></g>
<rect width="1280" height="320" fill="url(#dots)" opacity=".05"/>
</g>
<image class="name" x="74" y="34" width="260" height="247" href="data:image/png;base64,{LOGO_PNG}"/>
<text class="name" x="390" y="150" font-family="{FONT}" font-size="54" font-weight="800" fill="{t['text']}">Uptime monitoring, in Rust.</text>
<g clip-path="url(#reveal)"><text x="390" y="204" font-family="{FONT}" font-size="26" fill="{t['sub']}">{tagline}</text></g>
<rect class="caret" x="893" y="180" width="3" height="30" fill="{TEAL}"/>
<g class="chip" font-family="{FONT}" font-size="16" font-weight="600">
<rect x="1030" y="236" width="170" height="40" rx="20" fill="{t['card']}" stroke="{t['line']}"/><circle cx="1054" cy="256" r="6" fill="#22c55e"/><text x="1070" y="262" fill="{t['text']}">HTTP · 42 ms</text>
</g>
<g class="chip2" font-family="{FONT}" font-size="16" font-weight="600">
<rect x="390" y="236" width="200" height="40" rx="20" fill="{t['card']}" stroke="{t['line']}"/><circle cx="414" cy="256" r="6" fill="#22c55e"/><text x="430" y="262" fill="{t['text']}">PostgreSQL · 99.98%</text>
</g>
</svg>
'''


FEATURES = [
    ("30+ monitor types", "HTTP, DNS, ping, databases, brokers, Docker", "pulse"),
    ("113 notification providers", "Slack, Teams, email, ntfy, PagerDuty …", "pulse"),
    ("Status pages", "Incidents, maintenance, custom domains, RSS", "draw"),
    ("Maintenance windows", "Cron, weekdays or one-off, per timezone", "spin"),
    ("Badges, metrics, API", "SVG badges, Prometheus, REST, MCP", "draw"),
    ("Drop-in for upstream", "Imports its database; same push URLs", "pulse"),
]
ICONS = {
    "pulse": f'<circle class="pulse" cx="0" cy="0" r="14" fill="none" stroke="{TEAL}" stroke-width="4"/>',
    "draw": f'<path class="draw" d="M-16 4 -6 -8 4 2 16 -12" fill="none" stroke="{BLUE}" stroke-width="4" stroke-linecap="round" stroke-linejoin="round"/>',
    "spin": f'<g class="spin"><circle r="14" fill="none" stroke="{TEAL}" stroke-width="4" stroke-dasharray="22 66"/></g>',
}


def features(t):
    cards = []
    for i, (title, text, icon) in enumerate(FEATURES):
        x, y = 20 + (i % 3) * 420, 20 + (i // 3) * 150
        cards.append(f'''<g transform="translate({x} {y})" style="--d:{i * 0.4}s">
<rect width="400" height="130" rx="16" fill="{t['card']}" stroke="{t['line']}"/>
<g transform="translate(48 65)">{ICONS[icon]}</g>
<text x="88" y="58" font-family="{FONT}" font-size="20" font-weight="700" fill="{t['text']}">{title}</text>
<text x="88" y="86" font-family="{FONT}" font-size="15" fill="{t['sub']}">{text}</text>
</g>''')
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 320" width="1280" height="320" role="img" aria-label="Key features of ruptime">
<style>
.pulse{{transform-box:fill-box;transform-origin:center;animation:pulse 3s ease-in-out var(--d) infinite}}
.draw{{stroke-dasharray:50;animation:draw 4s ease-in-out var(--d) infinite}}
.spin{{animation:spin 6s linear infinite}}
@keyframes pulse{{50%{{transform:scale(.7);opacity:.6}}}}
@keyframes draw{{0%{{stroke-dashoffset:50}}40%,100%{{stroke-dashoffset:0}}}}
@keyframes spin{{to{{transform:rotate(360deg)}}}}
{REDUCE}
</style>
{chr(10).join(cards)}
</svg>
'''


STEPS = [("Check", "each monitor on its interval"), ("Decide", "retries, flapping, maintenance"),
         ("Store", "beats and stats in PostgreSQL"), ("Notify", "channels, status pages, badges")]


def how(t):
    parts = []
    for i, (title, text) in enumerate(STEPS):
        x = 20 + i * 315
        parts.append(f'''<rect x="{x}" y="40" width="270" height="120" rx="16" fill="{t['card']}" stroke="{t['line']}"/>
<circle cx="{x + 36}" cy="76" r="16" fill="url(#g)"/><text x="{x + 36}" y="82" text-anchor="middle" font-family="{FONT}" font-size="16" font-weight="700" fill="#fff">{i + 1}</text>
<text x="{x + 64}" y="83" font-family="{FONT}" font-size="20" font-weight="700" fill="{t['text']}">{title}</text>
<text x="{x + 24}" y="130" font-family="{FONT}" font-size="15" fill="{t['sub']}">{text}</text>''')
        if i < len(STEPS) - 1:
            parts.append(f'<path class="flow" d="M{x + 278} 100 H{x + 307}" stroke="{TEAL}" stroke-width="4" stroke-linecap="round"/>')
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 200" width="1280" height="200" role="img" aria-label="How ruptime works: check, decide, store, notify">
<style>
.flow{{stroke-dasharray:6 8;animation:flow 1.2s linear infinite}}
@keyframes flow{{to{{stroke-dashoffset:-14}}}}
{REDUCE}
</style>
<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{TEAL}"/><stop offset="1" stop-color="{BLUE}"/></linearGradient></defs>
{chr(10).join(parts)}
</svg>
'''


for name, theme in THEMES.items():
    for stem, fn in (("banner", banner), ("features", features), ("how-it-works", how)):
        (OUT / f"{stem}-{name}.svg").write_text(fn(theme), encoding="utf-8", newline="\n")
