//! MMS PDU encoding and decoding: object names, the confirmed
//! request/response envelope, and the Read, Write and GetNameList services.
//!
//! Ported from `pkg/mms/pdu.go`.

use iec61850_ber as ber;
use iec61850_data as data;
use iec61850_model::Value;

use crate::{MmsError, Result};

/// Top-level `MMSpdu` CHOICE context tags.
pub mod tag {
    /// `[0] confirmed-RequestPDU`.
    pub const CONFIRMED_REQ: u8 = 0xA0;
    /// `[1] confirmed-ResponsePDU`.
    pub const CONFIRMED_RESP: u8 = 0xA1;
    /// `[2] confirmed-ErrorPDU`.
    pub const CONFIRMED_ERR: u8 = 0xA2;
    /// `[3] unconfirmed-PDU`.
    pub const UNCONFIRMED: u8 = 0xA3;
    /// `[4] rejectPDU`.
    pub const REJECT: u8 = 0xA4;
    /// `[8] initiate-RequestPDU`.
    pub const INITIATE_REQ: u8 = 0xA8;
    /// `[9] initiate-ResponsePDU`.
    pub const INITIATE_RESP: u8 = 0xA9;
    /// `[10] initiate-ErrorPDU`.
    pub const INITIATE_ERR: u8 = 0xAA;
    /// `[11] conclude-RequestPDU`.
    pub const CONCLUDE_REQ: u8 = 0xAB;
    /// `[12] conclude-ResponsePDU`.
    pub const CONCLUDE_RESP: u8 = 0xAC;
}

/// `ConfirmedServiceRequest` / `Response` CHOICE tags (the subset used here).
pub mod svc {
    /// `[1] getNameList`.
    pub const GET_NAME_LIST: u8 = 0xA1;
    /// `[4] read`.
    pub const READ: u8 = 0xA4;
    /// `[5] write`.
    pub const WRITE: u8 = 0xA5;
    /// `[6] getVariableAccessAttributes`.
    pub const GET_VAR_ACCESS: u8 = 0xA6;
    /// `[11] defineNamedVariableList`.
    pub const DEFINE_NVL: u8 = 0xAB;
    /// `[12] getNamedVariableListAttributes`.
    pub const GET_NVL_ATTRS: u8 = 0xAC;
    /// `[13] deleteNamedVariableList`.
    pub const DELETE_NVL: u8 = 0xAD;
}

/// ASN.1 primitive tags used inside MMS.
pub mod asn1 {
    /// `BOOLEAN`.
    pub const BOOLEAN: u8 = 0x01;
    /// `INTEGER`.
    pub const INTEGER: u8 = 0x02;
    /// `BIT STRING`.
    pub const BIT_STRING: u8 = 0x03;
    /// `NULL`.
    pub const NULL: u8 = 0x05;
    /// `VisibleString`.
    pub const VISIBLE_STRING: u8 = 0x1A;
    /// `SEQUENCE`.
    pub const SEQUENCE: u8 = 0x30;
    /// `[0] extendedObjectClass`.
    pub const OBJ_CLASS: u8 = 0xA0;
    /// `[1] objectScope`.
    pub const OBJ_SCOPE: u8 = 0xA1;
}

/// MMS object classes used with GetNameList (ISO 9506-2 `ObjectClass`).
pub mod object_class {
    /// `named-variable`.
    pub const NAMED_VARIABLE: i32 = 0;
    /// `named-variable-list` (a dataset).
    pub const NAMED_VARIABLE_LIST: i32 = 2;
    /// `domain`.
    pub const DOMAIN: i32 = 9;
}

/// The MMS domain-specific object name: a domain identifier (the IEC 61850
/// logical device name) and an item identifier of the form `LN$FC$DO$DA1$DA2`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct ObjectName {
    /// The MMS domain, e.g. `IED1SENSORS`.
    pub domain: String,
    /// The item identifier, e.g. `MMXU1$MX$PhV$mag$f`.
    pub item: String,
}

impl ObjectName {
    /// Builds an object name.
    pub fn new(domain: impl Into<String>, item: impl Into<String>) -> Self {
        Self {
            domain: domain.into(),
            item: item.into(),
        }
    }

