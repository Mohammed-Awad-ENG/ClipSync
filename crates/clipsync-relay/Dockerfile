# syntax=docker/dockerfile:1
FROM rust:1.83-bookworm AS builder
WORKDIR /app
COPY Cargo.toml Cargo.lock* ./
COPY crates/clipsync-proto crates/clipsync-proto
COPY crates/clipsync-relay crates/clipsync-relay
RUN cargo build --release --package clipsync-relay

FROM gcr.io/distroless/cc-debian12
COPY --from=builder /app/target/release/clipsync-relay /usr/local/bin/clipsync-relay
EXPOSE 8443
ENV CLIPSYNC_RELAY_BIND=0.0.0.0:8443
ENV CLIPSYNC_TLS_MODE=proxy
ENTRYPOINT ["/usr/local/bin/clipsync-relay"]
