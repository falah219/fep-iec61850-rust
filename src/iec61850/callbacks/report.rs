//! Handler report (padanan `iec104/callbacks/asdu.rs` FEP IEC 104).
//!
//! Dipanggil dari thread runtime Tokio yang membaca socket MMS, bukan thread IED — sama seperti
//! dulu dipanggil dari thread penerima libIEC61850. Jadi aturannya tidak berubah: tidak boleh ada
//! request MMS di sini, hanya decode + publish.

use std::sync::Arc;

use iec61850_mms::Report;

use crate::iec61850::acquisition::{decode, MemberPlan, RtuCtx};
use crate::iec61850::client::Liveness;
use crate::iec61850::mapper::{action_rank, reason_action};
use crate::iec61850::traffic;
use crate::kafka::publisher::Origin;

pub(crate) struct ReportCtx {
    pub(crate) rtu: Arc<RtuCtx>,
    pub(crate) rcb_ref: String,
    /// Untuk baris REPORT RX (dataset dari DB / RCB)
    pub(crate) dataset: String,
    pub(crate) members: Vec<MemberPlan>,
    /// Report masuk = tanda hidup koneksi
    pub(crate) alive: Arc<Liveness>,
}

/// BRCB dari tag `.BR.` di referensi (LN apa saja), bukan dari nama RCB.
fn is_brcb(rcb_ref: &str) -> bool {
    rcb_ref.contains(".BR.")
}

impl ReportCtx {
    /// `source`/`rcb` pesan dari report ini: RCB yang MENERIMA report (konteks handler), bukan tebakan dari
    /// dataset. `rcb_ref` = `iec61850_report_controls.rcb_reference` apa adanya (bukan format MMS `LLN0$BR$...`).
    pub(crate) fn origin(&self) -> Origin<'_> {
        Origin::Report { rcb: &self.rcb_ref }
    }

    /// Proses satu report: decode anggota yang termuat, publish per titik, lalu catat EntryID.
    pub(crate) fn on_report(&self, report: &Report) {
        self.alive.touch();
        let rtu = &self.rtu;
        let Ok(mut state) = rtu.state.lock() else { return };
        let mut actions: Vec<(usize, &'static str)> = Vec::new();
        // untuk baris REPORT RX: gabungan reason & jumlah entri yang termuat
        let (mut mask, mut entries) = (0u8, 0usize);

        // `included()` memasangkan tiap nilai dengan anggota dataset asalnya. Report sebagian
        // (yang biasa, karena dchg hanya memuat yang berubah) punya nilai lebih sedikit daripada
        // anggota dataset, jadi mengindeks nilai dengan nomor anggota akan memasangkan nilai ke
        // titik yang salah.
        for (i, value, reason) in report.included() {
            let Some(member) = self.members.get(i) else {
                continue;
            };
            mask |= reason;
            entries += 1;
            let action = reason_action(reason).unwrap_or("DATA_UPDATE");
            let mut touched = Vec::new();
            decode(member, value, &rtu.points, &mut state, &mut touched);
            for p in touched {
                match actions.iter_mut().find(|(q, _)| *q == p) {
                    Some(slot) if action_rank(action) > action_rank(slot.1) => slot.1 = action,
                    Some(_) => {}
                    None => actions.push((p, action)),
                }
            }
        }

        // Waktu entri report: dipakai untuk titik yang tidak punya atribut `t`.
        let entry_time = report.entry_time().map(|t| t.unix_ms());
        // titik yang ada di dua RCB tetap ber-rcb pengirim report. stVal + q + t satu titik = satu pesan.
        let origin = self.origin();
        for (p, action) in actions {
            rtu.publish(p, &state[p], action, entry_time, origin);
        }
        drop(state);

        // EntryID dicatat SETELAH report diproses: saat reconnect IED melanjutkan dari entri berikutnya.
        let entry_id = (!report.entry_id.is_empty()).then(|| report.entry_id.clone());
        let seq = report.has(iec61850_mms::report::opt::SEQ_NUM).then_some(report.seq_num);
        let brcb = is_brcb(&self.rcb_ref);
        rtu.log_data(|| {
            let id = entry_id.as_deref().filter(|_| brcb);
            traffic::report_rx(&self.rcb_ref, &self.dataset, mask, entries, seq, id)
        });
        if let Some(id) = entry_id {
            rtu.set_entry_id(&self.rcb_ref, id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::ConnectGate;
    use crate::iec61850::client::RcbSettings;

    /// ReportCtx seperti dibuat setup_rcb: satu per baris iec61850_report_controls, rcb_ref = rcb_reference DB.
    fn report_ctxs(rcbs: &[&str]) -> Vec<ReportCtx> {
        let mgr = crate::connection::testing::manager();
        let rows = rcbs
            .iter()
            .map(|r| (r.to_string(), RcbSettings::default()))
            .collect();
        let rtu = Arc::new(RtuCtx::new(
            crate::connection::testing::rtu(1),
            rows,
            vec![],
            Arc::clone(&mgr.publisher),
            Arc::new(ConnectGate::new(1)),
        ));
        rtu.rcbs
            .iter()
            .map(|(r, _)| ReportCtx {
                rtu: Arc::clone(&rtu),
                rcb_ref: r.clone(),
                dataset: "LD/LLN0.ds".into(),
                members: vec![],
                alive: Arc::default(),
            })
            .collect()
    }

    /// (a) BRCB, (b) URCB, (e) format = rcb_reference DB; dua RCB dataset sama -> rcb masing-masing.
    #[tokio::test]
    async fn rcb_dari_rcb_penerima_format_db() {
        let db = [
            "iec61850SC01_LD0/LLN0.BR.brcbST01",
            "iec61850SC01_LD0/LLN0.BR.brcbST02",
            "iec61850SC01_LD0/LLN0.RP.urcbMX01",
            // RCB di LN selain LLN0 (IED 9302): rcb = rcb_reference apa adanya, tanpa asumsi LLN0
            "iec61850SC01_LD0/MainCSWI1.RP.brcbName01",
        ];
        let ctxs = report_ctxs(&db);
        for (c, want) in ctxs.iter().zip(db) {
            let o = c.origin();
            // persis rcb_reference DB (bukan format MMS LLN0$BR$...)
            assert_eq!((o.source(), o.rcb()), ("REPORT", Some(want)));
        }
        assert!(ctxs[2].origin().rcb().is_some_and(|r| r.contains(".RP.")));
        // nama "brcb..." di .RP. tetap URCB (EntryID hanya untuk .BR.)
        assert!(!is_brcb(&ctxs[3].rcb_ref) && is_brcb(&ctxs[0].rcb_ref));
    }

    /// Report tanpa anggota yang dikenal tidak boleh panik atau menulis state.
    #[tokio::test]
    async fn report_tanpa_anggota_dikenal_diabaikan() {
        let ctxs = report_ctxs(&["LD/LLN0.BR.brcbST01"]);
        let report = Report {
            inclusion: vec![true, true],
            typed: vec![
                iec61850_mms::typed::TypedData::Boolean(true),
                iec61850_mms::typed::TypedData::Integer(1),
            ],
            reasons: vec![4, 4],
            ..Default::default()
        };
        // members kosong -> tidak ada yang bisa didecode, tapi tetap dianggap tanda hidup.
        ctxs[0].on_report(&report);
        assert!(ctxs[0].alive.idle() < std::time::Duration::from_secs(1));
    }
}
