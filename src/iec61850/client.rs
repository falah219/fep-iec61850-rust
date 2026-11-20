//! Pembungkus tipis di atas `iec61850-mms` (stack IEC 61850 Rust kita sendiri).
//!
//! API-nya sengaja dibuat sama dengan versi libIEC61850 sebelumnya — `Ied`, `Rcb`, `Control`,
//! `plan_enable` — supaya `acquisition.rs`, `browse.rs`, dan handler Kafka tidak perlu berubah
//! bentuk. Yang hilang: tidak ada satu pun blok `unsafe`, tidak ada handle C yang harus
//! di-destroy, dan tidak ada pointer yang harus tetap hidup selama callback.
//!
//! Semua fungsi di sini BLOCKING: setiap request MMS dijalankan lewat `Handle::block_on` di
//! runtime Tokio milik proses. Jangan dipanggil langsung dari task async — sama seperti
//! sebelumnya, pemanggilnya adalah thread per-IED di `acquisition.rs`. Report tetap datang dari
//! thread runtime (dulu: thread penerima libIEC61850), jadi pola kuncinya tidak berubah.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iec61850_model::{
    BitString, ControlModel, FunctionalConstraint as Fc, Quality, Timestamp, Value,
};
use iec61850_mms::client::{Client, ClientConfig};
use iec61850_mms::control::CommandTermination;
use iec61850_mms::ctlclient::{ControlClient, CtlValKind};
use iec61850_mms::osi::OsiAddresses;
use iec61850_mms::rcb::{RcbWrite, RcbValues};
use iec61850_mms::report::opt;
use iec61850_mms::typed::{TypedData, TypedResult};
use iec61850_mms::varattr::{TypeKind, TypeSpec};
use iec61850_mms::{MmsError, ObjectName, Report};
use tokio::runtime::Handle;

use super::reference::{self, MmsName};
use crate::error::{Iec61850Error, MmsKind, Result};

pub struct ConnectParams<'a> {
    pub host: &'a str,
    pub port: i32,
    pub local_ip: Option<&'a str>,
    pub connect_timeout_ms: u32,
    pub request_timeout_ms: u32,
    /// None = parameter OSI default (OSI_PARAMS_SIDE=none)
    pub osi: Option<&'a OsiParams>,
}

/// Sisi mana yang diisi ap_title/ae_qualifier/selector dari iec61850s (env OSI_PARAMS_SIDE).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum OsiSide {
    /// Tidak diubah: default library (perilaku sebelum ini)
    #[default]
    None,
    /// Identitas FEP (calling)
    Local,
    /// Identitas IED tujuan (called)
    Remote,
}

impl OsiSide {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Some(Self::None),
            "local" => Some(Self::Local),
            "remote" => Some(Self::Remote),
            _ => None,
        }
    }
}

/// Default library (sama dengan default kolom di iec61850s).
pub const DEFAULT_P_SELECTOR: [u8; 4] = [0, 0, 0, 1];
pub const DEFAULT_S_SELECTOR: [u8; 2] = [0, 1];
pub const DEFAULT_T_SELECTOR: [u8; 2] = [0, 1];

/// Parameter OSI yang sudah divalidasi. `ap_title` None = AP title default.
#[derive(Debug, Clone, PartialEq)]
pub struct OsiParams {
    pub side: OsiSide,
    pub ap_title: Option<String>,
    pub ae_qualifier: i32,
    pub p_selector: Vec<u8>,
    pub s_selector: Vec<u8>,
    pub t_selector: Vec<u8>,
}

/// `"00 00 00 01"` -> bytes. 1..=`max` byte, tiap byte 2 digit hex dipisah spasi.
pub fn parse_selector(s: &str, max: usize) -> std::result::Result<Vec<u8>, String> {
    let bytes: Option<Vec<u8>> = s
        .split_whitespace()
        .map(|b| {
            let hex = b.len() == 2 && b.bytes().all(|c| c.is_ascii_hexdigit());
            hex.then(|| u8::from_str_radix(b, 16).ok()).flatten()
        })
        .collect();
    match bytes {
        Some(b) if !b.is_empty() && b.len() <= max => Ok(b),
        _ => Err(format!(
            "selector {s:?} harus 1..{max} byte hex 2 digit dipisah spasi"
        )),
    }
}

/// AP title format OID bertitik, minimal 2 komponen: `1.1.999.1`.
pub fn valid_ap_title(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_digit()))
        // Library menolak arc pertama > 2 dan arc kedua >= 40 di bawah arc 0/1,
        // jadi ap_title yang lolos di sini pasti bisa dikodekan.
        && iec61850_mms::osi::encode_oid(s).is_ok()
}

/// Bangun OsiParams dari kolom iec61850s. Nilai tidak valid diganti default; pesan errornya
/// dikembalikan supaya pemanggil bisa log ERROR.
pub fn osi_params(
    side: OsiSide,
    ap_title: &str,
    ae_qualifier: i32,
    p: &str,
    s: &str,
    t: &str,
) -> (Option<OsiParams>, Vec<String>) {
    if side == OsiSide::None {
        return (None, Vec::new());
    }
    let mut errors = Vec::new();
    let mut sel = |name: &str, v: &str, max: usize, default: &[u8]| {
        parse_selector(v, max).unwrap_or_else(|e| {
            errors.push(format!("{name}: {e}, pakai default"));
            default.to_vec()
        })
    };
    let p_selector = sel("p_selector", p, 16, &DEFAULT_P_SELECTOR[..]);
    let s_selector = sel("s_selector", s, 16, &DEFAULT_S_SELECTOR[..]);
    let t_selector = sel("t_selector", t, 4, &DEFAULT_T_SELECTOR[..]);
    let valid_ap = valid_ap_title(ap_title).then(|| ap_title.to_string());
    if valid_ap.is_none() {
        errors.push(format!("ap_title {ap_title:?} tidak valid, pakai default"));
    }
    let params = OsiParams {
        side,
        ap_title: valid_ap,
        ae_qualifier,
        p_selector,
        s_selector,
        t_selector,
    };
    (Some(params), errors)
}

/// OsiParams -> alamat OSI library. Sisi yang tidak dipilih memakai default.
fn osi_addresses(o: &OsiParams) -> OsiAddresses {
    let mut addrs = OsiAddresses::default();
    let side = match o.side {
        OsiSide::Local => &mut addrs.local,
        OsiSide::Remote => &mut addrs.remote,
        // Dipanggil hanya kalau side != None (lihat `Ied::connect`).
        OsiSide::None => return addrs,
    };
    if let Some(ap) = &o.ap_title {
        // Sudah divalidasi `valid_ap_title`; kalau tetap gagal, biarkan default.
        let _ = side.set_ap_title(ap);
        side.ae_qualifier = i64::from(o.ae_qualifier);
    }
    side.p_selector = o.p_selector.clone();
    side.s_selector = o.s_selector.clone();
    side.t_selector = o.t_selector.clone();
    addrs
}

/// Env MMS_MAX_PDU_SIZE (> 0). Tidak diisi = default library.
pub fn max_pdu_from_env() -> Option<u32> {
    std::env::var("MMS_MAX_PDU_SIZE")
        .ok()
        .and_then(|v| v.trim().parse::<u32>().ok())
        .filter(|n| *n > 0)
}

