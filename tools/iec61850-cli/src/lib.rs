//! Pembungkus kecil di atas `iec61850-mms` untuk alat bantu `browse` dan `poll`.
//!
//! Hanya MEMBACA dari IED. Semua fungsi blocking (dijalankan lewat runtime Tokio di dalam),
//! supaya kedua binari tetap program sinkron yang sederhana.
#![forbid(unsafe_code)]

use std::time::Duration;

use iec61850_model::FunctionalConstraint as Fc;
use iec61850_mms::client::{Client, ClientConfig};
use iec61850_mms::typed::{TypedData, TypedResult};
use iec61850_mms::ObjectName;
use std::sync::Arc;
use tokio::runtime::Runtime;

/// Koneksi MMS ke satu IED.
pub struct Ied {
    client: Arc<Client>,
    rt: Runtime,
}

impl Ied {
    pub fn connect(host: &str, port: i32) -> Result<Self, String> {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let cfg = ClientConfig {
            full_stack: true,
            ..ClientConfig::default()
        };
        let client = rt
            .block_on(Client::dial(&format!("{host}:{port}"), cfg))
            .map_err(|e| e.to_string())?;
        Ok(Self { client, rt })
    }

    /// Daftar nama Logical Device.
    pub fn logical_devices(&self) -> Result<Vec<String>, String> {
        self.rt
            .block_on(self.client.get_domain_names())
            .map_err(|e| e.to_string())
    }

    /// Daftar nama Logical Node di dalam satu LD.
    pub fn logical_nodes(&self, ld: &str) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = self
            .variables(ld)?
            .iter()
            .filter_map(|v| v.split('$').next().map(str::to_string))
            .filter(|n| !n.is_empty())
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Semua nama variabel MMS satu LD, format `LN$FC$DO$DA`.
    pub fn variables(&self, ld: &str) -> Result<Vec<String>, String> {
        self.rt
            .block_on(self.client.get_name_list(ld))
            .map_err(|e| e.to_string())
    }

