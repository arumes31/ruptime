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
# Release downloads are checked against the SHA-256 values in the RUN below: bump version and hashes together.
ARG TRUNK_VERSION=0.22.3
# wasm-opt for the release UI bundle; trunk uses this copy because the versions match exactly.
ARG BINARYEN_VERSION=version_131
ENV TRUNK_TOOLS_WASM_OPT=${BINARYEN_VERSION}
# Tool binaries match the build machine (x86_64 or aarch64): each platform builds natively.
RUN A=$(uname -m) \
 && case "$A" in \
      x86_64)  trunk=8c2ace46d7aac385096fee7e6905047a6b449b7917031f2b91e9a1caf437b827 binaryen=b5bf1f0eaf17c63ee588ff7a5954dc8f6ce2c26989051c66f24dfe9ece3e46db ;; \
      aarch64) trunk=019e6cf750622bdf6c3e56da1d0913ac63cf0a303a532aa46ad9d61c1b9252a0 binaryen=ba991f677edd9a21d2bc96c0144bc8ac5b112d4d98a3eb266e075e22e557df2a ;; \
    esac \
 && rustup target add wasm32-unknown-unknown \
 && curl -fsSL --retry 5 -o /tmp/trunk.tgz "https://github.com/trunk-rs/trunk/releases/download/v${TRUNK_VERSION}/trunk-${A}-unknown-linux-musl.tar.gz" \
 && curl -fsSL --retry 5 -o /tmp/binaryen.tgz "https://github.com/WebAssembly/binaryen/releases/download/${BINARYEN_VERSION}/binaryen-${BINARYEN_VERSION}-${A}-linux.tar.gz" \
 && printf '%s  %s\n' "$trunk" /tmp/trunk.tgz "$binaryen" /tmp/binaryen.tgz | sha256sum -c - \
 && tar -xzf /tmp/trunk.tgz -C /usr/local/bin trunk \
 && tar -xzf /tmp/binaryen.tgz -C /opt \
 && rm /tmp/trunk.tgz /tmp/binaryen.tgz \
 && ln -s /opt/binaryen-${BINARYEN_VERSION}/bin/wasm-opt /usr/local/bin/wasm-opt \
 && wasm-opt --version
COPY --from=planner /src/recipe.json recipe.json
RUN cargo chef cook --release --locked -p ruptime-server --recipe-path recipe.json \
 && cargo chef cook --release --locked --target wasm32-unknown-unknown -p ruptime-web --recipe-path recipe.json
COPY . .
# Optional cargo features, e.g. --build-arg FEATURES=ruptime-monitors-svc/oracle (the Oracle monitor
# also needs Oracle Instant Client in the final image).
ARG FEATURES=""
# sqlx checksums migrations byte for byte: one checked out with CRLF (a Windows build) would refuse to
# start against a database migrated by an LF build.
RUN if grep -l "$(printf '\r')" migrations/*.sql; then echo "migrations must use LF line endings" >&2; exit 1; fi
# trunk runs wasm-opt -Oz on the image's UI bundle and writes the integrity hashes after it. The
# --enable flags are the WASM features rustc targets by default; wasm-opt rejects the module without them.
# wasm-bindgen CLI at the Cargo.lock version (trunk would download it without retries).
RUN A=$(uname -m) && v=$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | sed -n 's/^version = "\(.*\)"/\1/p') \
 && curl -fsSL --retry 5 -o /tmp/wb.tgz "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$v/wasm-bindgen-$v-${A}-unknown-linux-musl.tar.gz" \
 && tar -xzf /tmp/wb.tgz -C /usr/local/bin --strip-components=1 "wasm-bindgen-$v-${A}-unknown-linux-musl/wasm-bindgen" \
 && rm /tmp/wb.tgz \
 && wasm-bindgen --version \
 && cargo build --release --locked -p ruptime-server ${FEATURES:+--features "$FEATURES"} \
 && cp target/release/ruptime /ruptime \
 && cd crates/web \
 && sed -i 's/data-wasm-opt="0"/data-wasm-opt="z" data-wasm-opt-params="--enable-bulk-memory --enable-bulk-memory-opt --enable-nontrapping-float-to-int --enable-sign-ext --enable-mutable-globals --enable-multivalue --enable-reference-types"/' index.html \
 && trunk build --release --locked

FROM debian:bookworm-slim AS runtime
# iputils-ping: ping monitors run the system ping. tini: reaps child processes (ping, chrome, apprise).
# chromium + fonts: real-browser monitors launch it when no remote browser is set.
# Upgrade from Bookworm's signed repositories, then fail closed on stale package candidates.
# DLA-5000-1 (Chromium) and DLA-4990-1 (passwd). Package floors allow later security updates.
RUN apt-get update \
 && apt-get upgrade -y \
 && apt-get install -y --no-install-recommends ca-certificates iputils-ping tini curl chromium fonts-liberation \
 && dpkg --compare-versions "$(dpkg-query -W -f='${Version}' chromium)" ge 156.0.8078.159-1~deb12u1 \
 && dpkg --compare-versions "$(dpkg-query -W -f='${Version}' chromium-common)" ge 156.0.8078.159-1~deb12u1 \
 && dpkg --compare-versions "$(dpkg-query -W -f='${Version}' passwd)" ge 1:4.13.1+dfsg1-0+deb12u1 \
 && dpkg --compare-versions "$(dpkg-query -W -f='${Version}' login)" ge 1:4.13.1+dfsg1-0+deb12u1 \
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
# https when both TLS variables are set, like the server; -k: no certificate names 127.0.0.1.
HEALTHCHECK --interval=60s --timeout=10s --start-period=60s --retries=3 \
    CMD curl -fsSk "http${RUPTIME_SSL_KEY:+${RUPTIME_SSL_CERT:+s}}://127.0.0.1:${RUPTIME_PORT}/healthz" >/dev/null || exit 1
ENTRYPOINT ["tini", "--", "ruptime"]
