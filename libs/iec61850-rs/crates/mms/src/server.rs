//! The MMS server: it exposes an [`iec61850_model::Server`] over ISO/TCP.
//!
//! Ported from `pkg/mms/server.go`, `nvl.go` and the server half of
//! `varattr.go`.

use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use iec61850_model::{
    AddCause, AttrRef, BasicType as T, BitString, ControlCommand, DataSet, FunctionalConstraint,
    Server as ModelServer, Timestamp, Value,
};
use iec61850_security::{AuditEvent, AuditLogger, Authorizer, Permission};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::assoc::ServerAssociation;
use crate::control::{
    control_service_suffix, decode_control_command, encode_control_struct, last_appl_error_object,
    ControlService, CONTROL_ERROR_BASE,
};
use crate::errors::data_access_error as dae;
use crate::initiate::{build_conclude_response, build_initiate_response, parse_initiate};
use crate::isotp::{IsoConn, Stream};
use crate::link::{server_full_stack_handshake, MmsLink};
use crate::osi::spdu;
use crate::pdu::{
    build_get_name_list_response, build_read_response, build_write_response, confirmed_error,
    confirmed_response, encode_list_of_variable, object_class, parse_get_name_list_request_ex,
    parse_read_request_ex, parse_write_request, svc, tag, AccessResult, Envelope, ObjectName,
    ReadRequest,
};
use crate::refmap::{guess_fc, item_fc, object_name_to_ref};
use crate::report::{
    build_info_report_named, decode_reason, encode_last_appl_error, encode_reason, opt_flds_bits,
    opt_flds_from_bits, LastApplError,
};
use crate::reportmgr::{RcbState, ReportControl, ReportManager, BRCB_ATTRS, URCB_ATTRS};
use crate::typed::decode_bit_string;
use crate::varattr::{plain_type_spec, type_spec_of, TypeSpec};
use crate::{MmsError, Result};

/// Bounds the identifiers returned per GetNameList response; clients page
/// through larger lists with `continueAfter`.
pub const NAME_LIST_PAGE_SIZE: usize = 200;

/// The presentation order of functional constraints (Go `fcOrder`).
pub const FC_ORDER: [&str; 17] = [
    "ST", "MX", "CO", "SP", "SV", "CF", "DC", "SG", "SE", "SR", "BR", "RP", "LG", "GO", "MS", "US",
    "EX",
];

/// Called when an association is established and when it ends.
pub type ConnHook = Arc<dyn Fn(&ServerAssociation, bool) + Send + Sync>;

/// Configures the MMS server.
#[derive(Clone)]
pub struct ServerConfig {
    /// The information model served.
    pub model: Arc<ModelServer>,
    /// When set, connections must be TLS (IEC 62351-4).
    #[cfg(feature = "tls")]
    pub tls: Option<Arc<rustls::ServerConfig>>,
    /// Decides access. `None` allows everything, for development.
    pub authorizer: Option<Arc<dyn Authorizer>>,
    /// Receives audit events.
    pub audit: Option<Arc<dyn AuditLogger>>,
    /// Caps concurrent associations; 0 means unlimited. A hardening control
    /// against resource exhaustion (IEC 62443 SR 7.1/7.2).
    pub max_conns: usize,
    /// Called on connect and disconnect.
    pub conn_hook: Option<ConnHook>,
    /// Bounds how long a single request may take.
    pub read_timeout: Option<Duration>,
}

impl std::fmt::Debug for ServerConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerConfig")
            .field("ied_name", &self.model.ied_name)
            .field("authorized", &self.authorizer.is_some())
            .field("audited", &self.audit.is_some())
            .field("max_conns", &self.max_conns)
            .field("read_timeout", &self.read_timeout)
            .finish()
    }
}

impl ServerConfig {
    /// Builds a configuration over a model.
    pub fn new(model: Arc<ModelServer>) -> Self {
        Self {
            model,
            #[cfg(feature = "tls")]
            tls: None,
            authorizer: None,
            audit: None,
            max_conns: 0,
            conn_hook: None,
            read_timeout: None,
        }
    }

    /// Sets the authorizer.
    pub fn with_authorizer(mut self, a: Arc<dyn Authorizer>) -> Self {
        self.authorizer = Some(a);
        self
    }

    /// Sets the audit logger.
    pub fn with_audit(mut self, a: Arc<dyn AuditLogger>) -> Self {
        self.audit = Some(a);
        self
    }

    /// Caps concurrent associations.
    pub fn with_max_conns(mut self, n: usize) -> Self {
        self.max_conns = n;
        self
    }

    /// Requires TLS on every connection.
    #[cfg(feature = "tls")]
    pub fn with_tls(mut self, tls: Arc<rustls::ServerConfig>) -> Self {
        self.tls = Some(tls);
        self
    }

    /// Sets the per-request read timeout.
    pub fn with_read_timeout(mut self, d: Duration) -> Self {
        self.read_timeout = Some(d);
        self
    }
}

/// An MMS server.
pub struct Server {
    cfg: ServerConfig,
    reports: Arc<ReportManager>,
    conns: AtomicUsize,
    cancel: CancellationToken,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("cfg", &self.cfg)
            .field("conns", &self.conns.load(Ordering::Relaxed))
            .finish()
    }
}

impl Server {
    /// Creates a server from a configuration (Go `NewServer`).
    pub fn new(cfg: ServerConfig) -> Arc<Self> {
        Arc::new(Self {
            cfg,
            reports: Arc::new(ReportManager::new()),
            conns: AtomicUsize::new(0),
            cancel: CancellationToken::new(),
        })
    }

    /// The model this server exposes.
    pub fn model(&self) -> &Arc<ModelServer> {
        &self.cfg.model
    }

    /// The report manager.
    pub fn reports(&self) -> &Arc<ReportManager> {
        &self.reports
    }

    /// Registers a Report Control Block that clients can enable to receive
    /// dataset-change and integrity reports (Go `AddReportControl`).
    pub fn add_report_control(&self, rc: ReportControl) -> Arc<RcbState> {
        self.reports.add(rc)
    }

    /// Number of established associations.
    pub fn connection_count(&self) -> usize {
        self.conns.load(Ordering::Relaxed)
    }

    /// Binds a TCP listener, so callers can learn the address before serving.
    ///
    /// The Go tests polled `Server.Addr()` until the listener appeared; binding
    /// first removes the race.
    pub async fn bind(addr: &str) -> Result<TcpListener> {
        Ok(TcpListener::bind(addr).await?)
    }

    /// Binds `addr` and serves associations until [`Server::close`]
    /// (Go `ListenAndServe`).
    pub async fn listen_and_serve(self: &Arc<Self>, addr: &str) -> Result<()> {
        let listener = Self::bind(addr).await?;
        self.serve(listener).await
    }

