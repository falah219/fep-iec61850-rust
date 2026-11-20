# syntax=docker/dockerfile:1
# Image produksi FEP IEC 61850 (pola sama dengan Dockerfile FEP IEC 104).
#
# PENTING: build context satu tingkat DI ATAS folder ini, karena FEP memakai crate
# `iec61850-rs` lewat path dependency:
#
#   docker build -f iconics-fep-iec61850/Dockerfile -t fep-iec61850 .
#
# dijalankan dari folder yang memuat `iconics-fep-iec61850/` dan `iec61850-rs/`.
#
# Tidak ada lagi libIEC61850: seluruh stack IEC 61850 adalah crate Rust di repo sebelah,
# jadi tidak ada cmake/clang untuk library C, tidak ada bindgen, dan tidak ada `unsafe`
# di FEP ini. cmake tetap dipasang karena rdkafka membangun librdkafka dari source.

FROM rust:slim-bookworm AS builder

ENV DEBIAN_FRONTEND=noninteractive
RUN apt-get update && apt-get install -y --no-install-recommends \
        ca-certificates build-essential cmake pkg-config libssl-dev libsasl2-dev \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /srv
# Library IEC 61850 (path dependency) dan FEP-nya.
COPY iec61850-rs/Cargo.toml iec61850-rs/Cargo.lock ./iec61850-rs/
COPY iec61850-rs/crates ./iec61850-rs/crates
COPY iconics-fep-iec61850/Cargo.toml iconics-fep-iec61850/Cargo.lock ./iconics-fep-iec61850/
COPY iconics-fep-iec61850/src ./iconics-fep-iec61850/src

WORKDIR /srv/iconics-fep-iec61850
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/srv/iconics-fep-iec61850/target \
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
