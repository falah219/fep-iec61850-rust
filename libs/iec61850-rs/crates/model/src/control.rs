//! Controllable objects and the select-before-operate state machine.
//!
//! Ported from `pkg/model/control.go`.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::value::{Timestamp, Value};

/// Default lifetime of a selection, as in the Go `selTimeout` fallback.
pub const DEFAULT_SELECT_TIMEOUT: Duration = Duration::from_secs(30);

/// The IEC 61850-7-2 control model (`ctlModel`) of a controllable data object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum ControlModel {
    /// Not controllable.
    #[default]
    StatusOnly = 0,
    /// Direct-operate, normal security.
    DirectNormal = 1,
    /// Select-before-operate, normal security.
    SboNormal = 2,
    /// Direct-operate, enhanced security.
    DirectEnhanced = 3,
    /// Select-before-operate, enhanced security.
    SboEnhanced = 4,
}

impl ControlModel {
    /// Returns the `ctlModel` code.
    pub fn code(self) -> i32 {
        self as i32
    }

    /// Parses a `ctlModel` code; anything out of range becomes
    /// [`ControlModel::StatusOnly`].
    pub fn from_code(code: i32) -> Self {
        match code {
            1 => ControlModel::DirectNormal,
            2 => ControlModel::SboNormal,
            3 => ControlModel::DirectEnhanced,
            4 => ControlModel::SboEnhanced,
            _ => ControlModel::StatusOnly,
        }
    }

    /// Reports whether the model requires a select before an operate.
    pub fn is_sbo(self) -> bool {
        matches!(self, ControlModel::SboNormal | ControlModel::SboEnhanced)
    }

    /// Reports whether the model uses enhanced security (command termination).
    pub fn is_enhanced(self) -> bool {
        matches!(
            self,
            ControlModel::DirectEnhanced | ControlModel::SboEnhanced
        )
    }
}

/// The IEC 61850-7-2 control-service "additional cause" code returned when a
/// control service is rejected.
///
/// The compact codes below are the library's own; the ones numbered 100+ are
/// standard causes the library's state machine never produces, offset so they
/// cannot collide with the compact set. [`AddCause::standard`] maps either onto
/// the IEC 61850-7-2 Ed.2 wire enumeration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum AddCause {
    /// The service succeeded.
    #[default]
    Success = 0,
    /// Unknown cause.
    Unknown = 1,
    /// The service is not supported by this control model.
    NotSupported = 2,
    /// Blocked by the switching hierarchy.
    BlockedBySwitching = 3,
    /// The select service failed.
    SelectFailed = 5,
    /// The object is in an invalid position.
    InvalidPosition = 6,
    /// The object has already reached the requested position.
    PositionReached = 7,
    /// Operate arrived without a selection.
    ObjectNotSelected = 18,
    /// The object is selected by another client.
    ObjectAlreadySelected = 19,
    /// The client is not authorised.
    NoAccessAuthority = 20,
    /// A command is already executing.
    CommandAlreadyInExec = 22,
    /// The command was cancelled.
    AbortionByCancel = 25,
    /// A time limit was exceeded.
    TimeLimitOver = 26,
    /// The selection expired before the operate (library-specific).
    SelectTimeout = 28,

    /// Parameter change in execution.
    ParameterChange = 106,
    /// Step limit reached.
    StepLimit = 107,
    /// Blocked by mode.
    BlockedByMode = 108,
    /// Blocked by process.
    BlockedByProcess = 109,
    /// Blocked by interlocking.
    BlockedByInterlocking = 110,
    /// Blocked by synchrocheck.
    BlockedBySynchrocheck = 111,
    /// Blocked by health.
    BlockedByHealth = 113,
    /// 1-of-n control violation.
    OneOfNControl = 114,
    /// Abortion by trip.
    AbortionByTrip = 117,
    /// Ended with overshoot.
    EndedWithOvershoot = 121,
    /// Abortion due to deviation.
    AbortionByDeviation = 122,
    /// Abortion by communication loss.
    AbortionByCommLoss = 123,
    /// Blocked by command.
    BlockedByCommand = 124,
    /// No cause given.
    None = 125,
    /// Inconsistent parameters.
    InconsistentParams = 126,
    /// Locked by another client.
    LockedByOtherClient = 127,
}

impl AddCause {
    /// Returns the library's own code.
    pub fn code(self) -> i32 {
        self as i32
    }