/// Env MMS_FULL_STACK: paksa asosiasi lewat Session/Presentation/ACSE lengkap.
/// Default true — itu yang dilakukan libIEC61850 dan yang diminta IED pihak ketiga.
pub fn full_stack_from_env() -> bool {
    std::env::var("MMS_FULL_STACK")
        .map(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
        .unwrap_or(true)
}

/// Error yang berarti koneksi MMS sudah mati: sesi harus diakhiri lalu reconnect.
pub fn is_connection_error(kind: MmsKind) -> bool {
    kind.is_connection_error()
}

/// Error yang berarti IED MENJAWAB request (ditolak / objek tidak ada): koneksinya hidup.
pub fn is_server_response(kind: MmsKind) -> bool {
    kind.is_server_response()
}

/// Kapan terakhir ada tanda hidup dari IED (request sukses / report masuk).
/// Disentuh dari thread IED dan dari thread yang menerima report.
pub struct Liveness {
    base: Instant,
    last_ms: AtomicU64,
}

impl Default for Liveness {
    fn default() -> Self {
        Self {
            base: Instant::now(),
            last_ms: AtomicU64::new(0),
        }
    }
}

impl Liveness {
    pub fn touch(&self) {
        self.last_ms
            .store(self.base.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// Lama tanpa tanda hidup.
    pub fn idle(&self) -> Duration {
        self.base
            .elapsed()
            .saturating_sub(Duration::from_millis(self.last_ms.load(Ordering::Relaxed)))
    }
}

/// Satu handler report, dipanggil dari thread runtime.
type ReportHandler = Arc<dyn Fn(&Report) + Send + Sync>;

/// Pengarah report ke handler per RCB.
///
/// libIEC61850 menyimpan handler per (RCB, RptID) di dalam koneksi; library kita punya satu
/// callback per klien, jadi pengarahannya di sini. Kunci utamanya RptID karena itu yang dibawa
/// report; kalau RptID tidak dikenal dan cuma ada satu handler, report tetap diantar — ada IED
/// yang mengirim RptID berbeda dari yang diiklankan RCB-nya, dan kalau dijatuhkan di situ
/// seluruh akuisisi diam tanpa pesan error.
#[derive(Default)]
struct ReportRouter {
    by_rpt_id: HashMap<String, ReportHandler>,
    /// RCB -> RptID, supaya uninstall tidak perlu tahu RptID lagi.
    rpt_id_of: HashMap<String, String>,
}

impl ReportRouter {
    fn route(&self, rpt_id: &str) -> Option<ReportHandler> {
        if let Some(h) = self.by_rpt_id.get(rpt_id) {
            return Some(Arc::clone(h));
        }
        (self.by_rpt_id.len() == 1)
            .then(|| self.by_rpt_id.values().next().map(Arc::clone))
            .flatten()
    }
}

/// Koneksi MMS ke satu IED.
pub struct Ied {
    client: Arc<Client>,
    handle: Handle,
    /// Ada request yang gagal karena koneksi mati (klien bisa tetap terlihat hidup).
    lost: AtomicBool,
    alive: Arc<Liveness>,
    router: Arc<Mutex<ReportRouter>>,
    request_timeout: Duration,
}

impl Ied {
    pub fn connect(p: &ConnectParams) -> Result<Self> {
        let handle = Handle::try_current().map_err(|_| {
            Iec61850Error::Other("tidak ada runtime Tokio untuk koneksi MMS".into())
        })?;
        Self::connect_on(p, handle)
    }

    /// Seperti `connect`, tapi runtime-nya diberikan pemanggil (thread per-IED
    /// tidak berjalan di dalam runtime, jadi handle-nya dibawa dari luar).
    pub fn connect_on(p: &ConnectParams, handle: Handle) -> Result<Self> {
        let request_timeout = Duration::from_millis(u64::from(p.request_timeout_ms));
        let mut cfg = ClientConfig::default()
            .with_dial_timeout(Duration::from_millis(u64::from(p.connect_timeout_ms)))
            .with_request_timeout(request_timeout);
        cfg.full_stack = full_stack_from_env();
        if let Some(n) = max_pdu_from_env() {
            cfg = cfg.with_max_pdu_size(n);
        }
        if let Some(o) = p.osi.filter(|o| o.side != OsiSide::None) {
            cfg = cfg.with_osi(osi_addresses(o));
        }
        if let Some(ip) = p
            .local_ip
            .filter(|ip| !ip.is_empty() && *ip != "0.0.0.0")
        {
            let addr: IpAddr = ip.parse().map_err(|_| {
                Iec61850Error::InvalidConfiguration(format!("local_ip bukan alamat IP: {ip}"))
            })?;
            cfg = cfg.with_local_addr(SocketAddr::new(addr, 0));
        }

        let target = format!("{}:{}", p.host, p.port);
        let client = handle
            .block_on(Client::dial(&target, cfg))
            .map_err(|e| Iec61850Error::mms_at(&e, &target))?;

        let router: Arc<Mutex<ReportRouter>> = Arc::default();
        let alive: Arc<Liveness> = Arc::default();
        // Satu callback untuk semua RCB, diarahkan per RptID.
        {
            let router = Arc::clone(&router);
            let alive = Arc::clone(&alive);
            client.on_report(move |r| {
                alive.touch();
                let handler = router
                    .lock()
                    .map(|g| g.route(&r.rpt_id))
                    .unwrap_or_default();
                if let Some(h) = handler {
                    h(&r);
                }
            });
        }
        alive.touch();
        Ok(Self {
            client,
            handle,
            lost: AtomicBool::new(false),
            alive,
            router,
            request_timeout,
        })
    }

    /// Jalankan satu request MMS dan catat hasilnya pada liveness.
    fn run<T, F>(&self, what: &str, f: F) -> Result<T>
    where
        F: std::future::Future<Output = std::result::Result<T, MmsError>>,
    {
        match self.handle.block_on(f) {
            Ok(v) => {
                self.alive.touch();
                Ok(v)
            }
            Err(e) => {
                let err = Iec61850Error::mms_at(&e, what);
                self.note_err(&err);
                Err(err)
            }
        }
    }

    /// Catat hasil satu request: dijawab IED = tanda hidup; error koneksi = sesi mati.
    fn note_err(&self, e: &Iec61850Error) {
        if e.is_server_response() {
            self.alive.touch();
        } else if e.is_connection_lost() {
            self.lost.store(true, Ordering::Relaxed);
        }
    }

    /// Max PDU size hasil negosiasi initiate (nilai yang disetujui IED).
    pub fn max_pdu_size(&self) -> u32 {
        self.client.max_pdu_size()
    }

    pub fn request_timeout(&self) -> Duration {
        self.request_timeout
    }

    /// Semua nama variabel MMS satu LD (GetNameList), format `LN$FC$DO$DA`.
    pub fn logical_device_variables(&self, ld: &str) -> Result<Vec<String>> {
        self.run(ld, self.client.get_name_list(ld))
    }

    /// Nama RCB (BRCB/URCB) di satu LN, dari daftar variabel LD.
    ///
    /// libIEC61850 punya `getLogicalNodeDirectory(ACSI_CLASS_BRCB)`; MMS sendiri tidak punya
    /// service itu — library C pun menyaring GetNameList. Di sini penyaringannya eksplisit.
    pub fn report_control_blocks(&self, ld: &str, ln: &str, buffered: bool) -> Result<Vec<String>> {
        let fc = if buffered { "BR" } else { "RP" };
        let prefix = format!("{ln}${fc}$");
        let mut out: Vec<String> = self
            .logical_device_variables(ld)?
            .into_iter()
            .filter_map(|v| {
                let rest = v.strip_prefix(&prefix)?;
                // `LN$BR$brcb01$RptEna` -> ambil nama RCB saja.
                let name = rest.split('$').next()?;
                (!name.is_empty()).then(|| name.to_string())
            })
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    pub fn is_connected(&self) -> bool {
        !self.lost.load(Ordering::Relaxed) && !self.client.is_closed()
    }

    /// true kalau ada request yang gagal karena koneksi mati: sesi harus diakhiri.
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed) || self.client.is_closed()
    }

    pub fn mark_lost(&self) {
        self.lost.store(true, Ordering::Relaxed);
    }

    pub fn touch(&self) {
        self.alive.touch();
    }

    pub fn idle(&self) -> Duration {
        self.alive.idle()
    }

    /// Untuk handler report (tanda hidup dari thread runtime).
    pub fn liveness(&self) -> Arc<Liveness> {
        Arc::clone(&self.alive)
    }

    /// Cek hidup: baca `reference` [ST]. Ok juga kalau IED menjawab dengan error (mis. objek tidak
    /// ada) karena itu tetap bukti koneksinya hidup. Err = timeout / koneksi mati.
    pub fn probe(&self, reference: &str) -> Result<()> {
        match self.read_object(reference, &Fc::Status) {
            Ok(_) => Ok(()),
            Err(e) if e.is_server_response() => Ok(()),
            Err(e) => Err(e),
        }
    }

    /// Nama Logical Device di IED.
    pub fn logical_devices(&self) -> Result<Vec<String>> {
        self.run("daftar LD", self.client.get_domain_names())
    }

    /// Nama Logical Node di dalam satu LD.
    pub fn logical_nodes(&self, ld: &str) -> Result<Vec<String>> {
        let mut out: Vec<String> = self
            .logical_device_variables(ld)?
            .into_iter()
            .filter_map(|v| v.split('$').next().map(str::to_string))
            .filter(|n| !n.is_empty())
            .collect();
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Nama dataset di satu LD, format ACSI (`LD/LLN0.DS_ST`).
    pub fn datasets(&self, ld: &str) -> Result<Vec<String>> {
        let names = self.run(ld, self.client.get_data_set_names(ld))?;
        Ok(names
            .iter()
            .map(|n| reference::dataset_from_mms(ld, n))
            .collect())
    }

    /// Anggota dataset, contoh `LD/GGIO1.AnIn1.mag.f[MX]`. `ds_ref` contoh `LD/LLN0.Events`.
    pub fn dataset_directory(&self, ds_ref: &str) -> Result<Vec<String>> {
        let n = reference::dataset_to_mms(ds_ref).ok_or_else(|| {
            Iec61850Error::InvalidConfiguration(format!("referensi dataset tidak valid: {ds_ref}"))
        })?;
        let members = self.run(
            ds_ref,
            self.client.get_data_set_directory(&n.domain, &n.item),
        )?;
        Ok(members
            .iter()
            .filter_map(|m| reference::member_text(&m.domain, &m.item))
            .collect())
    }

    /// Tipe (nama child) dari sebuah reference + FC. Dipakai untuk mengambil `stVal`/`q`/`t`
    /// dari struktur.
    pub fn variable_spec(&self, reference: &str, fc: &Fc) -> Result<Spec> {
        let n = mms_name(reference, fc)?;
        let spec = self.run(
            reference,
            self.client
                .get_variable_access_attributes(&n.domain, &n.item),
        )?;
        Ok(Spec(spec))
    }

    /// Baca satu objek (LN+FC, DO, atau DA) dalam satu request MMS.
    pub fn read_object(&self, reference: &str, fc: &Fc) -> Result<TypedData> {
        let n = mms_name(reference, fc)?;
        let name = ObjectName::new(&n.domain, &n.item);
        let mut res = self.run(reference, self.client.read_typed(&[name]))?;
        match res.pop() {
            Some(TypedResult::Success(d)) => Ok(d),
            Some(TypedResult::Failure(code)) => {
                let err = Iec61850Error::Mms {
                    kind: MmsKind::ServerResponse(code),
                    msg: format!(
                        "{reference}: {}",
                        iec61850_mms::errors::data_access_error::name(code)
                    ),
                };
                self.note_err(&err);
                Err(err)
            }
            None => Err(Iec61850Error::Other(format!("{reference}: nilai kosong"))),
        }
    }

    /// Baca beberapa objek dalam satu request. Hasilnya sejajar dengan `refs`;
    /// objek yang ditolak IED jadi `Err` sendiri tanpa menjatuhkan yang lain.
    pub fn read_objects(&self, refs: &[(String, Fc)]) -> Result<Vec<Result<TypedData>>> {
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        let mut names = Vec::with_capacity(refs.len());
        for (r, fc) in refs {
            let n = mms_name(r, fc)?;
            names.push(ObjectName::new(&n.domain, &n.item));
        }
        let what = format!("{} objek mulai {}", refs.len(), refs[0].0);
        let res = self.run(&what, self.client.read_typed(&names))?;
        Ok(refs
            .iter()
            .zip(res)
            .map(|((r, _), v)| match v {
                TypedResult::Success(d) => Ok(d),
                TypedResult::Failure(code) => Err(Iec61850Error::Mms {
                    kind: MmsKind::ServerResponse(code),
                    msg: format!(
                        "{r}: {}",
                        iec61850_mms::errors::data_access_error::name(code)
                    ),
                }),
            })
            .collect())
    }

    /// Tutup asosiasi dengan rapi (Conclude), supaya IED melepas reservasi RCB.
    pub fn close(&self) {
        let _ = self.handle.block_on(self.client.close());
    }
}

impl Drop for Ied {
    fn drop(&mut self) {
        self.close();
    }
}

fn mms_name(reference: &str, fc: &Fc) -> Result<MmsName> {
    reference::to_mms(reference, fc).ok_or_else(|| {
        Iec61850Error::InvalidConfiguration(format!("referensi tidak valid: {reference}"))
    })
}

/// Deskripsi tipe satu variabel MMS.
pub struct Spec(TypeSpec);

/// Salinan struktur tipe (untuk browse).
#[derive(Debug, Clone, PartialEq)]
pub struct SpecNode {
    pub name: String,
    pub ty: SpecType,
    pub children: Vec<SpecNode>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpecType {
    Bool,
    BitString,
    Int,
    Struct,
    Other,
}

impl SpecType {
    fn of(kind: TypeKind) -> Self {
        match kind {
            TypeKind::Structure => Self::Struct,
            TypeKind::Boolean => Self::Bool,
            TypeKind::BitString => Self::BitString,
            TypeKind::Integer | TypeKind::Unsigned => Self::Int,
            _ => Self::Other,
        }
    }
}

impl Spec {
    pub fn tree(&self) -> SpecNode {
        spec_node(&self.0)
    }

    /// Ambil child dari `value` (yang bertipe spec ini). `path` dalam format MMS (`mag$f`).
    pub fn child<'v>(&self, value: &'v TypedData, path: &str) -> Option<&'v TypedData> {
        child_value(&self.0, value, path)
    }
}

fn spec_node(s: &TypeSpec) -> SpecNode {
    SpecNode {
        name: s.name.clone(),
        ty: SpecType::of(s.kind),
        children: s.components.iter().map(spec_node).collect(),
    }
}

/// Telusuri `path` (`mag$f`) di `value`, memakai nama komponen dari `spec`.
///
/// Nama komponen hanya ada di deskripsi tipe, bukan di nilainya: struktur MMS di kabel cuma urutan
/// tanpa nama. Jadi kedua pohon ditelusuri bersamaan.
pub fn child_value<'v>(
    spec: &TypeSpec,
    value: &'v TypedData,
    path: &str,
) -> Option<&'v TypedData> {
    let mut spec = spec;
    let mut value = value;
    for part in path.split('$').filter(|p| !p.is_empty()) {
        let i = spec.components.iter().position(|c| c.name == part)?;
        let members = match value {
            TypedData::Structure(m) | TypedData::Array(m) => m,
            _ => return None,
        };
        value = members.get(i)?;
        spec = spec.components.get(i)?;
    }
    Some(value)
}

