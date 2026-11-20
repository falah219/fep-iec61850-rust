//! Terjemahan referensi ACSI <-> nama objek MMS.
//!
//! Dulu ini dikerjakan di dalam libIEC61850: FEP menyebut `LD/GGIO1.AnIn1.mag.f` dengan FC `MX`,
//! library yang memecahnya jadi domain `LD` dan item `GGIO1$MX$AnIn1$mag$f`. Sekarang FEP yang
//! melakukannya, jadi aturannya ditulis di satu tempat dengan test — kalau salah, semua request
//! ke IED salah alamat tanpa pesan error yang jelas.
//!
//! Bentuk ACSI: `LD/LN.DO[.SDO...].DA`, dipakai di DB, log, dan Kafka.
//! Bentuk MMS:  domain `LD`, item `LN$FC$DO$SDO$DA`.

use iec61850_model::FunctionalConstraint as Fc;

/// Nama objek MMS: domain (Logical Device) + item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmsName {
    pub domain: String,
    pub item: String,
}

impl MmsName {
    pub fn new(domain: impl Into<String>, item: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            item: item.into(),
        }
    }

    /// Referensi lengkap untuk log: `LD/LN$FC$DO$DA`.
    pub fn full(&self) -> String {
        format!("{}/{}", self.domain, self.item)
    }
}

/// `LD/LN.DO.da` + FC -> nama MMS. None kalau referensi tidak punya `LD/LN`.
pub fn to_mms(reference: &str, fc: &Fc) -> Option<MmsName> {
    let (ld, rest) = reference.split_once('/')?;
    if ld.is_empty() || rest.is_empty() {
        return None;
    }
    let (ln, path) = rest.split_once('.').unwrap_or((rest, ""));
    if ln.is_empty() {
        return None;
    }
    let item = if path.is_empty() {
        // Satu Logical Node + FC: `LN$ST`. Dipakai untuk membaca semua DO
        // satu LN dalam satu request.
        format!("{ln}${}", fc.as_str())
    } else {
        format!("{ln}${}${}", fc.as_str(), path.replace('.', "$"))
    };
    Some(MmsName::new(ld, item))
}

/// Nama MMS -> referensi ACSI + FC. `LD` + `GGIO1$ST$Pos$stVal` -> (`LD/GGIO1.Pos.stVal`, ST).
///
/// Item tanpa FC (mis. nama dataset `LLN0$Events`) mengembalikan None: tanpa FC itu bukan
/// referensi data.
pub fn from_mms(domain: &str, item: &str) -> Option<(String, Fc)> {
    let mut parts = item.split('$');
    let ln = parts.next()?;
    let fc = parts.next()?;
    if ln.is_empty() || fc.len() != 2 {
        return None;
    }
    let fc = Fc::parse(fc);
    if matches!(fc, Fc::Other(_)) {
        return None;
    }
    let path: Vec<&str> = parts.collect();
    let reference = if path.is_empty() {
        format!("{domain}/{ln}")
    } else {
        format!("{domain}/{ln}.{}", path.join("."))
    };
    Some((reference, fc))
}

/// Referensi RCB ACSI -> nama MMS. `LD/LLN0.BR.brcbST01` -> `LD` + `LLN0$BR$brcbST01`.
///
/// FC-nya sudah ada di dalam referensi (`BR` buffered, `RP` unbuffered), jadi tidak diambil dari
/// luar seperti referensi data.
pub fn rcb_to_mms(reference: &str) -> Option<MmsName> {
    let (ld, rest) = reference.split_once('/')?;
    if ld.is_empty() || rest.is_empty() {
        return None;
    }
    let item = rest.replace('.', "$");
    // Harus `LN$BR$nama` atau `LN$RP$nama`.
    let parts: Vec<&str> = item.split('$').collect();
    if parts.len() != 3 || !matches!(parts[1], "BR" | "RP") || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    Some(MmsName::new(ld, item))
}