    /// Returns the IEC 61850-7-2 `AddCause` code used on the wire
    /// (LastApplError) (Go `Standard`).
    ///
    /// Causes with no standard counterpart map to 0, as in the Go lookup.
    pub fn standard(self) -> i32 {
        use AddCause::*;
        match self {
            Unknown => 0,
            NotSupported => 1,
            BlockedBySwitching => 2,
            SelectFailed => 3,
            InvalidPosition => 4,
            PositionReached => 5,
            ParameterChange => 6,
            StepLimit => 7,
            BlockedByMode => 8,
            BlockedByProcess => 9,
            BlockedByInterlocking => 10,
            BlockedBySynchrocheck => 11,
            CommandAlreadyInExec => 12,
            BlockedByHealth => 13,
            OneOfNControl => 14,
            AbortionByCancel => 15,
            // An expired selection is reported as time-limit-over.
            TimeLimitOver | SelectTimeout => 16,
            AbortionByTrip => 17,
            ObjectNotSelected => 18,
            ObjectAlreadySelected => 19,
            NoAccessAuthority => 20,
            EndedWithOvershoot => 21,
            AbortionByDeviation => 22,
            AbortionByCommLoss => 23,
            BlockedByCommand => 24,
            None => 25,
            InconsistentParams => 26,
            LockedByOtherClient => 27,
            Success => 0,
        }
    }

    /// Converts an IEC 61850-7-2 `AddCause` wire code to the library's cause
    /// (Go `AddCauseFromStandard`).
    ///
    /// Code 16 maps to [`AddCause::TimeLimitOver`]; the library-specific
    /// [`AddCause::SelectTimeout`] is never produced here, matching the Go
    /// lookup which skipped it.
    pub fn from_standard(code: i32) -> Self {
        use AddCause::*;
        match code {
            0 => Unknown,
            1 => NotSupported,
            2 => BlockedBySwitching,
            3 => SelectFailed,
            4 => InvalidPosition,
            5 => PositionReached,
            6 => ParameterChange,
            7 => StepLimit,
            8 => BlockedByMode,
            9 => BlockedByProcess,
            10 => BlockedByInterlocking,
            11 => BlockedBySynchrocheck,
            12 => CommandAlreadyInExec,
            13 => BlockedByHealth,
            14 => OneOfNControl,
            15 => AbortionByCancel,
            16 => TimeLimitOver,
            17 => AbortionByTrip,
            18 => ObjectNotSelected,
            19 => ObjectAlreadySelected,
            20 => NoAccessAuthority,
            21 => EndedWithOvershoot,
            22 => AbortionByDeviation,
            23 => AbortionByCommLoss,
            24 => BlockedByCommand,
            25 => None,
            26 => InconsistentParams,
            27 => LockedByOtherClient,
            _ => Unknown,
        }
    }

    /// Returns a readable name for the cause (Go `String`).
    pub fn name(self) -> &'static str {
        use AddCause::*;
        match self {
            Success => "success",
            Unknown => "unknown",
            NotSupported => "not-supported",
            BlockedBySwitching => "blocked-by-switching-hierarchy",
            SelectFailed => "select-failed",
            InvalidPosition => "invalid-position",
            PositionReached => "position-reached",
            ParameterChange => "parameter-change-in-execution",
            StepLimit => "step-limit",
            BlockedByMode => "blocked-by-mode",
            BlockedByProcess => "blocked-by-process",
            BlockedByInterlocking => "blocked-by-interlocking",
            BlockedBySynchrocheck => "blocked-by-synchrocheck",
            CommandAlreadyInExec => "command-already-in-execution",
            BlockedByHealth => "blocked-by-health",
            OneOfNControl => "1-of-n-control",
            AbortionByCancel => "abortion-by-cancel",
            TimeLimitOver => "time-limit-over",
            AbortionByTrip => "abortion-by-trip",
            ObjectNotSelected => "object-not-selected",
            ObjectAlreadySelected => "object-already-selected",
            NoAccessAuthority => "no-access-authority",
            EndedWithOvershoot => "ended-with-overshoot",
            AbortionByDeviation => "abortion-due-to-deviation",
            AbortionByCommLoss => "abortion-by-communication-loss",
            BlockedByCommand => "blocked-by-command",
            None => "none",
            InconsistentParams => "inconsistent-parameters",
            LockedByOtherClient => "locked-by-other-client",
            SelectTimeout => "select-timeout",
        }
    }

    /// Reports whether the cause signals success.
    pub fn is_success(self) -> bool {
        self == AddCause::Success
    }
}