/// Nilai untuk ctlVal, dibentuk sesuai tipe yang didefinisikan IED.
pub fn ctl_bool(v: bool) -> Value {
    Value::Bool(v)
}

pub fn ctl_float(v: f32) -> Value {
    Value::Float32(v)
}

pub fn ctl_int32(v: i32) -> Value {
    Value::Int(i64::from(v))
}

/// Tcmd BSC: BIT STRING 2 bit, bit pertama di kabel adalah bit paling berarti
/// (sama dengan `Dbpos`/`Tcmd` libIEC61850: stop=00, lower=01, higher=10).
pub fn ctl_tcmd(v: u8) -> Value {
    let v = v & 0b11;
    Value::BitString(BitString::new(vec![v & 0b10 != 0, v & 0b01 != 0]))
}

/// Isi octet string (mis. EntryID report). None kalau bukan octet string.
pub fn octet_bytes(v: &TypedData) -> Option<Vec<u8>> {
    match v {
        TypedData::OctetString(b) => Some(b.clone()),
        _ => None,
    }
}

/// Nilai integer / unsigned dari satu nilai IED. None untuk tipe lain.
pub fn as_i64(v: &TypedData) -> Option<i64> {
    match v {
        TypedData::Integer(i) => Some(*i),
        TypedData::Unsigned(u) => Some(*u as i64),
        _ => None,
    }
}