    /// Encodes a domain-specific `ObjectName` (`[1] IMPLICIT SEQUENCE`)
    /// (Go `encodeObjectName`).
    pub fn encode(&self) -> Vec<u8> {
        let mut seq = Vec::new();
        ber::tlv(&mut seq, asn1::VISIBLE_STRING, self.domain.as_bytes());
        ber::tlv(&mut seq, asn1::VISIBLE_STRING, self.item.as_bytes());
        ber::tlv_vec(0xA1, &seq) // domain-specific [1]
    }

    /// Decodes a domain-specific `ObjectName` (Go `decodeObjectName`).
    pub fn decode(b: &[u8]) -> Result<Self> {
        let mut r = ber::Reader::new(b);
        let (tag, seq) = r.read_tlv()?;
        if tag != 0xA1 {
            return Err(MmsError::Protocol(format!(
                "only domain-specific ObjectName supported (tag 0x{tag:02x})"
            )));
        }
        let mut rr = ber::Reader::new(seq);
        let (_, d) = rr.read_tlv()?;
        let (_, it) = rr.read_tlv()?;
        Ok(Self {
            domain: String::from_utf8_lossy(d).into_owned(),
            item: String::from_utf8_lossy(it).into_owned(),
        })
    }

    /// Wraps the name as a `VariableSpecification.name [0]`
    /// (Go `encodeVariableSpec`).
    pub fn encode_variable_spec(&self) -> Vec<u8> {
        ber::tlv_vec(0xA0, &self.encode())
    }
}

impl std::fmt::Display for ObjectName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.domain, self.item)
    }
}

/// Builds `VariableAccessSpecification.listOfVariable [0]`
/// (Go `encodeListOfVariable`).
pub fn encode_list_of_variable(names: &[ObjectName]) -> Vec<u8> {
    let mut list = Vec::new();
    for n in names {
        // Each element is SEQUENCE { variableSpecification }.
        ber::tlv(&mut list, asn1::SEQUENCE, &n.encode_variable_spec());
    }
    ber::tlv_vec(0xA0, &list) // listOfVariable [0]
}

/// Decodes a `listOfVariable [0]` (Go `decodeListOfVariable`).
pub fn decode_list_of_variable(b: &[u8]) -> Result<Vec<ObjectName>> {
    let mut r = ber::Reader::new(b);
    let (tag, list) = r.read_tlv()?;
    if tag != 0xA0 {
        return Err(MmsError::Protocol(format!(
            "expected listOfVariable [0], got 0x{tag:02x}"
        )));
    }
    let mut out = Vec::new();
    let mut lr = ber::Reader::new(list);
    while lr.remaining() > 0 {
        let (_, elem) = lr.read_tlv()?; // SEQUENCE
        let mut er = ber::Reader::new(elem);
        let (_, name_field) = er.read_tlv()?; // name [0]
        out.push(ObjectName::decode(name_field)?);
    }
    Ok(out)
}

// --- Confirmed request/response envelope ----------------------------------

/// Wraps a service body in a confirmed-RequestPDU (Go `confirmedRequest`).
pub fn confirmed_request(invoke_id: u32, service_tag: u8, service_body: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(service_body.len() + 8);
    ber::tlv(
        &mut body,
        asn1::INTEGER,
        &ber::encode_uint(invoke_id as u64),
    );
    ber::tlv(&mut body, service_tag, service_body);
    ber::tlv_vec(tag::CONFIRMED_REQ, &body)
}

/// Wraps a service body in a confirmed-ResponsePDU (Go `confirmedResponse`).
pub fn confirmed_response(invoke_id: u32, service_tag: u8, service_body: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(service_body.len() + 8);
    ber::tlv(
        &mut body,
        asn1::INTEGER,
        &ber::encode_uint(invoke_id as u64),
    );
    ber::tlv(&mut body, service_tag, service_body);
    ber::tlv_vec(tag::CONFIRMED_RESP, &body)
}

/// Wraps a `DataAccessError`-style service error (Go `confirmedError`).
///
/// The `serviceError` is simplified to a single INTEGER carrying the code, as
/// in Go; `_error_class` is accepted for signature compatibility and ignored.
pub fn confirmed_error(invoke_id: u32, _error_class: i32, code: i32) -> Vec<u8> {
    let mut body = Vec::new();
    ber::tlv(
        &mut body,
        asn1::INTEGER,
        &ber::encode_uint(invoke_id as u64),
    );
    ber::tlv(&mut body, 0x80, &ber::encode_int(code as i64));
    ber::tlv_vec(tag::CONFIRMED_ERR, &body)
}