    /// Accepts connections on `listener` (Go `Serve`).
    pub async fn serve(self: &Arc<Self>, listener: TcpListener) -> Result<()> {
        let reports = Arc::clone(&self.reports);
        let scan_cancel = self.cancel.clone();
        tokio::spawn(async move { reports.run(scan_cancel).await });

        loop {
            let accepted = tokio::select! {
                _ = self.cancel.cancelled() => return Ok(()),
                a = listener.accept() => a,
            };
            let (stream, peer) = match accepted {
                Ok(v) => v,
                Err(_) if self.cancel.is_cancelled() => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            if self.cfg.max_conns > 0 && self.connection_count() >= self.cfg.max_conns {
                drop(stream);
                continue;
            }
            self.conns.fetch_add(1, Ordering::Relaxed);
            let srv = Arc::clone(self);
            tokio::spawn(async move {
                let _ = srv.handle_conn(stream, peer).await;
                srv.conns.fetch_sub(1, Ordering::Relaxed);
            });
        }
    }

    /// Stops the server (Go `Close`).
    pub fn close(&self) {
        self.cancel.cancel();
    }

    /// The cancellation token the server stops on.
    pub fn cancel_token(&self) -> CancellationToken {
        self.cancel.clone()
    }

    async fn handle_conn(self: &Arc<Self>, stream: TcpStream, peer: SocketAddr) -> Result<()> {
        let mut peer_identity = String::new();
        let mut secure = false;

        #[cfg(feature = "tls")]
        let boxed: Box<dyn Stream> = match &self.cfg.tls {
            Some(tls) => {
                let acceptor = tokio_rustls::TlsAcceptor::from(Arc::clone(tls));
                let tls_stream = acceptor.accept(stream).await?;
                secure = true;
                if let Some(certs) = tls_stream.get_ref().1.peer_certificates() {
                    if let Some(first) = certs.first() {
                        if let Some(cn) = iec61850_security::tls::peer_common_name(first) {
                            peer_identity = cn;
                        }
                    }
                }
                Box::new(tls_stream)
            }
            None => Box::new(stream),
        };
        #[cfg(not(feature = "tls"))]
        let boxed: Box<dyn Stream> = Box::new(stream);

        let inner = Arc::new(iec61850_security::Association::new(
            peer.to_string(),
            peer_identity,
            secure,
        ));
        let ic = Arc::new(IsoConn::accept(boxed).await?);

        // Unsolicited PDUs (reports, LastApplError) are queued here and written
        // by the task below, so the report manager never blocks on the socket.
        let (push_tx, mut push_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let assoc = Arc::new(ServerAssociation::with_push(inner, push_tx));

        if let Some(hook) = &self.cfg.conn_hook {
            hook(&assoc, true);
        }

        // Peek the first payload to decide compact (bare MMS) versus full stack
        // (Session CONNECT). One server therefore accepts both this library's
        // compact clients and third-party stacks using the full OSI layers.
        let first = self
            .recv_with_timeout(&MmsLink::Compact(Arc::clone(&ic)))
            .await;
        let (link, mut pending_first) = match first {
            Ok(first) => {
                if !first.is_empty() && (first[0] == spdu::CN || first[0] == spdu::AC) {
                    match server_full_stack_handshake(Arc::clone(&ic), &first).await {
                        Ok(link) => (Arc::new(link), None),
                        Err(e) => {
                            self.finish_conn(&assoc);
                            return Err(e);
                        }
                    }
                } else {
                    (Arc::new(MmsLink::Compact(Arc::clone(&ic))), Some(first))
                }
            }
            Err(e) => {
                self.finish_conn(&assoc);
                return Err(e);
            }
        };

        // Drain the push queue to the link.
        let writer = {
            let link = Arc::clone(&link);
            tokio::spawn(async move {
                while let Some(pdu) = push_rx.recv().await {
                    if link.send(&pdu).await.is_err() {
                        return;
                    }
                }
            })
        };

        let result = loop {
            let pdu = match pending_first.take() {
                Some(p) => p,
                // Closing the server ends live associations too, not just the
                // accept loop. A client whose server went away should learn it
                // from the dropped connection rather than from its own request
                // timeout — and an association that never ends holds its
                // report-control-block reservation with it.
                None => tokio::select! {
                    biased;
                    _ = self.cancel.cancelled() => break Ok(()),
                    r = self.recv_with_timeout(&link) => match r {
                        Ok(p) => p,
                        Err(e) => break Err(e),
                    },
                },
            };
            let (resp, close_after) = self.dispatch(&assoc, &pdu);
            if let Some(resp) = resp {
                if let Err(e) = link.send(&resp).await {
                    break Err(e);
                }
            }
            if close_after {
                break Ok(());
            }
        };

        writer.abort();
        let _ = link.close().await;
        self.finish_conn(&assoc);
        result
    }

    fn finish_conn(&self, assoc: &Arc<ServerAssociation>) {
        self.reports.remove_assoc(assoc);
        if let Some(hook) = &self.cfg.conn_hook {
            hook(assoc, false);
        }
    }

    async fn recv_with_timeout(&self, link: &MmsLink) -> Result<Vec<u8>> {
        match self.cfg.read_timeout {
            None => link.recv().await,
            Some(d) => match tokio::time::timeout(d, link.recv()).await {
                Ok(r) => r,
                Err(_) => Err(MmsError::Timeout),
            },
        }
    }

    /// Handles one request PDU, returning the response, if any, and whether to
    /// close the association afterwards (Go `dispatch`).
    pub fn dispatch(&self, assoc: &Arc<ServerAssociation>, pdu: &[u8]) -> (Option<Vec<u8>>, bool) {
        let Ok(env) = Envelope::decode(pdu) else {
            return (None, true);
        };
        match env.tag {
            tag::INITIATE_REQ => {
                let p = parse_initiate(&env.raw);
                (Some(build_initiate_response(&p)), false)
            }
            tag::CONCLUDE_REQ => (Some(build_conclude_response()), true),
            tag::CONFIRMED_REQ => (Some(self.handle_confirmed(assoc, &env)), false),
            _ => (None, false),
        }
    }

    fn handle_confirmed(&self, assoc: &Arc<ServerAssociation>, env: &Envelope) -> Vec<u8> {
        match env.service_tag {
            Some(svc::READ) => self.handle_read(assoc, env),
            Some(svc::WRITE) => self.handle_write(assoc, env),
            Some(svc::GET_NAME_LIST) => self.handle_get_name_list(assoc, env),
            Some(svc::GET_NVL_ATTRS) => self.handle_get_nvl_attr(assoc, env),
            Some(svc::GET_VAR_ACCESS) => self.handle_get_var_acc(assoc, env),
            // object-access-unsupported
            _ => confirmed_error(env.invoke_id, 5, 9),
        }
    }

    fn audit(
        &self,
        assoc: &ServerAssociation,
        perm: Permission,
        reference: &str,
        allowed: bool,
        detail: &str,
    ) {
        if let Some(audit) = &self.cfg.audit {
            audit.log(
                &AuditEvent::now(Some(assoc.inner()), perm, reference, allowed).with_detail(detail),
            );
        }
    }

    fn authorize(
        &self,
        assoc: &ServerAssociation,
        perm: Permission,
        reference: &str,
    ) -> std::result::Result<(), String> {
        match &self.cfg.authorizer {
            None => Ok(()),
            Some(a) => a
                .authorize(assoc.inner(), perm, reference)
                .map_err(|e| e.to_string()),
        }
    }

    // --- Read -------------------------------------------------------------

    fn handle_read(&self, assoc: &Arc<ServerAssociation>, env: &Envelope) -> Vec<u8> {
        let names = match parse_read_request_ex(&env.service) {
            Ok(ReadRequest::Variables(names)) => names,
            // A dataset read (IEC 61850-7-2 GetDataSetValues): every member in
            // one response, in dataset order.
            Ok(ReadRequest::NamedList(name)) => {
                return self.handle_read_data_set(assoc, env, &name)
            }
            Err(_) => return confirmed_error(env.invoke_id, 5, 7), // type-inconsistent
        };
        let mut results = Vec::with_capacity(names.len());
        for n in &names {
            // Report control block attributes.
            if let Some((st, attr)) = self.reports.lookup(&n.domain, &n.item) {
                results.push(self.handle_rcb_read(assoc, &st, &attr));
                continue;
            }
            // Reading `$CO$...$SBO` is the normal-security SBO select service:
            // it reserves the object and returns its reference on success.
            if let Some((ControlService::Sbo, co_ref)) = control_service_suffix(&n.domain, &n.item)
            {
                results.push(self.handle_sbo_select(assoc, &co_ref));
                continue;
            }
            let reference = object_name_to_ref(n);
            if let Err(why) = self.authorize(assoc, Permission::Read, &reference) {
                self.audit(assoc, Permission::Read, &reference, false, &why);
                results.push(AccessResult::Failure(dae::OBJECT_ACCESS_DENIED));
                continue;
            }
            match self.cfg.model.object_reference(&reference) {
                None => {
                    self.audit(assoc, Permission::Read, &reference, false, "not found");
                    results.push(AccessResult::Failure(dae::OBJECT_NON_EXISTENT));
                }
                Some(attr) => {
                    self.audit(assoc, Permission::Read, &reference, true, "");
                    let fc = item_fc(&n.item).map(FunctionalConstraint::parse);
                    results.push(AccessResult::Success(attr_to_value_fc(&attr, fc.as_ref())));
                }
            }
        }
        build_read_response(env.invoke_id, &results)
    }

    /// Reads every member of a dataset in one response.
    ///
    /// A member whose reference does not resolve is reported as one failed
    /// access result rather than failing the whole read, so a client still
    /// gets the members that do resolve and can see which one is misconfigured.
    fn handle_read_data_set(
        &self,
        assoc: &Arc<ServerAssociation>,
        env: &Envelope,
        name: &ObjectName,
    ) -> Vec<u8> {
        let reference = format!("{}/{}", name.domain, name.item);
        if let Err(why) = self.authorize(assoc, Permission::Read, &reference) {
            self.audit(assoc, Permission::Read, &reference, false, &why);
            return build_read_response(
                env.invoke_id,
                &[AccessResult::Failure(dae::OBJECT_ACCESS_DENIED)],
            );
        }
        let Some(ds) = self.find_data_set(&name.domain, &name.item) else {
            self.audit(assoc, Permission::Read, &reference, false, "not found");
            return build_read_response(
                env.invoke_id,
                &[AccessResult::Failure(dae::OBJECT_NON_EXISTENT)],
            );
        };
        let results: Vec<AccessResult> = ds
            .entries()
            .iter()
            .map(|e| match &e.attr {
                Some(attr) => AccessResult::Success(attr_to_value_fc(attr, e.fc.as_ref())),
                None => AccessResult::Failure(dae::OBJECT_NON_EXISTENT),
            })
            .collect();
        self.audit(
            assoc,
            Permission::Read,
            &reference,
            true,
            &format!("{} members", results.len()),
        );
        build_read_response(env.invoke_id, &results)
    }

    // --- Write ------------------------------------------------------------

    fn handle_write(&self, assoc: &Arc<ServerAssociation>, env: &Envelope) -> Vec<u8> {
        let Ok((names, values)) = parse_write_request(&env.service) else {
            return confirmed_error(env.invoke_id, 5, 7);
        };
        let mut results = Vec::with_capacity(names.len());
        for (i, n) in names.iter().enumerate() {
            let value = values.get(i).cloned().unwrap_or(Value::Null);

            // Report control block writes (RptEna, GI, ...) manage subscriptions.
            if let Some((st, attr)) = self.reports.lookup(&n.domain, &n.item) {
                results.push(self.handle_rcb_write(assoc, &st, &attr, &value));
                continue;
            }
            // Control services are routed to the control state machine rather
            // than a plain data write.
            if let Some((service, co_ref)) = control_service_suffix(&n.domain, &n.item) {
                if service != ControlService::Sbo {
                    results.push(self.handle_control(assoc, service, &co_ref, &value));
                    continue;
                }
            }
            let reference = object_name_to_ref(n);
            let perm = if n.item.contains("$CO$") || n.item.contains("Oper") {
                Permission::Control
            } else {
                Permission::Write
            };
            if let Err(why) = self.authorize(assoc, perm, &reference) {
                self.audit(assoc, perm, &reference, false, &why);
                results.push(AccessResult::Failure(dae::OBJECT_ACCESS_DENIED));
                continue;
            }
            let Some(attr) = self.cfg.model.object_reference(&reference) else {
                self.audit(assoc, perm, &reference, false, "not found");
                results.push(AccessResult::Failure(dae::OBJECT_NON_EXISTENT));
                continue;
            };
            match attr.set(coerce_to_attr(&attr, &value)) {
                Err(e) => {
                    self.audit(assoc, perm, &reference, false, &e.to_string());
                    results.push(AccessResult::Failure(dae::OBJECT_VALUE_INVALID));
                }
                Ok(()) => {
                    self.audit(assoc, perm, &reference, true, &format!("value={value}"));
                    results.push(AccessResult::ok());
                }
            }
        }
        build_write_response(env.invoke_id, &results)
    }

    // --- Report control blocks -------------------------------------------

    /// Processes a write to a report control block attribute: `RptEna`
    /// enables or disables the subscription for this association, and `GI`
    /// triggers a general-interrogation report (Go `handleRCBWrite`).
    ///
    /// Enabling reporting requires read permission: the client is subscribing
    /// to data it must be allowed to read.
    fn handle_rcb_write(
        &self,
        assoc: &Arc<ServerAssociation>,
        st: &Arc<RcbState>,
        attr: &str,
        value: &Value,
    ) -> AccessResult {
        let cfg = st.config();
        let reference = cfg.reference();
        if let Err(why) = self.authorize(assoc, Permission::Read, &reference) {
            self.audit(
                assoc,
                Permission::Read,
                &reference,
                false,
                &format!("rcb {attr}: {why}"),
            );
            return AccessResult::Failure(dae::OBJECT_ACCESS_DENIED);
        }
        match attr {
            "RptEna" => {
                if value.as_bool().unwrap_or(false) {
                    st.enable(assoc);
                    self.audit(assoc, Permission::Read, &reference, true, "report enabled");
                } else {
                    st.disable(assoc);
                    self.audit(assoc, Permission::Read, &reference, true, "report disabled");
                }
                AccessResult::ok()
            }
            "GI" => {
                if value.as_bool().unwrap_or(false) {
                    st.general_interrogation(assoc);
                    self.audit(
                        assoc,
                        Permission::Read,
                        &reference,
                        true,
                        "general interrogation",
                    );
                }
                AccessResult::ok()
            }
            "IntgPd" => match value.as_i64() {
                Some(n) if n >= 0 => {
                    st.update_config(|c| c.integrity_period = Duration::from_millis(n as u64));
                    self.audit(
                        assoc,
                        Permission::Write,
                        &reference,
                        true,
                        &format!("IntgPd={n}ms"),
                    );
                    AccessResult::ok()
                }
                _ => AccessResult::Failure(dae::TYPE_INCONSISTENT),
            },
            "BufTm" => match value.as_i64() {
                Some(n) if n >= 0 => {
                    st.update_config(|c| c.buf_time = Duration::from_millis(n as u64));
                    AccessResult::ok()
                }
                _ => AccessResult::Failure(dae::TYPE_INCONSISTENT),
            },
            "TrgOps" => match value.as_bytes() {
                Some(raw) => {
                    let trg = decode_reason(raw);
                    st.update_config(|c| c.trg_ops = trg);
                    self.audit(assoc, Permission::Write, &reference, true, "TrgOps updated");
                    AccessResult::ok()
                }
                None => AccessResult::Failure(dae::TYPE_INCONSISTENT),
            },
            "OptFlds" => match value.as_bytes() {
                Some(raw) => {
                    let flds = opt_flds_from_bits(&decode_bit_string(raw));
                    st.update_config(|c| c.opt_flds = flds);
                    AccessResult::ok()
                }
                None => AccessResult::Failure(dae::TYPE_INCONSISTENT),
            },
            // Other RCB attributes (RptID, DatSet, Resv, PurgeBuf, EntryID)
            // are accepted but treated as read-mostly configuration.
            _ => AccessResult::ok(),
        }
    }

    /// Returns the value of a report control block attribute, or the whole RCB
    /// structure when `attr` is empty (Go `handleRCBRead`).
    fn handle_rcb_read(
        &self,
        assoc: &Arc<ServerAssociation>,
        st: &Arc<RcbState>,
        attr: &str,
    ) -> AccessResult {
        let cfg = st.config();
        let reference = cfg.reference();
        if self.authorize(assoc, Permission::Read, &reference).is_err() {
            return AccessResult::Failure(dae::OBJECT_ACCESS_DENIED);
        }
        if attr.is_empty() {
            let attrs: &[&str] = if cfg.buffered() {
                &BRCB_ATTRS
            } else {
                &URCB_ATTRS
            };
            let members = attrs
                .iter()
                .map(|a| self.rcb_attr_value(assoc, st, a).unwrap_or(Value::Null))
                .collect();
            return AccessResult::Success(Value::Structure(members));
        }
        match self.rcb_attr_value(assoc, st, attr) {
            None => AccessResult::Failure(dae::OBJECT_NON_EXISTENT),
            Some(v) => AccessResult::Success(v),
        }
    }

    /// Returns one report control block attribute value
    /// (Go `rcbAttrValue`).
    pub fn rcb_attr_value(
        &self,
        assoc: &Arc<ServerAssociation>,
        st: &Arc<RcbState>,
        attr: &str,
    ) -> Option<Value> {
        use crate::report::opt;
        let cfg = st.config();
        let seq = st.seq_num();
        let mut flds = cfg.opt_flds
            | opt::SEQ_NUM
            | opt::TIME_STAMP
            | opt::REASON
            | opt::DATA_SET
            | opt::CONF_REV;
        if cfg.buffered() {
            flds |= opt::ENTRY_ID;
        }
        Some(match attr {
            "RptID" => Value::VisibleString(cfg.rpt_id.clone()),
            "RptEna" => Value::Bool(st.enabled_for(assoc)),
            "Resv" | "GI" | "PurgeBuf" => Value::Bool(false),
            "ResvTms" => Value::Int(0),
            "DatSet" => Value::VisibleString(cfg.data_set_ref()),
            "ConfRev" => Value::Uint(cfg.conf_rev as u64),
            "OptFlds" => Value::BitString(BitString::new(opt_flds_bits(flds))),
            "BufTm" => Value::Uint(cfg.buf_time.as_millis() as u64),
            "SqNum" => Value::Uint(if cfg.buffered() {
                seq as u64
            } else {
                (seq as u8) as u64
            }),
            "TrgOps" => {
                let bits = decode_bit_string(&encode_reason(cfg.trg_ops));
                Value::BitString(BitString::new(bits[..6.min(bits.len())].to_vec()))
            }
            "IntgPd" => Value::Uint(cfg.integrity_period.as_millis() as u64),
            "EntryID" => Value::OctetString(vec![
                0,
                0,
                0,
                0,
                (seq >> 24) as u8,
                (seq >> 16) as u8,
                (seq >> 8) as u8,
                seq as u8,
            ]),
            "TimeOfEntry" => Value::Timestamp(Timestamp::now()),
            _ => return None,
        })
    }

    // --- Control ----------------------------------------------------------

    /// Implements the normal-security SBO select, a read of the `SBO` object:
    /// it authorizes, selects the object, and returns its reference on success
    /// (Go `handleSBOSelect`).
    fn handle_sbo_select(&self, assoc: &Arc<ServerAssociation>, co_ref: &str) -> AccessResult {
        if let Err(why) = self.authorize(assoc, Permission::Control, co_ref) {
            self.audit(
                assoc,
                Permission::Control,
                co_ref,
                false,
                &format!("SBO select: {why}"),
            );
            return AccessResult::Failure(dae::OBJECT_ACCESS_DENIED);
        }
        let Some(co) = self.cfg.model.control(co_ref) else {
            return AccessResult::Failure(dae::OBJECT_NON_EXISTENT);
        };
        let cause = co.select(&assoc.identity(), &ControlCommand::default());
        let allowed = cause.is_success();
        self.audit(
            assoc,
            Permission::Control,
            co_ref,
            allowed,
            &format!("SBO select -> {cause}"),
        );
        if !allowed {
            return AccessResult::Failure(CONTROL_ERROR_BASE + cause.code());
        }
        AccessResult::Success(Value::VisibleString(co_ref.to_string()))
    }

    /// Routes a control service to the model control object with RBAC gating
    /// and audit (Go `handleControl`).
    ///
    /// On rejection the write result's failure code carries the
    /// [`AddCause`](iec61850_model::AddCause) offset by
    /// [`CONTROL_ERROR_BASE`].
    fn handle_control(
        &self,
        assoc: &Arc<ServerAssociation>,
        service: ControlService,
        co_ref: &str,
        value: &Value,
    ) -> AccessResult {
        if let Err(why) = self.authorize(assoc, Permission::Control, co_ref) {
            self.audit(
                assoc,
                Permission::Control,
                co_ref,
                false,
                &format!("control {service}: {why}"),
            );
            return AccessResult::Failure(dae::OBJECT_ACCESS_DENIED);
        }
        let Some(co) = self.cfg.model.control(co_ref) else {
            self.audit(
                assoc,
                Permission::Control,
                co_ref,
                false,
                "control object not found",
            );
            return AccessResult::Failure(dae::OBJECT_NON_EXISTENT);
        };
        let Some(cmd) = decode_control_command(value) else {
            self.audit(
                assoc,
                Permission::Control,
                co_ref,
                false,
                "malformed control structure",
            );
            return AccessResult::Failure(dae::TYPE_INCONSISTENT);
        };

        let by = assoc.identity();
        let cause = match service {
            ControlService::SboWithValue => co.select(&by, &cmd),
            ControlService::Oper => co.operate(&by, &cmd),
            ControlService::Cancel => co.cancel(&by, &cmd),
            ControlService::Sbo => AddCause::NotSupported,
        };
        let allowed = cause.is_success();
        self.audit(
            assoc,
            Permission::Control,
            co_ref,
            allowed,
            &format!(
                "{service} ctlVal={} test={} -> {cause}",
                cmd.ctl_val, cmd.test
            ),
        );
        if !allowed {
            // IEC 61850-8-1 §20.2: report the AddCause in a LastApplError
            // information report ahead of the negative write response, so that
            // standard clients learn why the control failed.
            assoc.push(build_info_report_named(
                "LastApplError",
                &encode_last_appl_error(&LastApplError {
                    cntrl_obj: last_appl_error_object(co_ref, service),
                    error: 1,
                    or_cat: cmd.or_cat,
                    or_ident: cmd.or_ident.clone(),
                    ctl_num: cmd.ctl_num as u32,
                    add_cause: cause,
                }),
            ));
            return AccessResult::Failure(CONTROL_ERROR_BASE + cause.code());
        }
        // IEC 61850-8-1 §20.2: with enhanced security the positive write
        // response only acknowledges the command. Once the process has
        // followed, report the outcome by sending the Oper structure back, so
        // the client learns the command actually took effect.
        if service == ControlService::Oper && co.model.is_enhanced() {
            assoc.push(build_info_report_named(
                &last_appl_error_object(co_ref, service),
                &encode_control_struct(&cmd),
            ));
        }
        AccessResult::ok()
    }

    // --- Browsing ---------------------------------------------------------

    fn handle_get_name_list(&self, assoc: &Arc<ServerAssociation>, env: &Envelope) -> Vec<u8> {
        let Ok(req) = parse_get_name_list_request_ex(&env.service) else {
            return confirmed_error(env.invoke_id, 5, 7);
        };
        let scope = if req.vmd_scope {
            "VMD".to_string()
        } else {
            req.domain.clone()
        };
        if let Err(why) = self.authorize(assoc, Permission::Browse, &scope) {
            self.audit(assoc, Permission::Browse, &scope, false, &why);
            return confirmed_error(env.invoke_id, 5, 3);
        }
        let names: Vec<String> = match req.obj_class {
            object_class::DOMAIN => {
                let mut n: Vec<String> = self
                    .cfg
                    .model
                    .logical_devices()
                    .iter()
                    .map(|ld| ld.name.clone())
                    .collect();
                n.sort();
                n
            }
            object_class::NAMED_VARIABLE_LIST => self.enumerate_data_sets(&req.domain),
            object_class::NAMED_VARIABLE if !req.vmd_scope => self.enumerate(&req.domain),
            _ => Vec::new(),
        };

        let start = if req.continue_after.is_empty() {
            0
        } else {
            match names.binary_search(&req.continue_after) {
                Ok(i) => i + 1,
                Err(i) => i,
            }
        };
        let end = (start + NAME_LIST_PAGE_SIZE).min(names.len());
        let more = start + NAME_LIST_PAGE_SIZE < names.len();
        let page = names.get(start..end).unwrap_or_default();
        self.audit(
            assoc,
            Permission::Browse,
            &scope,
            true,
            &format!("{} names", page.len()),
        );
        build_get_name_list_response(env.invoke_id, page, more)
    }

    /// Lists the MMS variable names of a logical device as an IEC 61850-8-1
    /// server does: every LN, `LN$FC`, `LN$FC$DO` and nested attribute, plus
    /// report control blocks and control service structures, sorted
    /// (Go `enumerate`).
    pub fn enumerate(&self, domain: &str) -> Vec<String> {
        let Some(ld) = self.cfg.model.logical_device(domain) else {
            return Vec::new();
        };
        let mut set: BTreeSet<String> = BTreeSet::new();
        for ln in &ld.logical_nodes {
            set.insert(ln.name.clone());
            for obj in &ln.data_objects {
                for fc_name in FC_ORDER {
                    let fc = FunctionalConstraint::parse(fc_name);
                    let mut sub = Vec::new();
                    for a in &obj.attributes {
                        collect_fc_names(
                            a,
                            &fc,
                            &format!("{}${fc_name}${}", ln.name, obj.name),
                            &mut sub,
                        );
                    }
                    if fc_name == "CO"
                        && self
                            .cfg
                            .model
                            .control(&format!("{domain}/{}.{}", ln.name, obj.name))
                            .is_some()
                    {
                        let base = format!("{}$CO${}", ln.name, obj.name);
                        sub.push(format!("{base}$Oper"));
                        sub.push(format!("{base}$SBOw"));
                        sub.push(format!("{base}$Cancel"));
                        sub.push(format!("{base}$SBO"));
                    }
                    if sub.is_empty() {
                        continue;
                    }
                    set.insert(format!("{}${fc_name}", ln.name));
                    set.insert(format!("{}${fc_name}${}", ln.name, obj.name));
                    set.extend(sub);
                }
            }
        }
        for rc in self.reports.for_domain(domain) {
            let parts: Vec<&str> = rc.name.splitn(3, '$').collect();
            if parts.len() == 3 {
                set.insert(parts[0].to_string());
                set.insert(format!("{}${}", parts[0], parts[1]));
            }
            set.insert(rc.name.clone());
            let attrs: &[&str] = if rc.buffered() {
                &BRCB_ATTRS
            } else {
                &URCB_ATTRS
            };
            for a in attrs {
                set.insert(format!("{}${a}", rc.name));
            }
        }
        set.into_iter().collect()
    }

    /// Lists the datasets attached to the logical nodes of a domain, plus
    /// those referenced by report control blocks (Go `enumerateDataSets`).
    pub fn enumerate_data_sets(&self, domain: &str) -> Vec<String> {
        let mut set: BTreeSet<String> = BTreeSet::new();
        if let Some(ld) = self.cfg.model.logical_device(domain) {
            for ln in &ld.logical_nodes {
                for ds in ln.data_sets() {
                    set.insert(format!("{}${}", ln.name, ds.name));
                }
            }
        }
        for rc in self.reports.for_domain(domain) {
            if let Some(ds) = &rc.data_set {
                if !ds.name.contains('$') {
                    set.insert(format!("LLN0${}", ds.name));
                }
            }
        }
        set.into_iter().collect()
    }

    /// Resolves `LN$name` within a domain from LN datasets or RCBs
    /// (Go `findDataSet`).
    pub fn find_data_set(&self, domain: &str, item: &str) -> Option<Arc<DataSet>> {
        let (ln_name, ds_name) = item.split_once('$')?;
        if let Some(ld) = self.cfg.model.logical_device(domain) {
            if let Some(ln) = ld.logical_node(ln_name) {
                if let Some(ds) = ln.data_set(ds_name) {
                    return Some(ds);
                }
            }
        }
        for rc in self.reports.for_domain(domain) {
            if let Some(ds) = &rc.data_set {
                if ds.name == ds_name || ds.name == item {
                    return Some(Arc::clone(ds));
                }
            }
        }
        None
    }

    fn handle_get_nvl_attr(&self, assoc: &Arc<ServerAssociation>, env: &Envelope) -> Vec<u8> {
        let Ok(n) = ObjectName::decode(&env.service) else {
            return confirmed_error(env.invoke_id, 5, 7);
        };
        if self
            .authorize(assoc, Permission::Browse, &n.domain)
            .is_err()
        {
            return confirmed_error(env.invoke_id, 5, 3);
        }
        let Some(ds) = self.find_data_set(&n.domain, &n.item) else {
            return confirmed_error(env.invoke_id, 2, 10);
        };
        let names: Vec<ObjectName> = ds
            .entries()
            .iter()
            .map(|e| ref_to_object_name(&e.reference, e.fc.as_ref()))
            .collect();
        let mut body = Vec::new();
        ber_tlv(&mut body, 0x80, &[0]); // mmsDeletable [0] FALSE
        let mut lv = encode_list_of_variable(&names);
        lv[0] = 0xA1; // re-tag listOfVariable [0] as [1]
        body.extend_from_slice(&lv);
        confirmed_response(env.invoke_id, svc::GET_NVL_ATTRS, &body)
    }

    fn handle_get_var_acc(&self, assoc: &Arc<ServerAssociation>, env: &Envelope) -> Vec<u8> {
        let mut r = iec61850_ber::Reader::new(&env.service);
        let Ok((0xA0, v)) = r.read_tlv() else {
            return confirmed_error(env.invoke_id, 5, 7);
        };
        let Ok(n) = ObjectName::decode(v) else {
            return confirmed_error(env.invoke_id, 5, 7);
        };
        let reference = object_name_to_ref(&n);
        if self
            .authorize(assoc, Permission::Browse, &reference)
            .is_err()
        {
            return confirmed_error(env.invoke_id, 5, 3);
        }

        let ts = if let Some((st, attr)) = self.reports.lookup(&n.domain, &n.item) {
            let val = self.rcb_attr_value(assoc, &st, &attr);
            match (attr.is_empty(), val) {
                (false, Some(v)) => plain_type_spec(&v),
                _ => {
                    let cfg = st.config();
                    let attrs: &[&str] = if cfg.buffered() {
                        &BRCB_ATTRS
                    } else {
                        &URCB_ATTRS
                    };
                    let components = attrs
                        .iter()
                        .map(|a| {
                            let v = self.rcb_attr_value(assoc, &st, a).unwrap_or(Value::Null);
                            plain_type_spec(&v).named(*a)
                        })
                        .collect();
                    TypeSpec::structure(components)
                }
            }
        } else {
            match self.cfg.model.object_reference(&reference) {
                None => return confirmed_error(env.invoke_id, 2, 10),
                Some(attr) => {
                    let fc = item_fc(&n.item).map(FunctionalConstraint::parse);
                    type_spec_of(&attr, fc.as_ref())
                }
            }
        };

        let mut body = Vec::new();
        ber_tlv(&mut body, 0x80, &[0]); // mmsDeletable [0] FALSE
        ber_tlv(&mut body, 0xA2, &ts.encode()); // typeDescription [2]
        confirmed_response(env.invoke_id, svc::GET_VAR_ACCESS, &body)
    }
}

fn ber_tlv(dst: &mut Vec<u8>, tag: u8, value: &[u8]) {
    iec61850_ber::tlv(dst, tag, value);
}

/// Converts `LD/LN.DO.DA` plus an optional FC to an MMS object name
/// (Go `refToObjectName`).
pub fn ref_to_object_name(reference: &str, fc: Option<&FunctionalConstraint>) -> ObjectName {
    let (ld, rest) = reference.split_once('/').unwrap_or(("", reference));
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() < 2 {
        return ObjectName::new(ld, rest);
    }
    let fc_name: String = match fc {
        Some(f) => f.as_str().to_string(),
        None => {
            let da = if parts.len() > 2 {
                parts[parts.len() - 1]
            } else {
                ""
            };
            if da == "f" || da == "mag" {
                "MX".to_string()
            } else {
                guess_fc(parts[1], da).to_string()
            }
        }
    };
    ObjectName::new(
        ld,
        format!("{}${fc_name}${}", parts[0], parts[1..].join("$")),
    )
}

/// Appends the MMS names of `attr` and its children that carry functional
/// constraint `fc` (Go `collectFCNames`).
pub fn collect_fc_names(
    attr: &AttrRef,
    fc: &FunctionalConstraint,
    prefix: &str,
    out: &mut Vec<String>,
) {
    if !attr.has_fc(fc) {
        return;
    }
    let name = format!("{prefix}${}", attr.name);
    out.push(name.clone());
    for c in &attr.children {
        if attr.fc.as_ref() == Some(fc) {
            // Children of an FC-typed struct inherit its FC.
            let child = format!("{name}${}", c.name);
            out.push(child.clone());
            collect_inherited(c, &child, out);
            continue;
        }
        collect_fc_names(c, fc, &name, out);
    }
}

fn collect_inherited(attr: &AttrRef, name: &str, out: &mut Vec<String>) {
    for c in &attr.children {
        let child = format!("{name}${}", c.name);
        out.push(child.clone());
        collect_inherited(c, &child, out);
    }
}

/// Renders an attribute as MMS data, keeping only the members carrying `fc`
/// when it is a structure without its own FC, e.g. a whole data object
/// (Go `attrToValueFC`).
pub fn attr_to_value_fc(attr: &AttrRef, fc: Option<&FunctionalConstraint>) -> Value {
    let own_matches = match (attr.fc.as_ref(), fc) {
        (Some(own), Some(want)) => own == want,
        _ => false,
    };
    if attr.ty != T::Struct || fc.is_none() || own_matches {
        return attr_to_value(attr);
    }
    let want = fc.expect("checked above");
    let members = attr
        .children
        .iter()
        .filter(|c| c.has_fc(want))
        .map(|c| attr_to_value_fc(c, fc))
        .collect();
    Value::Structure(members)
}

/// Renders an attribute as MMS data (Go `attrToValue`).
pub fn attr_to_value(attr: &AttrRef) -> Value {
    if attr.ty == T::Struct {
        return Value::Structure(attr.children.iter().map(attr_to_value).collect());
    }
    attr.wire_value()
}

/// Adapts a decoded MMS value to the attribute's declared type, e.g. a wire
/// integer into the narrower type a status expects (Go `coerceToAttr`).
pub fn coerce_to_attr(attr: &AttrRef, v: &Value) -> Value {
    match attr.ty {
        T::Int8 | T::Int16 | T::Int32 | T::Enum | T::CodedEnum => {
            if let Some(n) = v.as_i64() {
                return Value::Int(n);
            }
            if attr.ty == T::CodedEnum {
                if let Some(raw) = v.as_bytes() {
                    let bits = decode_bit_string(raw);
                    return Value::Int(BitString::new(bits).to_coded_enum() as i64);
                }
            }
        }
        T::Int64 | T::Int128 => {
            if let Some(n) = v.as_i64() {
                return Value::Int(n);
            }
        }
        T::Uint8 | T::Uint16 | T::Uint32 => {
            if let Some(n) = v.as_u64() {
                return Value::Uint(n);
            }
            if let Some(n) = v.as_i64() {
                if n >= 0 {
                    return Value::Uint(n as u64);
                }
            }
        }
        T::Float32 => match v {
            Value::Float64(f) => return Value::Float32(*f as f32),
            Value::Float32(_) => return v.clone(),
            _ => {}
        },
        T::Float64 => match v {
            Value::Float32(f) => return Value::Float64(*f as f64),
            Value::Float64(_) => return v.clone(),
            _ => {}
        },
        T::Quality => {
            if let Some(q) = iec61850_data::quality_from_value(v) {
                return Value::Quality(q);
            }
        }
        T::BitString => {
            if let Some(raw) = v.as_bytes() {
                return Value::RawBitString(raw.to_vec());
            }
        }
        _ => {}
    }
    v.clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use iec61850_model::{cdc, DataAttribute, LogicalDevice, LogicalNode};

    fn test_model() -> Arc<ModelServer> {
        let srv = ModelServer::new("IED1");
        let mmxu = LogicalNode::new("MMXU1", "MMXU")
            .with_do(cdc::mv("Hz", 50.0))
            .with_do(cdc::mv("PhV", 230.0));
        let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
        srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu).with_ln(xcbr));
        srv
    }

