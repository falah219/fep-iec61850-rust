//! In-process broadcast medium emulating an Ethernet broadcast domain without
//! OS raw-socket privileges.
//!
//! Ported from `LoopbackBus` in `pkg/l2/l2.go`.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use tokio::sync::{mpsc, Notify};

use crate::{L2Error, Result, Transport};

/// Depth of each port's receive queue, matching the Go channel capacity.
const PORT_QUEUE: usize = 512;

struct Port {
    id: usize,
    tx: mpsc::Sender<Vec<u8>>,
}

/// An in-process multi-subscriber broadcast medium.
///
/// Every port receives every other port's frames; a port never receives its
/// own, matching Ethernet multicast semantics. A frame is dropped when a
/// subscriber is not keeping up, as a real NIC ring would.
#[derive(Default)]
pub struct LoopbackBus {
    ports: Mutex<Vec<Port>>,
    next_id: AtomicUsize,
}

impl std::fmt::Debug for LoopbackBus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopbackBus")
            .field("ports", &self.port_count())
            .finish()
    }
}

impl LoopbackBus {
    /// Creates an empty bus (Go `NewLoopbackBus`).
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Returns a new transport attached to the bus (Go `Port`).
    pub fn port(self: &Arc<Self>) -> Arc<LoopbackPort> {
        let (tx, rx) = mpsc::channel(PORT_QUEUE);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.ports
            .lock()
            .expect("bus lock poisoned")
            .push(Port { id, tx });
        Arc::new(LoopbackPort {
            bus: Arc::clone(self),
            id,
            rx: tokio::sync::Mutex::new(rx),
            closed: AtomicBool::new(false),
            close_notify: Notify::new(),
        })
    }

    /// Number of ports currently attached.
    pub fn port_count(&self) -> usize {
        self.ports.lock().expect("bus lock poisoned").len()
    }

    fn broadcast(&self, sender: usize, frame: &[u8]) {
        let ports = self.ports.lock().expect("bus lock poisoned");
        for p in ports.iter() {
            if p.id == sender {
                continue; // a station does not receive its own multicast
            }
            // Drop if the subscriber is not keeping up, like a real NIC ring.
            let _ = p.tx.try_send(frame.to_vec());
        }
    }

    fn detach(&self, id: usize) {
        self.ports
            .lock()
            .expect("bus lock poisoned")
            .retain(|p| p.id != id);
    }
}

/// A transport attached to a [`LoopbackBus`].
pub struct LoopbackPort {
    bus: Arc<LoopbackBus>,
    id: usize,
    rx: tokio::sync::Mutex<mpsc::Receiver<Vec<u8>>>,
    closed: AtomicBool,
    close_notify: Notify,
}

impl std::fmt::Debug for LoopbackPort {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoopbackPort")
            .field("id", &self.id)
            .field("closed", &self.closed.load(Ordering::Acquire))
            .finish()
    }
}

#[async_trait]
impl Transport for LoopbackPort {
    async fn send(&self, frame: &[u8]) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            return Err(L2Error::Closed);
        }
        self.bus.broadcast(self.id, frame);
        Ok(())
    }

    async fn receive(&self) -> Result<Vec<u8>> {
        if self.closed.load(Ordering::Acquire) {
            return Err(L2Error::Closed);
        }
        let mut rx = self.rx.lock().await;
        tokio::select! {
            frame = rx.recv() => frame.ok_or(L2Error::Closed),
            _ = self.close_notify.notified() => Err(L2Error::Closed),
        }
    }

    async fn close(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(()); // closing twice is a no-op, as in Go's sync.Once
        }
        self.bus.detach(self.id);
        self.close_notify.notify_waiters();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[tokio::test]
    async fn broadcast_reaches_other_ports_only() {
        let bus = LoopbackBus::new();
        let a = bus.port();
        let b = bus.port();
        let c = bus.port();

        a.send(b"goose-frame").await.unwrap();
        assert_eq!(b.receive().await.unwrap(), b"goose-frame");
        assert_eq!(c.receive().await.unwrap(), b"goose-frame");

        // The sender does not receive its own frame.
        let own = tokio::time::timeout(Duration::from_millis(50), a.receive()).await;
        assert!(own.is_err(), "sender must not receive its own multicast");
    }

    #[tokio::test]
    async fn close_unblocks_receive() {
        let bus = LoopbackBus::new();
        let a = bus.port();
        let waiter = {
            let a = Arc::clone(&a);
            tokio::spawn(async move { a.receive().await })
        };
        tokio::time::sleep(Duration::from_millis(20)).await;
        a.close().await.unwrap();
        let res = waiter.await.unwrap();
        assert!(matches!(res, Err(L2Error::Closed)));

        // Closing twice is fine; sending afterwards reports closed.
        a.close().await.unwrap();
        assert!(matches!(a.send(b"x").await, Err(L2Error::Closed)));
    }

    #[tokio::test]
    async fn closed_port_detaches_from_bus() {
        let bus = LoopbackBus::new();
        let a = bus.port();
        let b = bus.port();
        assert_eq!(bus.port_count(), 2);
        b.close().await.unwrap();
        assert_eq!(bus.port_count(), 1);
        // Sending to a bus with no other listeners is still fine.
        a.send(b"x").await.unwrap();
    }

    #[tokio::test]
    async fn slow_subscriber_drops_frames_instead_of_blocking() {
        let bus = LoopbackBus::new();
        let a = bus.port();
        let _b = bus.port();
        // Overfill the queue; sends must not block or error.
        for _ in 0..(PORT_QUEUE + 50) {
            a.send(b"frame").await.unwrap();
        }
    }
}
