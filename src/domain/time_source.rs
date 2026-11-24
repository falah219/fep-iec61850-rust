//! Sumber waktu pesan RTU_DATAS / DATAPOINTS (`iec61850s.time_source`, `master_datapoint_iec61850s.time_source`).

use tracing::warn;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSource {
    /// Atribut `t` -> waktu entri report -> jam server (perilaku default)
    Rtu,
    /// Selalu jam server FEP
    Server,
}

impl TimeSource {
    /// Nilai kolom DB (case-insensitive). NULL / kosong -> None; tidak dikenal -> WARN + None.
    pub fn parse(v: Option<&str>) -> Option<Self> {
        let v = v.map(str::trim).filter(|v| !v.is_empty())?;
        if v.eq_ignore_ascii_case("RTU") {
            Some(Self::Rtu)
        } else if v.eq_ignore_ascii_case("SERVER") {
            Some(Self::Server)
        } else {
            warn!("time_source={v:?} tidak dikenal (RTU|SERVER), dianggap NULL");
            None
        }
    }

    /// Efektif: titik -> RTU -> `Rtu`.
    pub fn effective(point: Option<Self>, rtu: Option<Self>) -> Self {
        point.or(rtu).unwrap_or(Self::Rtu)
    }

    /// Untuk penyimpanan atomik (0 = NULL).
    pub fn encode(v: Option<Self>) -> u8 {
        match v {
            None => 0,
            Some(Self::Rtu) => 1,
            Some(Self::Server) => 2,
        }
    }

    pub fn decode(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::Rtu),
            2 => Some(Self::Server),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TimeSource::{self, *};

    #[test]
    fn parse_case_insensitive() {
        assert_eq!(TimeSource::parse(Some("server")), Some(Server));
        assert_eq!(TimeSource::parse(Some(" Rtu ")), Some(Rtu));
        assert_eq!(TimeSource::parse(None), None);
        assert_eq!(TimeSource::parse(Some("")), None);
        assert_eq!(TimeSource::parse(Some("GPS")), None);
    }

    #[test]
    fn resolusi_efektif() {
        assert_eq!(TimeSource::effective(None, None), Rtu);
        assert_eq!(TimeSource::effective(None, Some(Server)), Server);
        assert_eq!(TimeSource::effective(Some(Server), Some(Rtu)), Server);
        assert_eq!(TimeSource::effective(Some(Rtu), Some(Server)), Rtu);
    }

    #[test]
    fn encode_decode() {
        for v in [None, Some(Rtu), Some(Server)] {
            assert_eq!(TimeSource::decode(TimeSource::encode(v)), v);
        }
    }
}
