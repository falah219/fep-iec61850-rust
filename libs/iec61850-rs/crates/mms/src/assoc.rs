//! The server's view of a client association.
//!
//! Ported from the `Association` type in `pkg/mms/server.go`. The
//! authorization-facing fields live in
//! [`iec61850_security::Association`]; what the server adds is the channel
//! used to push unsolicited PDUs such as reports.
//!
//! Go stored that as a `sendFn func([]byte) error` that wrote straight to the
//! socket, so the report manager blocked on the network while holding its
//! state. Here it is an unbounded channel drained by the connection's own
//! writer task, so a slow client cannot stall the scan loop.

use std::sync::Arc;

use iec61850_security::Association;
use tokio::sync::mpsc;

/// A connected client, for authorization, auditing and unsolicited pushes.
#[derive(Debug)]
pub struct ServerAssociation {
    inner: Arc<Association>,
    push: Option<mpsc::UnboundedSender<Vec<u8>>>,
}

impl ServerAssociation {
    /// Builds an association with no push channel, for request/response only.
    pub fn new(inner: Arc<Association>) -> Self {
        Self { inner, push: None }
    }

    /// Builds an association that can receive unsolicited PDUs.
    pub fn with_push(inner: Arc<Association>, push: mpsc::UnboundedSender<Vec<u8>>) -> Self {
        Self {
            inner,
            push: Some(push),
        }
    }

    /// The authorization-facing association record.
    pub fn inner(&self) -> &Arc<Association> {
        &self.inner
    }

    /// The peer address.
    pub fn remote_addr(&self) -> &str {
        &self.inner.remote_addr
    }

    /// The authenticated peer identity, empty when unauthenticated.
    pub fn peer_identity(&self) -> &str {
        &self.inner.peer_identity
    }

    /// Whether the transport is TLS protected.
    pub fn secure(&self) -> bool {
        self.inner.secure
    }

    /// A stable identifier used to key SBO selections and report
    /// subscriptions: the authenticated peer identity, or the remote address
    /// when unauthenticated (Go `identity`).
    pub fn identity(&self) -> String {
        if self.inner.peer_identity.is_empty() {
            self.inner.remote_addr.clone()
        } else {
            self.inner.peer_identity.clone()
        }
    }

    /// Queues an unsolicited PDU for this association.
    ///
    /// Silently drops the PDU when the association has no push channel or the
    /// connection has gone, as the Go code ignored `sendFn`'s error.
    pub fn push(&self, pdu: Vec<u8>) {
        if let Some(tx) = &self.push {
            let _ = tx.send(pdu);
        }
    }

    /// Reports whether unsolicited PDUs can be delivered.
    pub fn can_push(&self) -> bool {
        self.push.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_prefers_the_authenticated_name() {
        let authed = ServerAssociation::new(Arc::new(Association::new(
            "10.0.0.1:5000",
            "engineer@ops",
            true,
        )));
        assert_eq!(authed.identity(), "engineer@ops");
        assert!(authed.secure());

        let anon = ServerAssociation::new(Arc::new(Association::new("10.0.0.2:5000", "", false)));
        assert_eq!(anon.identity(), "10.0.0.2:5000");
        assert!(!anon.secure());
        assert_eq!(anon.peer_identity(), "");
        assert_eq!(anon.remote_addr(), "10.0.0.2:5000");
    }

    #[test]
    fn push_is_dropped_without_a_channel() {
        let a = ServerAssociation::new(Arc::new(Association::new("x", "", false)));
        assert!(!a.can_push());
        a.push(vec![1, 2, 3]); // must not panic
    }

    #[test]
    fn push_queues_to_the_channel() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let a = ServerAssociation::with_push(Arc::new(Association::new("x", "", false)), tx);
        assert!(a.can_push());
        a.push(vec![1, 2, 3]);
        assert_eq!(rx.try_recv().unwrap(), vec![1, 2, 3]);
    }

    #[test]
    fn push_after_the_receiver_is_gone_is_silent() {
        let (tx, rx) = mpsc::unbounded_channel();
        let a = ServerAssociation::with_push(Arc::new(Association::new("x", "", false)), tx);
        drop(rx);
        a.push(vec![1]); // must not panic
    }
}