/// A decoded top-level PDU with its invoke identifier and inner service.
#[derive(Debug, Clone, Default)]
pub struct Envelope {
    /// The top-level PDU tag.
    pub tag: u8,
    /// The invoke identifier, for confirmed PDUs and rejects.
    pub invoke_id: u32,
    /// The inner service tag, when present.
    pub service_tag: Option<u8>,
    /// The service body bytes.
    pub service: Vec<u8>,
    /// The PDU content, excluding the top-level tag and length.
    pub raw: Vec<u8>,
}

impl Envelope {
    /// Parses the top-level PDU and, for confirmed PDUs, the invoke identifier
    /// and service (Go `decodeEnvelope`).
    pub fn decode(pdu: &[u8]) -> Result<Self> {
        let mut r = ber::Reader::new(pdu);
        let (tag, body) = r.read_tlv()?;
        let mut e = Envelope {
            tag,
            raw: body.to_vec(),
            ..Default::default()
        };
        match tag {
            tag::CONFIRMED_REQ | tag::CONFIRMED_RESP | tag::CONFIRMED_ERR => {
                let mut br = ber::Reader::new(body);
                let (_, idb) = br.read_tlv()?; // invokeID INTEGER
                e.invoke_id = ber::decode_uint(idb) as u32;
                if br.remaining() > 0 {
                    let (st, sv) = br.read_tlv()?;
                    e.service_tag = Some(st);
                    e.service = sv.to_vec();
                }
            }
            tag::REJECT => {
                // RejectPDU ::= SEQUENCE { originalInvokeID [0] IMPLICIT
                //   Unsigned32 OPTIONAL, rejectReason CHOICE { [1]..[10] } }
                let mut br = ber::Reader::new(body);
                while br.remaining() > 0 {
                    let (t, v) = br.read_tlv()?;
                    if t == 0x80 {
                        e.invoke_id = ber::decode_uint(v) as u32;
                        continue;
                    }
                    e.service_tag = Some(t);
                    e.service = v.to_vec();
                }
            }
            _ => {}
        }
        Ok(e)
    }
}

// --- Read service ---------------------------------------------------------

/// Builds a Read request (Go `buildReadRequest`).
///
/// `VariableAccessSpecification` is a CHOICE, so the `[1]` tag is explicit and
/// wraps the `listOfVariable [0]`. Real IEDs reject a Read without it.
pub fn build_read_request(invoke_id: u32, names: &[ObjectName]) -> Vec<u8> {
    let spec = ber::tlv_vec(0xA1, &encode_list_of_variable(names));
    confirmed_request(invoke_id, svc::READ, &spec)
}

/// Builds a Read request for a named variable list — a dataset — rather than
/// for a list of variables (ISO 9506 `VariableAccessSpecification`'s
/// `variableListName` alternative; IEC 61850-7-2 `GetDataSetValues`).
///
/// A dataset is not a variable: reading it by name through `listOfVariable`
/// is answered `object-non-existent`, because no variable of that name
/// exists. The whole dataset comes back as one access result per member.
pub fn build_read_named_list_request(invoke_id: u32, name: &ObjectName) -> Vec<u8> {
    // variableAccessSpecification [1] CHOICE { variableListName [1] ObjectName }
    let spec = ber::tlv_vec(0xA1, &ber::tlv_vec(0xA1, &name.encode()));
    confirmed_request(invoke_id, svc::READ, &spec)
}

/// Parses a Read request (Go `parseReadRequest`).
pub fn parse_read_request(service: &[u8]) -> Result<Vec<ObjectName>> {
    match parse_read_request_ex(service)? {
        ReadRequest::Variables(names) => Ok(names),
        // A caller that only understands variable lists sees the dataset as
        // the single name it was asked for, which is what it can act on.
        ReadRequest::NamedList(name) => Ok(vec![name]),
    }
}

/// What a Read request asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadRequest {
    /// A list of variables, each named individually.
    Variables(Vec<ObjectName>),
    /// One named variable list — a dataset — whose members are all read.
    NamedList(ObjectName),
}