    fn server() -> Arc<Server> {
        Server::new(ServerConfig::new(test_model()))
    }

    #[test]
    fn enumerate_lists_standards_shaped_names() {
        let s = server();
        let names = s.enumerate("SENSORS");
        assert!(names.contains(&"MMXU1".to_string()));
        assert!(names.contains(&"MMXU1$MX".to_string()));
        assert!(names.contains(&"MMXU1$MX$Hz".to_string()));
        assert!(names.contains(&"MMXU1$MX$Hz$mag$f".to_string()));
        assert!(names.contains(&"XCBR1$ST$Pos".to_string()));
        assert!(names.contains(&"XCBR1$ST$Pos$stVal".to_string()));
        // The list is sorted and free of duplicates.
        let mut sorted = names.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(names, sorted);
        assert!(s.enumerate("NOPE").is_empty());
    }

    #[test]
    fn enumerate_includes_control_services_for_controllable_objects() {
        let model = test_model();
        model.add_control(iec61850_model::ControlObject::new(
            "SENSORS/XCBR1.Pos",
            iec61850_model::ControlModel::SboEnhanced,
        ));
        let s = Server::new(ServerConfig::new(model));
        let names = s.enumerate("SENSORS");
        for suffix in ["Oper", "SBOw", "Cancel", "SBO"] {
            assert!(
                names.contains(&format!("XCBR1$CO$Pos${suffix}")),
                "missing {suffix}"
            );
        }
    }

