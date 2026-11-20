//! FEP IEC 61850.
//!
//! Seluruh protokol datang dari crate `iec61850-rs` (Rust murni), jadi crate ini tidak perlu
//! `unsafe` sama sekali — dan itu dijaga compiler, bukan hanya oleh pemeriksaan manual.
#![forbid(unsafe_code)]

pub mod config;
pub mod connection;
pub mod domain;
pub mod error;
pub mod iec61850;
pub mod kafka;
pub mod logger;
pub mod repository;
pub mod resolver;
pub mod scl;
pub mod utils;