/// Dbpos (BIT STRING 2 bit): 0 intermediate, 1 off, 2 on, 3 bad.
pub fn dbpos(v: &TypedData) -> Option<i32> {
    match v {
        TypedData::BitString { bits, .. } => {
            let bit = |i: usize| i32::from(bits.get(i).copied().unwrap_or(false));
            Some((bit(0) << 1) | bit(1))
        }
        _ => None,
    }
}

/// Quality dari atribut `q`.
pub fn quality(v: &TypedData) -> Option<Quality> {
    super::mapper::value_quality(v)
}

/// Jumlah elemen struktur/array (0 untuk tipe dasar).
pub fn element_count(v: &TypedData) -> usize {
    match v {
        TypedData::Structure(m) | TypedData::Array(m) => m.len(),
        _ => 0,
    }
}

/// Tipe dasar nilai (untuk browse fallback: tipe `stVal`).
pub fn spec_type_of(v: &TypedData) -> SpecType {
    match v {
        TypedData::Structure(_) | TypedData::Array(_) => SpecType::Struct,
        TypedData::Boolean(_) => SpecType::Bool,
        TypedData::BitString { .. } => SpecType::BitString,
        TypedData::Integer(_) | TypedData::Unsigned(_) => SpecType::Int,
        _ => SpecType::Other,
    }
}

/// Satu Report Control Block (BRCB `.BR.` / URCB `.RP.`).
pub struct Rcb {
    pub reference: String,
    name: MmsName,
    values: RcbValues,
}

/// Parameter RCB dari DB. `None` = TIDAK ditulis ke IED (pakai setting IED).
#[derive(Debug, Clone, Default)]
pub struct RcbSettings {
    pub dataset: Option<String>,
    pub trg_ops: Option<u8>,
    pub intg_pd_ms: Option<u32>,
    pub buf_tm_ms: Option<u32>,
}

/// Nilai RCB di IED saat ini yang relevan untuk enable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RcbCurrent {
    pub buffered: bool,
    pub dataset: Option<String>,
    pub trg_ops: u8,
    pub intg_pd_ms: u32,
    pub buf_tm_ms: u32,
    pub opt_flds: u16,
    pub has_resv_tms: bool,
    pub resv_tms: i16,
}

/// Elemen yang akan ditulis saat enable. None = tidak ditulis.
#[derive(Debug, Default, PartialEq)]
pub struct EnablePlan {
    pub dataset: Option<String>,
    pub trg_ops: Option<u8>,
    pub intg_pd_ms: Option<u32>,
    pub buf_tm_ms: Option<u32>,
    pub opt_flds: Option<u16>,
    pub resv_tms: Option<i16>,
}

fn changed<T: PartialEq>(want: Option<T>, cur: T) -> Option<T> {
    want.filter(|w| *w != cur)
}

/// Hanya tulis yang BERBEDA dari IED: menulis ulang DatSet dkk. ke BRCB bisa mengosongkan
/// buffer IED, padahal event selama putus justru mau diambil lewat EntryID.
/// OptFlds selalu memuat reason (action), time-stamp (waktu entri), dan entryID (BRCB).
pub fn plan_enable(cur: &RcbCurrent, want: &RcbSettings, resv_tms_secs: i16) -> EnablePlan {
    let mut need = opt::REASON | opt::TIME_STAMP;
    if cur.buffered {
        need |= opt::ENTRY_ID;
    }
    let o = cur.opt_flds | need;
    // ResvTms < 0 = reservasi dari konfigurasi IED, jangan ditimpa
    let resv = cur.buffered && cur.has_resv_tms && cur.resv_tms >= 0 && resv_tms_secs > 0;
    EnablePlan {
        dataset: want
            .dataset
            .clone()
            .filter(|d| cur.dataset.as_deref() != Some(d.as_str())),
        trg_ops: changed(want.trg_ops, cur.trg_ops),
        intg_pd_ms: changed(want.intg_pd_ms, cur.intg_pd_ms),
        buf_tm_ms: changed(want.buf_tm_ms, cur.buf_tm_ms),
        opt_flds: (o != cur.opt_flds).then_some(o),
        resv_tms: changed(resv.then_some(resv_tms_secs), cur.resv_tms),
    }
}

impl Rcb {
    pub fn read(ied: &Ied, reference: &str) -> Result<Self> {
        let name = reference::rcb_to_mms(reference).ok_or_else(|| {
            Iec61850Error::InvalidConfiguration(format!("referensi RCB tidak valid: {reference}"))
        })?;
        let values = ied.run(
            reference,
            ied.client.read_rcb_values(&name.domain, &name.item),
        )?;
        Ok(Self {
            reference: reference.into(),
            name,
            values,
        })
    }

    pub fn is_buffered(&self) -> bool {
        self.values.buffered
    }

    pub fn rpt_ena(&self) -> bool {
        self.values.rpt_ena.unwrap_or(false)
    }

    /// `ConfRev` (0 kalau IED tidak mengirimnya).
    pub fn conf_rev(&self) -> u32 {
        self.values.conf_rev.unwrap_or(0)
    }

    pub fn rpt_id(&self) -> Option<String> {
        self.values.rpt_id.clone()
    }

    /// Dataset yang terpasang di RCB, format ACSI (`LD/LLN0.Events`).
    pub fn dataset(&self) -> Option<String> {
        self.values.data_set_acsi()
    }

    /// Atribut yang gagal dibaca, untuk log saat setup.
    pub fn unread_attributes(&self) -> &[(String, String)] {
        &self.values.failed
    }

    /// Nilai RCB yang dibaca saat `read`.
    pub fn current(&self) -> RcbCurrent {
        RcbCurrent {
            buffered: self.values.buffered,
            dataset: self.dataset(),
            trg_ops: self.values.trg_ops.unwrap_or(0),
            intg_pd_ms: self
                .values
                .intg_pd
                .map_or(0, |d| d.as_millis().min(u128::from(u32::MAX)) as u32),
            buf_tm_ms: self
                .values
                .buf_tm
                .map_or(0, |d| d.as_millis().min(u128::from(u32::MAX)) as u32),
            opt_flds: self.values.opt_flds.unwrap_or(0),
            has_resv_tms: self.values.resv_tms.is_some(),
            resv_tms: self.values.resv_tms.unwrap_or(0),
        }
    }

    /// Pasang handler report untuk RCB ini. Handler dipanggil dari thread runtime.
    ///
    /// Diarahkan lewat RptID yang diiklankan RCB; kalau IED tidak memberi RptID, referensi RCB
    /// yang dipakai — libIEC61850 juga mengirim keduanya ke `installReportHandler`.
    pub fn install_handler<F>(&self, ied: &Ied, handler: F)
    where
        F: Fn(&Report) + Send + Sync + 'static,
    {
        let key = self
            .rpt_id()
            .unwrap_or_else(|| self.name.item.replace('$', "."));
        if let Ok(mut r) = ied.router.lock() {
            r.by_rpt_id.insert(key.clone(), Arc::new(handler));
            r.rpt_id_of.insert(self.reference.clone(), key);
        }
    }

