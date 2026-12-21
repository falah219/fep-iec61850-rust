//! The IEC 61850 control services (Oper, SBOw, SBO, Cancel) over MMS writes.
//!
//! Ported from `pkg/mms/control.go`.

use std::time::Duration;

use iec61850_ber as ber;
use iec61850_data as data;
use iec61850_model::{AddCause, ControlCommand, Timestamp, Value};

use crate::typed::{bit_string_field, decode_bit_string, TypedData};

/// Offsets an [`AddCause`] into a write-failure error
/// code so a control rejection can be conveyed over the standard write
/// response and recovered by the client.
///
/// Values below this base remain ordinary `DataAccessError` codes.
pub const CONTROL_ERROR_BASE: i32 = 1000;

/// How long a rejected control waits for a `LastApplError` report that the
/// server sends after, rather than before, the write response.
pub const LAST_APPL_ERROR_GRACE: Duration = Duration::from_millis(300);

/// The control services an MMS item can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlService {
    /// Direct operate, or the operate phase of select-before-operate.
    Oper,
    /// Select-before-operate with value.
    SboWithValue,
    /// Normal-security select, performed as a read of the `SBO` object.
    Sbo,
    /// Cancel a pending selection.
    Cancel,
}

impl ControlService {
    /// The MMS attribute name.
    pub fn as_str(self) -> &'static str {
        match self {
            ControlService::Oper => "Oper",
            ControlService::SboWithValue => "SBOw",
            ControlService::Sbo => "SBO",
            ControlService::Cancel => "Cancel",
        }
    }

    /// Parses an MMS attribute name.
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "Oper" => Some(ControlService::Oper),
            "SBOw" => Some(ControlService::SboWithValue),
            "SBO" => Some(ControlService::Sbo),
            "Cancel" => Some(ControlService::Cancel),
            _ => None,
        }
    }
}

impl std::fmt::Display for ControlService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Encodes an Oper/SBOw/Cancel control structure as an MMS Data structure TLV:
/// `{ ctlVal, origin{orCat, orIdent}, ctlNum, T, Test, Check }`
/// (Go `encodeControlStruct`).
///
/// Encoding cannot fail here, unlike in Go, because [`Value`] is closed.
pub fn encode_control_struct(cmd: &ControlCommand) -> Vec<u8> {
    encode_control_struct_at(cmd, None)
}

/// Encodes an `Oper` structure with an `operTm`, so the device acts at that
/// time rather than at once (IEC 61850-7-2 §20.5.3, time-activated operate).
///
/// `operTm` is the second attribute of `Oper` when present, and a device that
/// does not support it refuses the write as type-inconsistent, so this is
/// only for a device whose `Oper` type definition includes it.
pub fn encode_control_struct_at(cmd: &ControlCommand, oper_tm: Option<&Timestamp>) -> Vec<u8> {
    use data::tag as t;
    let mut inner = Vec::new();
    data::encode_data(&mut inner, &cmd.ctl_val);
    if let Some(at) = oper_tm {
        ber::tlv(&mut inner, t::UTC_TIME, &data::encode_utc_time(at));
    }
    // origin ::= structure { orCat INTEGER, orIdent OCTET-STRING }
    let mut origin = Vec::new();
    ber::tlv(&mut origin, t::INTEGER, &ber::encode_int(cmd.or_cat as i64));
    ber::tlv(&mut origin, t::OCTET_STRING, &cmd.or_ident);
    ber::tlv(&mut inner, t::STRUCTURE, &origin);

    ber::tlv(
        &mut inner,
        t::UNSIGNED,
        &ber::encode_uint(cmd.ctl_num as u64),
    );
    ber::tlv(&mut inner, t::UTC_TIME, &data::encode_utc_time(&cmd.t));
    ber::tlv(&mut inner, t::BOOLEAN, &[u8::from(cmd.test)]);
    // Check ::= BIT STRING (SIZE 2): bit 0 synchrocheck, bit 1 interlock-check.
    ber::tlv(
        &mut inner,
        t::BIT_STRING,
        &bit_string_field(&[cmd.check & 1 != 0, cmd.check & 2 != 0]),
    );
    ber::tlv_vec(t::STRUCTURE, &inner)
}