impl fmt::Display for AddCause {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// An error returned by a control object's apply callback.
#[derive(Debug, Clone, thiserror::Error)]
#[error("{0}")]
pub struct ApplyError(pub String);

impl From<&str> for ApplyError {
    fn from(s: &str) -> Self {
        ApplyError(s.to_string())
    }
}
impl From<String> for ApplyError {
    fn from(s: String) -> Self {
        ApplyError(s)
    }
}

/// Result of a control object's apply callback.
pub type ApplyResult = Result<(), ApplyError>;

/// The callback that performs the physical effect of an operate.
pub type ApplyFn = Arc<dyn Fn(&ControlCommand) -> ApplyResult + Send + Sync>;

/// Carries the parameters of an Oper/SBOw/Cancel control service (the members
/// of the IEC 61850-7-2 control structure).
#[derive(Debug, Clone, Default)]
pub struct ControlCommand {
    /// The target value (bool for SPC/DPC, integer for INC, ...).
    pub ctl_val: Value,
    /// Originator category (1 = bay-control, 2 = station, 3 = remote, ...).
    pub or_cat: i32,
    /// Originator identity.
    pub or_ident: Vec<u8>,
    /// Control sequence number.
    pub ctl_num: u8,
    /// Command timestamp.
    pub t: Timestamp,
    /// Test flag — validate without affecting the process.
    pub test: bool,
    /// Check bits: bit 0 = synchrocheck, bit 1 = interlock-check.
    pub check: u8,
}

impl ControlCommand {
    /// Builds a command carrying `ctl_val` with the current timestamp.
    pub fn new(ctl_val: impl Into<Value>) -> Self {
        Self {
            ctl_val: ctl_val.into(),
            t: Timestamp::now(),
            ..Default::default()
        }
    }

    /// Sets the originator category.
    pub fn with_or_cat(mut self, or_cat: i32) -> Self {
        self.or_cat = or_cat;
        self
    }

    /// Sets the control sequence number.
    pub fn with_ctl_num(mut self, ctl_num: u8) -> Self {
        self.ctl_num = ctl_num;
        self
    }

    /// Marks the command as a test.
    pub fn with_test(mut self, test: bool) -> Self {
        self.test = test;
        self
    }

    /// Sets the check bits.
    pub fn with_check(mut self, check: u8) -> Self {
        self.check = check;
        self
    }

    /// Reports whether synchrocheck was requested.
    pub fn synchrocheck(&self) -> bool {
        self.check & 0b01 != 0
    }

    /// Reports whether interlock-check was requested.
    pub fn interlock_check(&self) -> bool {
        self.check & 0b10 != 0
    }
}

#[derive(Debug, Default)]
struct SelectState {
    selected_by: Option<String>,
    select_exp: Option<Instant>,
    last_ctl_num: u8,
}

/// A controllable data object with a select-before-operate state machine.
///
/// The apply callback performs the actual effect (e.g. moving a breaker); it is
/// called only for a validated, authorised, non-test operate.
pub struct ControlObject {
    /// Object reference `LD/LN.DO`.
    pub reference: String,
    /// The `ctlModel`.
    pub model: ControlModel,
    /// How long a selection stays valid.
    pub select_timeout: Duration,
    apply: Option<ApplyFn>,
    state: Mutex<SelectState>,
}

impl fmt::Debug for ControlObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControlObject")
            .field("reference", &self.reference)
            .field("model", &self.model)
            .field("select_timeout", &self.select_timeout)
            .field("has_apply", &self.apply.is_some())
            .finish()
    }
}

impl ControlObject {
    /// Builds a control object with no apply callback and the default select
    /// timeout.
    pub fn new(reference: impl Into<String>, model: ControlModel) -> Self {
        Self {
            reference: reference.into(),
            model,
            select_timeout: DEFAULT_SELECT_TIMEOUT,
            apply: None,
            state: Mutex::new(SelectState::default()),
        }
    }

    /// Sets the callback invoked on a successful, non-test operate.
    pub fn with_apply<F>(mut self, f: F) -> Self
    where
        F: Fn(&ControlCommand) -> ApplyResult + Send + Sync + 'static,
    {
        self.apply = Some(Arc::new(f));
        self
    }