    /// Lepas handler report. Setelah kembali, handler lama tidak dipanggil lagi.
    pub fn uninstall_handler(&self, ied: &Ied) {
        if let Ok(mut r) = ied.router.lock() {
            if let Some(key) = r.rpt_id_of.remove(&self.reference) {
                r.by_rpt_id.remove(&key);
            }
        }
    }

    /// Tulis EntryID (BRCB, sebelum enable): IED mengirim entri buffer SETELAH entri ini.
    pub fn write_entry_id(&self, ied: &Ied, entry_id: &[u8]) -> Result<()> {
        ied.run(
            &format!("{} EntryID", self.reference),
            ied.client
                .write_rcb_entry_id(&self.name.domain, &self.name.item, entry_id),
        )
    }

    pub fn enable(&self, ied: &Ied, s: &RcbSettings, resv_tms_secs: i16) -> Result<()> {
        let plan = plan_enable(&self.current(), s, resv_tms_secs);
        let write = RcbWrite {
            data_set: plan.dataset,
            trg_ops: plan.trg_ops,
            intg_pd: plan.intg_pd_ms.map(u64::from).map(Duration::from_millis),
            buf_tm: plan.buf_tm_ms.map(u64::from).map(Duration::from_millis),
            opt_flds: plan.opt_flds,
            resv_tms: plan.resv_tms,
            // URCB dipesan untuk FEP selama asosiasi hidup.
            resv: (!self.is_buffered()).then_some(true),
            rpt_ena: Some(true),
            ..RcbWrite::new()
        };
        self.write(ied, write)
    }

    pub fn gi(&self, ied: &Ied) -> Result<()> {
        self.write(
            ied,
            RcbWrite {
                gi: Some(true),
                ..RcbWrite::new()
            },
        )
    }

    pub fn disable(&self, ied: &Ied) -> Result<()> {
        self.write(
            ied,
            RcbWrite {
                rpt_ena: Some(false),
                ..RcbWrite::new()
            },
        )
    }

    fn write(&self, ied: &Ied, w: RcbWrite) -> Result<()> {
        let rejected = ied.run(
            &self.reference,
            ied.client
                .write_rcb_values(&self.name.domain, &self.name.item, &w),
        )?;
        if rejected.is_empty() {
            return Ok(());
        }
        // Satu atribut ditolak bukan berarti koneksi bermasalah, tapi RCB belum
        // tentu aktif, jadi tetap error supaya setup dicoba lagi.
        Err(Iec61850Error::Mms {
            kind: MmsKind::ServerResponse(rejected[0].code),
            msg: format!(
                "{}: IED menolak {}",
                self.reference,
                rejected
                    .iter()
                    .map(RcbWriteError_to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        })
    }
}

#[allow(non_snake_case)]
fn RcbWriteError_to_string(e: &iec61850_mms::rcb::RcbWriteError) -> String {
    e.to_string()
}

// Tidak ada lagi polling LastApplError di sini. libIEC61850 hanya menyediakannya lewat getter
// terpisah, jadi FEP harus menunggu 300 ms dan mencocokkan ctlNum sendiri. Library sekarang
// menyatukan AddCause ke dalam jawaban perintah — termasuk yang datang sebagai LastApplError
// sesaat setelah jawaban write — sehingga `operate` sudah mengembalikan sebabnya.

/// LastApplError (dari objek kontrol atau dari koneksi).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ApplError {
    pub ctl_num: u32,
    pub error: i32,
    pub add_cause: i32,
}

impl ApplError {
    fn is_set(&self) -> bool {
        self.error != 0 || self.add_cause != 0
    }
}

/// LastApplError untuk perintah dengan ctlNum `want`: milik objek kontrol dulu, lalu milik koneksi
/// (nama objek di LastApplError IED bisa beda format sehingga tidak tercatat di objek).
pub fn pick_appl_error(object: ApplError, connection: ApplError, want: u8) -> Option<ApplError> {
    [object, connection]
        .into_iter()
        .find(|a| a.is_set() && a.ctl_num == u32::from(want))
}

/// Objek kontrol untuk satu DO kontrol, mis. `LD/CSWI1.Pos`.
pub struct Control {
    inner: ControlClient,
    reference: String,
    handle: Handle,
    /// Penerima CommandTermination; di-subscribe saat dibuat supaya IED yang
    /// menjawab cepat tidak melapor sebelum ada yang mendengar.
    terminations: Mutex<tokio::sync::broadcast::Receiver<CommandTermination>>,
    /// ctlNum yang terakhir dikirim.
    ctl_num: AtomicU8,
    /// LastApplError perintah terakhir yang ditolak (dicocokkan dengan ctlNum).
    last_appl: Mutex<Option<ApplError>>,
    /// Hasil CommandTermination terakhir, untuk `termination_error`.
    last_term: Mutex<Option<CommandTermination>>,
    /// ctlVal SELECT terakhir: Cancel harus membawa nilai yang sama.
    last_ctl_val: Mutex<Value>,
    lost: AtomicBool,
}

impl Control {
    /// Membuat objek kontrol. Membaca ctlModel & tipe ctlVal dari IED (request MMS).
    pub fn create(ied: &Ied, reference: &str) -> Result<Self> {
        let n = reference::control_to_mms(reference).ok_or_else(|| {
            Iec61850Error::InvalidConfiguration(format!(
                "referensi objek kontrol tidak valid: {reference}"
            ))
        })?;
        let terminations = ied.client.subscribe_command_termination();
        let inner = ied
            .handle
            .block_on(ControlClient::create(
                Arc::clone(&ied.client),
                &n.domain,
                &n.item,
            ))
            .map_err(|e| Iec61850Error::mms_at(&e, reference))?;
        Ok(Self {
            inner,
            reference: reference.to_string(),
            handle: ied.handle.clone(),
            terminations: Mutex::new(terminations),
            ctl_num: AtomicU8::new(0),
            last_appl: Mutex::new(None),
            last_term: Mutex::new(None),
            last_ctl_val: Mutex::new(Value::Bool(false)),
            lost: AtomicBool::new(false),
        })
    }

    pub fn control_model(&self) -> ControlModel {
        self.inner.control_model()
    }

    /// Timpa ctlModel hasil baca IED (dari kolom ctl_model di DB).
    pub fn set_control_model(&mut self, m: ControlModel) {
        self.inner.set_control_model(m);
    }

    /// Tipe ctlVal yang didefinisikan IED, supaya nilai perintah dikirim
    /// dengan tipe yang benar (DPC bisa boolean atau Dbpos 2 bit).
    pub fn ctl_val_kind(&self) -> CtlValKind {
        self.inner.ctl_val_kind()
    }

    /// orIdent + orCat (env CONTROL_OR_CAT / override per titik), interlock & synchro check.
    pub fn prepare(
        &mut self,
        or_ident: &str,
        or_cat: i32,
        interlock: bool,
        synchro: bool,
    ) -> Result<()> {
        self.inner.set_originator(or_cat, or_ident.as_bytes());
        self.inner.set_checks(interlock, synchro);
        Ok(())
    }

    /// ctlNum yang dibawa perintah terakhir.
    pub fn ctl_num(&self) -> u8 {
        self.ctl_num.load(Ordering::Relaxed)
    }

    /// ctlNum yang akan dibawa perintah berikutnya: select dan operate direct
    /// menaikkannya, operate SBO dan cancel memakai yang sama. Hanya untuk
    /// baris CONTROL DEBUG — yang benar-benar dikirim ditentukan library.
    pub fn next_ctl_num(&self, increments: bool) -> u8 {
        let cur = self.ctl_num();
        if increments {
            cur.wrapping_add(1)
        } else {
            cur
        }
    }

