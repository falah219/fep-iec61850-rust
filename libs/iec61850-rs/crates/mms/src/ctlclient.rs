//! Controlling a switch or other controllable object on someone else's IED.
//!
//! The raw services in [`Client`] write `Oper`, `SBOw` and `Cancel`. What a
//! client actually needs around them is bookkeeping the standard requires but
//! does not perform for it:
//!
//! * the object's `ctlModel`, which decides whether to select first and
//!   whether to expect a later outcome (IEC 61850-7-2 §20.5);
//! * the type of `ctlVal`, which the device defines and which a client must
//!   match exactly or the write is refused as type-inconsistent;
//! * `ctlNum`, which must increase per command and which the device quotes
//!   back in `LastApplError` and in the command termination;
//! * for enhanced security, the wait for that termination, because a positive
//!   write response only means the command was accepted for execution.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iec61850_model::{AddCause, ControlCommand, ControlModel, Timestamp, Value};

use crate::control::CommandTermination;
use crate::varattr::TypeKind;
use crate::{Client, MmsError, Result};

/// The type a device defines for a control object's `ctlVal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtlValKind {
    /// `SPC`, `DPC` with a boolean, `BSC`: a single boolean.
    Boolean,
    /// `DPC` on a device that types `ctlVal` as a two-bit Dbpos.
    BitString(i32),
    /// `INC`, `ENC`: an integer.
    Integer(i32),
    /// `APC` with an integer setpoint.
    Unsigned(i32),
    /// `APC` with an analogue setpoint.
    Float(i32),
}

impl CtlValKind {
    /// The kind a device's type definition describes.
    pub fn from_spec(kind: TypeKind, size: i32) -> Option<Self> {
        Some(match kind {
            TypeKind::Boolean => Self::Boolean,
            TypeKind::BitString => Self::BitString(size),
            TypeKind::Integer => Self::Integer(size),
            TypeKind::Unsigned => Self::Unsigned(size),
            TypeKind::Float => Self::Float(size),
            _ => return None,
        })
    }

    /// Converts a commanded value to the type the device expects, so a write
    /// is not refused as type-inconsistent.
    ///
    /// A double-point command is the case that matters: the same open or close
    /// is a boolean on one device and a two-bit Dbpos on the next.
    pub fn coerce(self, v: &Value) -> Value {
        match self {
            Self::Boolean => Value::Bool(truthy(v)),
            // Dbpos: off is 01, on is 10.
            Self::BitString(_) => {
                let bits = if truthy(v) {
                    vec![true, false]
                } else {
                    vec![false, true]
                };
                Value::BitString(iec61850_model::BitString::new(bits))
            }
            Self::Integer(_) => Value::Int(as_int(v)),
            Self::Unsigned(_) => Value::Uint(as_int(v).max(0) as u64),
            Self::Float(_) => Value::Float32(as_float(v)),
        }
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::BitString(bs) => bs.bits.first().copied().unwrap_or(false),
        Value::RawBitString(raw) => iec61850_model::BitString::from_content_octets(raw)
            .bits
            .first()
            .copied()
            .unwrap_or(false),
        other => other.as_i64().unwrap_or(0) >= 2,
    }
}

fn as_int(v: &Value) -> i64 {
    match v {
        Value::Bool(b) => *b as i64,
        Value::Float32(f) => *f as i64,
        Value::Float64(f) => *f as i64,
        other => other.as_i64().unwrap_or(0),
    }
}

fn as_float(v: &Value) -> f32 {
    match v {
        Value::Float32(f) => *f,
        Value::Float64(f) => *f as f32,
        Value::Bool(b) => *b as i32 as f32,
        other => other.as_i64().unwrap_or(0) as f32,
    }
}

/// What a device said about a command it was given.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Whether the device took the command.
    pub accepted: bool,
    /// Why it refused, when it did.
    pub add_cause: AddCause,
    /// Whether the real outcome is still to come, as a command termination.
    /// True only for the enhanced-security models, and only once the device
    /// has accepted the command.
    pub awaits_termination: bool,
}

/// A client for one controllable object.
///
/// Built with [`ControlClient::create`], which asks the device how the object
/// is to be controlled rather than assuming it.
pub struct ControlClient {
    client: Arc<Client>,
    domain: String,
    /// The control object item, `LN$CO$DO`.
    co_item: String,
    model: ControlModel,
    ctl_val: CtlValKind,
    ctl_num: AtomicU8,
    /// Set once `Oper` has been accepted, so a later `LastApplError` for this
    /// object is read as the command's outcome and not as a refusal.
    pending: Mutex<Option<u8>>,
    or_cat: i32,
    or_ident: Vec<u8>,
    check: u8,
    test: bool,
    /// The `operTm` of a time-activated operate, when one was asked for.
    oper_tm: Option<Timestamp>,
}

