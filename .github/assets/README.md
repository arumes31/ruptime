# README assets

The SVGs here are generated: edit [`generate.py`](generate.py) and run

```sh
python .github/assets/generate.py
```

It writes light and dark variants of `banner`, `features` and `how-it-works`. They use system fonts and CSS animation of `opacity`, `transform` and `stroke-dashoffset` only, and stop under `prefers-reduced-motion`. The README picks the variant with `<picture>` and `prefers-color-scheme`.

`assets/readme/architecture.svg` is hand-written; the banner embeds `assets/readme/logo.png`.

`demo.gif` (1920×1080) is a screen recording of the running app: start it with the root `docker-compose.yml` (set `RUPTIME_INITIAL_ADMIN_*` in `.env`), add a few monitors, record the browser at 1920×1080 (Chrome DevTools screencast), then convert:

```sh
ffmpeg -i demo.mp4 -vf "fps=6,split[a][b];[a]palettegen=max_colors=128:stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle" -loop 0 demo.gif
```