    /// ctlVal SELECT terakhir. Cancel harus membawa nilai yang sama
    /// (IEC 61850-7-2 §20.5.4), dan payload CANCEL tidak memuat value.
    pub fn last_ctl_val(&self) -> Value {
        self.last_ctl_val.lock().expect("control lock").clone()
    }

    /// SBO normal: select; SBO enhanced: select-with-value; model direct: tidak ada yang perlu
    /// dipilih (Ok tanpa request, seperti sebelumnya).
    pub fn select(&self, value: &Value) -> Result<()> {
        if self.control_model() == ControlModel::StatusOnly {
            return Err("ctlModel status-only, tidak bisa dikontrol".into());
        }
        if !self.inner.needs_select() {
            return Ok(());
        }
        *self.last_appl.lock().expect("control lock") = None;
        *self.last_ctl_val.lock().expect("control lock") = value.clone();
        let out = self
            .handle
            .block_on(self.inner.select(value))
            .map_err(|e| self.mms_error(&e, "select"))?;
        self.ctl_num.store(self.inner.ctl_num(), Ordering::Relaxed);
        if out.accepted {
            Ok(())
        } else {
            Err(self.rejected("select", out.add_cause))
        }
    }

    /// Operate. Ok(true) = enhanced security: panggil `wait_termination` sesudahnya.
    pub fn operate(&self, value: &Value) -> Result<bool> {
        *self.last_appl.lock().expect("control lock") = None;
        *self.last_term.lock().expect("control lock") = None;
        *self.last_ctl_val.lock().expect("control lock") = value.clone();
        let out = self
            .handle
            .block_on(self.inner.operate(value))
            .map_err(|e| self.mms_error(&e, "operate"))?;
        self.ctl_num.store(self.inner.ctl_num(), Ordering::Relaxed);
        if !out.accepted {
            return Err(self.rejected("operate", out.add_cause));
        }
        Ok(out.awaits_termination)
    }

    /// Cancel: ctlNum & ctlVal sama dengan SELECT terakhir.
    pub fn cancel(&self, value: &Value) -> Result<()> {
        let out = self
            .handle
            .block_on(self.inner.cancel(value))
            .map_err(|e| self.mms_error(&e, "cancel"))?;
        if out.accepted {
            Ok(())
        } else {
            Err(self.rejected("cancel", out.add_cause))
        }
    }

    /// Tunggu CommandTermination (maks `wait`). Some(true) = positif, Some(false) = negatif,
    /// None = tidak datang.
    pub fn wait_termination(&self, wait: Duration) -> Option<bool> {
        let mut rx = self.terminations.lock().ok()?;
        let term = self.handle.block_on(self.inner.wait_termination(&mut rx, wait))?;
        let positive = term.positive;
        *self.last_term.lock().expect("control lock") = Some(term);
        Some(positive)
    }

    /// Error untuk CommandTermination negatif (pakai LastApplError-nya).
    pub fn termination_error(&self) -> Iec61850Error {
        let term = self.last_term.lock().expect("control lock").clone();
        let detail = term.map_or_else(
            || "LastApplError tidak diterima".to_string(),
            |t| {
                format!(
                    "{}, ctlNum={}",
                    super::traffic::appl_error(t.error, t.add_cause.code()),
                    t.ctl_num.unwrap_or_else(|| u32::from(self.ctl_num()))
                )
            },
        );
        Iec61850Error::Other(format!("CommandTermination- gagal: ditolak IED ({detail})"))
    }

    /// AddCause dari LastApplError perintah terakhir yang ditolak (ctlNum sama). 0 = tidak diterima.
    pub fn add_cause(&self) -> i32 {
        self.last_appl
            .lock()
            .expect("control lock")
            .map_or(0, |a| a.add_cause)
    }

    /// true kalau perintah terakhir gagal karena koneksi mati.
    pub fn connection_lost(&self) -> bool {
        self.lost.load(Ordering::Relaxed)
    }

    /// Perintah dijawab IED dengan penolakan: AddCause-nya sudah ada di jawaban,
    /// jadi tidak perlu menunggu LastApplError lagi.
    fn rejected(&self, what: &str, cause: iec61850_model::AddCause) -> Iec61850Error {
        let appl = ApplError {
            ctl_num: u32::from(self.ctl_num()),
            error: 1,
            add_cause: cause.code(),
        };
        *self.last_appl.lock().expect("control lock") = Some(appl);
        Iec61850Error::Other(format!(
            "{what} gagal: ditolak IED ({}, ctlNum={})",
            super::traffic::appl_error(appl.error, appl.add_cause),
            appl.ctl_num
        ))
    }