impl std::fmt::Debug for ControlClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlClient")
            .field("object", &self.reference())
            .field("model", &self.model)
            .field("ctl_val", &self.ctl_val)
            .field("ctl_num", &self.ctl_num.load(Ordering::SeqCst))
            .finish()
    }
}

impl ControlClient {
    /// Prepares a control client for `LN$CO$DO` in `domain`, reading the
    /// object's `ctlModel` and the type of its `ctlVal` from the device.
    ///
    /// A device that offers no `ctlModel` is treated as direct-with-normal
    /// security, which is what libiec61850 assumes; a device that does offer
    /// one and says `status-only` yields an error, because commanding it is a
    /// configuration mistake worth reporting rather than a command to send.
    pub async fn create(client: Arc<Client>, domain: &str, co_item: &str) -> Result<Self> {
        let (ln, data_object) = split_co_item(co_item).ok_or_else(|| {
            MmsError::Protocol(format!("{co_item:?} is not a LN$CO$DO control object"))
        })?;

        let model = match client
            .read_value(domain, &format!("{ln}$CF${data_object}$ctlModel"))
            .await
        {
            Ok(v) => {
                let code = v
                    .as_i64()
                    .unwrap_or(ControlModel::DirectNormal.code() as i64);
                ControlModel::from_code(code as i32)
            }
            // No ctlModel attribute: assume the commonest model, as
            // libiec61850 does, rather than refusing to control the object.
            Err(_) => ControlModel::DirectNormal,
        };
        if model == ControlModel::StatusOnly {
            return Err(MmsError::Protocol(format!(
                "{domain}/{co_item}: ctlModel is status-only, the object cannot be controlled"
            )));
        }

        let ctl_val = client
            .get_variable_access_attributes(domain, &format!("{co_item}$Oper"))
            .await
            .ok()
            .and_then(|spec| {
                spec.components
                    .iter()
                    .find(|c| c.name == "ctlVal")
                    .and_then(|c| CtlValKind::from_spec(c.kind, c.size))
            })
            // Every controllable common data class but the analogue ones
            // takes a boolean, so that is the safer assumption.
            .unwrap_or(CtlValKind::Boolean);

        Ok(Self {
            client,
            domain: domain.to_string(),
            co_item: co_item.to_string(),
            model,
            ctl_val,
            ctl_num: AtomicU8::new(0),
            pending: Mutex::new(None),
            or_cat: 2, // station control, the usual originator for a gateway
            or_ident: Vec::new(),
            check: 0,
            test: false,
            oper_tm: None,
        })
    }

    /// The object's reference, `<domain>/<LN$CO$DO>`.
    pub fn reference(&self) -> String {
        format!("{}/{}", self.domain, self.co_item)
    }

    /// The control model the device reported.
    pub fn control_model(&self) -> ControlModel {
        self.model
    }

    /// Overrides the control model, for a device whose `ctlModel` attribute
    /// disagrees with how it actually behaves.
    pub fn set_control_model(&mut self, model: ControlModel) {
        self.model = model;
    }

    /// The type the device defines for `ctlVal`.
    pub fn ctl_val_kind(&self) -> CtlValKind {
        self.ctl_val
    }

    /// Sets the originator recorded with each command: the category
    /// (1 bay-control, 2 station-control, 3 remote-control, ...) and the
    /// identity the device logs and reports back.
    pub fn set_originator(&mut self, or_cat: i32, or_ident: impl Into<Vec<u8>>) {
        self.or_cat = or_cat;
        self.or_ident = or_ident.into();
    }

    /// Asks the device to run its interlock and synchrocheck before acting.
    pub fn set_checks(&mut self, interlock: bool, synchro: bool) {
        self.check = (synchro as u8) | ((interlock as u8) << 1);
    }

    /// Marks commands as tests: the device validates them without acting on
    /// the process.
    pub fn set_test(&mut self, test: bool) {
        self.test = test;
    }

    /// Sets `operTm`, so the device acts at that time rather than at once.
    /// `None` clears it.
    pub fn set_oper_time(&mut self, at: Option<Timestamp>) {
        self.oper_tm = at;
    }

    /// Whether this object must be selected before it is operated.
    pub fn needs_select(&self) -> bool {
        matches!(
            self.model,
            ControlModel::SboNormal | ControlModel::SboEnhanced
        )
    }

    /// Whether the device reports the outcome of a command separately.
    pub fn is_enhanced(&self) -> bool {
        matches!(
            self.model,
            ControlModel::DirectEnhanced | ControlModel::SboEnhanced
        )
    }

    /// The `ctlNum` of the command in flight, or of the last one sent.
    pub fn ctl_num(&self) -> u8 {
        self.ctl_num.load(Ordering::SeqCst)
    }

