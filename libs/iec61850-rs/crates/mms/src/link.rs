//! The message transport the client and server use to move MMS PDUs, and the
//! full-stack association handshakes.
//!
//! Ported from `pkg/mms/osiconn.go`. Go used an `mmsLink` interface satisfied
//! by both the compact `isoConn` and the full-stack `fullConn`; here it is an
//! enum, which avoids a trait object and keeps the two cases visible.

use std::sync::Arc;

use crate::initiate::{
    build_initiate_request, build_initiate_response, parse_initiate, InitiateParams,
};
use crate::isotp::IsoConn;
use crate::osi;
use crate::pdu::{tag, Envelope};
use crate::{MmsError, Result};

/// Carries MMS PDUs either directly over COTP or over the full OSI upper
/// stack.
#[derive(Debug)]
pub enum MmsLink {
    /// The compact association: an MMS PDU per COTP TSDU.
    Compact(Arc<IsoConn>),
    /// The full stack: each PDU wrapped in a Presentation fully-encoded-data
    /// for the MMS context and a Session DATA-TRANSFER.
    Full(Arc<IsoConn>),
}

impl MmsLink {
    /// The underlying ISO connection.
    pub fn iso(&self) -> &Arc<IsoConn> {
        match self {
            MmsLink::Compact(ic) | MmsLink::Full(ic) => ic,
        }
    }

    /// Reports whether this link uses the full OSI upper stack.
    pub fn is_full_stack(&self) -> bool {
        matches!(self, MmsLink::Full(_))
    }

    /// Sends one MMS PDU.
    pub async fn send(&self, pdu: &[u8]) -> Result<()> {
        match self {
            MmsLink::Compact(ic) => ic.send(pdu).await,
            MmsLink::Full(ic) => {
                let pres = osi::build_fully_encoded_data(osi::PCTX_MMS, pdu);
                ic.send(&osi::wrap_session_data(&pres)).await
            }
        }
    }

    /// Receives one MMS PDU.
    pub async fn recv(&self) -> Result<Vec<u8>> {
        match self {
            MmsLink::Compact(ic) => ic.recv().await,
            MmsLink::Full(ic) => {
                let raw = ic.recv().await?;
                let pres = osi::strip_session_data(&raw)?;
                osi::parse_fully_encoded_data(pres)
            }
        }
    }

    /// Closes the association.
    pub async fn close(&self) -> Result<()> {
        self.iso().close().await
    }
}

/// Performs the Session/Presentation/ACSE association as the initiator,
/// carrying the MMS Initiate request and expecting the Initiate-Response
/// inside the AARE (Go `clientFullStackHandshake`).
pub async fn client_full_stack_handshake(
    ic: Arc<IsoConn>,
    params: &InitiateParams,
    addrs: Option<&osi::OsiAddresses>,
) -> Result<(MmsLink, InitiateParams)> {
    let initiate = build_initiate_request(params);
    let default = osi::OsiAddresses::default();
    let addrs = addrs.unwrap_or(&default);
    let cn = osi::build_session_connect_with(
        addrs,
        &osi::build_cp_with(addrs, &osi::build_aarq_with(addrs, &initiate)),
    );
    ic.send(&cn).await?;
    let raw = ic.recv().await?;
    let pres = osi::parse_session_connect(&raw)?;
    let acse = osi::parse_presentation_connect(&pres)?;
    let mms = osi::parse_acse(&acse)?;
    let env = Envelope::decode(&mms)?;
    if env.tag != tag::INITIATE_RESP {
        return Err(MmsError::Protocol("full-stack initiate rejected".into()));
    }
    let agreed = parse_initiate(&env.raw);
    Ok((MmsLink::Full(ic), agreed))
}

