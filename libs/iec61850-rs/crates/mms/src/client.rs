//! The MMS client association.
//!
//! Ported from `pkg/mms/client.go`, `client_report.go`, the client half of
//! `control.go`, `nvl.go`, `typed.go` and `varattr.go`.
//!
//! A background read task delivers unsolicited information reports — from
//! enabled report control blocks — to a handler concurrently with confirmed
//! request/reply exchanges, which are correlated by invoke identifier.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iec61850_ber as ber;
use iec61850_model::{AddCause, ControlCommand, Value};
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::control::{
    decode_oper_ctl_num, encode_control_struct_at, is_oper_item, CommandTermination,
    CONTROL_ERROR_BASE, LAST_APPL_ERROR_GRACE,
};
use crate::errors::data_access_error;
use crate::initiate::{
    build_conclude_request, build_initiate_request, parse_initiate, InitiateParams,
};
use crate::isotp::{IsoConn, Stream};
use crate::link::{client_full_stack_handshake, MmsLink};
use crate::osi::OsiAddresses;
use crate::pdu::{
    self, build_get_name_list_request_ex, build_read_named_list_request, build_read_request,
    build_write_request, build_write_request_raw, decode_list_of_variable, object_class,
    parse_get_name_list_response, parse_read_response, parse_write_response, svc, tag,
    AccessResult, Envelope, NameListRequest, ObjectName,
};
use crate::report::{parse_last_appl_error, parse_report_fields, split_information_report};
use crate::report::{InformationReport, LastApplError, Report};
use crate::typed::{parse_read_response_typed, TypedData, TypedResult};
use crate::varattr::TypeSpec;
use crate::{MmsError, Result, ServiceError};

/// Default TCP dial timeout.
pub const DEFAULT_DIAL_TIMEOUT: Duration = Duration::from_secs(10);
/// Default per-request timeout.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Upper bound on GetNameList pages, matching the Go loop guard.
const MAX_NAME_LIST_PAGES: usize = 10_000;

/// One entry of a named variable list (dataset) directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataSetMember {
    /// The MMS domain.
    pub domain: String,
    /// The item identifier, `LN$FC$DO[$DA...]`.
    pub item: String,
}

/// Configures the MMS client.
#[derive(Clone)]
pub struct ClientConfig {
    /// When set, connect with TLS (IEC 62351-4).
    #[cfg(feature = "tls")]
    pub tls: Option<Arc<rustls::ClientConfig>>,
    /// The server name to validate the certificate against.
    #[cfg(feature = "tls")]
    pub server_name: Option<String>,
    /// TCP dial timeout.
    pub dial_timeout: Duration,
    /// Per-request timeout.
    pub request_timeout: Duration,
    /// Proposed association parameters.
    pub initiate_params: InitiateParams,
    /// When true, establishes the association over the full OSI upper stack
    /// (Session + Presentation + ACSE) for interoperability with third-party
    /// IEC 61850 servers. When false the compact COTP+MMS association is used.
    pub full_stack: bool,
    /// The OSI addresses to present: AP titles, AE qualifiers and the
    /// Presentation, Session and Transport selectors. `None` uses the
    /// defaults most IEDs accept.
    ///
    /// Only the Transport selectors apply to a compact association; the rest
    /// take effect on the full stack, which is where a device checks them.
    pub osi: Option<OsiAddresses>,
    /// The local address to bind the socket to, for a host with more than one
    /// interface on separate substation networks. `None` lets the operating
    /// system choose.
    pub local_addr: Option<SocketAddr>,
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig")
            .field("dial_timeout", &self.dial_timeout)
            .field("request_timeout", &self.request_timeout)
            .field("full_stack", &self.full_stack)
            .field("osi", &self.osi)
            .field("local_addr", &self.local_addr)
            .finish()
    }
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            #[cfg(feature = "tls")]
            tls: None,
            #[cfg(feature = "tls")]
            server_name: None,
            dial_timeout: DEFAULT_DIAL_TIMEOUT,
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            initiate_params: InitiateParams::default(),
            full_stack: false,
            osi: None,
            local_addr: None,
        }
    }
}

impl ClientConfig {
    /// A configuration that uses the full OSI upper stack.
    pub fn full_stack() -> Self {
        Self {
            full_stack: true,
            ..Default::default()
        }
    }

    /// Sets the TCP dial timeout.
    pub fn with_dial_timeout(mut self, d: Duration) -> Self {
        self.dial_timeout = d;
        self
    }

    /// Sets the per-request timeout.
    pub fn with_request_timeout(mut self, d: Duration) -> Self {
        self.request_timeout = d;
        self
    }

    /// Sets the OSI addresses to present.
    pub fn with_osi(mut self, addrs: OsiAddresses) -> Self {
        self.osi = Some(addrs);
        self
    }

    /// Binds the socket to a local address, for a host with interfaces on
    /// more than one substation network.
    pub fn with_local_addr(mut self, addr: SocketAddr) -> Self {
        self.local_addr = Some(addr);
        self
    }

    /// Proposes a maximum MMS PDU size; the device may negotiate it down.
    pub fn with_max_pdu_size(mut self, bytes: u32) -> Self {
        self.initiate_params.local_detail_calling = bytes;
        self
    }

    /// Connects with TLS, validating the server certificate against
    /// `server_name`.
    #[cfg(feature = "tls")]
    pub fn with_tls(
        mut self,
        tls: Arc<rustls::ClientConfig>,
        server_name: impl Into<String>,
    ) -> Self {
        self.tls = Some(tls);
        self.server_name = Some(server_name.into());
        self
    }
}

/// Handlers for unsolicited traffic.
#[derive(Default)]
struct Handlers {
    report: Option<Arc<dyn Fn(Report) + Send + Sync>>,
    info: Option<Arc<dyn Fn(InformationReport) + Send + Sync>>,
    appl_err: Option<Arc<dyn Fn(LastApplError) + Send + Sync>>,
}

struct Shared {
    invoke: AtomicU32,
    pending: Mutex<HashMap<u32, oneshot::Sender<Envelope>>>,
    handlers: Mutex<Handlers>,
    last_err: Mutex<HashMap<String, LastApplError>>,
    closed: CancellationToken,
    close_reason: Mutex<Option<String>>,
    /// Command terminations, broadcast so each pending control can wait for
    /// its own without a registry of handlers.
    terminations: tokio::sync::broadcast::Sender<CommandTermination>,
}

impl Shared {
    fn fail(&self, reason: String) {
        let mut slot = self.close_reason.lock().expect("client lock poisoned");
        if slot.is_none() {
            *slot = Some(reason);
        }
        drop(slot);
        self.closed.cancel();
        // Waiting requests are released when their sender is dropped.
        self.pending.lock().expect("client lock poisoned").clear();
    }

    fn close_error(&self) -> MmsError {
        match self
            .close_reason
            .lock()
            .expect("client lock poisoned")
            .clone()
        {
            Some(r) => MmsError::Protocol(r),
            None => MmsError::Closed,
        }
    }
}

/// An MMS client association to a single server.
pub struct Client {
    cfg: ClientConfig,
    link: Arc<MmsLink>,
    shared: Arc<Shared>,
    params: InitiateParams,
    reader: tokio::task::JoinHandle<()>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client")
            .field("cfg", &self.cfg)
            .field("full_stack", &self.link.is_full_stack())
            .field("params", &self.params)
            .finish()
    }
}

