//! Titik IEC 61850 yang dimapping ke IOA virtual + nilai terakhirnya.

use iec61850_model::{Quality, Timestamp};
use serde_json::Value;

use super::TimeSource;

#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub id_rtu: i32,
    pub ioa: i32,
    pub tag: Option<String>,
    /// Level Data Object, contoh `BAY1LD0/XCBR1.Pos`
    pub object_reference: String,
    pub fc: String,
    pub cdc: String,
    /// Sudah di-resolve: dari DB, atau default dari CDC
    pub value_attribute: String,
    /// Dari iec61850_command_formulas (None = baca dari IED)
    pub ctl_model: Option<String>,
    pub interlock_check: bool,
    pub synchro_check: bool,
    pub deadband: Option<f64>,
    /// orCat khusus titik ini (iec61850_command_formulas.or_cat), None = env CONTROL_OR_CAT
    pub or_cat: Option<i32>,
    /// master_datapoint_iec61850s.time_source (None = ikut iec61850s.time_source, lalu RTU).
    /// Efektif dihitung saat publish (`RtuCtx::publish`), supaya perubahan time_source RTU tidak perlu reconnect.
    pub time_source: Option<TimeSource>,
}

/// Nilai terakhir satu titik (gabungan value + q + t dari anggota-anggota dataset).
///
/// `q` dan `t` disimpan dalam bentuk terstruktur, bukan bitmask: urutan bit quality di kabel
/// terbalik dibanding penomoran libIEC61850, jadi menyimpannya sebagai angka berarti nomor bitnya
/// hanya benar untuk satu library. Lihat `iec61850::mapper`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PointState {
    pub value: Value,
    pub q: Option<Quality>,
    pub t: Option<Timestamp>,
}

impl PointState {
    /// Waktu titik ini dalam ms epoch UTC, kalau IED mengirimkannya.
    pub fn time_ms(&self) -> Option<i64> {
        self.t.map(|t| t.unix_ms())
    }
}

