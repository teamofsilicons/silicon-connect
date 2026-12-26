# The server for ARM64 Linux, as a pod runs it. Settings: .env.example. More: deploy/pods/README.md.
#   docker build --build-arg CONNECT_BUILD_REVISION=$(git rev-parse HEAD) -t silicon-connect .
# Both images are Debian 13: a program built on it does not start on 12.
FROM rust:1-trixie@sha256:d8efef4176c256ac3b3a94cb964ce570e37906df5a818b4e8a0993a886b5932f AS rust
WORKDIR /src

# Only the Cargo files, with empty programs. What comes out changes only when a library does.
FROM rust AS manifests
COPY Cargo.toml Cargo.lock ./
COPY crates crates
RUN find crates -type f ! -name Cargo.toml -delete \
 && for crate in crates/*; do mkdir -p "$crate/src" && echo 'fn main() {}' > "$crate/src/main.rs" && touch "$crate/src/lib.rs"; done

FROM rust AS build
ARG CARGO_BUILD_JOBS
COPY --from=manifests /src ./
RUN cargo build --release --locked -p silicon-connect-server && rm -r crates
COPY crates crates
COPY docs/API.md docs/openapi.yaml docs/
ARG CONNECT_BUILD_REVISION
# Cargo compares times, and the copied files can be older than the empty programs.
RUN find crates -name '*.rs' -exec touch {} + \
 && cargo build --release --locked -p silicon-connect-server --bin silicon-connect-server \
 && install -D target/release/silicon-connect-server /out/server

FROM gcr.io/distroless/cc-debian13:nonroot@sha256:147226966a55b5d45e282d5c504872f2b0abcc2ef2a3a7eba44f8e175f872bdd
COPY --from=build /out/server /server
ENV CONNECT_BIND=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/server"]
CMD ["serve"]