/// Reconstructs a [`ControlCommand`] from a generically decoded structure
/// (Go `decodeControlCommand`).
pub fn decode_control_command(v: &Value) -> Option<ControlCommand> {
    let members = match v {
        Value::Structure(s) | Value::Array(s) if s.len() >= 6 => s,
        _ => return None,
    };
    // Time-activated control: { ctlVal, operTm, origin, ... } — drop operTm.
    let trimmed: Vec<&Value> = if members.len() >= 7 && matches!(members[1], Value::Timestamp(_)) {
        std::iter::once(&members[0])
            .chain(members[2..].iter())
            .collect()
    } else {
        members.iter().collect()
    };
    if trimmed.len() < 6 {
        return None;
    }

    let mut cmd = ControlCommand {
        ctl_val: trimmed[0].clone(),
        ..Default::default()
    };
    if let Some(origin) = trimmed[1].as_slice() {
        if origin.len() >= 2 {
            cmd.or_cat = origin[0].as_i64().unwrap_or(0) as i32;
            cmd.or_ident = origin[1].as_bytes().unwrap_or_default().to_vec();
        }
    }
    if let Some(n) = trimmed[2].as_i64() {
        cmd.ctl_num = n as u8;
    }
    if let Some(ts) = trimmed[3].as_timestamp() {
        cmd.t = ts;
    }
    if let Some(b) = trimmed[4].as_bool() {
        cmd.test = b;
    }
    if let Some(raw) = trimmed[5].as_bytes() {
        let bits = decode_bit_string(raw);
        if bits.first().copied().unwrap_or(false) {
            cmd.check |= 1;
        }
        if bits.get(1).copied().unwrap_or(false) {
            cmd.check |= 2;
        }
    }
    Some(cmd)
}

/// Reports whether an MMS item names a control service and, if so, returns the
/// service and the control object reference with the service attribute
/// stripped (Go `controlServiceSuffix`).
///
/// For example `XCBR1$CO$Pos$Oper` in domain `LD` yields
/// `(Oper, "LD/XCBR1.Pos")`.
pub fn control_service_suffix(domain: &str, item: &str) -> Option<(ControlService, String)> {
    let parts: Vec<&str> = item.split('$').collect();
    if parts.len() < 4 || parts[1] != "CO" {
        return None;
    }
    let last = parts[parts.len() - 1];
    let service = ControlService::parse(last)?;
    let ln = parts[0];
    let data_object = parts[2..parts.len() - 1].join(".");
    Some((service, format!("{domain}/{ln}.{data_object}")))
}