    /// Isi satu LN untuk satu kelas: `Do` (data object), `Brcb`, `Urcb`, `DataSet`.
    /// `ln_ref` contoh `LD/GGIO1`.
    ///
    /// MMS tidak punya service "directory per kelas ACSI" — libIEC61850 pun menyaring
    /// GetNameList; di sini penyaringannya eksplisit.
    pub fn ln_directory(&self, ln_ref: &str, class: AcsiClass) -> Result<Vec<String>, String> {
        let (ld, ln) = ln_ref
            .split_once('/')
            .ok_or_else(|| format!("referensi LN tidak valid: {ln_ref}"))?;
        let names = self.variables(ld)?;
        let mut out: Vec<String> = match class {
            AcsiClass::DataObject => names
                .iter()
                .filter_map(|v| {
                    let mut parts = v.split('$');
                    (parts.next()? == ln).then_some(())?;
                    let fc = parts.next()?;
                    // Hanya FC data, bukan blok kontrol.
                    (!matches!(fc, "BR" | "RP" | "LG" | "GO" | "MS" | "SE")).then_some(())?;
                    let name = parts.next()?;
                    (!name.is_empty()).then(|| name.to_string())
                })
                .collect(),
            AcsiClass::Brcb | AcsiClass::Urcb => {
                let fc = if class == AcsiClass::Brcb { "BR" } else { "RP" };
                let prefix = format!("{ln}${fc}$");
                names
                    .iter()
                    .filter_map(|v| {
                        let rest = v.strip_prefix(&prefix)?;
                        let name = rest.split('$').next()?;
                        (!name.is_empty()).then(|| name.to_string())
                    })
                    .collect()
            }
            AcsiClass::DataSet => {
                let sets = self
                    .rt
                    .block_on(self.client.get_data_set_names(ld))
                    .map_err(|e| e.to_string())?;
                sets.iter()
                    .filter_map(|s| {
                        let (owner, name) = s.split_once('$')?;
                        (owner == ln).then(|| name.to_string())
                    })
                    .collect()
            }
        };
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Anak langsung dari DO beserta FC-nya, contoh `stVal[ST]`, `ctlModel[CF]`.
    pub fn data_directory_fc(&self, do_ref: &str) -> Result<Vec<String>, String> {
        let (ld, rest) = do_ref
            .split_once('/')
            .ok_or_else(|| format!("referensi DO tidak valid: {do_ref}"))?;
        let (ln, path) = rest
            .split_once('.')
            .ok_or_else(|| format!("referensi DO tidak valid: {do_ref}"))?;
        let want = path.replace('.', "$");
        let mut out: Vec<String> = self
            .variables(ld)?
            .iter()
            .filter_map(|v| {
                let mut parts = v.splitn(3, '$');
                (parts.next()? == ln).then_some(())?;
                let fc = parts.next()?;
                let tail = parts.next()?;
                // `want` persis, lalu satu tingkat di bawahnya.
                let child = tail.strip_prefix(&want)?.strip_prefix('$')?;
                let name = child.split('$').next()?;
                (!name.is_empty()).then(|| format!("{name}[{fc}]"))
            })
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Anggota dataset + flag apakah dataset bisa dihapus. `ds_ref` contoh `LD/LLN0.Events`.
    ///
    /// MMS tidak memberi flag deletable lewat GetNamedVariableListAttributes di sini, jadi
    /// nilainya selalu false — tidak dipakai alat ini selain untuk ditampilkan.
    pub fn dataset_directory(&self, ds_ref: &str) -> Result<(Vec<String>, bool), String> {
        let (ld, rest) = ds_ref
            .split_once('/')
            .ok_or_else(|| format!("referensi dataset tidak valid: {ds_ref}"))?;
        let item = rest.replacen('.', "$", 1);
        let members = self
            .rt
            .block_on(self.client.get_data_set_directory(ld, &item))
            .map_err(|e| e.to_string())?;
        let out = members
            .iter()
            .map(|m| match member_reference(&m.domain, &m.item) {
                Some(r) => r,
                None => format!("{}/{}", m.domain, m.item),
            })
            .collect();
        Ok((out, false))
    }

    /// Baca satu objek (`LD/LN.DO[.DA]` + FC).
    pub fn read(&self, reference: &str, fc: &Fc) -> Result<Sample, String> {
        let name = object_name(reference, fc)?;
        let mut res = self
            .rt
            .block_on(self.client.read_typed(&[name]))
            .map_err(|e| e.to_string())?;
        match res.pop() {
            Some(TypedResult::Success(d)) => Ok(sample(&d)),
            Some(TypedResult::Failure(code)) => Err(format!(
                "{reference}: {}",
                iec61850_mms::errors::data_access_error::name(code)
            )),
            None => Err(format!("{reference}: jawaban kosong")),
        }
    }
}

/// Kelas ACSI yang bisa didaftar alat ini.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcsiClass {
    DataObject,
    DataSet,
    Brcb,
    Urcb,
}

/// `LD/LN.DO.da` + FC -> nama objek MMS.
fn object_name(reference: &str, fc: &Fc) -> Result<ObjectName, String> {
    let (ld, rest) = reference
        .split_once('/')
        .ok_or_else(|| format!("referensi tidak valid: {reference}"))?;
    let (ln, path) = rest.split_once('.').unwrap_or((rest, ""));
    if ld.is_empty() || ln.is_empty() {
        return Err(format!("referensi tidak valid: {reference}"));
    }
    let item = if path.is_empty() {
        format!("{ln}${}", fc.as_str())
    } else {
        format!("{ln}${}${}", fc.as_str(), path.replace('.', "$"))
    };
    Ok(ObjectName::new(ld, item))
}

/// Nama anggota dataset dalam bentuk yang ditampilkan: `LD/LN.DO.DA[FC]`.
fn member_reference(domain: &str, item: &str) -> Option<String> {
    let mut parts = item.split('$');
    let ln = parts.next()?;
    let fc = parts.next()?;
    if ln.is_empty() || fc.len() != 2 {
        return None;
    }
    let path: Vec<&str> = parts.collect();
    let reference = if path.is_empty() {
        format!("{domain}/{ln}")
    } else {
        format!("{domain}/{ln}.{}", path.join("."))
    };
    Some(format!("{reference}[{fc}]"))
}

/// Satu nilai anggota dataset. `text` untuk tampilan & perbandingan, `num` hanya untuk float (deadband).
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub text: String,
    pub num: Option<f64>,
}

/// Pembaca dataset berulang: satu request MMS per siklus.
pub struct DataSetReader {
    domain: String,
    item: String,
}

impl DataSetReader {
    pub fn new(reference: &str) -> Result<Self, String> {
        let (ld, rest) = reference
            .split_once('/')
            .ok_or_else(|| format!("referensi dataset tidak valid: {reference}"))?;
        let (ln, name) = rest
            .split_once('.')
            .ok_or_else(|| format!("referensi dataset tidak valid: {reference}"))?;
        if ld.is_empty() || ln.is_empty() || name.is_empty() {
            return Err(format!("referensi dataset tidak valid: {reference}"));
        }
        Ok(Self {
            domain: ld.to_string(),
            item: format!("{ln}${name}"),
        })
    }

