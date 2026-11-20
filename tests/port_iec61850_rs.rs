//! Uji jalur yang ditulis ulang saat pindah dari libIEC61850 ke `iec61850-rs`, melawan server MMS
//! sungguhan (bukan mock): koneksi, browse, baca, RCB + report, dan kontrol.
//!
//! Pola threading-nya sama dengan produksi: server jalan di runtime Tokio, klien FEP jalan di
//! thread OS terpisah dan memanggil fungsi blocking `iec61850::client` lewat handle runtime itu.
//! Report datang dari thread runtime — tempat yang dulu diisi thread penerima libIEC61850.
//!
//! Karena itu test di sini memakai runtime MULTI-THREAD. Dengan runtime current-thread (default
//! `#[tokio::test]`) test akan menggantung: thread IED menunggu `Handle::block_on`, sementara
//! satu-satunya thread runtime menunggu thread IED selesai.

use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iec61850_mms::client::{Client, ClientConfig};
use iec61850_mms::report::{opt, reason};
use iec61850_mms::reportmgr::ReportControl;
use iec61850_mms::server::{Server, ServerConfig};
use iec61850_mms::ObjectName;
use iec61850_model::{
    cdc, ApplyError, ControlModel, ControlObject, DataSet, FunctionalConstraint as Fc,
    LogicalDevice, LogicalNode, Server as ModelServer, Validity,
};

use fep_iec61850::iec61850::client::{
    control_model_from_str, ctl_bool, Control, Ied, Rcb, RcbSettings,
};
use fep_iec61850::iec61850::mapper::{quality_group, reason_action, trg_ops_text, value_to_json};
use fep_iec61850::iec61850::reference;

/// Model IED uji: satu breaker yang bisa dikontrol (sbo-with-enhanced-security) dan satu
/// pengukuran, plus dataset & BRCB seperti konfigurasi lapangan.
fn model() -> (Arc<ModelServer>, Arc<AtomicI64>) {
    let srv = ModelServer::new("UJI");
    let pos = cdc::dpc("Pos", 1);
    let st_val = pos.attr("stVal").expect("stVal");
    let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(pos);
    let mmxu = LogicalNode::new("MMXU1", "MMXU").with_do(cdc::mv("Hz", 50.0));
    srv.add_logical_device(
        LogicalDevice::new("UJILD0")
            .with_ln(xcbr)
            .with_ln(mmxu)
            .with_ln(LogicalNode::new("LLN0", "LLN0")),
    );

    let applied = Arc::new(AtomicI64::new(0));
    let a = Arc::clone(&applied);
    srv.add_control(
        ControlObject::new("UJILD0/XCBR1.Pos", ControlModel::SboEnhanced).with_apply(move |cmd| {
            let v = if cmd.ctl_val.as_bool().unwrap_or(false) {
                2
            } else {
                1
            };
            a.store(v, Ordering::SeqCst);
            st_val.set(iec61850_model::Value::Int(v)).map_err(|e| ApplyError(e.to_string()))
        }),
    );
    (srv, applied)
}

async fn start() -> (Arc<Server>, String, Arc<ModelServer>, Arc<AtomicI64>) {
    let (m, applied) = model();
    let ds = DataSet::build(
        "DS_ST",
        &m,
        &[
            ("UJILD0/XCBR1.Pos.stVal", Some(Fc::Status)),
            ("UJILD0/XCBR1.Pos.q", Some(Fc::Status)),
            ("UJILD0/MMXU1.Hz.mag.f", None),
        ],
    );
    let listener = Server::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr").to_string();
    let srv = Server::new(ServerConfig::new(Arc::clone(&m)));
    srv.add_report_control(
        ReportControl::new("UJILD0", "LLN0$BR$brcb01", ds)
            .with_conf_rev(1)
            .with_trg_ops(reason::DATA_CHANGE | reason::QUALITY_CHANGE | reason::GI)
            .with_integrity_period(Duration::from_secs(30))
            .with_buf_time(Duration::from_millis(20)),
    );
    let s = Arc::clone(&srv);
    tokio::spawn(async move {
        let _ = s.serve(listener).await;
    });
    (srv, addr, m, applied)
}

