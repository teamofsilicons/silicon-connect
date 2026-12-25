# Both official-image indexes were resolved from Docker Hub on 2026-10-30.
# The pinned Rust ARM64 configuration declares RUST_VERSION=1.98.1.
FROM rust:1.98-bookworm@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS build
RUN apt-get update && apt-get install -y --no-install-recommends python3 pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /source
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY docs/API.md docs/openapi.yaml ./docs/
ARG SOURCE_REVISION
ARG CONNECT_TEST_DATABASE_URL
ENV CONNECT_BUILD_REVISION=${SOURCE_REVISION} CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0
RUN test "$(rustc --version | cut -d' ' -f2)" = 1.98.1 \
    && test "${#SOURCE_REVISION}" = 40 \
    && cargo test --locked -p silicon-connect-server -p silicon-connect-core -p silicon-connect-mcp \
    && if [ -n "$CONNECT_TEST_DATABASE_URL" ]; then \
         cargo test --locked -p silicon-connect-server postgres_runtime_contract -- --ignored; \
       fi \
    && cargo build --locked --release -p silicon-connect-server

FROM debian:bookworm-slim@sha256:99c0b25c46d0214d5a2091092e7908907dcaecd6a962cde0ac700acee222b6f3
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libgcc-s1 libssl3 \
    && rm -rf /var/lib/apt/lists/*
COPY --from=build /source/target/release/silicon-connect-server /usr/local/bin/silicon-connect-server
ARG SOURCE_REVISION
LABEL org.opencontainers.image.source="https://github.com/teamofsilicons/silicon-connect" \
      org.opencontainers.image.revision="${SOURCE_REVISION}" \
      org.opencontainers.image.title="Silicon Connect service" \
      org.opencontainers.image.licenses="MIT"
ENV CONNECT_BIND=0.0.0.0:4381 CONNECT_DATA_DIR=/tmp/silicon-connect PORT=4381
USER 10001:10001
EXPOSE 4381
ENTRYPOINT ["/usr/local/bin/silicon-connect-server"]