/// Parses a Read request, distinguishing a list of variables from a dataset.
pub fn parse_read_request_ex(service: &[u8]) -> Result<ReadRequest> {
    let mut r = ber::Reader::new(service);
    while r.remaining() > 0 {
        let start = r.pos();
        let (tag, v) = r.read_tlv()?;
        match tag {
            0x80 => continue, // specificationWithResult
            0xA1 => {
                // variableAccessSpecification: a CHOICE of listOfVariable [0]
                // or variableListName [1].
                let mut inner = ber::Reader::new(v);
                let inner_start = inner.pos();
                let (itag, ival) = inner.read_tlv()?;
                return match itag {
                    0xA1 => Ok(ReadRequest::NamedList(ObjectName::decode(ival)?)),
                    0xA0 => Ok(ReadRequest::Variables(decode_list_of_variable(
                        &v[inner_start..],
                    )?)),
                    _ => Ok(ReadRequest::Variables(decode_list_of_variable(v)?)),
                };
            }
            0xA0 => {
                return Ok(ReadRequest::Variables(decode_list_of_variable(
                    &service[start..],
                )?))
            }
            _ => {}
        }
    }
    Err(MmsError::Protocol(
        "read request without variableAccessSpecification".into(),
    ))
}

/// One element of a read or write response.
#[derive(Debug, Clone, PartialEq)]
pub enum AccessResult {
    /// The access succeeded, carrying the value for a read.
    Success(Value),
    /// The access failed with a `DataAccessError` code.
    Failure(i32),
}

impl AccessResult {
    /// Returns the value of a successful result.
    pub fn value(&self) -> Option<&Value> {
        match self {
            AccessResult::Success(v) => Some(v),
            AccessResult::Failure(_) => None,
        }
    }

    /// Returns the error code of a failed result.
    pub fn error(&self) -> Option<i32> {
        match self {
            AccessResult::Failure(c) => Some(*c),
            AccessResult::Success(_) => None,
        }
    }

    /// Reports whether the access failed.
    pub fn is_failure(&self) -> bool {
        matches!(self, AccessResult::Failure(_))
    }

    /// A successful write result, which carries no value.
    pub fn ok() -> Self {
        AccessResult::Success(Value::Null)
    }
}

/// Builds a Read response (Go `buildReadResponse`).
///
/// Encoding cannot fail here, unlike in Go, because [`Value`] is a closed enum.
pub fn build_read_response(invoke_id: u32, results: &[AccessResult]) -> Vec<u8> {
    let mut list = Vec::new();
    for res in results {
        match res {
            AccessResult::Failure(code) => {
                ber::tlv(&mut list, 0x80, &ber::encode_int(*code as i64)) // failure [0]
            }
            // Success is Data, untagged.
            AccessResult::Success(v) => data::encode_data(&mut list, v),
        }
    }
    let body = ber::tlv_vec(0xA1, &list); // listOfAccessResult [1]
    confirmed_response(invoke_id, svc::READ, &body)
}

/// Parses a Read response (Go `parseReadResponse`).
pub fn parse_read_response(service: &[u8]) -> Result<Vec<AccessResult>> {
    let mut r = ber::Reader::new(service);
    let mut results = Vec::new();
    while r.remaining() > 0 {
        let (tag, v) = r.read_tlv()?;
        if tag != 0xA1 {
            continue; // skip the optional variableAccessSpecification [0]
        }
        let mut lr = ber::Reader::new(v);
        while lr.remaining() > 0 {
            let (at, av) = lr.read_tlv()?;
            if at == 0x80 {
                results.push(AccessResult::Failure(ber::decode_int(av) as i32));
                continue;
            }
            results.push(AccessResult::Success(data::decode_data(at, av)?));
        }
    }
    Ok(results)
}

// --- Write service --------------------------------------------------------

/// Builds a Write request (Go `buildWriteRequest`).
pub fn build_write_request(invoke_id: u32, names: &[ObjectName], values: &[Value]) -> Vec<u8> {
    let mut service = encode_list_of_variable(names);
    let mut encoded = Vec::new();
    for v in values {
        data::encode_data(&mut encoded, v);
    }
    ber::tlv(&mut service, 0xA0, &encoded); // listOfData [0]
    confirmed_request(invoke_id, svc::WRITE, &service)
}