/// Jalankan kerja FEP di thread OS terpisah, seperti `run_ied` di produksi.
fn on_ied_thread<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> std::thread::JoinHandle<T> {
    std::thread::spawn(f)
}

fn connect(addr: &str, handle: tokio::runtime::Handle) -> Ied {
    let (host, port) = addr.rsplit_once(':').expect("host:port");
    let port: i32 = port.parse().expect("port");
    Ied::connect_on(
        &fep_iec61850::iec61850::client::ConnectParams {
            host,
            port,
            local_ip: None,
            connect_timeout_ms: 5_000,
            request_timeout_ms: 5_000,
            osi: None,
        },
        handle,
    )
    .expect("konek MMS")
}

/// Browse: LD, LN, dataset, anggota dataset, dan RCB — semuanya lewat terjemahan
/// referensi ACSI <-> MMS yang dulu dikerjakan libIEC61850.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn browse_dan_baca_lewat_klien_fep() {
    let (srv, addr, _m, _) = start().await;
    let handle = tokio::runtime::Handle::current();
    let a = addr.clone();

    let out = on_ied_thread(move || {
        let ied = connect(&a, handle);
        let pdu = ied.max_pdu_size();
        let lds = ied.logical_devices().expect("daftar LD");
        let lns = ied.logical_nodes("UJILD0").expect("daftar LN");
        let sets = ied.datasets("UJILD0").expect("daftar dataset");
        let members = ied
            .dataset_directory("UJILD0/LLN0.DS_ST")
            .expect("anggota dataset");
        let rcbs = ied
            .report_control_blocks("UJILD0", "LLN0", true)
            .expect("daftar BRCB");
        // Baca satu nilai lewat referensi ACSI.
        let hz = ied
            .read_object("UJILD0/MMXU1.Hz.mag.f", &Fc::Measurand)
            .expect("baca Hz");
        (pdu, lds, lns, sets, members, rcbs, hz)
    })
    .join()
    .expect("thread IED");

    let (pdu, lds, lns, sets, members, rcbs, hz) = out;
    assert!(pdu > 0, "max PDU hasil negosiasi harus terbaca");
    assert!(lds.contains(&"UJILD0".to_string()), "{lds:?}");
    for ln in ["XCBR1", "MMXU1", "LLN0"] {
        assert!(lns.contains(&ln.to_string()), "{ln} tidak ada di {lns:?}");
    }
    assert_eq!(sets, vec!["UJILD0/LLN0.DS_ST".to_string()]);
    assert_eq!(
        members,
        vec![
            "UJILD0/XCBR1.Pos.stVal[ST]".to_string(),
            "UJILD0/XCBR1.Pos.q[ST]".to_string(),
            "UJILD0/MMXU1.Hz.mag.f[MX]".to_string(),
        ],
        "anggota dataset harus urut & ber-FC, format sama dengan sebelumnya"
    );
    assert_eq!(rcbs, vec!["brcb01".to_string()]);
    assert_eq!(value_to_json(&hz, "MV"), serde_json::json!(50.0));

    srv.close();
}

