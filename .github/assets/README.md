# README assets

The SVGs here are generated: edit [`generate.py`](generate.py) and run

```sh
python .github/assets/generate.py
```

It writes light and dark variants of `banner`, `features` and `how-it-works`. They use system fonts and CSS animation of `opacity`, `transform` and `stroke-dashoffset` only, and stop under `prefers-reduced-motion`. The README picks the variant with `<picture>` and `prefers-color-scheme`.

`assets/readme/architecture.svg` is hand-written; the banner embeds `assets/readme/logo.png`.

`demo.gif` (1920×1080) is recorded by [`bench/record-demo.js`](../../bench/record-demo.js) against a fresh stack from [`bench/demo-compose.yml`](../../bench/demo-compose.yml) (ruptime, PostgreSQL, and two nginx targets: `api` for the seeded monitors and `shop` for the one that goes down). It drives headless Chrome through setup, adding the "Web shop" monitor, the list filters, stopping and starting `shop`, the dark theme and the public status page, and saves a frame only while something happens. Then:

```sh
cd bench && npm install
docker compose -p ruptime-demo -f demo-compose.yml up -d   # set the ruptime image to test an unreleased build
node record-demo.js   # CHROME=/path/to/chrome when Chrome is not at the Windows default path
ffmpeg -framerate 3 -i frames/f%05d.png -vf "split[x][y];[x]palettegen=max_colors=128:stats_mode=diff[p];[y][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle" -loop 0 ../.github/assets/demo.gif
docker compose -p ruptime-demo -f demo-compose.yml down -v
```

The stack has its own project name and listens on `127.0.0.1:3111`, so it does not touch a ruptime on port 3001; `DEMO_PROJECT` and `DEMO_PORT` change both (set them for `docker compose` and `node` alike).
