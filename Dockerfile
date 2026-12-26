# The server for ARM64 Linux, as a pod runs it. Settings: .env.example. More: deploy/pods/README.md.
#   docker build --build-arg CONNECT_BUILD_REVISION=$(git rev-parse HEAD) -t silicon-connect .
FROM rust:1.98.1-bookworm@sha256:93ce27a88655056a51dbdd8f5f2d7ddc071c7b0070fb288a37b5a285fc83971e AS rust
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

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
COPY --from=build /out/server /server
ENV CONNECT_BIND=0.0.0.0:8080
EXPOSE 8080
ENTRYPOINT ["/server"]
CMD ["serve"]