/// RCB: baca setelannya, aktifkan, lalu terima report saat nilai berubah — termasuk
/// reason-for-inclusion yang dipetakan ke `action`, dan pemasangan nilai ke anggota
/// dataset yang benar.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rcb_aktif_dan_report_masuk() {
    let (srv, addr, m, _) = start().await;
    let handle = tokio::runtime::Handle::current();
    let a = addr.clone();
    let model = Arc::clone(&m);

    let got: Arc<Mutex<Vec<(usize, String, u8)>>> = Arc::default();
    let seen = Arc::clone(&got);

    let probe = on_ied_thread(move || {
        let ied = connect(&a, handle);
        let rcb = Rcb::read(&ied, "UJILD0/LLN0.BR.brcb01").expect("baca RCB");

        // Setelan yang dibaca dari IED, dipakai `plan_enable`.
        let cur = rcb.current();
        assert!(rcb.is_buffered(), "brcb01 harus buffered");
        assert_eq!(cur.dataset.as_deref(), Some("UJILD0/LLN0.DS_ST"));
        assert_eq!(
            trg_ops_text(cur.trg_ops),
            "dchg,qchg,gi",
            "trg_ops terbaca sebagai teks kolom DB"
        );
        assert_eq!(cur.intg_pd_ms, 30_000);
        assert_eq!(cur.buf_tm_ms, 20);
        assert!(
            cur.opt_flds & (opt::REASON | opt::TIME_STAMP | opt::ENTRY_ID) != 0,
            "IED mengiklankan OptFlds"
        );
        assert!(rcb.unread_attributes().is_empty(), "{:?}", rcb.unread_attributes());

        // Handler report: catat (indeks anggota, nilai JSON, reason).
        let sink = Arc::clone(&seen);
        rcb.install_handler(&ied, move |report| {
            let mut v = sink.lock().expect("lock");
            for (i, value, r) in report.included() {
                v.push((i, value_to_json(value, "DPC").to_string(), r));
            }
        });

        // Aktifkan dengan setelan dari DB; dataset tidak ditulis karena sudah sama.
        let want = RcbSettings {
            dataset: Some("UJILD0/LLN0.DS_ST".into()),
            trg_ops: Some(reason::DATA_CHANGE | reason::QUALITY_CHANGE | reason::GI),
            intg_pd_ms: Some(30_000),
            buf_tm_ms: None,
        };
        rcb.enable(&ied, &want, 60).expect("aktifkan RCB");

        // GI: semua anggota dilaporkan sekarang.
        rcb.gi(&ied).expect("GI");
        std::thread::sleep(Duration::from_millis(400));
        let after_gi = seen.lock().expect("lock").len();

        // Perubahan nilai: hanya anggota yang berubah yang masuk.
        model
            .write("UJILD0/MMXU1.Hz.mag.f", 49.5f32)
            .expect("ubah Hz");
        std::thread::sleep(Duration::from_millis(500));

        // `ied` di-drop di sini: asosiasi ditutup dengan rapi.
        after_gi
    })
    .join()
    .expect("thread IED");

    assert!(probe >= 3, "GI harus melaporkan semua anggota, dapat {probe}");
    let all = got.lock().expect("lock").clone();
    // Anggota 2 = MMXU1.Hz.mag.f: harus muncul sebagai perubahan data setelah GI.
    let change = all
        .iter()
        .skip(probe)
        .find(|(i, _, _)| *i == 2)
        .unwrap_or_else(|| panic!("perubahan Hz tidak dilaporkan; isi report: {all:?}"));
    assert_eq!(
        reason_action(change.2),
        Some("DATA_CHANGE"),
        "reason report harus dchg"
    );
    // Indeksnya anggota dataset, bukan urutan nilai dalam report.
    assert_eq!(change.1, "49.5");

    srv.close();
}

