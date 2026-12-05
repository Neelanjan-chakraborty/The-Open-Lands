FROM rust:1.97.1-bookworm AS builder

WORKDIR /app
ENV CARGO_TERM_COLOR=always

COPY . .
RUN cargo build --release --locked -p tol-api -p tol-scheduler

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && useradd --system --uid 10001 --create-home tol

COPY --from=builder /app/target/release/tol-api /usr/local/bin/tol-api
COPY --from=builder /app/target/release/tol-scheduler /usr/local/bin/tol-scheduler

USER tol
EXPOSE 8080

ENTRYPOINT ["/usr/local/bin/tol-api"]
