#!/bin/sh
# Fresh upstream container + fresh ruptime DB/process, then both setups. Run from this directory.
# Needs: docker, the ruptime-pg container, a built ruptime binary ($RUPTIME_BIN) and web dist ($RUPTIME_WEB).
set -e
NODE="${NODE:-/c/Program Files/nodejs/node.exe}"
RUPTIME_BIN="${RUPTIME_BIN:-/d/BUILD/ruptime/target-compat/debug/ruptime.exe}"
RUPTIME_WEB="${RUPTIME_WEB:-D:/BUILD/ruptime/target-compat/dist}"
RUN="${RUN:-/d/BUILD/ruptime/target-compat/run}"
docker rm -f compat-kuma >/dev/null 2>&1 || true
docker run -d --name compat-kuma -p 13001:3001 -e UPTIME_KUMA_DB_TYPE=sqlite -e TZ=UTC \
  -e UK_INITIAL_ADMIN_USERNAME=admin -e 'UK_INITIAL_ADMIN_PASSWORD=Compat-Replay-Pass-2026!x' \
  louislam/uptime-kuma:3.0.0-beta.4 >/dev/null
[ -f "$RUN/pid" ] && kill "$(cat "$RUN/pid")" 2>/dev/null || true
docker exec ruptime-pg psql -U postgres -q -c "DROP DATABASE IF EXISTS agent_compat WITH (FORCE)" -c "CREATE DATABASE agent_compat"
mkdir -p "$RUN" && rm -rf "$RUN/data"
(cd "$RUN" && DATABASE_URL=postgres://postgres:ruptime@localhost:55432/agent_compat RUPTIME_PORT=13002 \
  RUPTIME_HOST=127.0.0.1 RUPTIME_WEB_DIR="$RUPTIME_WEB" RUPTIME_DATA_DIR="$RUN/data" \
  RUPTIME_DISABLE_LEAK_PWD_CHECK=1 TZ=UTC nohup "$RUPTIME_BIN" < /dev/null > server.log 2>&1 & echo $! > "$RUN/pid")
for i in $(seq 1 60); do curl -sf -o /dev/null http://localhost:13001/api/entry-page && curl -sf -o /dev/null http://localhost:13002/api/auth/status && break; sleep 2; done
"$NODE" setup-upstream.mjs http://localhost:13001
"$NODE" setup-ruptime.mjs http://localhost:13002
# upstream registers tag names as Prometheus labels only at startup: restart so both expose tag labels
docker restart compat-kuma >/dev/null
for i in $(seq 1 60); do curl -sf -o /dev/null http://localhost:13001/api/entry-page && break; sleep 2; done
echo "both ready"