/// Kontrol enhanced-security lengkap: ctlModel dibaca dari IED, SELECT, OPERATE, lalu
/// CommandTermination ditunggu — jalur yang dulu memakai callback C.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn kontrol_sbo_enhanced_sampai_termination() {
    let (srv, addr, _m, applied) = start().await;
    let handle = tokio::runtime::Handle::current();
    let a = addr.clone();
    let done = Arc::clone(&applied);

    let out = on_ied_thread(move || {
        let ied = connect(&a, handle);
        let mut ctl = Control::create(&ied, "UJILD0/XCBR1.Pos").expect("objek kontrol");
        // ctlModel datang dari IED, bukan tebakan.
        assert_eq!(ctl.control_model(), ControlModel::SboEnhanced);
        ctl.prepare("penguji", 2, false, false).expect("origin");

        let close = ctl_bool(true);
        ctl.select(&close).expect("SELECT");
        let ctl_num = ctl.ctl_num();
        let awaits = ctl.operate(&close).expect("OPERATE");
        assert!(awaits, "enhanced security menunggu CommandTermination");
        assert_eq!(ctl.ctl_num(), ctl_num, "OPERATE memakai ctlNum SELECT");

        let positive = ctl.wait_termination(Duration::from_secs(3));
        let value = done.load(Ordering::SeqCst);

        // OPERATE tanpa SELECT: ditolak IED dengan sebab yang jelas.
        let err = ctl.operate(&close).expect_err("tanpa SELECT harus ditolak");
        let add_cause = ctl.add_cause();

        (positive, value, err.to_string(), add_cause)
    })
    .join()
    .expect("thread IED");

    let (positive, value, err, add_cause) = out;
    assert_eq!(positive, Some(true), "CommandTermination positif");
    assert_eq!(value, 2, "breaker tertutup di model IED");
    assert!(err.contains("object-not-selected"), "{err}");
    assert_eq!(
        add_cause,
        iec61850_model::AddCause::ObjectNotSelected.code(),
        "AddCause tercatat untuk baris CONTROL RX"
    );

    srv.close();
}

/// Objek yang ditolak IED tidak menjatuhkan sesi: klasifikasi error harus membedakan
/// "IED menjawab" dari "koneksi mati".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn objek_tidak_ada_bukan_koneksi_putus() {
    let (srv, addr, _m, _) = start().await;
    let handle = tokio::runtime::Handle::current();
    let a = addr.clone();

    let out = on_ied_thread(move || {
        let ied = connect(&a, handle);
        let e = ied
            .read_object("UJILD0/GGIO1.TIDAKADA.stVal", &Fc::Status)
            .expect_err("objek tidak ada");
        let still = ied
            .read_object("UJILD0/MMXU1.Hz.mag.f", &Fc::Measurand)
            .is_ok();
        (
            e.is_server_response(),
            e.is_connection_lost(),
            e.is_object_missing(),
            ied.lost(),
            still,
            e.to_string(),
        )
    })
    .join()
    .expect("thread IED");

    let (server_response, lost, missing, session_lost, still_works, msg) = out;
    assert!(server_response, "IED menjawab: {msg}");
    assert!(!lost, "jangan dianggap koneksi putus: {msg}");
    assert!(missing, "objek tidak ada = konfigurasi: {msg}");
    assert!(!session_lost, "sesi tidak boleh ditandai mati");
    assert!(still_works, "request berikutnya tetap jalan");
    assert!(
        msg.starts_with("UJILD0/GGIO1.TIDAKADA.stVal: "),
        "pesan menyebut objeknya: {msg}"
    );

    srv.close();
}

/// Quality dari kabel dipetakan ke grup yang dipakai kolom `quality`, tanpa lewat
/// bitmask bernomor library tertentu.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn quality_dari_ied_terbaca_sebagai_grup() {
    let (srv, addr, m, _) = start().await;
    let handle = tokio::runtime::Handle::current();
    let a = addr.clone();

    // IED menandai posisi breaker tidak valid.
    let q = m.object_reference("UJILD0/XCBR1.Pos.q").expect("atribut q");
    let mut bad = iec61850_model::Quality::good();
    bad.validity = Validity::Invalid;
    bad.failure = true;
    q.set(iec61850_model::Value::Quality(bad)).expect("tulis q");

    let group = on_ied_thread(move || {
        let ied = connect(&a, handle);
        let v = ied
            .read_object("UJILD0/XCBR1.Pos.q", &Fc::Status)
            .expect("baca q");
        let quality = fep_iec61850::iec61850::client::quality(&v).expect("q adalah quality");
        quality_group(Some(&quality)).to_string()
    })
    .join()
    .expect("thread IED");

    assert_eq!(group, "INVALID");
    srv.close();
}