    /// Sets how long a selection stays valid.
    ///
    /// A zero or negative duration meant "use the default" in Go; a zero
    /// duration here is replaced by [`DEFAULT_SELECT_TIMEOUT`] for the same
    /// behaviour.
    pub fn with_select_timeout(mut self, d: Duration) -> Self {
        self.select_timeout = if d.is_zero() {
            DEFAULT_SELECT_TIMEOUT
        } else {
            d
        };
        self
    }

    fn sel_timeout(&self) -> Duration {
        if self.select_timeout.is_zero() {
            DEFAULT_SELECT_TIMEOUT
        } else {
            self.select_timeout
        }
    }

    /// Implements the SBO select service, reserving the object for the given
    /// association identity (Go `Select`).
    ///
    /// Only valid for select-before-operate control models.
    pub fn select(&self, by: &str, cmd: &ControlCommand) -> AddCause {
        if !self.model.is_sbo() {
            return AddCause::NotSupported;
        }
        let mut st = self.state.lock().expect("control lock poisoned");
        let now = Instant::now();
        if let (Some(holder), Some(exp)) = (&st.selected_by, st.select_exp) {
            if now < exp && holder != by {
                return AddCause::ObjectAlreadySelected;
            }
        }
        st.selected_by = Some(by.to_string());
        st.select_exp = Some(now + self.sel_timeout());
        st.last_ctl_num = cmd.ctl_num;
        AddCause::Success
    }

    /// Implements the operate service for both direct and SBO models,
    /// enforcing selection and expiry for SBO (Go `Operate`).
    ///
    /// On success it invokes the apply callback, unless the command is a test.
    pub fn operate(&self, by: &str, cmd: &ControlCommand) -> AddCause {
        let apply = {
            let mut st = self.state.lock().expect("control lock poisoned");
            match self.model {
                ControlModel::StatusOnly => return AddCause::NotSupported,
                ControlModel::SboNormal | ControlModel::SboEnhanced => {
                    let now = Instant::now();
                    // The three failures are distinct, and a client acts on
                    // the difference: it retries a select that timed out, but
                    // an operate with no select at all is its own mistake, and
                    // an object held by someone else is nobody's to command.
                    match (&st.selected_by, st.select_exp) {
                        (None, _) | (_, None) => return AddCause::ObjectNotSelected,
                        (Some(holder), Some(exp)) => {
                            if now > exp {
                                return AddCause::SelectTimeout;
                            }
                            if holder != by {
                                return AddCause::ObjectAlreadySelected;
                            }
                        }
                    }
                }
                _ => {}
            }
            // Clear the selection: a successful operate consumes it.
            st.selected_by = None;
            st.select_exp = None;
            self.apply.clone()
        };

        if cmd.test {
            return AddCause::Success; // validated but not applied
        }
        if let Some(apply) = apply {
            if apply(cmd).is_err() {
                return AddCause::InvalidPosition;
            }
        }
        AddCause::Success
    }

    /// Implements the cancel service, releasing a selection (Go `Cancel`).
    pub fn cancel(&self, by: &str, _cmd: &ControlCommand) -> AddCause {
        let mut st = self.state.lock().expect("control lock poisoned");
        match &st.selected_by {
            None => AddCause::ObjectNotSelected,
            Some(holder) if holder != by => AddCause::ObjectNotSelected,
            Some(_) => {
                st.selected_by = None;
                st.select_exp = None;
                AddCause::Success
            }
        }
    }

    /// Returns the identity currently holding the selection, if any.
    pub fn selected_by(&self) -> Option<String> {
        self.state
            .lock()
            .expect("control lock poisoned")
            .selected_by
            .clone()
    }

