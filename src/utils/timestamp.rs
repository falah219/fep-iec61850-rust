//! Waktu pesan (padanan `utils/timestamp.rs` FEP IEC 104).

use iec61850_model::Timestamp;

use crate::domain::TimeSource;

/// Jam server sekarang, ms epoch UTC.
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// `Rtu`: atribut `t` -> waktu entri report -> jam server. `Server`: selalu jam server.
/// Waktu IEC 61850 sudah UTC: tidak dikoreksi TIMEZONE seperti waktu RTU IEC 104.
pub fn message_time(
    source: TimeSource,
    t: Option<&Timestamp>,
    entry_time: Option<i64>,
    now: impl FnOnce() -> i64,
) -> (i64, &'static str) {
    if source == TimeSource::Server {
        return (now(), "SERVER");
    }
    match (t, entry_time) {
        (Some(t), _) => (t.unix_ms(), "RTU"),
        (None, Some(ms)) => (ms, "RTU"),
        (None, None) => (now(), "SERVER"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(ms: i64) -> Timestamp {
        Timestamp::from_unix_ms(ms)
    }

    #[test]
    fn sumber_waktu() {
        let now = || 999;
        let rtu = TimeSource::Rtu;
        // atribut t menang
        assert_eq!(message_time(rtu, Some(&ts(100)), Some(200), now), (100, "RTU"));
        // waktu entri report
        assert_eq!(message_time(rtu, None, Some(200), now), (200, "RTU"));
        assert_eq!(message_time(rtu, None, None, now), (999, "SERVER"));
    }

    #[test]
    fn server_abaikan_t_dan_entry_time() {
        let s = TimeSource::Server;
        assert_eq!(message_time(s, Some(&ts(100)), Some(200), || 999), (999, "SERVER"));
        assert_eq!(message_time(s, None, Some(200), || 999), (999, "SERVER"));
        assert_eq!(message_time(s, None, None, || 999), (999, "SERVER"));
    }
}