impl Client {
    /// Connects to an MMS server and performs the ISO transport and MMS
    /// Initiate handshakes, then starts the background read task
    /// (Go `Dial`).
    pub async fn dial(addr: &str, cfg: ClientConfig) -> Result<Arc<Self>> {
        let connect = async {
            match cfg.local_addr {
                None => TcpStream::connect(addr).await,
                // Bind first, so the connection leaves by the interface the
                // caller named. A substation host often sits on two networks.
                Some(local) => {
                    let target: SocketAddr = tokio::net::lookup_host(addr)
                        .await?
                        .find(|a| a.is_ipv4() == local.is_ipv4())
                        .ok_or_else(|| {
                            std::io::Error::new(
                                std::io::ErrorKind::AddrNotAvailable,
                                format!("{addr}: no address matching the local address {local}"),
                            )
                        })?;
                    let socket = if local.is_ipv4() {
                        tokio::net::TcpSocket::new_v4()?
                    } else {
                        tokio::net::TcpSocket::new_v6()?
                    };
                    socket.bind(local)?;
                    socket.connect(target).await
                }
            }
        };
        let tcp = match tokio::time::timeout(cfg.dial_timeout, connect).await {
            Ok(r) => r?,
            Err(_) => return Err(MmsError::Timeout),
        };

        #[cfg(feature = "tls")]
        let stream: Box<dyn Stream> = match (&cfg.tls, &cfg.server_name) {
            (Some(tls), name) => {
                let host = name
                    .clone()
                    .unwrap_or_else(|| addr.split(':').next().unwrap_or(addr).to_string());
                let server_name = iec61850_security::tls::server_name(&host)
                    .map_err(|e| MmsError::Protocol(e.to_string()))?;
                let connector = tokio_rustls::TlsConnector::from(Arc::clone(tls));
                Box::new(connector.connect(server_name, tcp).await?)
            }
            (None, _) => Box::new(tcp),
        };
        #[cfg(not(feature = "tls"))]
        let stream: Box<dyn Stream> = Box::new(tcp);

        let (calling_tsel, called_tsel) = match &cfg.osi {
            Some(a) => (a.local.t_selector.clone(), a.remote.t_selector.clone()),
            None => (
                crate::osi::DEFAULT_TSEL.to_vec(),
                crate::osi::DEFAULT_TSEL.to_vec(),
            ),
        };
        let ic = Arc::new(IsoConn::dial_with(stream, &calling_tsel, &called_tsel).await?);
        Self::start(ic, cfg).await
    }

    /// Completes the MMS handshake over an established ISO connection.
    ///
    /// Exposed so the association can be driven over any transport, which the
    /// Go code could not do.
    pub async fn start(ic: Arc<IsoConn>, cfg: ClientConfig) -> Result<Arc<Self>> {
        let (link, params) = if cfg.full_stack {
            let (link, params) = client_full_stack_handshake(
                Arc::clone(&ic),
                &cfg.initiate_params,
                cfg.osi.as_ref(),
            )
            .await?;
            (Arc::new(link), params)
        } else {
            // Compact association: MMS Initiate directly over COTP.
            let link = Arc::new(MmsLink::Compact(Arc::clone(&ic)));
            link.send(&build_initiate_request(&cfg.initiate_params))
                .await?;
            let resp = link.recv().await?;
            let env = Envelope::decode(&resp)?;
            if env.tag != tag::INITIATE_RESP {
                return Err(MmsError::Protocol("initiate rejected".into()));
            }
            let params = parse_initiate(&env.raw);
            (link, params)
        };

        let shared = Arc::new(Shared {
            invoke: AtomicU32::new(0),
            pending: Mutex::new(HashMap::new()),
            handlers: Mutex::new(Handlers::default()),
            last_err: Mutex::new(HashMap::new()),
            closed: CancellationToken::new(),
            close_reason: Mutex::new(None),
            // Deep enough that a burst of terminations does not outrun a
            // waiting control between its polls.
            terminations: tokio::sync::broadcast::channel(64).0,
        });

        let reader = {
            let link = Arc::clone(&link);
            let shared = Arc::clone(&shared);
            tokio::spawn(async move { read_loop(link, shared).await })
        };

        Ok(Arc::new(Self {
            cfg,
            link,
            shared,
            params,
            reader,
        }))
    }

    /// The association parameters the server agreed to.
    pub fn params(&self) -> &InitiateParams {
        &self.params
    }

    /// Whether the association has ended.
    ///
    /// A client learns this without issuing a request, which matters for a
    /// gateway that polls on a schedule: it can give up on the session and
    /// reconnect rather than waiting for the next read to time out.
    pub fn is_closed(&self) -> bool {
        self.shared.closed.is_cancelled()
    }

    /// Why the association ended, when it has.
    pub fn close_reason(&self) -> Option<String> {
        self.shared
            .close_reason
            .lock()
            .expect("client lock poisoned")
            .clone()
    }

    /// Subscribes to command terminations: the unsolicited outcome a device
    /// reports for an enhanced-security command.
    ///
    /// Every subscriber sees every termination, so one client can carry many
    /// controls at once. Subscribe before writing `Oper`, or a fast device
    /// can report the outcome before anyone is listening.
    pub fn subscribe_command_termination(
        &self,
    ) -> tokio::sync::broadcast::Receiver<CommandTermination> {
        self.shared.terminations.subscribe()
    }

    /// The maximum MMS PDU size the device agreed to.
    ///
    /// A device commonly negotiates this well below what a client proposes;
    /// a caller that reads or writes many objects at once has to keep each
    /// request under it, so this is worth logging when an association opens.
    pub fn max_pdu_size(&self) -> u32 {
        self.params.local_detail_calling
    }

    /// Reports whether the association uses the full OSI upper stack.
    pub fn is_full_stack(&self) -> bool {
        self.link.is_full_stack()
    }

    /// Registers a handler invoked for every unsolicited report received from
    /// an enabled BRCB/URCB, replacing any previous handler (Go `OnReport`).
    pub fn on_report<F>(&self, f: F)
    where
        F: Fn(Report) + Send + Sync + 'static,
    {
        self.shared
            .handlers
            .lock()
            .expect("client lock poisoned")
            .report = Some(Arc::new(f));
    }

    /// Registers a handler for unsolicited information reports that are not
    /// IEC 61850 `RPT` reports (Go `OnInformationReport`).
    pub fn on_information_report<F>(&self, f: F)
    where
        F: Fn(InformationReport) + Send + Sync + 'static,
    {
        self.shared
            .handlers
            .lock()
            .expect("client lock poisoned")
            .info = Some(Arc::new(f));
    }

    /// Registers a handler for control error reports (Go `OnLastApplError`).
    pub fn on_last_appl_error<F>(&self, f: F)
    where
        F: Fn(LastApplError) + Send + Sync + 'static,
    {
        self.shared
            .handlers
            .lock()
            .expect("client lock poisoned")
            .appl_err = Some(Arc::new(f));
    }