    /// Baca SEMUA anggota dataset dalam satu request MMS (GetDataSetValues).
    ///
    /// Dataset dibaca dengan namanya, bukan sebagai variabel: membacanya
    /// sebagai variabel dijawab `object-non-existent` oleh IED.
    pub fn read(&mut self, ied: &Ied) -> Result<Vec<Sample>, String> {
        let res = ied
            .rt
            .block_on(ied.client.read_data_set_values(&self.domain, &self.item))
            .map_err(|e| e.to_string())?;
        if res.is_empty() {
            return Err("dataset kosong".into());
        }
        // Satu anggota yang ditolak tidak menjatuhkan siklus: nilainya
        // ditampilkan sebagai error di tempatnya.
        Ok(res
            .iter()
            .map(|r| match r {
                TypedResult::Success(d) => sample(d),
                TypedResult::Failure(code) => Sample {
                    text: format!(
                        "<{}>",
                        iec61850_mms::errors::data_access_error::name(*code)
                    ),
                    num: None,
                },
            })
            .collect())
    }
}

/// Ubah satu nilai dari IED menjadi Sample.
pub fn sample(v: &TypedData) -> Sample {
    let num = match v {
        TypedData::Float32(f) => Some(f64::from(*f)),
        TypedData::Float64(f) => Some(*f),
        _ => None,
    };
    Sample {
        text: print_value(v),
        num,
    }
}

/// Teks satu nilai, bentuknya mengikuti `MmsValue_printToBuffer` libIEC61850 supaya keluaran
/// alat ini tidak berubah: bit-string sebagai deretan 0/1, struktur dalam kurung kurawal.
pub fn print_value(v: &TypedData) -> String {
    match v {
        TypedData::Boolean(b) => b.to_string(),
        TypedData::Integer(i) => i.to_string(),
        TypedData::Unsigned(u) => u.to_string(),
        TypedData::Float32(f) => f.to_string(),
        TypedData::Float64(f) => f.to_string(),
        TypedData::BitString { bits, .. } => {
            bits.iter().map(|b| if *b { '1' } else { '0' }).collect()
        }
        TypedData::OctetString(b) => b.iter().map(|x| format!("{x:02x}")).collect(),
        TypedData::VisibleString(s) | TypedData::MmsString(s) => s.clone(),
        TypedData::UtcTime(t) | TypedData::BinaryTime(t) => {
            t.time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
        }
        TypedData::Bcd(i) => i.to_string(),
        TypedData::Structure(m) | TypedData::Array(m) => {
            let inner: Vec<String> = m.iter().map(print_value).collect();
            format!("{{{}}}", inner.join(", "))
        }
        TypedData::Unknown(_) => "<unknown>".into(),
    }
}

/// Apakah `cur` perlu dikirim dibanding nilai terakhir yang DIKIRIM (`prev`)?
/// Float: hanya jika selisih > deadband. Lainnya (status, quality, struktur): jika teksnya berubah.
pub fn changed(prev: &Sample, cur: &Sample, deadband: f64) -> bool {
    match (prev.num, cur.num) {
        (Some(a), Some(b)) if !a.is_nan() && !b.is_nan() => (b - a).abs() > deadband,
        _ => prev.text != cur.text,
    }
}