/// Referensi dataset ACSI -> nama MMS. `LD/LLN0.Events` -> `LD` + `LLN0$Events`.
pub fn dataset_to_mms(reference: &str) -> Option<MmsName> {
    let (ld, rest) = reference.split_once('/')?;
    let (ln, ds) = rest.split_once('.')?;
    if ld.is_empty() || ln.is_empty() || ds.is_empty() || ds.contains('.') {
        return None;
    }
    Some(MmsName::new(ld, format!("{ln}${ds}")))
}

/// Nama dataset MMS -> referensi ACSI. `LD` + `LLN0$Events` -> `LD/LLN0.Events`.
pub fn dataset_from_mms(domain: &str, item: &str) -> String {
    format!("{domain}/{}", item.replacen('$', ".", 1))
}

/// Referensi objek kontrol ACSI -> nama MMS item `LN$CO$DO`, tanpa akhiran service.
/// `LD/CSWI1.Pos` -> `LD` + `CSWI1$CO$Pos`.
pub fn control_to_mms(reference: &str) -> Option<MmsName> {
    to_mms(reference, &Fc::Control).filter(|n| n.item.contains("$CO$"))
}

/// `"ST"` -> FunctionalConstraint. None kalau FC tidak dikenal.
pub fn parse_fc(fc: &str) -> Option<Fc> {
    let parsed = Fc::parse(fc);
    (!matches!(parsed, Fc::Other(_))).then_some(parsed)
}

