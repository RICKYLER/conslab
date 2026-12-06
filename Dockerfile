# Stage 1: Build React + TypeScript frontend
FROM node:22-alpine AS frontend
WORKDIR /app/frontend
COPY frontend/package*.json ./
RUN npm ci
COPY frontend/ ./
ARG VITE_API_BASE=""
ENV VITE_API_BASE=$VITE_API_BASE
RUN npm run build

# Stage 2: Build Rust backend
FROM rust:slim AS backend
WORKDIR /app/backend
COPY backend/Cargo.toml backend/Cargo.lock* ./
COPY backend/src ./src
RUN cargo build --release

# Stage 3: Minimal runtime image
FROM debian:bookworm-slim
WORKDIR /app
COPY --from=backend /app/backend/target/release/conslab-site-server /app/conslab-site-server
COPY --from=frontend /app/frontend/dist /app/dist

ENV PORT=8765
ENV CONSLAB_SITE_DIST=/app/dist
EXPOSE 8765

CMD ["/app/conslab-site-server"]
