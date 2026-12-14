# Multi-arch: both stages are official images published for amd64 and arm64, and the binary is
# compiled from source inside the build stage, so `docker compose up` works on Apple Silicon too.
FROM rust:1.100-bookworm AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock build.rs ./
COPY src ./src
COPY database ./database
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    cargo build --release --locked -j 4 \
    && cp target/release/pigeon-race /usr/local/bin/pigeon-race

FROM debian:bookworm-slim
WORKDIR /app
RUN mkdir -p public resources/views storage/logs
COPY --from=build /usr/local/bin/pigeon-race /app/pigeon-race
ENV APP_NAME=PigeonRace APP_ENV=production APP_DEBUG=false LOG_CHANNEL=stderr LOG_LEVEL=info \
    SERVER_HOST=0.0.0.0 SERVER_PORT=8080 DB_CONNECTION=postgres \
    SESSION_DRIVER=memory CACHE_STORE=memory QUEUE_CONNECTION=sync
EXPOSE 8080
# Migrations are forward-only and idempotent (tracked in the `migrations` table), so run them on every start.
CMD ["sh", "-c", "/app/pigeon-race migrate --force && exec /app/pigeon-race"]