/// Builds a Write request whose `listOfData` is supplied as already-encoded
/// Data TLVs (Go `buildWriteRequestRaw`).
///
/// Used by the control services, which encode structured Oper values with
/// exact typing.
pub fn build_write_request_raw(
    invoke_id: u32,
    names: &[ObjectName],
    raw_data: &[Vec<u8>],
) -> Vec<u8> {
    let mut service = encode_list_of_variable(names);
    let mut encoded = Vec::new();
    for d in raw_data {
        encoded.extend_from_slice(d);
    }
    ber::tlv(&mut service, 0xA0, &encoded);
    confirmed_request(invoke_id, svc::WRITE, &service)
}

/// Parses a Write request (Go `parseWriteRequest`).
pub fn parse_write_request(service: &[u8]) -> Result<(Vec<ObjectName>, Vec<Value>)> {
    let mut r = ber::Reader::new(service);
    // variableAccessSpecification.listOfVariable [0]
    let (tag, v) = r.read_tlv()?;
    if tag != 0xA0 {
        return Err(MmsError::Protocol(format!(
            "write: expected listOfVariable, got 0x{tag:02x}"
        )));
    }
    let names = decode_list_of_variable(&ber::tlv_vec(0xA0, v))?;
    // listOfData [0]
    let (dtag, dv) = r.read_tlv()?;
    if dtag != 0xA0 {
        return Err(MmsError::Protocol(format!(
            "write: expected listOfData, got 0x{dtag:02x}"
        )));
    }
    Ok((names, data::decode_data_list(dv)?))
}

/// Builds a Write response (Go `buildWriteResponse`).
pub fn build_write_response(invoke_id: u32, results: &[AccessResult]) -> Vec<u8> {
    let mut list = Vec::new();
    for res in results {
        match res {
            AccessResult::Failure(code) => {
                ber::tlv(&mut list, 0x80, &ber::encode_int(*code as i64)) // failure [0]
            }
            AccessResult::Success(_) => ber::tlv(&mut list, 0x81, &[]), // success [1] NULL
        }
    }
    confirmed_response(invoke_id, svc::WRITE, &list)
}

/// Parses a Write response (Go `parseWriteResponse`).
pub fn parse_write_response(service: &[u8]) -> Result<Vec<AccessResult>> {
    let mut out = Vec::new();
    let mut r = ber::Reader::new(service);
    while r.remaining() > 0 {
        let (tag, v) = r.read_tlv()?;
        if tag == 0x80 {
            out.push(AccessResult::Failure(ber::decode_int(v) as i32));
        } else {
            out.push(AccessResult::ok());
        }
    }
    Ok(out)
}

// --- GetNameList service --------------------------------------------------

/// A decoded GetNameList request.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameListRequest {
    /// The requested object class.
    pub obj_class: i32,
    /// Domain-specific scope; empty for VMD scope.
    pub domain: String,
    /// Whether the scope is VMD-specific.
    pub vmd_scope: bool,
    /// Resume point for paged browsing.
    pub continue_after: String,
}

impl NameListRequest {
    /// A request for the named variables of one domain.
    pub fn for_domain(domain: impl Into<String>) -> Self {
        Self {
            obj_class: object_class::NAMED_VARIABLE,
            domain: domain.into(),
            ..Default::default()
        }
    }

    /// A request at VMD scope, e.g. to list domains.
    pub fn vmd(obj_class: i32) -> Self {
        Self {
            obj_class,
            vmd_scope: true,
            ..Default::default()
        }
    }

    /// Sets the resume point.
    pub fn with_continue_after(mut self, after: impl Into<String>) -> Self {
        self.continue_after = after.into();
        self
    }
}

/// Builds a GetNameList request for the named variables of a domain
/// (Go `buildGetNameListRequest`).
pub fn build_get_name_list_request(invoke_id: u32, domain: &str) -> Vec<u8> {
    build_get_name_list_request_ex(invoke_id, &NameListRequest::for_domain(domain))
}

