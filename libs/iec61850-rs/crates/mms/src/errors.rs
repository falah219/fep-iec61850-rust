//! MMS service errors and reject PDUs.
//!
//! Ported from `pkg/mms/errors.go`.

use iec61850_ber as ber;

use crate::pdu::Envelope;

/// Names of the ISO 9506-2 `errorClass` CHOICE alternatives.
pub const ERROR_CLASS_NAMES: [&str; 13] = [
    "vmd-state",
    "application-reference",
    "definition",
    "resource",
    "service",
    "service-preempt",
    "time-resolution",
    "access",
    "initiate",
    "conclude",
    "cancel",
    "file",
    "others",
];

/// The codes of the error classes IEDs commonly return.
fn error_code_names(class: i32) -> Option<&'static [&'static str]> {
    Some(match class {
        2 => &[
            "other",
            "object-undefined",
            "invalid-address",
            "type-unsupported",
            "type-inconsistent",
            "object-exists",
            "object-attribute-inconsistent",
        ],
        3 => &[
            "other",
            "memory-unavailable",
            "processor-resource-unavailable",
            "mass-storage-unavailable",
            "capability-unavailable",
            "capability-unknown",
        ],
        4 => &[
            "other",
            "primitives-out-of-sequence",
            "object-state-conflict",
            "pdu-size",
            "continuation-invalid",
            "object-constraint-conflict",
        ],
        7 => &[
            "other",
            "object-access-unsupported",
            "object-non-existent",
            "object-access-denied",
            "object-invalid",
        ],
        12 => &["other"],
        _ => return None,
    })
}

/// An MMS confirmed-ErrorPDU returned by the peer
/// (ISO 9506-2 `ServiceError`: `errorClass` + code).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceError {
    /// The invoke identifier the error answers.
    pub invoke_id: u32,
    /// `errorClass` CHOICE index (0 `vmd-state` .. 12 `others`), or `None`
    /// when the peer did not supply one.
    pub class: Option<i32>,
    /// The class-specific code.
    pub code: i32,
}

impl ServiceError {
    /// The class name, or `unknown`.
    pub fn class_name(&self) -> &str {
        match self.class {
            Some(c) if (0..ERROR_CLASS_NAMES.len() as i32).contains(&c) => {
                ERROR_CLASS_NAMES[c as usize]
            }
            _ => "unknown",
        }
    }

    /// The code name when it is known, otherwise the number.
    pub fn code_name(&self) -> String {
        if let Some(class) = self.class {
            if let Some(names) = error_code_names(class) {
                if self.code >= 0 && (self.code as usize) < names.len() {
                    return names[self.code as usize].to_string();
                }
            }
        }
        self.code.to_string()
    }

    /// Reports whether the peer denied access (class `access`).
    pub fn is_access_denied(&self) -> bool {
        self.class == Some(7)
    }

    /// Decodes the `serviceError [2]` of a confirmed-ErrorPDU
    /// (Go `parseServiceError`).
    pub fn parse(env: &Envelope) -> Self {
        let mut se = ServiceError {
            invoke_id: env.invoke_id,
            class: None,
            code: 0,
        };
        match env.service_tag {
            // serviceError [2] IMPLICIT ServiceError
            Some(0xA2) => {
                let mut r = ber::Reader::new(&env.service);
                if let Ok((0xA0, v)) = r.read_tlv() {
                    // errorClass [0]
                    let mut cr = ber::Reader::new(v);
                    if let Ok((ct, cv)) = cr.read_tlv() {
                        se.class = Some((ct & 0x1F) as i32);
                        se.code = ber::decode_int(cv) as i32;
                    }
                }
            }
            // This library's simplified form.
            Some(0x80) => se.code = ber::decode_int(&env.service) as i32,
            _ => {}
        }
        se
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "mms: service error {}/{} (invoke {})",
            self.class_name(),
            self.code_name(),
            self.invoke_id
        )
    }
}

