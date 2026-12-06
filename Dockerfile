# syntax=docker/dockerfile:1
# ruptime: server binary + web UI (WASM) in one image. PostgreSQL is external (DATABASE_URL).

FROM rust:1.99-bookworm AS build
ARG TRUNK_VERSION=0.22.2
RUN rustup target add wasm32-unknown-unknown \
 && curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}/trunk-x86_64-unknown-linux-gnu.tar.gz" \
    | tar -xz -C /usr/local/bin trunk
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -p ruptime-server \
 && cp target/release/ruptime /ruptime \
 && cd crates/web && trunk build --release --locked

FROM debian:bookworm-slim
# iputils-ping: ping monitors run the system ping. tini: reaps child processes (ping, chrome, apprise).
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates iputils-ping tini curl \
 && rm -rf /var/lib/apt/lists/* \
 && useradd --system --uid 10001 --home-dir /app ruptime \
 && mkdir -p /app/data && chown -R ruptime /app
COPY --from=build /ruptime /usr/local/bin/ruptime
COPY --from=build /src/crates/web/dist /app/web
COPY LICENSE LICENSE-THIRD-PARTY /app/
ENV RUPTIME_HOST=0.0.0.0 \
    RUPTIME_PORT=3001 \
    RUPTIME_WEB_DIR=/app/web \
    RUPTIME_DATA_DIR=/app/data \
    RUPTIME_CONTAINER=1
WORKDIR /app
USER ruptime
VOLUME /app/data
EXPOSE 3001
HEALTHCHECK --interval=60s --timeout=10s --start-period=60s --retries=3 \
    CMD curl -fsS "http://127.0.0.1:${RUPTIME_PORT}/api/entry-page" >/dev/null || exit 1
ENTRYPOINT ["tini", "--", "ruptime"]
