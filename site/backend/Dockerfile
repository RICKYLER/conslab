# Stage 1: Build Rust backend
FROM rust:1.85-slim AS builder
WORKDIR /app/backend

COPY Cargo.toml Cargo.lock* ./
COPY src ./src
ENV CARGO_NET_RETRY=5
RUN cargo build --release

# Stage 2: Minimal runtime image (API-only backend)
FROM debian:bookworm-slim
WORKDIR /app

RUN useradd --system --no-create-home --uid 10001 appuser \
    && mkdir -p /app/data \
    && chown -R appuser:appuser /app/data
COPY --from=builder /app/backend/target/release/conslab-site-server /app/conslab-site-server
USER appuser

ENV PORT=8765
EXPOSE 8765

CMD ["/app/conslab-site-server"]