    /// Perintah gagal di tingkat MMS (timeout, koneksi putus, objek tidak ada).
    fn mms_error(&self, e: &MmsError, what: &str) -> Iec61850Error {
        let err = Iec61850Error::mms_at(e, &format!("{what} {}", self.reference));
        if err.is_connection_lost() {
            self.lost.store(true, Ordering::Relaxed);
        }
        err
    }
}

/// Nama FC, contoh `MX`.
pub fn fc_name(fc: &Fc) -> String {
    fc.as_str().to_string()
}

/// Teks ctl_model di DB -> ControlModel.
pub fn control_model_from_str(s: &str) -> Option<ControlModel> {
    Some(match s {
        "status-only" => ControlModel::StatusOnly,
        "direct-with-normal-security" => ControlModel::DirectNormal,
        "sbo-with-normal-security" => ControlModel::SboNormal,
        "direct-with-enhanced-security" => ControlModel::DirectEnhanced,
        "sbo-with-enhanced-security" => ControlModel::SboEnhanced,
        _ => return None,
    })
}

/// Waktu dari atribut `t` dalam ms epoch, atau None kalau IED belum punya jam.
pub fn time_of(v: &TypedData) -> Option<Timestamp> {
    super::mapper::value_time(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_mms::osi::{DEFAULT_PSEL, DEFAULT_SSEL, DEFAULT_TSEL};
    use iec61850_mms::report::reason;

    #[test]
    fn last_appl_error_sesuai_ctl_num() {
        let a = |ctl_num, error, add_cause| ApplError {
            ctl_num,
            error,
            add_cause,
        };
        let none = a(0, 0, 0);
        // dari objek kontrol, ctlNum sama
        assert_eq!(pick_appl_error(a(5, 1, 1), none, 5), Some(a(5, 1, 1)));
        // objek tidak terisi (nama objek beda format) -> level koneksi dengan ctlNum sama
        assert_eq!(pick_appl_error(none, a(5, 1, 10), 5), Some(a(5, 1, 10)));
        // ctlNum lain = milik perintah lain -> tidak dipakai
        assert_eq!(pick_appl_error(a(4, 1, 1), a(3, 1, 2), 5), None);
        // objek beda ctlNum tapi koneksi cocok -> koneksi
        assert_eq!(pick_appl_error(a(4, 1, 1), a(5, 1, 18), 5), Some(a(5, 1, 18)));
        // belum ada LastApplError
        assert_eq!(pick_appl_error(none, none, 5), None);
    }

    #[test]
    fn klasifikasi_error() {
        assert!(is_connection_error(MmsKind::ConnectionLost));
        assert!(is_connection_error(MmsKind::NotConnected));
        // timeout bukan bukti putus (bisa IED lambat) -> ditangani liveness
        assert!(!is_connection_error(MmsKind::Timeout));
        let missing =
            MmsKind::ServerResponse(iec61850_mms::errors::data_access_error::OBJECT_NON_EXISTENT);
        assert!(!is_connection_error(missing));
        // IED menjawab -> koneksi hidup
        assert!(is_server_response(missing));
        assert!(is_server_response(MmsKind::ServerResponse(
            iec61850_mms::errors::data_access_error::OBJECT_ACCESS_DENIED
        )));
        assert!(!is_server_response(MmsKind::Timeout));
        assert!(!is_server_response(MmsKind::ConnectionLost));
    }

    #[test]
    fn liveness_idle_dan_touch() {
        let l = Liveness::default();
        std::thread::sleep(Duration::from_millis(60));
        assert!(l.idle() >= Duration::from_millis(50));
        l.touch();
        assert!(l.idle() < Duration::from_millis(50));
        // disentuh dari thread lain (handler report)
        let l = Arc::new(l);
        std::thread::sleep(Duration::from_millis(60));
        let l2 = Arc::clone(&l);
        std::thread::spawn(move || l2.touch()).join().unwrap();
        assert!(l.idle() < Duration::from_millis(50));
    }

    #[test]
    fn selector_hex() {
        assert_eq!(parse_selector("00 00 00 01", 16), Ok(vec![0, 0, 0, 1]));
        assert_eq!(parse_selector("aB ff", 4), Ok(vec![0xab, 0xff]));
        assert!(parse_selector("", 4).is_err());
        assert!(parse_selector("0001", 4).is_err()); // tanpa spasi
        assert!(parse_selector("0g 01", 4).is_err());
        assert!(parse_selector("+1 01", 4).is_err());
        assert!(parse_selector("00 01 02 03 04", 4).is_err()); // T-selector maks 4 byte
    }

    #[test]
    fn ap_title() {
        assert!(valid_ap_title("1.1.999.1"));
        assert!(!valid_ap_title("1"));
        assert!(!valid_ap_title("1..2"));
        assert!(!valid_ap_title("1.a.2"));
        // Arc pertama > 2 tidak bisa dikodekan sebagai OID, jadi ditolak di sini
        // dan bukan diam-diam dipakai.
        assert!(!valid_ap_title("3.1.1"));
    }

    #[test]
    fn sisi_osi() {
        assert_eq!(OsiSide::parse(""), Some(OsiSide::None));
        assert_eq!(OsiSide::parse("Remote"), Some(OsiSide::Remote));
        assert_eq!(OsiSide::parse(" local "), Some(OsiSide::Local));
        assert_eq!(OsiSide::parse("both"), None);
    }

    #[test]
    fn parameter_osi() {
        // none = perilaku lama, kolom tidak dibaca sama sekali
        assert_eq!(
            osi_params(OsiSide::None, "x", 1, "x", "x", "x"),
            (None, vec![])
        );

        let (p, err) = osi_params(OsiSide::Remote, "1.1.999.1", 12, "00 00 00 02", "00 01", "00 01");
        assert!(err.is_empty());
        let p = p.unwrap();
        assert_eq!(
            (p.ap_title.as_deref(), p.ae_qualifier, p.p_selector.clone()),
            (Some("1.1.999.1"), 12, vec![0, 0, 0, 2])
        );

        // selector & ap_title rusak -> default + pesan error (untuk log ERROR)
        let (bad, err) = osi_params(OsiSide::Local, "abc", 12, "zz", "00 01", "00 01 02 03 04");
        let bad = bad.unwrap();
        assert_eq!(err.len(), 3);
        assert_eq!(bad.ap_title, None);
        assert_eq!(bad.p_selector, DEFAULT_P_SELECTOR.to_vec());
        assert_eq!(bad.t_selector, DEFAULT_T_SELECTOR.to_vec());
    }

    #[test]
    fn alamat_osi_mengisi_sisi_yang_dipilih() {
        let (remote, _) = osi_params(
            OsiSide::Remote,
            "1.3.9999.13",
            23,
            "00 00 00 02",
            "00 05",
            "00 06",
        );
        let a = osi_addresses(&remote.unwrap());
        assert_eq!(a.remote.ap_title_dotted(), "1.3.9999.13");
        assert_eq!(a.remote.ae_qualifier, 23);
        assert_eq!(a.remote.p_selector, vec![0, 0, 0, 2]);
        assert_eq!(a.remote.s_selector, vec![0, 5]);
        assert_eq!(a.remote.t_selector, vec![0, 6]);
        // Sisi lain tidak disentuh.
        assert_eq!(a.local.p_selector, DEFAULT_PSEL);
        assert_eq!(a.local.s_selector, DEFAULT_SSEL);
        assert_eq!(a.local.t_selector, DEFAULT_TSEL);
        assert_eq!(a.local.ap_title_dotted(), "1.1.1.999");

        // ap_title tidak valid -> default, tapi selector tetap dipakai.
        let (local, _) = osi_params(OsiSide::Local, "abc", 7, "00 00 00 09", "00 01", "00 01");
        let a = osi_addresses(&local.unwrap());
        assert_eq!(a.local.ap_title_dotted(), "1.1.1.999");
        assert_eq!(a.local.ae_qualifier, 12, "ae_qualifier ikut default");
        assert_eq!(a.local.p_selector, vec![0, 0, 0, 9]);
    }

    #[test]
    fn nilai_ctl_val() {
        assert_eq!(ctl_bool(true), Value::Bool(true));
        assert_eq!(ctl_int32(-5), Value::Int(-5));
        assert_eq!(ctl_float(1.5), Value::Float32(1.5));
        // Tcmd: stop=00, lower=01, higher=10 (bit pertama paling berarti).
        assert_eq!(ctl_tcmd(0), Value::BitString(BitString::new(vec![false, false])));
        assert_eq!(ctl_tcmd(1), Value::BitString(BitString::new(vec![false, true])));
        assert_eq!(ctl_tcmd(2), Value::BitString(BitString::new(vec![true, false])));
    }

    #[test]
    fn nilai_dari_ied() {
        assert_eq!(as_i64(&TypedData::Integer(-3)), Some(-3));
        assert_eq!(as_i64(&TypedData::Unsigned(7)), Some(7));
        assert_eq!(as_i64(&TypedData::Boolean(true)), None);

        let off = TypedData::BitString {
            raw: vec![],
            bits: vec![false, true],
        };
        assert_eq!(dbpos(&off), Some(1));
        let on = TypedData::BitString {
            raw: vec![],
            bits: vec![true, false],
        };
        assert_eq!(dbpos(&on), Some(2));
        assert_eq!(dbpos(&TypedData::Boolean(true)), None);

        assert_eq!(octet_bytes(&TypedData::OctetString(vec![1, 2])), Some(vec![1, 2]));
        assert_eq!(octet_bytes(&TypedData::Boolean(true)), None);

        let st = TypedData::Structure(vec![TypedData::Boolean(true), TypedData::Integer(1)]);
        assert_eq!(element_count(&st), 2);
        assert_eq!(element_count(&TypedData::Boolean(true)), 0);
        assert_eq!(spec_type_of(&st), SpecType::Struct);
        assert_eq!(spec_type_of(&TypedData::Boolean(true)), SpecType::Bool);
        assert_eq!(spec_type_of(&on), SpecType::BitString);
        assert_eq!(spec_type_of(&TypedData::Integer(1)), SpecType::Int);
        assert_eq!(spec_type_of(&TypedData::Float32(1.0)), SpecType::Other);
    }

    /// Nama komponen hanya ada di deskripsi tipe, jadi penelusuran `mag$f`
    /// harus menyusuri kedua pohon bersamaan.
    #[test]
    fn telusuri_anak_struktur() {
        let spec = TypeSpec::structure(vec![
            TypeSpec::leaf(TypeKind::Boolean, 0).named("stVal"),
            TypeSpec::leaf(TypeKind::BitString, 13).named("q"),
            TypeSpec::structure(vec![
                TypeSpec::leaf(TypeKind::Float, 32).named("f"),
                TypeSpec::leaf(TypeKind::Integer, 32).named("i"),
            ])
            .named("mag"),
        ])
        .named("AnIn1");
        let value = TypedData::Structure(vec![
            TypedData::Boolean(true),
            TypedData::BitString {
                raw: vec![],
                bits: vec![false, true],
            },
            TypedData::Structure(vec![TypedData::Float32(12.5), TypedData::Integer(12)]),
        ]);

        assert_eq!(
            child_value(&spec, &value, "stVal"),
            Some(&TypedData::Boolean(true))
        );
        assert_eq!(
            child_value(&spec, &value, "mag$f"),
            Some(&TypedData::Float32(12.5))
        );
        assert_eq!(
            child_value(&spec, &value, "mag$i"),
            Some(&TypedData::Integer(12))
        );
        // Path kosong = nilai itu sendiri.
        assert_eq!(child_value(&spec, &value, ""), Some(&value));
        // Komponen tidak ada, atau menembus daun.
        assert_eq!(child_value(&spec, &value, "tidakAda"), None);
        assert_eq!(child_value(&spec, &value, "stVal$x"), None);
        assert_eq!(child_value(&spec, &value, "mag$f$x"), None);
    }

    #[test]
    fn pohon_spec_untuk_browse() {
        let spec = TypeSpec::structure(vec![
            TypeSpec::leaf(TypeKind::Boolean, 0).named("stVal"),
            TypeSpec::structure(vec![TypeSpec::leaf(TypeKind::Float, 32).named("f")]).named("mag"),
        ])
        .named("X");
        let tree = Spec(spec).tree();
        assert_eq!(tree.name, "X");
        assert_eq!(tree.ty, SpecType::Struct);
        assert_eq!(tree.children.len(), 2);
        assert_eq!(tree.children[0].name, "stVal");
        assert_eq!(tree.children[0].ty, SpecType::Bool);
        assert_eq!(tree.children[1].children[0].name, "f");
        assert_eq!(tree.children[1].children[0].ty, SpecType::Other);
    }

    fn opt_wajib(buffered: bool) -> u16 {
        let mut o = opt::REASON | opt::TIME_STAMP;
        if buffered {
            o |= opt::ENTRY_ID;
        }
        o
    }

    #[test]
    fn rencana_enable_hanya_yang_berubah() {
        let trg = reason::DATA_CHANGE | reason::QUALITY_CHANGE | reason::INTEGRITY | reason::GI;
        let cur = RcbCurrent {
            buffered: true,
            dataset: Some("LD/LLN0.Events".into()),
            trg_ops: trg,
            intg_pd_ms: 5000,
            buf_tm_ms: 100,
            opt_flds: opt_wajib(true),
            has_resv_tms: true,
            resv_tms: 60,
        };
        // Semua sudah sama dengan IED -> tidak ada elemen yang ditulis (buffer BRCB aman)
        let same = RcbSettings {
            dataset: Some("LD/LLN0.Events".into()),
            trg_ops: Some(trg),
            intg_pd_ms: Some(5000),
            buf_tm_ms: None,
        };
        assert_eq!(plan_enable(&cur, &same, 60), EnablePlan::default());

        let other_trg = reason::DATA_CHANGE | reason::GI;
        let want = RcbSettings {
            dataset: Some("LD/LLN0.Other".into()),
            trg_ops: Some(other_trg),
            intg_pd_ms: None,
            buf_tm_ms: Some(200),
        };
        let plan = plan_enable(
            &RcbCurrent {
                opt_flds: 0,
                resv_tms: 0,
                ..cur.clone()
            },
            &want,
            60,
        );
        assert_eq!(plan.dataset.as_deref(), Some("LD/LLN0.Other"));
        assert_eq!(
            (plan.trg_ops, plan.intg_pd_ms, plan.buf_tm_ms),
            (Some(other_trg), None, Some(200))
        );
        assert_eq!(plan.opt_flds, Some(opt_wajib(true)));
        assert_eq!(plan.resv_tms, Some(60));

        // ResvTms tidak ada di IED / -1 (dari konfigurasi) / env 0 -> tidak ditulis
        assert_eq!(
            plan_enable(
                &RcbCurrent {
                    has_resv_tms: false,
                    resv_tms: 0,
                    ..cur.clone()
                },
                &same,
                60
            )
            .resv_tms,
            None
        );
        assert_eq!(
            plan_enable(
                &RcbCurrent {
                    resv_tms: -1,
                    ..cur.clone()
                },
                &same,
                60
            )
            .resv_tms,
            None
        );
        assert_eq!(
            plan_enable(
                &RcbCurrent {
                    resv_tms: 0,
                    ..cur.clone()
                },
                &same,
                0
            )
            .resv_tms,
            None
        );

        // URCB: tanpa entryID & ResvTms
        let urcb = RcbCurrent {
            buffered: false,
            opt_flds: 0,
            ..cur
        };
        let plan = plan_enable(&urcb, &same, 60);
        assert_eq!((plan.opt_flds, plan.resv_tms), (Some(opt_wajib(false)), None));
    }

    #[test]
    fn opt_flds_wajib_tidak_menghapus_milik_ied() {
        // IED sudah mengirim DataSet & ConfRev: itu harus tetap ada setelah
        // FEP menambahkan yang dibutuhkannya.
        let cur = RcbCurrent {
            buffered: true,
            opt_flds: opt::DATA_SET | opt::CONF_REV,
            ..Default::default()
        };
        let plan = plan_enable(&cur, &RcbSettings::default(), 0);
        let o = plan.opt_flds.expect("harus ditulis karena belum lengkap");
        assert_eq!(o & opt::DATA_SET, opt::DATA_SET);
        assert_eq!(o & opt::CONF_REV, opt::CONF_REV);
        assert_eq!(o & opt_wajib(true), opt_wajib(true));
    }

    #[test]
    fn model_kontrol_dari_teks_db() {
        assert_eq!(
            control_model_from_str("sbo-with-enhanced-security"),
            Some(ControlModel::SboEnhanced)
        );
        assert_eq!(
            control_model_from_str("direct-with-normal-security"),
            Some(ControlModel::DirectNormal)
        );
        assert_eq!(control_model_from_str("status-only"), Some(ControlModel::StatusOnly));
        assert_eq!(control_model_from_str("xyz"), None);
    }

    #[test]
    fn nama_fc_terbaca() {
        assert_eq!(fc_name(&Fc::Measurand), "MX");
        assert_eq!(fc_name(&Fc::Status), "ST");
    }

    #[test]
    fn router_report_mengarah_per_rpt_id() {
        use std::sync::atomic::AtomicUsize;
        let mut r = ReportRouter::default();
        let a = Arc::new(AtomicUsize::new(0));
        let b = Arc::new(AtomicUsize::new(0));
        let (ca, cb) = (Arc::clone(&a), Arc::clone(&b));
        r.by_rpt_id
            .insert("A".into(), Arc::new(move |_: &Report| {
                ca.fetch_add(1, Ordering::Relaxed);
            }));
        r.route("A").expect("handler A")(&Report::default());
        assert_eq!(a.load(Ordering::Relaxed), 1);

        // Satu handler: RptID tak dikenal tetap diantar, karena ada IED yang
        // mengirim RptID berbeda dari yang diiklankan RCB-nya.
        r.route("tidak-dikenal").expect("satu-satunya handler")(&Report::default());
        assert_eq!(a.load(Ordering::Relaxed), 2);

        // Dua handler: RptID tak dikenal tidak boleh ditebak.
        r.by_rpt_id
            .insert("B".into(), Arc::new(move |_: &Report| {
                cb.fetch_add(1, Ordering::Relaxed);
            }));
        assert!(r.route("tidak-dikenal").is_none());
        r.route("B").expect("handler B")(&Report::default());
        assert_eq!((a.load(Ordering::Relaxed), b.load(Ordering::Relaxed)), (2, 1));
    }
}
