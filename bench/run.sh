#!/bin/bash
# bash run.sh <kuma|ruptime>  -> results/results.jsonl lines per monitor count
# BENCH_PROJECT: compose project of this run (default ruptime-bench-<app>). BENCH_OUT: results folder.
set -e
cd "$(dirname "$0")"
APP=$1
case "$APP" in kuma|ruptime) ;; *) echo "usage: bash run.sh <kuma|ruptime>" >&2; exit 2 ;; esac
NODE=${NODE:-node}
PROJECT=${BENCH_PROJECT:-ruptime-bench-$APP}
OUT=${BENCH_OUT:-results}
dc() { docker compose -p "$PROJECT" --profile "$APP" "$@"; }
# A project of that name that is already there is not this run's to remove (down -v deletes its volumes).
if [ -n "$(dc ps -aq)" ]; then echo "compose project $PROJECT already exists: remove it or set BENCH_PROJECT" >&2; exit 1; fi
mkdir -p "$OUT"
trap 'dc down -v >/dev/null 2>&1' EXIT
dc up -d >/dev/null
# ready <url> <tries>: 2 s apart; the run stops when the app never answers.
ready() {
  for _ in $(seq "$2"); do curl -fs -o /dev/null "$1" && return 0; sleep 2; done
  echo "not ready: $1" >&2; return 1
}
ready "http://127.0.0.1:$([ "$APP" = kuma ] && echo 3101 || echo 3102)/" 60
if [ "$APP" = kuma ]; then  # Kuma 2 asks which database to use on first start: pick its default, embedded SQLite
  curl -fs -X POST -H 'content-type: application/json' -d '{"dbConfig":{"type":"sqlite"}}' http://127.0.0.1:3101/setup-database
  sleep 30
  ready http://127.0.0.1:3101/api/entry-page 90
fi
sleep 10
for N in 100 200 500 10000; do
  t=$(date +%s); "$NODE" seed.js "$APP" $N; seedS=$(( $(date +%s) - t ))
  sleep 150   # every monitor has run at least twice
  names=$(dc ps --format '{{.Name}}' | grep -v target)
  : > "$OUT/stats.tmp"
  # shellcheck disable=SC2086  # one argument per container name
  for _ in $(seq 24); do docker stats --no-stream --format '{{.Name}} {{.CPUPerc}} {{.MemUsage}}' $names >> "$OUT/stats.tmp"; sleep 3; done
  ui=$("$NODE" ui.js "$APP" || echo '{"error":"dashboard did not load"}')
  # per container: mean CPU %, max memory MiB
  agg=$(awk '{c=$2; sub("%","",c); m=$3; u=m; gsub(/[0-9.]/,"",u); v=m+0; if(u=="GiB")v*=1024; if(u=="KiB")v/=1024; n[$1]++; cs[$1]+=c; if(v>mx[$1])mx[$1]=v}
    END{for(k in n) printf "\"%s\":{\"cpu\":%.1f,\"memMiB\":%.0f},", k, cs[k]/n[k], mx[k]}' "$OUT/stats.tmp")
  echo "{\"app\":\"$APP\",\"n\":$N,\"seedS\":$seedS,${agg}\"ui\":$ui}" | tee -a "$OUT/results.jsonl"
done