/// Completes the association as the responder, given the already-received
/// Session CONNECT SPDU, replying with ACCEPT/CPA/AARE plus the MMS
/// Initiate-Response (Go `serverFullStackHandshake`).
pub async fn server_full_stack_handshake(ic: Arc<IsoConn>, connect_spdu: &[u8]) -> Result<MmsLink> {
    let pres = osi::parse_session_connect(connect_spdu)?;
    let acse = osi::parse_presentation_connect(&pres)?;
    let mms = osi::parse_acse(&acse)?;
    let env = Envelope::decode(&mms)?;
    if env.tag != tag::INITIATE_REQ {
        return Err(MmsError::Protocol(
            "full-stack CONNECT without MMS initiate".into(),
        ));
    }
    let resp = build_initiate_response(&parse_initiate(&env.raw));
    let ac = osi::build_session_accept(&osi::build_cpa(&osi::build_aare(&resp)));
    ic.send(&ac).await?;
    Ok(MmsLink::Full(ic))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn full_stack_handshake_between_both_ends() {
        let (client_side, server_side) = tokio::io::duplex(64 * 1024);
        let server_ic = tokio::spawn(async move { IsoConn::accept(Box::new(server_side)).await });
        let client_ic = Arc::new(IsoConn::dial(Box::new(client_side)).await.expect("dial"));
        let server_ic = Arc::new(server_ic.await.unwrap().expect("accept"));

        // The server waits for the CONNECT SPDU, then completes the handshake.
        let server_task = {
            let ic = Arc::clone(&server_ic);
            tokio::spawn(async move {
                let connect = ic.recv().await.expect("recv CONNECT");
                server_full_stack_handshake(ic, &connect).await
            })
        };

        let (client_link, agreed) =
            client_full_stack_handshake(Arc::clone(&client_ic), &InitiateParams::default(), None)
                .await
                .expect("client handshake");
        let server_link = server_task.await.unwrap().expect("server handshake");

        assert!(client_link.is_full_stack());
        assert!(server_link.is_full_stack());
        assert_eq!(agreed, InitiateParams::default());

        // PDUs now flow wrapped in session and presentation layers.
        let pdu = crate::pdu::build_read_request(1, &[crate::ObjectName::new("D", "I")]);
        client_link.send(&pdu).await.unwrap();
        assert_eq!(server_link.recv().await.unwrap(), pdu);
        server_link.send(&pdu).await.unwrap();
        assert_eq!(client_link.recv().await.unwrap(), pdu);
    }

    /// A device configured with its own AP titles and selectors is addressed
    /// by setting them on the client; the association still completes.
    #[tokio::test]
    async fn full_stack_handshake_carries_configured_osi_addresses() {
        let (client_side, server_side) = tokio::io::duplex(64 * 1024);
        let server_ic = tokio::spawn(async move { IsoConn::accept(Box::new(server_side)).await });
        let client_ic = Arc::new(IsoConn::dial(Box::new(client_side)).await.expect("dial"));
        let server_ic = Arc::new(server_ic.await.unwrap().expect("accept"));

        let captured = Arc::new(std::sync::Mutex::new(Vec::new()));
        let server_task = {
            let ic = Arc::clone(&server_ic);
            let captured = Arc::clone(&captured);
            tokio::spawn(async move {
                let connect = ic.recv().await.expect("recv CONNECT");
                *captured.lock().unwrap() = connect.clone();
                server_full_stack_handshake(ic, &connect).await
            })
        };

        let mut addrs = osi::OsiAddresses::default();
        addrs
            .local
            .set_ap_title("1.3.9999.13")
            .expect("local AP title");
        addrs
            .remote
            .set_ap_title("1.1.1.998.2")
            .expect("remote AP title");
        addrs.local.ae_qualifier = 23;
        addrs.remote.ae_qualifier = 7;
        addrs.local.s_selector = vec![0x00, 0x05];
        addrs.remote.s_selector = vec![0x00, 0x06];
        addrs.local.p_selector = vec![0x00, 0x00, 0x00, 0x02];

        let (client_link, _) = client_full_stack_handshake(
            Arc::clone(&client_ic),
            &InitiateParams::default(),
            Some(&addrs),
        )
        .await
        .expect("client handshake");
        let server_link = server_task.await.unwrap().expect("server handshake");
        assert!(client_link.is_full_stack());

        // The CONNECT really carried what was configured, not the defaults.
        let connect = captured.lock().unwrap().clone();
        let expected = osi::build_session_connect_with(
            &addrs,
            &osi::build_cp_with(
                &addrs,
                &osi::build_aarq_with(&addrs, &build_initiate_request(&InitiateParams::default())),
            ),
        );
        assert_eq!(connect, expected);
        assert!(
            connect.windows(2).any(|w| w == [0x00, 0x05]),
            "the calling session selector should be on the wire"
        );

        let pdu = crate::pdu::build_read_request(1, &[crate::ObjectName::new("D", "I")]);
        client_link.send(&pdu).await.unwrap();
        assert_eq!(server_link.recv().await.unwrap(), pdu);
    }

    #[tokio::test]
    async fn compact_link_passes_pdus_through_unwrapped() {
        let (a, b) = tokio::io::duplex(8192);
        let left = MmsLink::Compact(Arc::new(IsoConn::from_stream(Box::new(a), 1024)));
        let right = MmsLink::Compact(Arc::new(IsoConn::from_stream(Box::new(b), 1024)));
        assert!(!left.is_full_stack());
        left.send(b"raw-mms-pdu").await.unwrap();
        assert_eq!(right.recv().await.unwrap(), b"raw-mms-pdu");
    }

    #[tokio::test]
    async fn server_rejects_a_connect_without_an_initiate() {
        let (a, b) = tokio::io::duplex(8192);
        let ic = Arc::new(IsoConn::from_stream(Box::new(a), 1024));
        let _peer = IsoConn::from_stream(Box::new(b), 1024);
        // A CONNECT whose ACSE user-information is a conclude request.
        let wrong = crate::initiate::build_conclude_request();
        let cn = osi::build_session_connect(&osi::build_cp(&osi::build_aarq(&wrong)));
        let err = server_full_stack_handshake(ic, &cn).await.unwrap_err();
        assert!(
            err.to_string().contains("without MMS initiate"),
            "got {err}"
        );
    }
}