impl std::error::Error for ServiceError {}

/// Names of the reject classes of a `RejectPDU`.
fn reject_class_name(tag: u8) -> Option<&'static str> {
    Some(match tag {
        0x81 => "confirmed-request",
        0x82 => "confirmed-response",
        0x83 => "confirmed-error",
        0x84 => "unconfirmed",
        0x85 => "pdu-error",
        0x86 => "cancel-request",
        0x87 => "cancel-response",
        0x88 => "cancel-error",
        0x89 => "conclude-request",
        0x8A => "conclude-response",
        0x8B => "conclude-error",
        _ => return None,
    })
}

const REJECT_CONFIRMED_REQ: [&str; 10] = [
    "other",
    "unrecognized-service",
    "unrecognized-modifier",
    "invalid-invokeID",
    "invalid-argument",
    "invalid-modifier",
    "max-serv-outstanding-exceeded",
    "reserved",
    "max-recursion-exceeded",
    "value-out-of-range",
];

const REJECT_PDU_ERROR: [&str; 3] = ["unknown-pdu-type", "invalid-pdu", "illegal-acse-mapping"];

/// A peer's `RejectPDU`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectError {
    /// The invoke identifier the rejection refers to.
    pub invoke_id: u32,
    /// The reject class tag.
    pub class_tag: u8,
    /// The reason code within the class.
    pub code: i32,
}

impl RejectError {
    /// Decodes a reject PDU envelope (Go `rejectError`).
    pub fn parse(env: &Envelope) -> Self {
        Self {
            invoke_id: env.invoke_id,
            class_tag: env.service_tag.unwrap_or(0),
            code: ber::decode_int(&env.service) as i32,
        }
    }

    /// The reject class name, or the raw tag.
    pub fn class_name(&self) -> String {
        reject_class_name(self.class_tag)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("0x{:02x}", self.class_tag))
    }

    /// The reason name when it is known, otherwise the number.
    pub fn reason(&self) -> String {
        let table: Option<&[&str]> = match self.class_tag {
            0x81 => Some(&REJECT_CONFIRMED_REQ),
            0x85 => Some(&REJECT_PDU_ERROR),
            _ => None,
        };
        if let Some(names) = table {
            if self.code >= 0 && (self.code as usize) < names.len() {
                return names[self.code as usize].to_string();
            }
        }
        self.code.to_string()
    }
}

impl std::fmt::Display for RejectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "mms: request rejected by peer ({}: {}, invoke {})",
            self.class_name(),
            self.reason(),
            self.invoke_id
        )
    }
}

impl std::error::Error for RejectError {}

/// ISO 9506-2 `DataAccessError` codes, as returned in a read or write
/// `AccessResult` failure.
pub mod data_access_error {
    /// The object is invalid.
    pub const OBJECT_INVALIDATED: i32 = 0;
    /// Hardware fault.
    pub const HARDWARE_FAULT: i32 = 1;
    /// Temporarily unavailable.
    pub const TEMPORARILY_UNAVAILABLE: i32 = 2;
    /// The object has no access support.
    pub const OBJECT_ACCESS_DENIED: i32 = 3;
    /// Undefined object.
    pub const OBJECT_UNDEFINED: i32 = 4;
    /// The address is invalid.
    pub const INVALID_ADDRESS: i32 = 5;
    /// The type is unsupported.
    pub const TYPE_UNSUPPORTED: i32 = 6;
    /// The type is inconsistent.
    pub const TYPE_INCONSISTENT: i32 = 7;
    /// The object attribute is inconsistent.
    pub const OBJECT_ATTRIBUTE_INCONSISTENT: i32 = 8;
    /// The object is not value-settable.
    pub const OBJECT_ACCESS_UNSUPPORTED: i32 = 9;
    /// The object does not exist.
    pub const OBJECT_NON_EXISTENT: i32 = 10;
    /// The value is out of range.
    pub const OBJECT_VALUE_INVALID: i32 = 11;