    /// Takes the next `ctlNum`, wrapping at 255 as the standard requires.
    fn next_ctl_num(&self) -> u8 {
        // fetch_update wraps through 0, which is a valid ctlNum.
        self.ctl_num
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| {
                Some(n.wrapping_add(1))
            })
            .unwrap_or(0)
            .wrapping_add(1)
    }

    fn command(&self, value: &Value, ctl_num: u8) -> ControlCommand {
        ControlCommand {
            ctl_val: self.ctl_val.coerce(value),
            or_cat: self.or_cat,
            or_ident: self.or_ident.clone(),
            ctl_num,
            t: Timestamp::now(),
            test: self.test,
            check: self.check,
        }
    }

    /// Selects the object, for either select-before-operate model.
    ///
    /// `sbo-with-normal-security` selects by reading `SBO`; the enhanced model
    /// selects by writing the command to `SBOw`. Both use the `ctlNum` the
    /// following operate will carry, so the device can tie them together.
    pub async fn select(&self, value: &Value) -> Result<Outcome> {
        let ctl_num = self.next_ctl_num();
        if self.model == ControlModel::SboNormal {
            let name = format!("{}$SBO", self.co_item);
            let v = self.client.read_value(&self.domain, &name).await?;
            // A device answers with its own name on success and an empty
            // string when the object is already selected or blocked.
            let selected = !matches!(&v, Value::VisibleString(s) if s.is_empty());
            return Ok(Outcome {
                accepted: selected,
                add_cause: if selected {
                    AddCause::Success
                } else {
                    AddCause::SelectFailed
                },
                awaits_termination: false,
            });
        }
        let cmd = self.command(value, ctl_num);
        let cause = self
            .client
            .select(&self.domain, &self.co_item, &cmd)
            .await?;
        Ok(Outcome {
            accepted: cause.is_success(),
            add_cause: cause,
            awaits_termination: false,
        })
    }

    /// Operates the object.
    ///
    /// For a select-before-operate model, call [`Self::select`] first; this
    /// reuses that command's `ctlNum`, as the standard requires. For an
    /// enhanced-security model, a successful outcome here means only that the
    /// device accepted the command — subscribe with
    /// [`Client::subscribe_command_termination`] before calling, then wait
    /// with [`Self::wait_termination`].
    pub async fn operate(&self, value: &Value) -> Result<Outcome> {
        // The select already took a ctlNum; a direct operate takes its own.
        let ctl_num = if self.needs_select() {
            self.ctl_num()
        } else {
            self.next_ctl_num()
        };
        let cmd = self.command(value, ctl_num);
        let cause = match &self.oper_tm {
            None => {
                self.client
                    .operate(&self.domain, &self.co_item, &cmd)
                    .await?
            }
            Some(at) => {
                self.client
                    .operate_at(&self.domain, &self.co_item, &cmd, at)
                    .await?
            }
        };
        let accepted = cause.is_success();
        *self.pending.lock().expect("control lock poisoned") = if accepted && self.is_enhanced() {
            Some(ctl_num)
        } else {
            None
        };
        Ok(Outcome {
            accepted,
            add_cause: cause,
            awaits_termination: accepted && self.is_enhanced(),
        })
    }

    /// Selects and operates in one call, stopping at whichever phase fails.
    pub async fn select_and_operate(&self, value: &Value) -> Result<Outcome> {
        if self.needs_select() {
            let sel = self.select(value).await?;
            if !sel.accepted {
                return Ok(sel);
            }
        }
        self.operate(value).await
    }

    /// Cancels a selection, or a time-activated operate that has not fired.
    pub async fn cancel(&self, value: &Value) -> Result<Outcome> {
        let cmd = self.command(value, self.ctl_num());
        let cause = self
            .client
            .cancel(&self.domain, &self.co_item, &cmd)
            .await?;
        *self.pending.lock().expect("control lock poisoned") = None;
        Ok(Outcome {
            accepted: cause.is_success(),
            add_cause: cause,
            awaits_termination: false,
        })
    }

    /// Waits for the device to report the outcome of the command in flight.
    ///
    /// `rx` must have been subscribed before the operate, or a device that
    /// reports quickly will have reported before anyone was listening.
    /// Returns `None` if nothing arrives within `timeout`, which the caller
    /// should treat as the command's fate being unknown rather than as a
    /// failure: the process may well have followed.
    pub async fn wait_termination(
        &self,
        rx: &mut tokio::sync::broadcast::Receiver<CommandTermination>,
        timeout: Duration,
    ) -> Option<CommandTermination> {
        let want = (*self.pending.lock().expect("control lock poisoned"))?;
        let oper = format!("{}/{}$Oper", self.domain, self.co_item);
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let term = match tokio::time::timeout(remaining, rx.recv()).await {
                Ok(Ok(t)) => t,
                // Lagged: terminations were dropped while we were away. Keep
                // waiting; the one for this command may still be queued.
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
                Ok(Err(_)) | Err(_) => return None,
            };
            if !self.is_mine(&term, &oper) || !term.matches(want) {
                continue;
            }
            *self.pending.lock().expect("control lock poisoned") = None;
            return Some(term);
        }
    }

    /// Whether a termination names this control object.
    ///
    /// Devices spell the object inconsistently — with or without the domain,
    /// with `$` or `.` separators — so the comparison is on the normalised
    /// form and accepts the object with or without its `$Oper` suffix.
    fn is_mine(&self, term: &CommandTermination, oper: &str) -> bool {
        let got = normalise(&term.object);
        let oper = normalise(oper);
        got == oper
            || got == normalise(&self.reference())
            || oper.ends_with(&got)
            || got.ends_with(&normalise(&self.co_item))
    }
}