/// Jadwal siklus tetap. Kembalikan deadline berikutnya + jumlah siklus yang dilewati
/// karena siklus sebelumnya terlambat (siklus tidak ditumpuk).
pub fn next_deadline(
    deadline: std::time::Instant,
    now: std::time::Instant,
    interval: Duration,
) -> (std::time::Instant, u32) {
    let mut next = deadline + interval;
    let mut skipped = 0;
    while next <= now {
        next += interval;
        skipped += 1;
    }
    (next, skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn f(v: f64) -> Sample {
        Sample {
            text: v.to_string(),
            num: Some(v),
        }
    }
    fn t(s: &str) -> Sample {
        Sample {
            text: s.into(),
            num: None,
        }
    }

    #[test]
    fn deadband_float() {
        assert!(!changed(&f(1.0), &f(1.05), 0.1));
        assert!(changed(&f(1.0), &f(1.2), 0.1));
        assert!(changed(&f(1.0), &f(0.8), 0.1));
        assert!(!changed(&f(1.0), &f(1.0), 0.0));
        assert!(changed(&f(1.0), &f(1.0001), 0.0));
    }

    #[test]
    fn nan_tetap_terdeteksi() {
        assert!(changed(&f(1.0), &f(f64::NAN), 10.0));
    }

    #[test]
    fn status_dan_quality_pakai_teks() {
        assert!(!changed(&t("true"), &t("true"), 100.0));
        assert!(changed(&t("true"), &t("false"), 100.0));
        assert!(changed(&t("0000000000000"), &t("0100000000000"), 100.0));
    }

    #[test]
    fn jadwal_lewati_siklus_terlambat() {
        let i = Duration::from_millis(100);
        let d = Instant::now();
        assert_eq!(
            next_deadline(d, d + Duration::from_millis(50), i),
            (d + i, 0)
        );
        assert_eq!(
            next_deadline(d, d + Duration::from_millis(250), i),
            (d + 3 * i, 2)
        );
    }

    #[test]
    fn teks_nilai_mengikuti_bentuk_lama() {
        assert_eq!(print_value(&TypedData::Boolean(true)), "true");
        assert_eq!(print_value(&TypedData::Integer(-7)), "-7");
        assert_eq!(print_value(&TypedData::Unsigned(7)), "7");
        // Dbpos "on" = 10; quality good 13 bit = nol semua.
        assert_eq!(
            print_value(&TypedData::BitString {
                raw: vec![],
                bits: vec![true, false]
            }),
            "10"
        );
        assert_eq!(
            print_value(&TypedData::BitString {
                raw: vec![],
                bits: vec![false; 13]
            }),
            "0000000000000"
        );
        assert_eq!(
            print_value(&TypedData::OctetString(vec![0x0a, 0xff])),
            "0aff"
        );
        // Struktur: anggota dipisah koma di dalam kurung kurawal.
        let st = TypedData::Structure(vec![
            TypedData::Boolean(false),
            TypedData::Structure(vec![TypedData::Float32(12.5)]),
        ]);
        assert_eq!(print_value(&st), "{false, {12.5}}");
        assert_eq!(print_value(&TypedData::Unknown(vec![1])), "<unknown>");
    }

    #[test]
    fn sample_hanya_mencatat_angka_untuk_float() {
        assert_eq!(sample(&TypedData::Float32(1.5)).num, Some(1.5));
        assert_eq!(sample(&TypedData::Float64(1.5)).num, Some(1.5));
        // Integer dibandingkan sebagai teks, sama seperti sebelumnya: deadband
        // hanya berlaku untuk pengukuran.
        assert_eq!(sample(&TypedData::Integer(2)).num, None);
        assert_eq!(sample(&TypedData::Boolean(true)).num, None);
    }

    #[test]
    fn referensi_ke_nama_objek_mms() {
        let n = object_name("LD/GGIO1.AnIn1.mag.f", &Fc::Measurand).unwrap();
        assert_eq!((n.domain.as_str(), n.item.as_str()), ("LD", "GGIO1$MX$AnIn1$mag$f"));
        let n = object_name("LD/GGIO1", &Fc::Status).unwrap();
        assert_eq!(n.item, "GGIO1$ST");
        for bad in ["tanpa-slash", "/LN.DO", "LD/"] {
            assert!(object_name(bad, &Fc::Status).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn anggota_dataset_ditampilkan_dengan_fc() {
        assert_eq!(
            member_reference("LD", "XSWI1$ST$Pos$stVal").as_deref(),
            Some("LD/XSWI1.Pos.stVal[ST]")
        );
        assert_eq!(
            member_reference("LD", "MMXU1$MX$PhV").as_deref(),
            Some("LD/MMXU1.PhV[MX]")
        );
        // Tanpa FC bukan anggota data.
        assert_eq!(member_reference("LD", "LLN0$Events"), None);
    }

    #[test]
    fn referensi_dataset_dipecah_saat_dibuat() {
        let r = DataSetReader::new("SIMIED1LD0/LLN0.DS_ST").unwrap();
        assert_eq!((r.domain.as_str(), r.item.as_str()), ("SIMIED1LD0", "LLN0$DS_ST"));
        for bad in ["LD/LLN0", "tanpa-slash", "/LLN0.ds", "LD/.ds", "LD/LLN0."] {
            assert!(DataSetReader::new(bad).is_err(), "{bad:?} harus ditolak");
        }
    }
}