    /// Returns the control sequence number recorded by the last select.
    pub fn last_ctl_num(&self) -> u8 {
        self.state
            .lock()
            .expect("control lock poisoned")
            .last_ctl_num
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn direct_operate_applies() {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = Arc::clone(&hits);
        let co = ControlObject::new("SENSORS/XCBR1.Pos", ControlModel::DirectNormal).with_apply(
            move |_| {
                h.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
        );
        let cmd = ControlCommand::new(true);
        assert_eq!(co.operate("client", &cmd), AddCause::Success);
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn status_only_rejects() {
        let co = ControlObject::new("X", ControlModel::StatusOnly);
        assert_eq!(
            co.operate("c", &ControlCommand::new(true)),
            AddCause::NotSupported
        );
        assert_eq!(
            co.select("c", &ControlCommand::new(true)),
            AddCause::NotSupported
        );
    }

    #[test]
    fn sbo_requires_selection() {
        let co = ControlObject::new("X", ControlModel::SboEnhanced).with_apply(|_| Ok(()));
        let cmd = ControlCommand::new(true);
        // Operate without select: never selected, which is not a timeout.
        assert_eq!(co.operate("c", &cmd), AddCause::ObjectNotSelected);
        // Select then operate.
        assert_eq!(co.select("c", &cmd), AddCause::Success);
        assert_eq!(co.operate("c", &cmd), AddCause::Success);
        // The operate consumed the selection.
        assert_eq!(co.operate("c", &cmd), AddCause::ObjectNotSelected);
    }

    #[test]
    fn sbo_rejects_other_client() {
        let co = ControlObject::new("X", ControlModel::SboNormal).with_apply(|_| Ok(()));
        let cmd = ControlCommand::new(true);
        assert_eq!(co.select("alice", &cmd), AddCause::Success);
        assert_eq!(co.select("bob", &cmd), AddCause::ObjectAlreadySelected);
        // Alice holds it, so it is not bob's to operate.
        assert_eq!(co.operate("bob", &cmd), AddCause::ObjectAlreadySelected);
        assert_eq!(co.operate("alice", &cmd), AddCause::Success);
    }

    #[test]
    fn select_expires() {
        let co = ControlObject::new("X", ControlModel::SboNormal)
            .with_select_timeout(Duration::from_millis(1))
            .with_apply(|_| Ok(()));
        let cmd = ControlCommand::new(true);
        assert_eq!(co.select("c", &cmd), AddCause::Success);
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(co.operate("c", &cmd), AddCause::SelectTimeout);
    }

    #[test]
    fn test_flag_skips_apply() {
        let hits = Arc::new(AtomicUsize::new(0));
        let h = Arc::clone(&hits);
        let co = ControlObject::new("X", ControlModel::DirectNormal).with_apply(move |_| {
            h.fetch_add(1, Ordering::SeqCst);
            Ok(())
        });
        let cmd = ControlCommand::new(true).with_test(true);
        assert_eq!(co.operate("c", &cmd), AddCause::Success);
        assert_eq!(hits.load(Ordering::SeqCst), 0, "test must not apply");
    }

    #[test]
    fn apply_failure_maps_to_invalid_position() {
        let co = ControlObject::new("X", ControlModel::DirectNormal)
            .with_apply(|_| Err(ApplyError::from("breaker stuck")));
        assert_eq!(
            co.operate("c", &ControlCommand::new(true)),
            AddCause::InvalidPosition
        );
    }

    #[test]
    fn cancel_releases_selection() {
        let co = ControlObject::new("X", ControlModel::SboNormal);
        let cmd = ControlCommand::new(true);
        assert_eq!(co.cancel("c", &cmd), AddCause::ObjectNotSelected);
        assert_eq!(co.select("c", &cmd), AddCause::Success);
        assert_eq!(co.cancel("other", &cmd), AddCause::ObjectNotSelected);
        assert_eq!(co.cancel("c", &cmd), AddCause::Success);
        assert_eq!(co.selected_by(), None);
    }

    #[test]
    fn add_cause_standard_mapping() {
        assert_eq!(AddCause::SelectTimeout.standard(), 16);
        assert_eq!(AddCause::TimeLimitOver.standard(), 16);
        assert_eq!(AddCause::from_standard(16), AddCause::TimeLimitOver);
        assert_eq!(AddCause::ObjectNotSelected.standard(), 18);
        assert_eq!(AddCause::from_standard(18), AddCause::ObjectNotSelected);
        assert_eq!(AddCause::from_standard(99), AddCause::Unknown);
        assert_eq!(
            AddCause::NoAccessAuthority.to_string(),
            "no-access-authority"
        );

        // Every standard code round-trips, except the library-only alias.
        for c in 0..28 {
            let cause = AddCause::from_standard(c);
            assert_eq!(cause.standard(), c, "round-trip code {c} via {cause}");
        }
    }

    #[test]
    fn control_model_codes() {
        for c in 0..5 {
            assert_eq!(ControlModel::from_code(c).code(), c);
        }
        assert_eq!(ControlModel::from_code(9), ControlModel::StatusOnly);
        assert!(ControlModel::SboEnhanced.is_sbo());
        assert!(ControlModel::SboEnhanced.is_enhanced());
        assert!(!ControlModel::DirectNormal.is_sbo());
    }
}