    #[test]
    fn enumerate_includes_report_control_blocks() {
        let s = server();
        let ds = DataSet::from_refs("AnalogValues", s.model(), &["SENSORS/MMXU1.Hz.mag.f"]);
        s.add_report_control(ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds));
        let names = s.enumerate("SENSORS");
        assert!(names.contains(&"LLN0".to_string()));
        assert!(names.contains(&"LLN0$BR".to_string()));
        assert!(names.contains(&"LLN0$BR$brcb01".to_string()));
        assert!(names.contains(&"LLN0$BR$brcb01$RptEna".to_string()));
        assert!(names.contains(&"LLN0$BR$brcb01$EntryID".to_string()));
    }

    #[test]
    fn enumerate_data_sets_covers_ln_and_rcb_datasets() {
        let s = server();
        let ld = s.model().logical_device("SENSORS").unwrap();
        let ln = ld.logical_node("MMXU1").unwrap();
        ln.add_data_set(DataSet::from_refs(
            "dsStatus",
            s.model(),
            &["SENSORS/MMXU1.Hz.mag.f"],
        ));
        let ds = DataSet::from_refs("AnalogValues", s.model(), &["SENSORS/MMXU1.PhV.mag.f"]);
        s.add_report_control(ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds));

        let sets = s.enumerate_data_sets("SENSORS");
        assert!(sets.contains(&"MMXU1$dsStatus".to_string()));
        assert!(sets.contains(&"LLN0$AnalogValues".to_string()));
    }

    #[test]
    fn find_data_set_resolves_both_sources() {
        let s = server();
        let ld = s.model().logical_device("SENSORS").unwrap();
        ld.logical_node("MMXU1")
            .unwrap()
            .add_data_set(DataSet::from_refs(
                "dsStatus",
                s.model(),
                &["SENSORS/MMXU1.Hz.mag.f"],
            ));
        assert!(s.find_data_set("SENSORS", "MMXU1$dsStatus").is_some());

        let ds = DataSet::from_refs("AnalogValues", s.model(), &["SENSORS/MMXU1.PhV.mag.f"]);
        s.add_report_control(ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds));
        assert!(s.find_data_set("SENSORS", "LLN0$AnalogValues").is_some());
        assert!(s.find_data_set("SENSORS", "LLN0$nope").is_none());
        assert!(s.find_data_set("SENSORS", "no-dollar").is_none());
    }

    #[test]
    fn ref_to_object_name_uses_the_fc_or_guesses() {
        assert_eq!(
            ref_to_object_name(
                "SENSORS/XCBR1.Pos.stVal",
                Some(&FunctionalConstraint::Status)
            ),
            ObjectName::new("SENSORS", "XCBR1$ST$Pos$stVal")
        );
        // Without an FC, a magnitude leaf is guessed as MX.
        assert_eq!(
            ref_to_object_name("SENSORS/MMXU1.Hz.mag.f", None),
            ObjectName::new("SENSORS", "MMXU1$MX$Hz$mag$f")
        );
        // A status attribute is guessed as ST.
        assert_eq!(
            ref_to_object_name("SENSORS/XCBR1.Pos.stVal", None),
            ObjectName::new("SENSORS", "XCBR1$ST$Pos$stVal")
        );
        // A reference with no data object passes through.
        assert_eq!(
            ref_to_object_name("SENSORS/LLN0", None),
            ObjectName::new("SENSORS", "LLN0")
        );
    }

    #[test]
    fn attr_to_value_filters_by_fc() {
        let dpc = cdc::dpc("Pos", 2);
        let whole = dpc.as_attribute();
        // ST keeps stVal, q, t and drops ctlVal and ctlModel.
        let v = attr_to_value_fc(&whole, Some(&FunctionalConstraint::Status));
        assert_eq!(v.as_slice().map(|s| s.len()), Some(3));
        // CF keeps only ctlModel.
        let v = attr_to_value_fc(&whole, Some(&FunctionalConstraint::Config));
        assert_eq!(v.as_slice().map(|s| s.len()), Some(1));
        // Unfiltered keeps everything.
        let v = attr_to_value_fc(&whole, None);
        assert_eq!(v.as_slice().map(|s| s.len()), Some(5));
        // A coded enum is rendered as its 2-bit wire form.
        let st_val = dpc.attr("stVal").unwrap();
        assert_eq!(
            attr_to_value(&st_val),
            Value::BitString(BitString::from_coded_enum(2))
        );
    }

    #[test]
    fn coerce_adapts_wire_values_to_declared_types() {
        let i32_attr = DataAttribute::leaf("x", T::Int32, FunctionalConstraint::Status, 0i32);
        assert_eq!(coerce_to_attr(&i32_attr, &Value::Int(5)), Value::Int(5));
        assert_eq!(coerce_to_attr(&i32_attr, &Value::Uint(5)), Value::Int(5));

        let u32_attr = DataAttribute::leaf("x", T::Uint32, FunctionalConstraint::Status, 0u32);
        assert_eq!(coerce_to_attr(&u32_attr, &Value::Int(5)), Value::Uint(5));

        let f32_attr = DataAttribute::leaf("x", T::Float32, FunctionalConstraint::Measurand, 0f32);
        assert_eq!(
            coerce_to_attr(&f32_attr, &Value::Float64(1.5)),
            Value::Float32(1.5)
        );

        // A Dbpos written as a 2-bit bit string becomes the integer state.
        let coded = DataAttribute::leaf("stVal", T::CodedEnum, FunctionalConstraint::Status, 0i64);
        let wire = Value::RawBitString(BitString::from_coded_enum(2).to_content_octets());
        assert_eq!(coerce_to_attr(&coded, &wire), Value::Int(2));

        // Writes that fit are passed through unchanged.
        let s = DataAttribute::leaf("x", T::VisibleString, FunctionalConstraint::Description, "");
        assert_eq!(
            coerce_to_attr(&s, &Value::VisibleString("hi".into())),
            Value::VisibleString("hi".into())
        );
    }

    #[test]
    fn collect_fc_names_descends_and_inherits() {
        let mv = cdc::mv("Hz", 50.0);
        let mut out = Vec::new();
        for a in &mv.attributes {
            collect_fc_names(a, &FunctionalConstraint::Measurand, "MMXU1$MX$Hz", &mut out);
        }
        assert!(out.contains(&"MMXU1$MX$Hz$mag".to_string()));
        assert!(out.contains(&"MMXU1$MX$Hz$mag$f".to_string()));
        assert!(out.contains(&"MMXU1$MX$Hz$q".to_string()));
        assert!(out.contains(&"MMXU1$MX$Hz$t".to_string()));

        // Nothing is collected for an FC the object does not carry.
        let mut out = Vec::new();
        for a in &mv.attributes {
            collect_fc_names(a, &FunctionalConstraint::Control, "MMXU1$CO$Hz", &mut out);
        }
        assert!(out.is_empty());
    }

    #[test]
    fn rcb_attribute_values() {
        let s = server();
        let ds = DataSet::from_refs("AnalogValues", s.model(), &["SENSORS/MMXU1.Hz.mag.f"]);
        let st = s.add_report_control(
            ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds)
                .with_conf_rev(3)
                .with_integrity_period(Duration::from_millis(500)),
        );
        let assoc = Arc::new(ServerAssociation::new(Arc::new(
            iec61850_security::Association::new("1.2.3.4:1", "", false),
        )));

        assert_eq!(
            s.rcb_attr_value(&assoc, &st, "RptID"),
            Some(Value::VisibleString("SENSORS/LLN0$BR$brcb01".into()))
        );
        assert_eq!(
            s.rcb_attr_value(&assoc, &st, "RptEna"),
            Some(Value::Bool(false))
        );
        assert_eq!(
            s.rcb_attr_value(&assoc, &st, "ConfRev"),
            Some(Value::Uint(3))
        );
        assert_eq!(
            s.rcb_attr_value(&assoc, &st, "IntgPd"),
            Some(Value::Uint(500))
        );
        assert_eq!(
            s.rcb_attr_value(&assoc, &st, "DatSet"),
            Some(Value::VisibleString("SENSORS/LLN0$AnalogValues".into()))
        );
        assert!(s.rcb_attr_value(&assoc, &st, "EntryID").is_some());
        assert!(s.rcb_attr_value(&assoc, &st, "Nonsense").is_none());

        st.enable(&assoc);
        assert_eq!(
            s.rcb_attr_value(&assoc, &st, "RptEna"),
            Some(Value::Bool(true))
        );
    }

    #[test]
    fn dispatch_answers_initiate_and_conclude() {
        let s = server();
        let assoc = Arc::new(ServerAssociation::new(Arc::new(
            iec61850_security::Association::new("1.2.3.4:1", "", false),
        )));

        let init = crate::initiate::build_initiate_request(&crate::InitiateParams::default());
        let (resp, close) = s.dispatch(&assoc, &init);
        assert!(!close);
        let env = Envelope::decode(&resp.unwrap()).unwrap();
        assert_eq!(env.tag, tag::INITIATE_RESP);

        let (resp, close) = s.dispatch(&assoc, &crate::initiate::build_conclude_request());
        assert!(close, "a conclude closes the association");
        assert_eq!(
            Envelope::decode(&resp.unwrap()).unwrap().tag,
            tag::CONCLUDE_RESP
        );

        // Garbage closes the association with no reply.
        let (resp, close) = s.dispatch(&assoc, &[0xFF]);
        assert!(resp.is_none());
        assert!(close);
    }

    #[test]
    fn unsupported_service_is_reported() {
        let s = server();
        let assoc = Arc::new(ServerAssociation::new(Arc::new(
            iec61850_security::Association::new("1.2.3.4:1", "", false),
        )));
        // A confirmed request with a service tag the server does not implement.
        let req = crate::pdu::confirmed_request(1, 0xAF, &[]);
        let (resp, _) = s.dispatch(&assoc, &req);
        let env = Envelope::decode(&resp.unwrap()).unwrap();
        assert_eq!(env.tag, tag::CONFIRMED_ERR);
        let se = crate::ServiceError::parse(&env);
        assert_eq!(se.code, 9, "object-access-unsupported");
    }
}
