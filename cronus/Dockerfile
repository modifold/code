# syntax=docker/dockerfile:1
FROM rust:1.90-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock* ./
COPY src ./src
COPY assets ./assets

RUN --mount=type=cache,id=cronus-cargo-registry,target=/usr/local/cargo/registry \
	--mount=type=cache,id=cronus-cargo-git,target=/usr/local/cargo/git \
	--mount=type=cache,id=cronus-target,target=/app/target \
	cargo build --release --bins --ignore-rust-version \
	&& mkdir -p /out \
	&& cp /app/target/release/cronus-rust /out/cronus-rust \
	&& cp /app/target/release/async-worker /out/async-worker

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
	ca-certificates \
	curl \
	libssl3 \
	&& rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /out/cronus-rust /usr/local/bin/cronus-rust
COPY --from=builder /out/async-worker /usr/local/bin/async-worker
COPY --from=builder /app/assets ./assets

EXPOSE 4000
CMD ["cronus-rust"]