fn normalise(s: &str) -> String {
    s.replace('.', "$")
}

/// Splits `LN$CO$DO` into the logical node and the data object.
fn split_co_item(co_item: &str) -> Option<(&str, &str)> {
    let (ln, rest) = co_item.split_once('$')?;
    let data_object = rest.strip_prefix("CO$")?;
    if ln.is_empty() || data_object.is_empty() {
        return None;
    }
    Some((ln, data_object))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_control_item_splits_into_node_and_data_object() {
        assert_eq!(split_co_item("XCBR1$CO$Pos"), Some(("XCBR1", "Pos")));
        assert_eq!(
            split_co_item("LLN0$CO$SomeDO$sub"),
            Some(("LLN0", "SomeDO$sub"))
        );
        for bad in ["XCBR1", "XCBR1$ST$Pos", "$CO$Pos", "XCBR1$CO$", ""] {
            assert_eq!(split_co_item(bad), None, "{bad:?} should not split");
        }
    }

    #[test]
    fn a_commanded_value_takes_the_type_the_device_defines() {
        // The same close travels as a boolean on one device...
        assert_eq!(
            CtlValKind::Boolean.coerce(&Value::Bool(true)),
            Value::Bool(true)
        );
        // ...and as a two-bit Dbpos on the next: on is 10, off is 01.
        let on = CtlValKind::BitString(2).coerce(&Value::Bool(true));
        assert_eq!(
            on,
            Value::BitString(iec61850_model::BitString::new(vec![true, false]))
        );
        let off = CtlValKind::BitString(2).coerce(&Value::Bool(false));
        assert_eq!(
            off,
            Value::BitString(iec61850_model::BitString::new(vec![false, true]))
        );

        // A Dbpos read back from a device converts the same way.
        assert_eq!(
            CtlValKind::Boolean.coerce(&Value::Int(2)),
            Value::Bool(true),
            "Dbpos 2 is on"
        );
        assert_eq!(
            CtlValKind::Boolean.coerce(&Value::Int(1)),
            Value::Bool(false),
            "Dbpos 1 is off"
        );

        assert_eq!(
            CtlValKind::Integer(32).coerce(&Value::Bool(true)),
            Value::Int(1)
        );
        assert_eq!(
            CtlValKind::Unsigned(16).coerce(&Value::Int(-5)),
            Value::Uint(0)
        );
        assert_eq!(
            CtlValKind::Float(32).coerce(&Value::Int(50)),
            Value::Float32(50.0)
        );
        assert_eq!(
            CtlValKind::Integer(32).coerce(&Value::Float32(49.6)),
            Value::Int(49)
        );
    }

    #[test]
    fn a_device_type_definition_maps_to_a_ctl_val_kind() {
        assert_eq!(
            CtlValKind::from_spec(TypeKind::Boolean, 0),
            Some(CtlValKind::Boolean)
        );
        assert_eq!(
            CtlValKind::from_spec(TypeKind::BitString, 2),
            Some(CtlValKind::BitString(2))
        );
        assert_eq!(
            CtlValKind::from_spec(TypeKind::Float, 32),
            Some(CtlValKind::Float(32))
        );
        // A structure or a string is not a control value.
        assert_eq!(CtlValKind::from_spec(TypeKind::Structure, 0), None);
        assert_eq!(CtlValKind::from_spec(TypeKind::VisibleString, 32), None);
    }

    #[test]
    fn a_termination_without_a_sequence_number_answers_the_command_in_flight() {
        let t = CommandTermination {
            object: "D/XCBR1$CO$Pos$Oper".into(),
            ctl_num: None,
            positive: true,
            add_cause: AddCause::Success,
            error: 0,
        };
        assert!(t.matches(7), "there is only one command per object");

        let t = CommandTermination {
            ctl_num: Some(7),
            ..t
        };
        assert!(t.matches(7));
        assert!(!t.matches(8), "another command's outcome is not this one's");
    }
}