/// Anggota dataset dengan FC-nya, format yang dipakai `dataset_directory`:
/// `LD/GGIO1.AnIn1.mag.f[MX]`.
pub fn member_text(domain: &str, item: &str) -> Option<String> {
    let (reference, fc) = from_mms(domain, item)?;
    Some(format!("{reference}[{}]", fc.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acsi_ke_mms() {
        let n = to_mms("SIMIED1LD0/GGIO1.AnIn1.mag.f", &Fc::Measurand).unwrap();
        assert_eq!(n.domain, "SIMIED1LD0");
        assert_eq!(n.item, "GGIO1$MX$AnIn1$mag$f");
        assert_eq!(n.full(), "SIMIED1LD0/GGIO1$MX$AnIn1$mag$f");

        // DO tanpa atribut.
        let n = to_mms("LD/XCBR1.Pos", &Fc::Status).unwrap();
        assert_eq!(n.item, "XCBR1$ST$Pos");

        // Satu LN + FC: dipakai membaca seluruh LN sekaligus.
        let n = to_mms("LD/GGIO1", &Fc::Status).unwrap();
        assert_eq!(n.item, "GGIO1$ST");

        // SDO berlapis.
        let n = to_mms("LD/MMXU1.PhV.phsA.cVal.mag.f", &Fc::Measurand).unwrap();
        assert_eq!(n.item, "MMXU1$MX$PhV$phsA$cVal$mag$f");

        for bad in ["tanpa-slash", "/LN.DO", "LD/", ""] {
            assert!(to_mms(bad, &Fc::Status).is_none(), "{bad:?} harus ditolak");
        }
    }

    #[test]
    fn mms_ke_acsi() {
        assert_eq!(
            from_mms("LD", "GGIO1$ST$Pos$stVal"),
            Some(("LD/GGIO1.Pos.stVal".to_string(), Fc::Status))
        );
        assert_eq!(
            from_mms("LD", "MMXU1$MX$PhV$phsA$cVal$mag$f"),
            Some(("LD/MMXU1.PhV.phsA.cVal.mag.f".to_string(), Fc::Measurand))
        );
        // LN + FC saja.
        assert_eq!(
            from_mms("LD", "GGIO1$ST"),
            Some(("LD/GGIO1".to_string(), Fc::Status))
        );
        // Nama dataset: tidak punya FC.
        assert_eq!(from_mms("LD", "LLN0$Events"), None);
        assert_eq!(from_mms("LD", "GGIO1"), None);
        assert_eq!(from_mms("LD", ""), None);
    }

    #[test]
    fn bolak_balik_referensi_data() {
        for (r, fc) in [
            ("LD/GGIO1.Pos.stVal", Fc::Status),
            ("LD/MMXU1.PhV.phsA.cVal.mag.f", Fc::Measurand),
            ("LD/GGIO1.SPCSO1.ctlVal", Fc::Control),
            ("SIMIED1LD0/GGIO1", Fc::Status),
        ] {
            let n = to_mms(r, &fc).expect(r);
            assert_eq!(
                from_mms(&n.domain, &n.item),
                Some((r.to_string(), fc.clone())),
                "bolak-balik {r}"
            );
        }
    }

    #[test]
    fn referensi_rcb() {
        let n = rcb_to_mms("SIMIED1LD0/LLN0.BR.brcbST01").unwrap();
        assert_eq!((n.domain.as_str(), n.item.as_str()), ("SIMIED1LD0", "LLN0$BR$brcbST01"));
        let n = rcb_to_mms("LD/LLN0.RP.urcbMX01").unwrap();
        assert_eq!(n.item, "LLN0$RP$urcbMX01");

        for bad in [
            "LD/LLN0.brcbST01",       // tanpa BR/RP
            "LD/LLN0.XX.brcbST01",    // FC bukan report
            "LD/LLN0.BR.",            // nama kosong
            "LLN0.BR.brcbST01",       // tanpa LD
            "LD/LLN0.BR.a.b",         // terlalu dalam
        ] {
            assert!(rcb_to_mms(bad).is_none(), "{bad:?} harus ditolak");
        }
    }

    #[test]
    fn referensi_dataset() {
        let n = dataset_to_mms("SIMIED1LD0/LLN0.DS_ST").unwrap();
        assert_eq!((n.domain.as_str(), n.item.as_str()), ("SIMIED1LD0", "LLN0$DS_ST"));
        assert_eq!(dataset_from_mms("SIMIED1LD0", "LLN0$DS_ST"), "SIMIED1LD0/LLN0.DS_ST");
        // Bolak-balik.
        let n = dataset_to_mms("LD/LLN0.Events").unwrap();
        assert_eq!(dataset_from_mms(&n.domain, &n.item), "LD/LLN0.Events");

        for bad in ["LD/LLN0", "LD/LLN0.a.b", "/LLN0.ds", "LD/.ds"] {
            assert!(dataset_to_mms(bad).is_none(), "{bad:?} harus ditolak");
        }
    }

    /// RCB & dataset di LN selain LLN0 (IED 9302 `LD/MainCSWI1.RP.brcbName01`) dikonversi sama dengan LLN0.
    #[test]
    fn rcb_dataset_ln_selain_lln0() {
        let n = dataset_to_mms("LD/MainCSWI1.dsCtl").unwrap();
        assert_eq!((n.domain.as_str(), n.item.as_str()), ("LD", "MainCSWI1$dsCtl"));
        assert_eq!(dataset_from_mms("LD", "MainCSWI1$dsCtl"), "LD/MainCSWI1.dsCtl");
        let n = rcb_to_mms("LD/MainCSWI1.RP.brcbName01").unwrap();
        assert_eq!((n.domain.as_str(), n.item.as_str()), ("LD", "MainCSWI1$RP$brcbName01"));
    }

    #[test]
    fn referensi_kontrol() {
        let n = control_to_mms("SIMIED1LD0/CSWI1.Pos").unwrap();
        assert_eq!((n.domain.as_str(), n.item.as_str()), ("SIMIED1LD0", "CSWI1$CO$Pos"));
        // LN tanpa DO bukan objek kontrol.
        assert!(control_to_mms("LD/CSWI1").is_none());
        assert!(control_to_mms("tanpa-slash").is_none());
    }

    #[test]
    fn nama_fc() {
        assert_eq!(parse_fc("ST"), Some(Fc::Status));
        assert_eq!(parse_fc("MX"), Some(Fc::Measurand));
        assert_eq!(parse_fc("CO"), Some(Fc::Control));
        assert_eq!(parse_fc("XX"), None);
        assert_eq!(parse_fc(""), None);
    }

    #[test]
    fn teks_anggota_dataset() {
        assert_eq!(
            member_text("LD", "GGIO1$MX$AnIn1$mag$f").as_deref(),
            Some("LD/GGIO1.AnIn1.mag.f[MX]")
        );
        assert_eq!(member_text("LD", "LLN0$Events"), None);
    }
}
