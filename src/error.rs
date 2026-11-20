//! Error FEP IEC 61850 (padanan `error.rs` FEP IEC 104).
//!
//! Hanya varian yang benar-benar dipakai. `Mms` membawa klasifikasi error MMS, jadi pemanggil bisa
//! membedakan timeout, koneksi putus, dan IED yang menolak request — tiga hal dengan penanganan
//! yang berbeda: timeout dicoba lagi, koneksi putus mengakhiri sesi dan reconnect, sedangkan IED
//! yang menolak satu objek tidak boleh menjatuhkan sesi.

use std::fmt;

use iec61850_mms::errors::data_access_error as dae;
use iec61850_mms::MmsError;

pub type Result<T> = std::result::Result<T, Iec61850Error>;

/// Klasifikasi error MMS, padanan `IedClientError` libIEC61850 tapi hanya yang dibedakan FEP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MmsKind {
    /// Request tidak dijawab dalam batas waktu. Koneksi mungkin masih hidup.
    Timeout,
    /// Koneksi MMS mati: sesi harus diakhiri lalu reconnect.
    ConnectionLost,
    /// Belum/tidak tersambung.
    NotConnected,
    /// IED menjawab dengan error untuk objek ini; koneksinya hidup.
    ServerResponse(i32),
    /// Pelanggaran protokol atau jawaban yang tidak bisa dibaca.
    Protocol,
    /// Kegagalan I/O di bawah MMS.
    Io,
}

impl MmsKind {
    /// Klasifikasi satu error dari library MMS.
    pub fn of(e: &MmsError) -> Self {
        match e {
            MmsError::Timeout => Self::Timeout,
            MmsError::PeerDisconnected(_) => Self::ConnectionLost,
            MmsError::Closed => Self::NotConnected,
            MmsError::Io(_) => Self::ConnectionLost,
            // Jawaban IED: errorClass access (5) membawa DataAccessError.
            MmsError::Service(se) => Self::ServerResponse(se.code),
            MmsError::AccessDenied(_) => Self::ServerResponse(dae::OBJECT_ACCESS_DENIED),
            MmsError::Reject(_) | MmsError::Protocol(_) | MmsError::Ber(_) | MmsError::Model(_) => {
                Self::Protocol
            }
        }
    }

    /// Koneksi mati: sesi harus diakhiri.
    pub fn is_connection_error(self) -> bool {
        matches!(self, Self::ConnectionLost | Self::NotConnected)
    }

    /// IED menjawab dengan error, bukan koneksi yang bermasalah: titik ini
    /// dilewati, sesi tetap jalan.
    pub fn is_server_response(self) -> bool {
        matches!(self, Self::ServerResponse(_))
    }