/// Builds the `LastApplError` control object string for a control reference and
/// service, e.g. `LD/XCBR1$CO$Pos$Oper`.
pub fn last_appl_error_object(control_ref: &str, service: ControlService) -> String {
    let (ld, rest) = control_ref.split_once('/').unwrap_or(("", control_ref));
    let (ln, data_object) = rest.split_once('.').unwrap_or((rest, ""));
    format!(
        "{ld}/{ln}$CO${}${}",
        data_object.replace('.', "$"),
        service.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::Timestamp;

    #[test]
    fn control_struct_round_trip() {
        let cmd = ControlCommand {
            ctl_val: Value::Bool(true),
            or_cat: 2,
            or_ident: b"scada".to_vec(),
            ctl_num: 7,
            t: Timestamp::now(),
            test: true,
            check: 0b11,
        };
        let encoded = encode_control_struct(&cmd);
        let mut r = ber::Reader::new(&encoded);
        let (tag, val) = r.read_tlv().unwrap();
        let decoded = data::decode_data(tag, val).unwrap();
        let got = decode_control_command(&decoded).expect("decode");

        assert_eq!(got.ctl_val, Value::Bool(true));
        assert_eq!(got.or_cat, 2);
        assert_eq!(got.or_ident, b"scada");
        assert_eq!(got.ctl_num, 7);
        assert!(got.test);
        assert_eq!(got.check, 0b11);
        assert!(got.synchrocheck() && got.interlock_check());
        assert_eq!(got.t.unix_secs(), cmd.t.unix_secs());
    }

    #[test]
    fn integer_ctl_val_round_trip() {
        let cmd = ControlCommand {
            ctl_val: Value::Int(2),
            ..Default::default()
        };
        let encoded = encode_control_struct(&cmd);
        let mut r = ber::Reader::new(&encoded);
        let (tag, val) = r.read_tlv().unwrap();
        let got = decode_control_command(&data::decode_data(tag, val).unwrap()).unwrap();
        assert_eq!(got.ctl_val, Value::Int(2));
        assert_eq!(got.check, 0);
        assert!(!got.test);
    }

    #[test]
    fn time_activated_control_drops_oper_tm() {
        // { ctlVal, operTm, origin, ctlNum, T, Test, Check }
        let v = Value::Structure(vec![
            Value::Bool(true),
            Value::Timestamp(Timestamp::now()), // operTm
            Value::Structure(vec![Value::Int(3), Value::OctetString(b"id".to_vec())]),
            Value::Uint(4),
            Value::Timestamp(Timestamp::now()),
            Value::Bool(false),
            Value::RawBitString(bit_string_field(&[false, true])),
        ]);
        let got = decode_control_command(&v).expect("decode");
        assert_eq!(got.or_cat, 3);
        assert_eq!(got.or_ident, b"id");
        assert_eq!(got.ctl_num, 4);
        assert_eq!(got.check, 2, "interlock-check only");
    }

    #[test]
    fn malformed_control_structures_are_rejected() {
        assert!(decode_control_command(&Value::Bool(true)).is_none());
        assert!(decode_control_command(&Value::Structure(vec![Value::Bool(true)])).is_none());
    }

    #[test]
    fn control_service_suffixes() {
        assert_eq!(
            control_service_suffix("LD", "XCBR1$CO$Pos$Oper"),
            Some((ControlService::Oper, "LD/XCBR1.Pos".to_string()))
        );
        assert_eq!(
            control_service_suffix("LD", "XCBR1$CO$Pos$SBOw"),
            Some((ControlService::SboWithValue, "LD/XCBR1.Pos".to_string()))
        );
        assert_eq!(
            control_service_suffix("LD", "XCBR1$CO$Pos$SBO"),
            Some((ControlService::Sbo, "LD/XCBR1.Pos".to_string()))
        );
        assert_eq!(
            control_service_suffix("LD", "XCBR1$CO$Pos$Cancel"),
            Some((ControlService::Cancel, "LD/XCBR1.Pos".to_string()))
        );
        // A nested data object keeps its dots.
        assert_eq!(
            control_service_suffix("LD", "CSWI1$CO$Pos$sub$Oper"),
            Some((ControlService::Oper, "LD/CSWI1.Pos.sub".to_string()))
        );
        // Not a control item.
        assert!(control_service_suffix("LD", "MMXU1$MX$PhV$mag$f").is_none());
        assert!(control_service_suffix("LD", "XCBR1$CO$Pos").is_none());
        assert!(control_service_suffix("LD", "XCBR1$CO$Pos$stVal").is_none());
    }

    #[test]
    fn last_appl_error_object_format() {
        assert_eq!(
            last_appl_error_object("IED1LD0/XCBR1.Pos", ControlService::Oper),
            "IED1LD0/XCBR1$CO$Pos$Oper"
        );
        assert_eq!(
            last_appl_error_object("LD/CSWI1.Pos.sub", ControlService::SboWithValue),
            "LD/CSWI1$CO$Pos$sub$SBOw"
        );
    }

    #[test]
    fn service_names_round_trip() {
        for s in [
            ControlService::Oper,
            ControlService::SboWithValue,
            ControlService::Sbo,
            ControlService::Cancel,
        ] {
            assert_eq!(ControlService::parse(s.as_str()), Some(s));
        }
        assert!(ControlService::parse("Nope").is_none());
    }
}

// --- Command termination (enhanced security) -------------------------------

/// What a device reports once an enhanced-security command has finished
/// acting on the process (IEC 61850-7-2 §20.4, `CommandTermination`).
///
/// With `direct-with-enhanced-security` or `sbo-with-enhanced-security`, the
/// positive write response to `Oper` only says the command was accepted. The
/// device reports the outcome later, unsolicited: a copy of the `Oper`
/// structure when the process reached the commanded state, or a
/// `LastApplError` naming the reason when it did not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandTermination {
    /// The control object the device named, e.g. `IED1LD0/XCBR1$CO$Pos$Oper`.
    pub object: String,
    /// The `ctlNum` of the command this terminates, when the device gave one.
    pub ctl_num: Option<u32>,
    /// Whether the command succeeded.
    pub positive: bool,
    /// The additional cause of a failure.
    pub add_cause: AddCause,
    /// The `error` field of a failure: 0 none, 1 unknown,
    /// 2 timeout-test-not-ok, 3 operator-test-not-ok.
    pub error: i32,
}

impl CommandTermination {
    /// Whether this termination answers a command with the given `ctlNum`.
    ///
    /// A device that reports no `ctlNum` is taken to mean the command in
    /// flight, because there can only be one per control object.
    pub fn matches(&self, ctl_num: u8) -> bool {
        self.ctl_num.map_or(true, |n| n == ctl_num as u32)
    }
}

/// Reads the `ctlNum` out of a received `Oper` structure.
///
/// `Oper` is `{ctlVal, [operTm,] origin, ctlNum, T, Test, Check}`: the
/// optional `operTm` shifts everything after it, so the originator structure
/// — the only nested structure in it — is what locates `ctlNum`.
pub fn decode_oper_ctl_num(members: &[TypedData]) -> Option<u32> {
    let origin = members
        .iter()
        .position(|m| matches!(m, TypedData::Structure(_)))?;
    match members.get(origin + 1)? {
        TypedData::Unsigned(n) => Some(*n as u32),
        TypedData::Integer(n) if *n >= 0 => Some(*n as u32),
        _ => None,
    }
}

/// Whether an item names the `Oper` attribute of a control object, which is
/// what a positive command termination carries.
pub fn is_oper_item(item: &str) -> bool {
    item.ends_with("$Oper") || item.ends_with(".Oper")
}