/// Builds a GetNameList request (Go `buildGetNameListRequestEx`).
pub fn build_get_name_list_request_ex(invoke_id: u32, req: &NameListRequest) -> Vec<u8> {
    let mut body = Vec::new();
    // objectClass [0] { objectClass [0] INTEGER }
    let inner = ber::tlv_vec(0x80, &ber::encode_int(req.obj_class as i64));
    ber::tlv(&mut body, asn1::OBJ_CLASS, &inner);
    // objectScope [1] CHOICE { vmdSpecific [0] NULL, domainSpecific [1] Identifier }
    let scope = if req.vmd_scope {
        ber::tlv_vec(0x80, &[])
    } else {
        ber::tlv_vec(0x81, req.domain.as_bytes())
    };
    ber::tlv(&mut body, asn1::OBJ_SCOPE, &scope);
    if !req.continue_after.is_empty() {
        ber::tlv(&mut body, 0x82, req.continue_after.as_bytes()); // continueAfter [2]
    }
    confirmed_request(invoke_id, svc::GET_NAME_LIST, &body)
}

/// Parses the domain of a GetNameList request (Go `parseGetNameListRequest`).
pub fn parse_get_name_list_request(service: &[u8]) -> Result<String> {
    Ok(parse_get_name_list_request_ex(service)?.domain)
}

/// Parses a GetNameList request (Go `parseGetNameListRequestEx`).
pub fn parse_get_name_list_request_ex(service: &[u8]) -> Result<NameListRequest> {
    let mut req = NameListRequest::default();
    let mut r = ber::Reader::new(service);
    while r.remaining() > 0 {
        let (tag, v) = r.read_tlv()?;
        match tag {
            asn1::OBJ_CLASS => {
                let mut cr = ber::Reader::new(v);
                if let Ok((_, cv)) = cr.read_tlv() {
                    req.obj_class = ber::decode_int(cv) as i32;
                }
            }
            asn1::OBJ_SCOPE => {
                let mut sr = ber::Reader::new(v);
                let (st, sv) = sr.read_tlv()?;
                match st {
                    0x80 => req.vmd_scope = true,
                    0x81 => req.domain = String::from_utf8_lossy(sv).into_owned(),
                    _ => {}
                }
            }
            0x82 => req.continue_after = String::from_utf8_lossy(v).into_owned(),
            _ => {}
        }
    }
    Ok(req)
}

/// Builds a GetNameList response (Go `buildGetNameListResponse`).
pub fn build_get_name_list_response(
    invoke_id: u32,
    names: &[String],
    more_follows: bool,
) -> Vec<u8> {
    let mut list = Vec::new();
    for n in names {
        ber::tlv(&mut list, asn1::VISIBLE_STRING, n.as_bytes());
    }
    let mut body = ber::tlv_vec(0xA0, &list); // listOfIdentifier [0]
    ber::tlv(&mut body, 0x81, &[if more_follows { 0xFF } else { 0x00 }]); // moreFollows [1]
    confirmed_response(invoke_id, svc::GET_NAME_LIST, &body)
}

/// Parses a GetNameList response (Go `parseGetNameListResponse`).
///
/// Returns the identifiers and whether more follow. `moreFollows` defaults to
/// true when absent, as in Go.
pub fn parse_get_name_list_response(service: &[u8]) -> Result<(Vec<String>, bool)> {
    let mut r = ber::Reader::new(service);
    let mut names = Vec::new();
    let mut more = true;
    while r.remaining() > 0 {
        let (tag, v) = r.read_tlv()?;
        match tag {
            0xA0 => {
                let mut lr = ber::Reader::new(v);
                while lr.remaining() > 0 {
                    let (_, nv) = lr.read_tlv()?;
                    names.push(String::from_utf8_lossy(nv).into_owned());
                }
            }
            0x81 => more = !v.is_empty() && v[0] != 0,
            _ => {}
        }
    }
    Ok((names, more))
}

#[cfg(test)]
mod read_request_tests {
    use super::*;

