FROM rust:1.90-bookworm AS builder
WORKDIR /app

COPY Cargo.toml Cargo.lock* ./
RUN mkdir -p src/bin \
	&& printf 'fn main() {}\n' > src/main.rs \
	&& printf 'fn main() {}\n' > src/bin/async_worker.rs \
	&& printf 'pub fn dummy() {}\n' > src/lib.rs \
	&& cargo build --release --bins --ignore-rust-version || true

COPY src ./src
COPY assets ./assets
RUN touch src/lib.rs src/main.rs src/bin/async_worker.rs \
	&& cargo build --release --bins --ignore-rust-version

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends \
	ca-certificates \
	curl \
	libssl3 \
	&& rm -rf /var/lib/apt/lists/*

WORKDIR /app
COPY --from=builder /app/target/release/cronus-rust /usr/local/bin/cronus-rust
COPY --from=builder /app/target/release/async-worker /usr/local/bin/async-worker
COPY --from=builder /app/assets ./assets

EXPOSE 4000
CMD ["cronus-rust"]