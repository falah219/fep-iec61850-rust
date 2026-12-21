# syntax=docker/dockerfile:1
# Image produksi FEP IEC 61850 (pola sama dengan Dockerfile FEP IEC 104).
#
# Build dari root repo ini (library iec61850-rs ikut di libs/iec61850-rs):
#
#   docker build -t fep-iec61850 .
#
# Tidak ada lagi libIEC61850: seluruh stack IEC 61850 adalah crate Rust di libs/iec61850-rs,
# jadi tidak ada cmake/clang untuk library C, tidak ada bindgen, dan tidak ada `unsafe`
# di FEP ini. cmake tetap dipasang karena rdkafka membangun librdkafka dari source.

FROM rust:slim-bookworm AS builder

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates build-essential cmake pkg-config libssl-dev libsasl2-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /srv
# FEP + library IEC 61850 (path dependency libs/iec61850-rs).
COPY Cargo.toml Cargo.lock ./
COPY libs/iec61850-rs/Cargo.toml libs/iec61850-rs/Cargo.lock ./libs/iec61850-rs/
COPY libs/iec61850-rs/crates ./libs/iec61850-rs/crates
COPY src ./src

RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/srv/target \
    cargo build --release --bin fep-iec61850 \
    && cp target/release/fep-iec61850 /usr/local/bin/fep-iec61850 \
    && strip /usr/local/bin/fep-iec61850

FROM debian:bookworm-slim

RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates libsasl2-2 libssl3 libcap2-bin \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd -r appuser && useradd -r -g appuser -d /app appuser

WORKDIR /app
COPY --from=builder /usr/local/bin/fep-iec61850 /app/

# Ping ICMP (status per channel) butuh raw socket.
RUN setcap cap_net_raw+ep /app/fep-iec61850 && chown -R appuser:appuser /app

USER appuser
CMD ["./fep-iec61850"]