/// Referensi ACSI <-> MMS: yang dikirim ke IED harus sama dengan yang dulu dibentuk
/// libIEC61850, dan nama dari IED harus kembali ke bentuk ACSI.
#[test]
fn terjemahan_referensi_bolak_balik() {
    let n = reference::to_mms("UJILD0/MMXU1.Hz.mag.f", &Fc::Measurand).expect("ke MMS");
    assert_eq!(
        ObjectName::new(&n.domain, &n.item),
        ObjectName::new("UJILD0", "MMXU1$MX$Hz$mag$f")
    );
    assert_eq!(
        reference::from_mms("UJILD0", "MMXU1$MX$Hz$mag$f"),
        Some(("UJILD0/MMXU1.Hz.mag.f".to_string(), Fc::Measurand))
    );
    let rcb = reference::rcb_to_mms("UJILD0/LLN0.BR.brcb01").expect("RCB");
    assert_eq!((rcb.domain.as_str(), rcb.item.as_str()), ("UJILD0", "LLN0$BR$brcb01"));
    let ds = reference::dataset_to_mms("UJILD0/LLN0.DS_ST").expect("dataset");
    assert_eq!(ds.item, "LLN0$DS_ST");
    let co = reference::control_to_mms("UJILD0/XCBR1.Pos").expect("kontrol");
    assert_eq!(co.item, "XCBR1$CO$Pos");
    assert_eq!(
        control_model_from_str("sbo-with-enhanced-security"),
        Some(ControlModel::SboEnhanced)
    );
}

/// Asosiasi yang ditutup terdeteksi tanpa perlu mengirim request lagi.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sesi_mati_terdeteksi_tanpa_request() {
    let (srv, addr, _m, _) = start().await;
    let handle = tokio::runtime::Handle::current();
    let a = addr.clone();
    let server = Arc::clone(&srv);

    let out = on_ied_thread(move || {
        let ied = connect(&a, handle);
        assert!(ied.is_connected(), "baru konek");
        assert!(!ied.lost());
        // Server berhenti: klien harus tahu tanpa menunggu timeout request.
        server.close();
        let mut lost = false;
        for _ in 0..50 {
            if ied.lost() {
                lost = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        lost
    })
    .join()
    .expect("thread IED");

    assert!(out, "sesi mati harus terdeteksi");
}

/// Klien lain yang juga memakai klien MMS yang sama tidak saling mengganggu: dua IED
/// (dua thread) jalan berdampingan, seperti satu FEP dengan banyak RTU.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dua_ied_paralel() {
    let (srv_a, addr_a, _ma, _) = start().await;
    let (srv_b, addr_b, _mb, _) = start().await;
    let handle = tokio::runtime::Handle::current();

    let mut threads = Vec::new();
    for a in [addr_a, addr_b] {
        let h = handle.clone();
        threads.push(on_ied_thread(move || {
            let ied = connect(&a, h);
            let mut reads = 0;
            for _ in 0..5 {
                if ied
                    .read_object("UJILD0/MMXU1.Hz.mag.f", &Fc::Measurand)
                    .is_ok()
                {
                    reads += 1;
                }
            }
            reads
        }));
    }
    for t in threads {
        assert_eq!(t.join().expect("thread IED"), 5);
    }
    srv_a.close();
    srv_b.close();
}

/// Sekadar memastikan dependency `Client` langsung tidak dipakai lagi oleh FEP untuk
/// hal yang sudah dibungkus `Ied` — dipakai hanya di test ini.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn server_uji_bisa_dipakai_klien_library_langsung() {
    let (srv, addr, _m, _) = start().await;
    let c = Client::dial(&addr, ClientConfig::default())
        .await
        .expect("dial");
    assert!(c.get_domain_names().await.is_ok());
    c.close().await.expect("close");
    srv.close();
}