    /// Objek tidak ada di IED — konfigurasi yang salah, bukan gangguan
    /// sementara, jadi tidak perlu dicoba lagi.
    pub fn is_object_missing(self) -> bool {
        matches!(
            self,
            Self::ServerResponse(dae::OBJECT_NON_EXISTENT)
                | Self::ServerResponse(dae::OBJECT_UNDEFINED)
                | Self::ServerResponse(dae::INVALID_ADDRESS)
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::ConnectionLost => "connection lost",
            Self::NotConnected => "not connected",
            Self::ServerResponse(code) => dae::name(code),
            Self::Protocol => "protocol error",
            Self::Io => "io error",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Iec61850Error {
    /// Request MMS gagal.
    Mms { kind: MmsKind, msg: String },
    /// Nilai konfigurasi tidak valid (reference, FC, dataset, ...).
    InvalidConfiguration(String),
    /// Postgres
    Database(String),
    Other(String),
}

impl Iec61850Error {
    /// Error dari library MMS, pesannya dari `MmsError` itu sendiri.
    pub fn mms(e: &MmsError) -> Self {
        Self::Mms {
            kind: MmsKind::of(e),
            msg: e.to_string(),
        }
    }

    /// Error MMS dengan konteks di depan pesannya, supaya log menyebut objek
    /// yang gagal dan bukan cuma "object non-existent".
    pub fn mms_at(e: &MmsError, what: &str) -> Self {
        Self::Mms {
            kind: MmsKind::of(e),
            msg: format!("{what}: {e}"),
        }
    }

    /// Klasifikasi error ini kalau dari request MMS.
    pub fn kind(&self) -> Option<MmsKind> {
        match self {
            Self::Mms { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    pub fn is_timeout(&self) -> bool {
        self.kind() == Some(MmsKind::Timeout)
    }

    /// Koneksi MMS mati: sesi harus diakhiri lalu reconnect.
    pub fn is_connection_lost(&self) -> bool {
        self.kind().is_some_and(MmsKind::is_connection_error)
    }

    /// IED menjawab dengan error (objek tidak ada, akses ditolak, ...): koneksinya hidup.
    pub fn is_server_response(&self) -> bool {
        self.kind().is_some_and(MmsKind::is_server_response)
    }

    /// Objek tidak ada di IED: konfigurasi, bukan gangguan.
    pub fn is_object_missing(&self) -> bool {
        self.kind().is_some_and(MmsKind::is_object_missing)
    }
}

impl fmt::Display for Iec61850Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Mms { msg, .. } => f.write_str(msg),
            Self::InvalidConfiguration(m) => write!(f, "konfigurasi tidak valid: {m}"),
            Self::Database(m) | Self::Other(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Iec61850Error {}

impl From<MmsError> for Iec61850Error {
    fn from(e: MmsError) -> Self {
        Self::mms(&e)
    }
}

impl From<String> for Iec61850Error {
    fn from(m: String) -> Self {
        Self::Other(m)
    }
}

impl From<&str> for Iec61850Error {
    fn from(m: &str) -> Self {
        Self::Other(m.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_mms::errors::ServiceError;

    fn service(code: i32) -> MmsError {
        MmsError::Service(ServiceError {
            invoke_id: 1,
            class: Some(5),
            code,
        })
    }

    #[test]
    fn klasifikasi_dari_error_library() {
        let t = Iec61850Error::mms(&MmsError::Timeout);
        assert!(t.is_timeout() && !t.is_connection_lost() && !t.is_server_response());
        assert!(!t.to_string().is_empty());

        assert!(Iec61850Error::mms(&MmsError::PeerDisconnected("3".into())).is_connection_lost());
        assert!(Iec61850Error::mms(&MmsError::Closed).is_connection_lost());
        // I/O di bawah MMS berarti socketnya hilang, bukan IED yang menolak.
        let io = std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe");
        assert!(Iec61850Error::mms(&MmsError::Io(io)).is_connection_lost());

        let missing = Iec61850Error::mms(&service(dae::OBJECT_NON_EXISTENT));
        assert!(missing.is_server_response() && !missing.is_connection_lost());
        assert!(missing.is_object_missing(), "objek tidak ada = konfigurasi");

        // Akses ditolak: jawaban IED, tapi bukan konfigurasi referensi yang salah.
        let denied = Iec61850Error::mms(&service(dae::OBJECT_ACCESS_DENIED));
        assert!(denied.is_server_response() && !denied.is_object_missing());

        // Protokol: tidak boleh dianggap koneksi putus, nanti sesi dijatuhkan
        // setiap kali ada satu jawaban aneh.
        let proto = Iec61850Error::mms(&MmsError::Protocol("tag aneh".into()));
        assert!(!proto.is_connection_lost() && !proto.is_server_response());

        let other: Iec61850Error = "x".into();
        assert_eq!(other.kind(), None);
        assert!(!other.is_timeout());
        assert_eq!(
            Iec61850Error::InvalidConfiguration("FC XX".into()).to_string(),
            "konfigurasi tidak valid: FC XX"
        );
    }

    #[test]
    fn pesan_menyebut_objek_yang_gagal() {
        let e = Iec61850Error::mms_at(&service(dae::OBJECT_NON_EXISTENT), "LD/GGIO1.Ind1.stVal");
        assert!(e.to_string().starts_with("LD/GGIO1.Ind1.stVal: "), "{e}");
        assert!(e.is_object_missing());
    }

    #[test]
    fn nama_klasifikasi_terbaca() {
        assert_eq!(MmsKind::Timeout.as_str(), "timeout");
        assert_eq!(
            MmsKind::ServerResponse(dae::OBJECT_NON_EXISTENT).as_str(),
            dae::name(dae::OBJECT_NON_EXISTENT)
        );
    }
}
