#!/bin/bash
# bash run.sh <kuma|ruptime>  -> results.jsonl lines per monitor count
set -e
cd "$(dirname "$0")"
APP=$1
NODE=${NODE:-node}
dc() { docker compose -p bench --profile "$APP" "$@"; }
dc down -v >/dev/null 2>&1 || true
trap 'dc down -v >/dev/null 2>&1' EXIT
dc up -d >/dev/null
for i in $(seq 60); do curl -fs -o /dev/null "http://127.0.0.1:$([ "$APP" = kuma ] && echo 3101 || echo 3102)/" && break; sleep 2; done
if [ "$APP" = kuma ]; then  # Kuma 2 asks which database to use on first start: pick its default, embedded SQLite
  curl -fs -X POST -H 'content-type: application/json' -d '{"dbConfig":{"type":"sqlite"}}' http://127.0.0.1:3101/setup-database
  sleep 30
  for i in $(seq 90); do curl -fs -o /dev/null http://127.0.0.1:3101/api/entry-page && break; sleep 2; done
fi
sleep 10
for N in 100 200 500 10000; do
  t=$(date +%s); "$NODE" seed.js "$APP" $N; seedS=$(( $(date +%s) - t ))
  sleep 150   # every monitor has run at least twice
  names=$(dc ps --format '{{.Name}}' | grep -v target)
  : > stats.tmp
  for s in $(seq 24); do docker stats --no-stream --format '{{.Name}} {{.CPUPerc}} {{.MemUsage}}' $names >> stats.tmp; sleep 3; done
  ui=$("$NODE" ui.js "$APP" || echo '{"error":"dashboard did not load"}')
  # per container: mean CPU %, max memory MiB
  agg=$(awk '{c=$2; sub("%","",c); m=$3; u=m; gsub(/[0-9.]/,"",u); v=m+0; if(u=="GiB")v*=1024; if(u=="KiB")v/=1024; n[$1]++; cs[$1]+=c; if(v>mx[$1])mx[$1]=v}
    END{for(k in n) printf "\"%s\":{\"cpu\":%.1f,\"memMiB\":%.0f},", k, cs[k]/n[k], mx[k]}' stats.tmp)
  echo "{\"app\":\"$APP\",\"n\":$N,\"seedS\":$seedS,${agg}\"ui\":$ui}" | tee -a results.jsonl
done
