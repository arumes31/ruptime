# syntax=docker/dockerfile:1
# ruptime: server binary + web UI (WASM) in one image. PostgreSQL is external (DATABASE_URL).

# cargo-chef: dependencies build in their own layer, keyed on Cargo.toml/Cargo.lock only, so a source
# change recompiles just the workspace crates. Rust version = the image tag (rust-toolchain.toml is
# kept out of the context so the image does not download a second toolchain).
FROM lukemathwalker/cargo-chef:latest-rust-1.100-bookworm AS chef
WORKDIR /src

FROM chef AS planner
COPY . .
RUN cargo chef prepare --recipe-path recipe.json

FROM chef AS build
ARG TRUNK_VERSION=0.22.2
RUN rustup target add wasm32-unknown-unknown \
 && curl -fsSL "https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}/trunk-x86_64-unknown-linux-gnu.tar.gz" \
    | tar -xz -C /usr/local/bin trunk
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked -p ruptime-server --recipe-path recipe.json \
 && cargo chef cook --release --locked --target wasm32-unknown-unknown -p ruptime-web --recipe-path recipe.json
COPY . .
# sqlx checksums migrations byte for byte: one checked out with CRLF (a Windows build) would refuse to
# start against a database migrated by an LF build.
RUN if grep -l "$(printf '\r')" migrations/*.sql; then echo "migrations must use LF line endings" >&2; exit 1; fi
RUN cargo build --release --locked -p ruptime-server \
 && cp target/release/ruptime /ruptime \
 && cd crates/web \
 # The image build may download binaryen: trunk runs wasm-opt -Oz and writes the integrity hashes after it.
 && sed -i 's/data-wasm-opt="0"/data-wasm-opt="z"/' index.html \
 && trunk build --release --locked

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
    CMD curl -fsS "http://127.0.0.1:${RUPTIME_PORT}/healthz" >/dev/null || exit 1
ENTRYPOINT ["tini", "--", "ruptime"]