    /// A dataset read and a variable read are different requests on the wire,
    /// and each parses back to what it asked for.
    #[test]
    fn a_named_list_read_is_distinguished_from_a_variable_read() {
        let ds = ObjectName::new("SENSORS", "LLN0$AnalogValues");
        let pdu = build_read_named_list_request(7, &ds);
        let env = Envelope::decode(&pdu).expect("decode");
        assert_eq!(
            parse_read_request_ex(&env.service).unwrap(),
            ReadRequest::NamedList(ds.clone())
        );

        let vars = vec![
            ObjectName::new("SENSORS", "MMXU1$MX$Hz$mag$f"),
            ObjectName::new("SENSORS", "XCBR1$ST$Pos$stVal"),
        ];
        let pdu = build_read_request(8, &vars);
        let env = Envelope::decode(&pdu).expect("decode");
        assert_eq!(
            parse_read_request_ex(&env.service).unwrap(),
            ReadRequest::Variables(vars.clone())
        );

        // The two encodings really differ: a dataset read must not be
        // mistaken for a one-variable read, or a server answers
        // object-non-existent for a dataset that exists.
        assert_ne!(
            build_read_named_list_request(9, &ds),
            build_read_request(9, std::slice::from_ref(&ds))
        );
    }

    /// The older parser still works, and sees a dataset as the one name asked
    /// for rather than failing.
    #[test]
    fn the_plain_parser_reports_the_dataset_name() {
        let ds = ObjectName::new("SENSORS", "LLN0$AnalogValues");
        let pdu = build_read_named_list_request(1, &ds);
        let env = Envelope::decode(&pdu).expect("decode");
        assert_eq!(parse_read_request(&env.service).unwrap(), vec![ds]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_name_round_trip() {
        let n = ObjectName::new("IED1SENSORS", "MMXU1$MX$PhV$mag$f");
        let enc = n.encode();
        assert_eq!(ObjectName::decode(&enc).unwrap(), n);
        assert_eq!(n.to_string(), "IED1SENSORS/MMXU1$MX$PhV$mag$f");

        // Only domain-specific names are supported.
        let vmd = ber::tlv_vec(0xA0, b"vmd-specific");
        assert!(ObjectName::decode(&vmd).is_err());
    }

    #[test]
    fn list_of_variable_round_trip() {
        let names = vec![
            ObjectName::new("D1", "A$ST$x"),
            ObjectName::new("D2", "B$MX$y"),
        ];
        let enc = encode_list_of_variable(&names);
        assert_eq!(decode_list_of_variable(&enc).unwrap(), names);

        // The wrong outer tag is rejected.
        let bad = ber::tlv_vec(0xA1, &[]);
        assert!(decode_list_of_variable(&bad).is_err());
    }

    #[test]
    fn read_request_round_trip() {
        let names = vec![ObjectName::new("SENSORS", "MMXU1$MX$Hz$mag$f")];
        let raw = build_read_request(7, &names);
        let env = Envelope::decode(&raw).unwrap();
        assert_eq!(env.tag, tag::CONFIRMED_REQ);
        assert_eq!(env.invoke_id, 7);
        assert_eq!(env.service_tag, Some(svc::READ));
        assert_eq!(parse_read_request(&env.service).unwrap(), names);
    }

    #[test]
    fn read_request_accepts_the_bare_list_form() {
        // Older peers of this library sent listOfVariable [0] without the
        // explicit VariableAccessSpecification [1] wrapper.
        let names = vec![ObjectName::new("D", "I")];
        let service = encode_list_of_variable(&names);
        assert_eq!(parse_read_request(&service).unwrap(), names);

        assert!(parse_read_request(&[]).is_err());
    }

    #[test]
    fn read_response_round_trip() {
        let results = vec![
            AccessResult::Success(Value::Float32(230.0)),
            AccessResult::Failure(10),
            AccessResult::Success(Value::Int(-1)),
        ];
        let raw = build_read_response(3, &results);
        let env = Envelope::decode(&raw).unwrap();
        assert_eq!(env.tag, tag::CONFIRMED_RESP);
        assert_eq!(env.invoke_id, 3);
        let got = parse_read_response(&env.service).unwrap();
        assert_eq!(got, results);
        assert_eq!(got[1].error(), Some(10));
        assert!(got[1].is_failure());
        assert_eq!(got[0].value(), Some(&Value::Float32(230.0)));
    }

    #[test]
    fn write_request_round_trip() {
        let names = vec![ObjectName::new("SENSORS", "XCBR1$ST$Pos$stVal")];
        let values = vec![Value::Int(1)];
        let raw = build_write_request(11, &names, &values);
        let env = Envelope::decode(&raw).unwrap();
        assert_eq!(env.service_tag, Some(svc::WRITE));
        let (got_names, got_values) = parse_write_request(&env.service).unwrap();
        assert_eq!(got_names, names);
        assert_eq!(got_values, values);
    }

    #[test]
    fn write_request_raw_matches_the_encoded_form() {
        let names = vec![ObjectName::new("D", "I")];
        let value = Value::Bool(true);
        let a = build_write_request(1, &names, std::slice::from_ref(&value));
        let b = build_write_request_raw(1, &names, &[data::encode_data_vec(&value)]);
        assert_eq!(a, b);
    }

    #[test]
    fn write_response_round_trip() {
        let results = vec![AccessResult::ok(), AccessResult::Failure(3)];
        let raw = build_write_response(5, &results);
        let env = Envelope::decode(&raw).unwrap();
        let got = parse_write_response(&env.service).unwrap();
        assert_eq!(got.len(), 2);
        assert!(!got[0].is_failure());
        assert_eq!(got[1].error(), Some(3));
    }

    #[test]
    fn get_name_list_round_trip() {
        let raw = build_get_name_list_request(2, "SENSORS");
        let env = Envelope::decode(&raw).unwrap();
        let req = parse_get_name_list_request_ex(&env.service).unwrap();
        assert_eq!(req.domain, "SENSORS");
        assert_eq!(req.obj_class, object_class::NAMED_VARIABLE);
        assert!(!req.vmd_scope);
        assert_eq!(
            parse_get_name_list_request(&env.service).unwrap(),
            "SENSORS"
        );

        let names = vec!["A$ST$x".to_string(), "B$MX$y".to_string()];
        let resp = build_get_name_list_response(2, &names, false);
        let env = Envelope::decode(&resp).unwrap();
        let (got, more) = parse_get_name_list_response(&env.service).unwrap();
        assert_eq!(got, names);
        assert!(!more);
    }

    #[test]
    fn get_name_list_vmd_scope_and_paging() {
        let req = NameListRequest::vmd(object_class::DOMAIN).with_continue_after("IED1LD0");
        let raw = build_get_name_list_request_ex(9, &req);
        let env = Envelope::decode(&raw).unwrap();
        let got = parse_get_name_list_request_ex(&env.service).unwrap();
        assert!(got.vmd_scope);
        assert_eq!(got.obj_class, object_class::DOMAIN);
        assert_eq!(got.continue_after, "IED1LD0");
        assert!(got.domain.is_empty());
    }

    #[test]
    fn more_follows_defaults_to_true_when_absent() {
        // A response carrying only the identifier list.
        let body = ber::tlv_vec(0xA0, &ber::tlv_vec(asn1::VISIBLE_STRING, b"x"));
        let (names, more) = parse_get_name_list_response(&body).unwrap();
        assert_eq!(names, vec!["x".to_string()]);
        assert!(more, "absent moreFollows is treated as true, as in Go");
    }

    #[test]
    fn reject_envelope_carries_invoke_and_reason() {
        let mut body = Vec::new();
        ber::tlv(&mut body, 0x80, &ber::encode_uint(12)); // originalInvokeID
        ber::tlv(&mut body, 0x81, &ber::encode_int(1)); // confirmed-request reason
        let raw = ber::tlv_vec(tag::REJECT, &body);
        let env = Envelope::decode(&raw).unwrap();
        assert_eq!(env.tag, tag::REJECT);
        assert_eq!(env.invoke_id, 12);
        assert_eq!(env.service_tag, Some(0x81));
    }

    #[test]
    fn envelope_without_a_service_is_tolerated() {
        let body = ber::tlv_vec(asn1::INTEGER, &ber::encode_uint(4));
        let raw = ber::tlv_vec(tag::CONFIRMED_RESP, &body);
        let env = Envelope::decode(&raw).unwrap();
        assert_eq!(env.invoke_id, 4);
        assert_eq!(env.service_tag, None);
        assert!(env.service.is_empty());
    }

    #[test]
    fn large_name_list_uses_long_form_lengths() {
        let names: Vec<String> = (0..200).map(|i| format!("ITEM{i}$ST$x")).collect();
        let raw = build_get_name_list_response(1, &names, true);
        let env = Envelope::decode(&raw).unwrap();
        let (got, more) = parse_get_name_list_response(&env.service).unwrap();
        assert_eq!(got.len(), 200);
        assert!(more);
        assert_eq!(got[199], "ITEM199$ST$x");
    }
}
