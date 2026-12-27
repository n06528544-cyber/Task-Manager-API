# syntax=docker/dockerfile:1

FROM rust:1-bookworm AS builder
WORKDIR /app
COPY . .
RUN cargo build --release --bin local --bin migrate

FROM debian:bookworm-slim AS runtime
RUN groupadd --system app && useradd --system --gid app --home-dir /app app
WORKDIR /app
COPY --from=builder /app/target/release/local /usr/local/bin/taskforge-api
COPY --from=builder /app/target/release/migrate /usr/local/bin/taskforge-migrate
COPY migrations ./migrations
USER app
EXPOSE 8080
CMD ["taskforge-api"]
