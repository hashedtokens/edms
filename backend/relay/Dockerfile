FROM rust:1.91-bookworm AS builder

WORKDIR /relay
COPY compute ./compute
COPY webserver ./webserver
COPY config.yaml ./
RUN cargo build --release --manifest-path compute/Cargo.toml
RUN cargo build --release --manifest-path webserver/Cargo.toml

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y curl && rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /relay/webserver/target/release/relay-server .
COPY --from=builder /relay/compute/target/release/relay-child .
COPY config.yaml .
RUN mkdir -p work/outbox

EXPOSE 3001
HEALTHCHECK --interval=30s --timeout=5s CMD curl -fsS http://localhost:3001/health || exit 1
CMD ["./relay-server"]