    fn next_invoke(&self) -> u32 {
        self.shared.invoke.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Sends a request PDU and waits for the matching response, the request
    /// timeout, or connection loss (Go `request`).
    async fn request(&self, invoke: u32, pdu: &[u8]) -> Result<Envelope> {
        if self.shared.closed.is_cancelled() {
            return Err(self.shared.close_error());
        }
        let (tx, rx) = oneshot::channel();
        self.shared
            .pending
            .lock()
            .expect("client lock poisoned")
            .insert(invoke, tx);

        if let Err(e) = self.link.send(pdu).await {
            self.shared
                .pending
                .lock()
                .expect("client lock poisoned")
                .remove(&invoke);
            return Err(e);
        }

        let waited = tokio::select! {
            env = rx => env.map_err(|_| self.shared.close_error()),
            _ = self.shared.closed.cancelled() => Err(self.shared.close_error()),
            _ = tokio::time::sleep(self.cfg.request_timeout),
                if !self.cfg.request_timeout.is_zero() => {
                self.shared.pending.lock().expect("client lock poisoned").remove(&invoke);
                Err(MmsError::Timeout)
            }
        };
        let env = waited?;
        match env.tag {
            tag::CONFIRMED_ERR => Err(MmsError::Service(ServiceError::parse(&env))),
            tag::REJECT => Err(MmsError::Reject(crate::RejectError::parse(&env))),
            _ => Ok(env),
        }
    }

    // --- Read -------------------------------------------------------------

    /// Reads one or more MMS variables, returning one result per name
    /// (Go `Read`).
    pub async fn read(&self, names: &[ObjectName]) -> Result<Vec<AccessResult>> {
        let invoke = self.next_invoke();
        let env = self
            .request(invoke, &build_read_request(invoke, names))
            .await?;
        if env.service_tag != Some(svc::READ) {
            return Err(MmsError::Protocol(format!(
                "unexpected read response 0x{:02x}",
                env.tag
            )));
        }
        parse_read_response(&env.service)
    }

    /// Reads a single domain/item pair and returns its decoded value
    /// (Go `ReadValue`).
    pub async fn read_value(&self, domain: &str, item: &str) -> Result<Value> {
        let res = self.read(&[ObjectName::new(domain, item)]).await?;
        let Some(first) = res.into_iter().next() else {
            return Err(MmsError::Protocol("empty read result".into()));
        };
        match first {
            AccessResult::Failure(code) => Err(MmsError::Protocol(format!(
                "read failed: {}",
                data_access_error::name(code)
            ))),
            AccessResult::Success(v) => Ok(v),
        }
    }

    /// Reads variables and returns their values with wire types
    /// (Go `ReadTyped`).
    pub async fn read_typed(&self, names: &[ObjectName]) -> Result<Vec<TypedResult>> {
        let invoke = self.next_invoke();
        let env = self
            .request(invoke, &build_read_request(invoke, names))
            .await?;
        if env.service_tag != Some(svc::READ) {
            return Err(MmsError::Protocol(format!(
                "unexpected read response 0x{:02x}",
                env.tag
            )));
        }
        parse_read_response_typed(&env.service)
    }

    // --- Write ------------------------------------------------------------

    /// Writes values to the named variables, returning one result per name
    /// (Go `Write`).
    pub async fn write(&self, names: &[ObjectName], values: &[Value]) -> Result<Vec<AccessResult>> {
        let invoke = self.next_invoke();
        let env = self
            .request(invoke, &build_write_request(invoke, names, values))
            .await?;
        if env.service_tag != Some(svc::WRITE) {
            return Err(MmsError::Protocol(format!(
                "unexpected write response 0x{:02x}",
                env.tag
            )));
        }
        parse_write_response(&env.service)
    }

    /// Writes a single value, returning an error when the server rejected it
    /// (Go `WriteValue`).
    pub async fn write_value(
        &self,
        domain: &str,
        item: &str,
        value: impl Into<Value>,
    ) -> Result<()> {
        let res = self
            .write(&[ObjectName::new(domain, item)], &[value.into()])
            .await?;
        if let Some(AccessResult::Failure(code)) = res.first() {
            return Err(MmsError::Protocol(format!(
                "write rejected: {}",
                data_access_error::name(*code)
            )));
        }
        Ok(())
    }

    // --- Browsing ---------------------------------------------------------

    /// Browses the variable names of a logical device, following
    /// `moreFollows`/`continueAfter` paging until the full list is retrieved
    /// (Go `GetNameList`).
    pub async fn get_name_list(&self, domain: &str) -> Result<Vec<String>> {
        self.get_name_list_all(NameListRequest::for_domain(domain))
            .await
    }

    /// Lists the logical devices (MMS domains) of the server
    /// (Go `GetDomainNames`).
    pub async fn get_domain_names(&self) -> Result<Vec<String>> {
        self.get_name_list_all(NameListRequest::vmd(object_class::DOMAIN))
            .await
    }

    /// Lists the named variable lists (datasets) of a logical device
    /// (Go `GetDataSetNames`).
    pub async fn get_data_set_names(&self, domain: &str) -> Result<Vec<String>> {
        self.get_name_list_all(NameListRequest {
            obj_class: object_class::NAMED_VARIABLE_LIST,
            domain: domain.to_string(),
            ..Default::default()
        })
        .await
    }

    async fn get_name_list_all(&self, mut req: NameListRequest) -> Result<Vec<String>> {
        let mut all = Vec::new();
        for _ in 0..MAX_NAME_LIST_PAGES {
            let invoke = self.next_invoke();
            let env = self
                .request(invoke, &build_get_name_list_request_ex(invoke, &req))
                .await?;
            let (names, more) = parse_get_name_list_response(&env.service)?;
            let last = names.last().cloned();
            all.extend(names);
            if !more || last.is_none() {
                return Ok(all);
            }
            req.continue_after = last.expect("checked above");
        }
        Ok(all)
    }

    /// Reads every member of a dataset in one request
    /// (IEC 61850-7-2 `GetDataSetValues`).
    ///
    /// Results come back in dataset order, one per member, and line up with
    /// [`Self::get_data_set_directory`]'s members. A dataset is not a
    /// variable, so reading it with [`Self::read_typed`] is answered
    /// `object-non-existent`.
    pub async fn read_data_set_values(&self, domain: &str, item: &str) -> Result<Vec<TypedResult>> {
        let invoke = self.next_invoke();
        let name = ObjectName::new(domain, item);
        let env = self
            .request(invoke, &build_read_named_list_request(invoke, &name))
            .await?;
        if env.service_tag != Some(svc::READ) {
            return Err(MmsError::Protocol(format!(
                "unexpected read response 0x{:02x}",
                env.service_tag.unwrap_or(0)
            )));
        }
        parse_read_response_typed(&env.service)
    }

    /// Returns the member references of a dataset
    /// (Go `GetDataSetDirectory`).
    pub async fn get_data_set_directory(
        &self,
        domain: &str,
        item: &str,
    ) -> Result<Vec<DataSetMember>> {
        let invoke = self.next_invoke();
        let body = ObjectName::new(domain, item).encode();
        let env = self
            .request(
                invoke,
                &pdu::confirmed_request(invoke, svc::GET_NVL_ATTRS, &body),
            )
            .await?;
        if env.service_tag != Some(svc::GET_NVL_ATTRS) {
            return Err(MmsError::Protocol(format!(
                "unexpected response 0x{:02x}",
                env.service_tag.unwrap_or(0)
            )));
        }
        let mut r = ber::Reader::new(&env.service);
        while r.remaining() > 0 {
            let (t, v) = r.read_tlv()?;
            if t != 0xA1 {
                continue; // listOfVariable [1]
            }
            let names = decode_list_of_variable(&ber::tlv_vec(0xA0, v))?;
            return Ok(names
                .into_iter()
                .map(|n| DataSetMember {
                    domain: n.domain,
                    item: n.item,
                })
                .collect());
        }
        Err(MmsError::Protocol(
            "dataset directory without listOfVariable".into(),
        ))
    }

    /// Returns the type description of a variable
    /// (Go `GetVariableAccessAttributes`).
    pub async fn get_variable_access_attributes(
        &self,
        domain: &str,
        item: &str,
    ) -> Result<TypeSpec> {
        let invoke = self.next_invoke();
        let body = ber::tlv_vec(0xA0, &ObjectName::new(domain, item).encode()); // name [0]
        let env = self
            .request(
                invoke,
                &pdu::confirmed_request(invoke, svc::GET_VAR_ACCESS, &body),
            )
            .await?;
        if env.service_tag != Some(svc::GET_VAR_ACCESS) {
            return Err(MmsError::Protocol(format!(
                "unexpected response 0x{:02x}",
                env.service_tag.unwrap_or(0)
            )));
        }
        let mut r = ber::Reader::new(&env.service);
        while r.remaining() > 0 {
            let (t, v) = r.read_tlv()?;
            if t == 0xA2 {
                // typeDescription [2]
                let mut tr = ber::Reader::new(v);
                let (tt, tv) = tr.read_tlv()?;
                return TypeSpec::decode(tt, tv);
            }
        }
        Err(MmsError::Protocol(
            "response without typeDescription".into(),
        ))
    }

    // --- Reporting --------------------------------------------------------

    /// Enables a report control block so that subsequent dataset changes and
    /// integrity reports are delivered to the report handler
    /// (Go `EnableReport`).
    ///
    /// `rcb_name` is the RCB item base, e.g. `LLN0$BR$brcb01`.
    pub async fn enable_report(&self, domain: &str, rcb_name: &str) -> Result<()> {
        self.rcb_write_bool(domain, &format!("{rcb_name}$RptEna"), true)
            .await
    }

    /// Disables a previously enabled RCB (Go `DisableReport`).
    pub async fn disable_report(&self, domain: &str, rcb_name: &str) -> Result<()> {
        self.rcb_write_bool(domain, &format!("{rcb_name}$RptEna"), false)
            .await
    }

    /// Requests an immediate full report of the RCB's dataset
    /// (Go `GeneralInterrogation`).
    pub async fn general_interrogation(&self, domain: &str, rcb_name: &str) -> Result<()> {
        self.rcb_write_bool(domain, &format!("{rcb_name}$GI"), true)
            .await
    }

    async fn rcb_write_bool(&self, domain: &str, item: &str, v: bool) -> Result<()> {
        let res = self
            .write(&[ObjectName::new(domain, item)], &[Value::Bool(v)])
            .await?;
        if let Some(AccessResult::Failure(code)) = res.first() {
            return Err(MmsError::Protocol(format!(
                "RCB write rejected: {}",
                data_access_error::name(*code)
            )));
        }
        Ok(())
    }

    // --- Control ----------------------------------------------------------

    /// Performs a direct operate, or the operate phase of SBO, on a
    /// controllable object addressed by domain and control object item
    /// `LN$CO$DO` (Go `Operate`).
    pub async fn operate(
        &self,
        domain: &str,
        co_item: &str,
        cmd: &ControlCommand,
    ) -> Result<AddCause> {
        self.control_write(domain, &format!("{co_item}$Oper"), cmd, None)
            .await
    }

    /// Performs a time-activated operate: the device acts at `at` rather than
    /// at once, and the command can be withdrawn with `Cancel` until then
    /// (Go `Operate` with `operTm`).
    pub async fn operate_at(
        &self,
        domain: &str,
        co_item: &str,
        cmd: &ControlCommand,
        at: &iec61850_model::Timestamp,
    ) -> Result<AddCause> {
        self.control_write(domain, &format!("{co_item}$Oper"), cmd, Some(at))
            .await
    }

    /// Performs the SBO-with-value select phase (Go `Select`).
    pub async fn select(
        &self,
        domain: &str,
        co_item: &str,
        cmd: &ControlCommand,
    ) -> Result<AddCause> {
        self.control_write(domain, &format!("{co_item}$SBOw"), cmd, None)
            .await
    }

    /// Aborts a pending selection (Go `Cancel`).
    pub async fn cancel(
        &self,
        domain: &str,
        co_item: &str,
        cmd: &ControlCommand,
    ) -> Result<AddCause> {
        self.control_write(domain, &format!("{co_item}$Cancel"), cmd, None)
            .await
    }

    /// Runs a full enhanced-security SBO sequence: SBOw then Oper, stopping at
    /// whichever phase fails first (Go `SelectBeforeOperate`).
    pub async fn select_before_operate(
        &self,
        domain: &str,
        co_item: &str,
        cmd: &ControlCommand,
    ) -> Result<AddCause> {
        let cause = self.select(domain, co_item, cmd).await?;
        if !cause.is_success() {
            return Ok(cause);
        }
        self.operate(domain, co_item, cmd).await
    }

    /// Returns, and clears, the most recent `LastApplError` for a control
    /// object (`<domain>/<item>`) (Go `takeLastApplError`).
    pub fn take_last_appl_error(&self, object: &str) -> Option<LastApplError> {
        self.shared
            .last_err
            .lock()
            .expect("client lock poisoned")
            .remove(object)
    }

    /// Polls for a `LastApplError` for up to `d` (Go `waitLastApplError`).
    async fn wait_last_appl_error(&self, object: &str, d: Duration) -> Option<LastApplError> {
        let deadline = tokio::time::Instant::now() + d;
        loop {
            if let Some(le) = self.take_last_appl_error(object) {
                return Some(le);
            }
            if tokio::time::Instant::now() >= deadline {
                return None;
            }
            tokio::select! {
                _ = self.shared.closed.cancelled() => return None,
                _ = tokio::time::sleep(Duration::from_millis(5)) => {}
            }
        }
    }

    async fn control_write(
        &self,
        domain: &str,
        item: &str,
        cmd: &ControlCommand,
        oper_tm: Option<&iec61850_model::Timestamp>,
    ) -> Result<AddCause> {
        let data = encode_control_struct_at(cmd, oper_tm);
        let object = format!("{domain}/{item}");
        // Drop any stale LastApplError for this object so a late report from an
        // earlier attempt is not mistaken for this one's.
        self.take_last_appl_error(&object);

        let invoke = self.next_invoke();
        let names = [ObjectName::new(domain, item)];
        let pdu = build_write_request_raw(invoke, &names, &[data]);
        let env = self.request(invoke, &pdu).await?;
        let results = parse_write_response(&env.service)?;
        let Some(first) = results.first() else {
            return Err(MmsError::Protocol("empty control response".into()));
        };
        let AccessResult::Failure(code) = first else {
            return Ok(AddCause::Success);
        };

        if *code >= CONTROL_ERROR_BASE {
            self.take_last_appl_error(&object);
            return Ok(add_cause_from_code(*code - CONTROL_ERROR_BASE));
        }
        // Standard servers convey the AddCause in a LastApplError report. It
        // should precede the write response, but some IEDs send it right after,
        // so allow a short grace period for it to arrive.
        if let Some(le) = self
            .wait_last_appl_error(&object, LAST_APPL_ERROR_GRACE)
            .await
        {
            return Ok(le.add_cause);
        }
        if *code == data_access_error::OBJECT_ACCESS_DENIED {
            return Ok(AddCause::NoAccessAuthority);
        }
        Err(MmsError::Protocol(format!(
            "control rejected: {}",
            data_access_error::name(*code)
        )))
    }

    /// Releases the association with an MMS Conclude and closes the connection
    /// (Go `Close`).
    pub async fn close(&self) -> Result<()> {
        let _ = self.link.send(&build_conclude_request()).await;
        self.shared.fail("client closed".into());
        self.reader.abort();
        self.link.close().await
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.reader.abort();
    }
}

/// Maps a control error code back to an [`AddCause`].
///
/// The Go code cast the integer straight to `model.AddCause`; this keeps the
/// mapping explicit so an unknown code does not become an invalid enum value.
fn add_cause_from_code(code: i32) -> AddCause {
    use AddCause::*;
    for candidate in [
        Success,
        Unknown,
        NotSupported,
        BlockedBySwitching,
        SelectFailed,
        InvalidPosition,
        PositionReached,
        ObjectNotSelected,
        ObjectAlreadySelected,
        NoAccessAuthority,
        CommandAlreadyInExec,
        AbortionByCancel,
        TimeLimitOver,
        SelectTimeout,
        ParameterChange,
        StepLimit,
        BlockedByMode,
        BlockedByProcess,
        BlockedByInterlocking,
        BlockedBySynchrocheck,
        BlockedByHealth,
        OneOfNControl,
        AbortionByTrip,
        EndedWithOvershoot,
        AbortionByDeviation,
        AbortionByCommLoss,
        BlockedByCommand,
        None,
        InconsistentParams,
        LockedByOtherClient,
    ] {
        if candidate.code() == code {
            return candidate;
        }
    }
    Unknown
}

/// Reads PDUs continuously, routing confirmed responses to the waiting
/// requester and unsolicited reports to the handlers (Go `readLoop`).
async fn read_loop(link: Arc<MmsLink>, shared: Arc<Shared>) {
    loop {
        let pdu = tokio::select! {
            _ = shared.closed.cancelled() => return,
            r = link.recv() => match r {
                Ok(p) => p,
                Err(e) => {
                    shared.fail(e.to_string());
                    return;
                }
            },
        };
        let Ok(env) = Envelope::decode(&pdu) else {
            continue;
        };
        match env.tag {
            tag::CONFIRMED_RESP | tag::CONFIRMED_ERR | tag::REJECT => {
                let waiting = shared
                    .pending
                    .lock()
                    .expect("client lock poisoned")
                    .remove(&env.invoke_id);
                if let Some(tx) = waiting {
                    let _ = tx.send(env);
                }
            }
            tag::UNCONFIRMED => handle_unconfirmed(&shared, &env.raw),
            _ => {}
        }
    }
}

/// Routes an unsolicited information report (Go `handleUnconfirmed`).
fn handle_unconfirmed(shared: &Arc<Shared>, raw: &[u8]) {
    let Ok((names, fields)) = split_information_report(raw) else {
        return;
    };
    if names.len() == 1 && names[0] == "RPT" {
        let handler = shared
            .handlers
            .lock()
            .expect("client lock poisoned")
            .report
            .clone();
        if let Some(h) = handler {
            if let Ok(rep) = parse_report_fields(&fields) {
                h(rep);
            }
        }
        return;
    }

    let mut info = InformationReport {
        names: names.clone(),
        values: Vec::new(),
    };
    for f in &fields {
        if let Ok(td) = TypedData::decode(f.tag, &f.val) {
            info.values.push(td);
        }
    }

    // Record any LastApplError so a pending control can pick it up.
    let mut appl_errors = Vec::new();
    for (i, n) in names.iter().enumerate() {
        if n != "LastApplError" {
            continue;
        }
        if let Some(td) = info.values.get(i) {
            if let Some(le) = parse_last_appl_error(td) {
                shared
                    .last_err
                    .lock()
                    .expect("client lock poisoned")
                    .insert(le.cntrl_obj.clone(), le.clone());
                appl_errors.push(le);
            }
        }
    }

    // A device reports the outcome of an enhanced-security command
    // unsolicited: a copy of Oper when the process followed, a LastApplError
    // when it did not.
    for (i, n) in names.iter().enumerate() {
        if !is_oper_item(n) {
            continue;
        }
        let Some(TypedData::Structure(members)) = info.values.get(i) else {
            continue;
        };
        let _ = shared.terminations.send(CommandTermination {
            object: n.clone(),
            ctl_num: decode_oper_ctl_num(members),
            positive: true,
            add_cause: AddCause::Success,
            error: 0,
        });
    }
    for le in &appl_errors {
        let _ = shared.terminations.send(CommandTermination {
            object: le.cntrl_obj.clone(),
            ctl_num: Some(le.ctl_num),
            positive: false,
            add_cause: le.add_cause,
            error: le.error,
        });
    }

    let (info_handler, err_handler) = {
        let h = shared.handlers.lock().expect("client lock poisoned");
        (h.info.clone(), h.appl_err.clone())
    };
    if let Some(h) = err_handler {
        for le in appl_errors {
            h(le);
        }
    }
    if let Some(h) = info_handler {
        h(info);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reportmgr::ReportControl;
    use crate::server::{Server, ServerConfig};
    use iec61850_model::{
        cdc, ApplyError, ControlModel, ControlObject, DataSet, LogicalDevice, LogicalNode,
        Server as ModelServer, Timestamp,
    };
    use std::sync::atomic::AtomicI64;

    fn test_model() -> Arc<ModelServer> {
        let srv = ModelServer::new("IED1");
        let mmxu = LogicalNode::new("MMXU1", "MMXU")
            .with_do(cdc::mv("Hz", 50.0))
            .with_do(cdc::mv("PhV", 230.0));
        let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(cdc::dpc("Pos", 2));
        srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(mmxu).with_ln(xcbr));
        srv
    }

    /// Starts a server on an ephemeral port and returns it with its address.
    async fn start_server(cfg: ServerConfig) -> (Arc<Server>, String) {
        let listener = Server::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        let srv = Server::new(cfg);
        let s = Arc::clone(&srv);
        tokio::spawn(async move {
            let _ = s.serve(listener).await;
        });
        (srv, addr)
    }

    /// Port of `TestMMSReadWriteBrowse`.
    #[tokio::test]
    async fn read_write_browse() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default())
            .await
            .expect("dial");

