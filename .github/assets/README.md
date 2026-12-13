# README assets

The SVGs here are generated: edit [`generate.py`](generate.py) and run

```sh
python .github/assets/generate.py
```

It writes light and dark variants of `banner`, `features` and `how-it-works`. They use system fonts and CSS animation of `opacity`, `transform` and `stroke-dashoffset` only, and stop under `prefers-reduced-motion`. The README picks the variant with `<picture>` and `prefers-color-scheme`.

`assets/readme/architecture.svg` is hand-written; the banner embeds `assets/readme/logo.png`.

`demo.gif` (1920×1080) is three screen recordings of a fresh instance (root `docker-compose.yml` plus an `nginx:alpine` container named `shop` on the same network), recorded at 1920×1080 with the Chrome DevTools screencast: `c1` the setup page and adding the "Web shop" HTTP monitor, `c2` `docker stop shop` and `docker start shop` on its detail page, `c3` the public status page. Join them, speeding up the outage clip:

```sh
ffmpeg -i c1.mp4 -i c2.mp4 -i c3.mp4 -filter_complex "[0:v]fps=12,scale=1920:1080,setpts=PTS/1.5,setsar=1[a];[1:v]fps=30,scale=1920:1080,setpts=PTS/6,setsar=1[b];[2:v]fps=12,scale=1920:1080,setsar=1,tpad=stop_mode=clone:stop_duration=3[c];[a][b][c]concat=n=3:v=1,fps=6,split[x][y];[x]palettegen=max_colors=128:stats_mode=diff[p];[y][p]paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle" -loop 0 demo.gif
```