    /// Returns a readable name for a `DataAccessError` code.
    pub fn name(code: i32) -> &'static str {
        match code {
            0 => "object-invalidated",
            1 => "hardware-fault",
            2 => "temporarily-unavailable",
            3 => "object-access-denied",
            4 => "object-undefined",
            5 => "invalid-address",
            6 => "type-unsupported",
            7 => "type-inconsistent",
            8 => "object-attribute-inconsistent",
            9 => "object-access-unsupported",
            10 => "object-non-existent",
            11 => "object-value-invalid",
            _ => "unknown",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdu;

    #[test]
    fn service_error_names() {
        let e = ServiceError {
            invoke_id: 7,
            class: Some(7),
            code: 3,
        };
        assert_eq!(e.class_name(), "access");
        assert_eq!(e.code_name(), "object-access-denied");
        assert!(e.is_access_denied());
        assert_eq!(
            e.to_string(),
            "mms: service error access/object-access-denied (invoke 7)"
        );

        let unknown = ServiceError {
            invoke_id: 1,
            class: None,
            code: 42,
        };
        assert_eq!(unknown.class_name(), "unknown");
        assert_eq!(unknown.code_name(), "42");

        // A class with no code table falls back to the number.
        let e = ServiceError {
            invoke_id: 1,
            class: Some(0),
            code: 5,
        };
        assert_eq!(e.class_name(), "vmd-state");
        assert_eq!(e.code_name(), "5");
    }

    #[test]
    fn parses_a_standard_service_error() {
        // confirmed-ErrorPDU { invokeID, serviceError [2] { errorClass [0] { access [7] 3 } } }
        let mut error_class = Vec::new();
        ber::tlv(&mut error_class, 0x87, &ber::encode_int(3)); // access [7]
        let mut service_error = Vec::new();
        ber::tlv(&mut service_error, 0xA0, &error_class);
        let mut body = Vec::new();
        ber::tlv(&mut body, 0x02, &ber::encode_uint(9));
        ber::tlv(&mut body, 0xA2, &service_error);
        let mut raw = Vec::new();
        ber::tlv(&mut raw, pdu::tag::CONFIRMED_ERR, &body);

        let env = Envelope::decode(&raw).expect("decode");
        let se = ServiceError::parse(&env);
        assert_eq!(se.invoke_id, 9);
        assert_eq!(se.class, Some(7));
        assert_eq!(se.code, 3);
        assert!(se.is_access_denied());
    }

    #[test]
    fn parses_the_simplified_service_error() {
        let raw = pdu::confirmed_error(4, 0, 10);
        let env = Envelope::decode(&raw).expect("decode");
        let se = ServiceError::parse(&env);
        assert_eq!(se.invoke_id, 4);
        assert_eq!(se.class, None);
        assert_eq!(se.code, 10);
    }

    #[test]
    fn reject_names() {
        let r = RejectError {
            invoke_id: 3,
            class_tag: 0x81,
            code: 1,
        };
        assert_eq!(r.class_name(), "confirmed-request");
        assert_eq!(r.reason(), "unrecognized-service");
        assert!(r.to_string().contains("invoke 3"));

        let r = RejectError {
            invoke_id: 0,
            class_tag: 0x85,
            code: 0,
        };
        assert_eq!(r.reason(), "unknown-pdu-type");

        let r = RejectError {
            invoke_id: 0,
            class_tag: 0xF0,
            code: 9,
        };
        assert_eq!(r.class_name(), "0xf0");
        assert_eq!(r.reason(), "9");
    }

    #[test]
    fn data_access_error_names() {
        assert_eq!(
            data_access_error::name(data_access_error::OBJECT_NON_EXISTENT),
            "object-non-existent"
        );
        assert_eq!(data_access_error::name(99), "unknown");
    }
}