        // Read a measured value leaf.
        let leaf = c
            .read_value("SENSORS", "MMXU1$MX$PhV$mag$f")
            .await
            .expect("read leaf");
        assert_eq!(leaf, Value::Float32(230.0));

        // Write the breaker position and read it back.
        c.write_value("SENSORS", "XCBR1$ST$Pos$stVal", 1i64)
            .await
            .expect("write");
        let got = c
            .read_value("SENSORS", "XCBR1$ST$Pos$stVal")
            .await
            .expect("read back");
        // Dbpos travels as a 2-bit bit-string: off (1) is "01", so the content
        // octets are {6 unused, 0x40}.
        assert_eq!(got, Value::RawBitString(vec![6, 0x40]));

        // Browse the domain.
        let names = c.get_name_list("SENSORS").await.expect("getNameList");
        assert!(!names.is_empty());
        assert!(
            names.contains(&"XCBR1$ST$Pos".to_string()),
            "expected XCBR1$ST$Pos in {names:?}"
        );

        c.close().await.unwrap();
        srv.close();
    }

    /// Port of `TestMMSReadMissing`.
    #[tokio::test]
    async fn read_missing_object_fails() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        let err = c
            .read_value("SENSORS", "MMXU1$MX$DOESNOTEXIST$f")
            .await
            .expect_err("expected an error for a missing object");
        assert!(err.to_string().contains("non-existent"), "got {err}");
        c.close().await.unwrap();
        srv.close();
    }

    /// Port of `TestFullStackEndToEnd`.
    #[tokio::test]
    async fn full_stack_end_to_end() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::full_stack())
            .await
            .expect("full-stack dial");
        assert!(c.is_full_stack());

        let v = c
            .read_value("SENSORS", "MMXU1$MX$PhV$mag$f")
            .await
            .expect("full-stack read");
        assert_eq!(v, Value::Float32(230.0));

        c.write_value("SENSORS", "XCBR1$ST$Pos$stVal", 1i64)
            .await
            .expect("full-stack write");
        let names = c.get_name_list("SENSORS").await.expect("full-stack browse");
        assert!(!names.is_empty());

        c.close().await.unwrap();
        srv.close();
    }

    /// Port of `TestCompactAndFullStackCoexist`.
    #[tokio::test]
    async fn compact_and_full_stack_coexist() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let compact = Client::dial(&addr, ClientConfig::default())
            .await
            .expect("compact dial");
        let full = Client::dial(&addr, ClientConfig::full_stack())
            .await
            .expect("full dial");

        for c in [&compact, &full] {
            c.read_value("SENSORS", "MMXU1$MX$Hz$mag$f")
                .await
                .expect("read");
        }
        compact.close().await.unwrap();
        full.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn browse_lists_domains_and_type_descriptions() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let domains = c.get_domain_names().await.expect("domains");
        assert_eq!(domains, vec!["SENSORS".to_string()]);

        let ts = c
            .get_variable_access_attributes("SENSORS", "MMXU1$MX$Hz$mag$f")
            .await
            .expect("type description");
        assert_eq!(ts.kind, crate::varattr::TypeKind::Float);
        assert_eq!(ts.size, 32);

        c.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn dataset_directory_round_trip() {
        let model = test_model();
        let ds = DataSet::build(
            "AnalogValues",
            &model,
            &[
                ("SENSORS/MMXU1.Hz.mag.f", None),
                (
                    "SENSORS/XCBR1.Pos.stVal",
                    Some(iec61850_model::FunctionalConstraint::Status),
                ),
            ],
        );
        let (srv, addr) = start_server(ServerConfig::new(Arc::clone(&model))).await;
        srv.add_report_control(ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds));

        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        let sets = c
            .get_data_set_names("SENSORS")
            .await
            .expect("dataset names");
        assert_eq!(sets, vec!["LLN0$AnalogValues".to_string()]);

        let members = c
            .get_data_set_directory("SENSORS", "LLN0$AnalogValues")
            .await
            .expect("directory");
        assert_eq!(members.len(), 2);
        assert_eq!(members[0].item, "MMXU1$MX$Hz$mag$f");
        assert_eq!(members[1].item, "XCBR1$ST$Pos$stVal");

        c.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn reports_reach_the_handler() {
        let model = test_model();
        let ds = DataSet::from_refs("AnalogValues", &model, &["SENSORS/MMXU1.Hz.mag.f"]);
        let (srv, addr) = start_server(ServerConfig::new(Arc::clone(&model))).await;
        srv.add_report_control(
            ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds).with_conf_rev(1),
        );

        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        c.on_report(move |r| {
            let _ = tx.send(r);
        });
        c.enable_report("SENSORS", "LLN0$BR$brcb01")
            .await
            .expect("enable");

        // A general interrogation reports everything immediately.
        c.general_interrogation("SENSORS", "LLN0$BR$brcb01")
            .await
            .expect("GI");
        let rep = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("a GI report should arrive")
            .unwrap();
        assert_eq!(rep.conf_rev, 1);
        assert_eq!(rep.values, vec![Value::Float32(50.0)]);

        // A data change is reported by the scan loop.
        model.write("SENSORS/MMXU1.Hz.mag.f", 49.5f32).unwrap();
        let rep = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("a change report should arrive")
            .unwrap();
        assert_eq!(rep.values, vec![Value::Float32(49.5)]);

        c.disable_report("SENSORS", "LLN0$BR$brcb01")
            .await
            .expect("disable");
        c.close().await.unwrap();
        srv.close();
    }

    /// A dataset is read by name, in one request, and its values line up
    /// with its directory.
    #[tokio::test]
    async fn a_dataset_is_read_by_name_in_one_request() {
        let model = test_model();
        let ds = DataSet::build(
            "AnalogValues",
            &model,
            &[
                ("SENSORS/MMXU1.Hz.mag.f", None),
                (
                    "SENSORS/XCBR1.Pos.stVal",
                    Some(iec61850_model::FunctionalConstraint::Status),
                ),
                // A member that does not resolve: reported on its own.
                ("SENSORS/MMXU1.DOESNOTEXIST", None),
            ],
        );
        let (srv, addr) = start_server(ServerConfig::new(Arc::clone(&model))).await;
        srv.add_report_control(ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds));
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let values = c
            .read_data_set_values("SENSORS", "LLN0$AnalogValues")
            .await
            .expect("read the dataset");
        assert_eq!(values.len(), 3, "one result per member");
        assert_eq!(
            values[0],
            TypedResult::Success(TypedData::Float32(50.0)),
            "members come back in dataset order"
        );
        // Dbpos travels as a two-bit string.
        assert!(matches!(
            &values[1],
            TypedResult::Success(TypedData::BitString { .. })
        ));
        // One bad member does not fail the read.
        assert!(matches!(values[2], TypedResult::Failure(_)));

        // The same dataset read as a variable is refused: it is not one.
        let as_variable = c
            .read_typed(&[ObjectName::new("SENSORS", "LLN0$AnalogValues")])
            .await
            .expect("the request itself succeeds");
        assert!(
            matches!(as_variable[0], TypedResult::Failure(_)),
            "a dataset is not a variable"
        );

        // A dataset that does not exist.
        let missing = c
            .read_data_set_values("SENSORS", "LLN0$NOPE")
            .await
            .expect("the request itself succeeds");
        assert!(matches!(missing[0], TypedResult::Failure(_)));

        c.close().await.unwrap();
        srv.close();
    }

    /// Every attribute of a report control block reads back, and a selective
    /// write changes only what it names.
    #[tokio::test]
    async fn report_control_block_attributes_round_trip() {
        use crate::rcb::RcbWrite;
        use crate::report::{opt, reason};

        let model = test_model();
        let ds = DataSet::from_refs("Events", &model, &["SENSORS/MMXU1.Hz.mag.f"]);
        let (srv, addr) = start_server(ServerConfig::new(Arc::clone(&model))).await;
        srv.add_report_control(
            ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds)
                .with_conf_rev(3)
                .with_trg_ops(reason::DATA_CHANGE | reason::QUALITY_CHANGE)
                .with_integrity_period(Duration::from_secs(30))
                .with_buf_time(Duration::from_millis(50)),
        );
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let cur = c
            .read_rcb_values("SENSORS", "LLN0$BR$brcb01")
            .await
            .expect("read the whole block");
        assert!(cur.failed.is_empty(), "unread attributes: {:?}", cur.failed);
        assert!(cur.buffered);
        assert_eq!(cur.rpt_ena, Some(false));
        assert_eq!(cur.conf_rev, Some(3));
        assert_eq!(cur.data_set.as_deref(), Some("SENSORS/LLN0$Events"));
        assert_eq!(cur.data_set_acsi().as_deref(), Some("SENSORS/LLN0.Events"));
        assert_eq!(
            cur.trg_ops,
            Some(reason::DATA_CHANGE | reason::QUALITY_CHANGE)
        );
        assert_eq!(cur.intg_pd, Some(Duration::from_secs(30)));
        assert_eq!(cur.buf_tm, Some(Duration::from_millis(50)));
        // A buffered block must offer the reason, the time stamp and the
        // entry identifier, or a client cannot process its reports.
        assert!(
            cur.has_required_opt_flds(),
            "OptFlds {:?} is missing a required field",
            cur.opt_flds
        );
        assert!(cur.entry_id.is_some_and(|id| !id.is_empty()));
        assert!(cur.seq_num.is_some());

        // Change the trigger options and the periods; leave the dataset alone,
        // because rewriting DatSet on a buffered block empties its buffer.
        let failed = c
            .write_rcb_values(
                "SENSORS",
                "LLN0$BR$brcb01",
                &RcbWrite {
                    trg_ops: Some(reason::DATA_CHANGE | reason::INTEGRITY | reason::GI),
                    intg_pd: Some(Duration::from_secs(5)),
                    buf_tm: Some(Duration::from_millis(200)),
                    opt_flds: Some(opt::REASON | opt::TIME_STAMP | opt::ENTRY_ID),
                    rpt_ena: Some(true),
                    ..RcbWrite::new()
                },
            )
            .await
            .expect("write the block");
        assert!(failed.is_empty(), "rejected: {failed:?}");

        let after = c
            .read_rcb_values("SENSORS", "LLN0$BR$brcb01")
            .await
            .expect("read back");
        assert_eq!(
            after.trg_ops,
            Some(reason::DATA_CHANGE | reason::INTEGRITY | reason::GI)
        );
        assert_eq!(after.intg_pd, Some(Duration::from_secs(5)));
        assert_eq!(after.buf_tm, Some(Duration::from_millis(200)));
        assert_eq!(after.rpt_ena, Some(true));
        // The dataset was not in the write, so the device kept its own.
        assert_eq!(after.data_set, cur.data_set);

        // Nothing to write is not an error, and costs no request.
        assert!(c
            .write_rcb_values("SENSORS", "LLN0$BR$brcb01", &RcbWrite::new())
            .await
            .expect("empty write")
            .is_empty());

        c.close().await.unwrap();
        srv.close();
    }

    /// A full enhanced-security sequence: discover the model, select,
    /// operate, and wait for the device to report that the process followed.
    #[tokio::test]
    async fn enhanced_security_control_waits_for_the_command_termination() {
        use crate::ctlclient::{ControlClient, CtlValKind};

        let (model, applied) = control_model();
        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let ctl = ControlClient::create(Arc::clone(&c), "SENSORS", "XCBR1$CO$Pos")
            .await
            .expect("the device should describe the object");
        // The model came from the device, not from a guess.
        assert_eq!(ctl.control_model(), ControlModel::SboEnhanced);
        assert!(ctl.needs_select());
        assert!(ctl.is_enhanced());
        assert_eq!(ctl.ctl_val_kind(), CtlValKind::Boolean);

        // Subscribe before operating: a quick device reports the outcome
        // before a later subscriber would be listening.
        let mut terms = c.subscribe_command_termination();

        let sel = ctl.select(&Value::Bool(true)).await.expect("select");
        assert!(sel.accepted, "select refused: {:?}", sel.add_cause);
        let ctl_num = ctl.ctl_num();
        assert!(ctl_num > 0, "a command needs a ctlNum");

        let op = ctl.operate(&Value::Bool(true)).await.expect("operate");
        assert!(op.accepted, "operate refused: {:?}", op.add_cause);
        assert!(
            op.awaits_termination,
            "an enhanced-security operate is not finished when it is accepted"
        );
        // The operate reused the select's ctlNum, as the standard requires.
        assert_eq!(ctl.ctl_num(), ctl_num);

        let term = ctl
            .wait_termination(&mut terms, Duration::from_secs(2))
            .await
            .expect("the device should report the outcome");
        assert!(term.positive, "the process followed: {term:?}");
        assert_eq!(term.ctl_num, Some(ctl_num as u32));
        assert_eq!(applied.load(Ordering::SeqCst), 2, "the breaker closed");

        // Nothing is left pending, so a second wait returns at once.
        assert!(ctl
            .wait_termination(&mut terms, Duration::from_millis(50))
            .await
            .is_none());

        c.close().await.unwrap();
        srv.close();
    }

    /// A refused operate reports why, and does not leave a termination
    /// pending that would never arrive.
    #[tokio::test]
    async fn a_refused_operate_reports_its_cause_and_awaits_nothing() {
        use crate::ctlclient::ControlClient;

        let (model, _) = control_model();
        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        let ctl = ControlClient::create(Arc::clone(&c), "SENSORS", "XCBR1$CO$Pos")
            .await
            .unwrap();
        let mut terms = c.subscribe_command_termination();

        // Operating without selecting first: the object is not selected.
        let op = ctl.operate(&Value::Bool(true)).await.expect("operate");
        assert!(!op.accepted);
        assert_eq!(op.add_cause, AddCause::ObjectNotSelected);
        assert!(
            !op.awaits_termination,
            "a refused command has already had its outcome"
        );
        assert!(ctl
            .wait_termination(&mut terms, Duration::from_millis(50))
            .await
            .is_none());

        c.close().await.unwrap();
        srv.close();
    }

    /// Commanding a status-only object is a configuration mistake, and is
    /// reported as one rather than sent to the device.
    #[tokio::test]
    async fn a_status_only_object_cannot_be_controlled() {
        use crate::ctlclient::ControlClient;

        let model = ModelServer::new("IED1");
        let pos = cdc::dpc("Pos", 1);
        model.add_logical_device(
            LogicalDevice::new("SENSORS").with_ln(LogicalNode::new("XCBR1", "XCBR").with_do(pos)),
        );
        model.add_control(ControlObject::new(
            "SENSORS/XCBR1.Pos",
            ControlModel::StatusOnly,
        ));
        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let err = ControlClient::create(Arc::clone(&c), "SENSORS", "XCBR1$CO$Pos")
            .await
            .expect_err("a status-only object should be refused");
        assert!(err.to_string().contains("status-only"), "got {err}");

        c.close().await.unwrap();
        srv.close();
    }

    /// The negotiated maximum PDU size is what the device agreed to, not
    /// what the client proposed.
    #[tokio::test]
    async fn the_negotiated_max_pdu_size_is_reported() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default().with_max_pdu_size(8000))
            .await
            .expect("dial");
        let agreed = c.max_pdu_size();
        assert!(agreed > 0 && agreed <= 8000, "negotiated {agreed}");
        assert_eq!(agreed, c.params().local_detail_calling);
        c.close().await.unwrap();
        srv.close();
    }

    /// A closed association says so without another request.
    #[tokio::test]
    async fn a_closed_association_reports_itself() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        assert!(!c.is_closed());
        assert_eq!(c.close_reason(), None);

        c.close().await.unwrap();
        assert!(c.is_closed());
        assert!(c.close_reason().is_some_and(|r| !r.is_empty()));
        srv.close();
    }

    /// Closing the server ends live associations, so a client learns its
    /// session died without waiting for its own request to time out.
    #[tokio::test]
    async fn closing_the_server_ends_live_associations() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        // The association works before the server closes.
        assert!(c.read_value("SENSORS", "MMXU1$MX$PhV$mag$f").await.is_ok());
        assert!(!c.is_closed());

        srv.close();
        // No request needed: the dropped connection reaches the read loop.
        for _ in 0..200 {
            if c.is_closed() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            c.is_closed(),
            "a client should notice its server went away: {:?}",
            c.close_reason()
        );
    }

    /// A client that binds a local address still reaches a server on the
    /// loopback interface.
    #[tokio::test]
    async fn a_bound_local_address_is_used_for_the_connection() {
        use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        // Port 0 lets the operating system pick, but the interface is ours.
        let local = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0));
        let c = Client::dial(&addr, ClientConfig::default().with_local_addr(local))
            .await
            .expect("dial from a bound local address");
        assert_eq!(
            c.read_value("SENSORS", "MMXU1$MX$PhV$mag$f").await.unwrap(),
            Value::Float32(230.0)
        );
        c.close().await.unwrap();
        srv.close();
    }

    /// An unbuffered block has `Resv` and none of the buffered attributes.
    #[tokio::test]
    async fn unbuffered_block_reads_its_own_attributes() {
        let model = test_model();
        let ds = DataSet::from_refs("Events", &model, &["SENSORS/MMXU1.Hz.mag.f"]);
        let (srv, addr) = start_server(ServerConfig::new(Arc::clone(&model))).await;
        srv.add_report_control(ReportControl::new("SENSORS", "LLN0$RP$urcb01", ds));
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let cur = c
            .read_rcb_values("SENSORS", "LLN0$RP$urcb01")
            .await
            .expect("read the block");
        assert!(!cur.buffered);
        assert_eq!(cur.resv, Some(false));
        assert_eq!(cur.entry_id, None, "an unbuffered block has no EntryID");
        assert_eq!(cur.resv_tms, None);
        // Without a buffer, the reason and time stamp are enough.
        assert!(cur.has_required_opt_flds());

        c.close().await.unwrap();
        srv.close();
    }

    /// Writing `EntryID` is how a client resumes a buffered block after an
    /// outage; a device that rejects it says so.
    #[tokio::test]
    async fn entry_id_can_be_written_to_resume_a_buffered_block() {
        let model = test_model();
        let ds = DataSet::from_refs("Events", &model, &["SENSORS/MMXU1.Hz.mag.f"]);
        let (srv, addr) = start_server(ServerConfig::new(Arc::clone(&model))).await;
        srv.add_report_control(ReportControl::new("SENSORS", "LLN0$BR$brcb01", ds));
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        c.write_rcb_entry_id("SENSORS", "LLN0$BR$brcb01", &[0, 0, 0, 0, 0, 0, 0, 7])
            .await
            .expect("resume from an entry the device still has");

        c.close().await.unwrap();
        srv.close();
    }

    fn control_model() -> (Arc<ModelServer>, Arc<AtomicI64>) {
        let srv = ModelServer::new("IED1");
        let pos = cdc::dpc("Pos", 1);
        let st_val = pos.attr("stVal").expect("stVal");
        let xcbr = LogicalNode::new("XCBR1", "XCBR").with_do(pos);
        srv.add_logical_device(LogicalDevice::new("SENSORS").with_ln(xcbr));

        let applied = Arc::new(AtomicI64::new(0));
        let a = Arc::clone(&applied);
        srv.add_control(
            ControlObject::new("SENSORS/XCBR1.Pos", ControlModel::SboEnhanced).with_apply(
                move |cmd| {
                    let v = if cmd.ctl_val.as_bool().unwrap_or(false) {
                        2
                    } else {
                        1
                    };
                    a.store(v, Ordering::SeqCst);
                    st_val
                        .set(Value::Int(v))
                        .map_err(|e| ApplyError(e.to_string()))
                },
            ),
        );
        (srv, applied)
    }

    /// Port of `TestSelectBeforeOperate`.
    #[tokio::test]
    async fn select_before_operate() {
        let (model, applied) = control_model();
        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let cmd = ControlCommand::new(true).with_or_cat(2).with_ctl_num(1);

        // Operate without selecting first must fail under the SBO model.
        let cause = c
            .operate("SENSORS", "XCBR1$CO$Pos", &cmd)
            .await
            .expect("operate");
        assert!(
            !cause.is_success(),
            "operate without select should fail, got {cause}"
        );

        // The full SBO sequence succeeds and applies the command.
        let cause = c
            .select_before_operate("SENSORS", "XCBR1$CO$Pos", &cmd)
            .await
            .expect("SBO");
        assert_eq!(cause, AddCause::Success, "SBO cause");
        assert_eq!(applied.load(Ordering::SeqCst), 2, "applied (closed)");

        c.close().await.unwrap();
        srv.close();
    }

    /// Port of `TestDirectOperate`.
    #[tokio::test]
    async fn direct_operate() {
        let model = ModelServer::new("IED1");
        let ggio = LogicalNode::new("GGIO1", "GGIO").with_do(cdc::sps("SPCSO1", false));
        model.add_logical_device(LogicalDevice::new("SENSORS").with_ln(ggio));
        let applied = Arc::new(AtomicI64::new(0));
        let a = Arc::clone(&applied);
        model.add_control(
            ControlObject::new("SENSORS/GGIO1.SPCSO1", ControlModel::DirectNormal).with_apply(
                move |cmd| {
                    if cmd.ctl_val.as_bool().unwrap_or(false) {
                        a.store(1, Ordering::SeqCst);
                    }
                    Ok(())
                },
            ),
        );

        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        let cause = c
            .operate(
                "SENSORS",
                "GGIO1$CO$SPCSO1",
                &ControlCommand::new(true).with_or_cat(3).with_ctl_num(1),
            )
            .await
            .expect("direct operate");
        assert_eq!(cause, AddCause::Success);
        assert_eq!(applied.load(Ordering::SeqCst), 1);

        c.close().await.unwrap();
        srv.close();
    }

    /// Port of `TestControlTestFlagDoesNotApply`.
    #[tokio::test]
    async fn control_test_flag_does_not_apply() {
        let (model, applied) = control_model();
        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let cmd = ControlCommand::new(true)
            .with_or_cat(2)
            .with_ctl_num(1)
            .with_test(true);
        let cause = c
            .select_before_operate("SENSORS", "XCBR1$CO$Pos", &cmd)
            .await
            .expect("test operate should validate");
        assert_eq!(cause, AddCause::Success);
        assert_eq!(
            applied.load(Ordering::SeqCst),
            0,
            "a test-flag operate must not affect the process"
        );

        c.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn rejected_control_reports_the_add_cause() {
        let (model, _) = control_model();
        let (srv, addr) = start_server(ServerConfig::new(model)).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        c.on_last_appl_error(move |e| {
            let _ = tx.send(e);
        });

        // Operate without select: the server answers with a LastApplError.
        let cmd = ControlCommand::new(true).with_ctl_num(1);
        let cause = c.operate("SENSORS", "XCBR1$CO$Pos", &cmd).await.unwrap();
        assert_eq!(cause, AddCause::ObjectNotSelected);

        let le = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("a LastApplError should arrive")
            .unwrap();
        assert_eq!(le.cntrl_obj, "SENSORS/XCBR1$CO$Pos$Oper");
        assert_eq!(le.ctl_num, 1);

        c.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn typed_read_keeps_wire_types() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        let res = c
            .read_typed(&[
                ObjectName::new("SENSORS", "MMXU1$MX$Hz$mag$f"),
                ObjectName::new("SENSORS", "XCBR1$ST$Pos$stVal"),
                ObjectName::new("SENSORS", "NOPE$ST$x"),
            ])
            .await
            .expect("typed read");
        assert_eq!(res.len(), 3);
        assert_eq!(res[0].data(), Some(&TypedData::Float32(50.0)));
        assert_eq!(res[1].data().map(|d| d.kind()), Some("bit-string"));
        assert!(res[2].is_failure());
        assert_eq!(res[2].error_text(), "object-non-existent");

        c.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn requests_after_close_fail_cleanly() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        c.close().await.unwrap();
        let err = c
            .read_value("SENSORS", "MMXU1$MX$Hz$mag$f")
            .await
            .unwrap_err();
        assert!(err.to_string().contains("closed"), "got {err}");
        srv.close();
    }

    #[tokio::test]
    async fn max_conns_is_enforced() {
        let listener = Server::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let srv = Server::new(ServerConfig::new(test_model()).with_max_conns(1));
        let s = Arc::clone(&srv);
        tokio::spawn(async move {
            let _ = s.serve(listener).await;
        });

        let first = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        first
            .read_value("SENSORS", "MMXU1$MX$Hz$mag$f")
            .await
            .unwrap();

        // The second association is dropped by the server, so its handshake
        // cannot complete.
        let second = tokio::time::timeout(
            Duration::from_millis(500),
            Client::dial(&addr, ClientConfig::default()),
        )
        .await;
        // Some platforms accept then reset; a request must then fail.
        if let Ok(Ok(c)) = second {
            assert!(c.read_value("SENSORS", "MMXU1$MX$Hz$mag$f").await.is_err());
        }

        first.close().await.unwrap();
        srv.close();
    }

    #[tokio::test]
    async fn timestamps_and_quality_read_back() {
        let (srv, addr) = start_server(ServerConfig::new(test_model())).await;
        let c = Client::dial(&addr, ClientConfig::default()).await.unwrap();
        // Reading a whole data object yields a structure of its ST members.
        let v = c.read_value("SENSORS", "XCBR1$ST$Pos").await.unwrap();
        let members = v.as_slice().expect("a structure");
        assert_eq!(members.len(), 3, "stVal, q, t");
        assert!(matches!(members[2], Value::Timestamp(_)));
        let t = members[2].as_timestamp().unwrap();
        assert!(t.time > Timestamp::default().time);

        c.close().await.unwrap();
        srv.close();
    }
}
