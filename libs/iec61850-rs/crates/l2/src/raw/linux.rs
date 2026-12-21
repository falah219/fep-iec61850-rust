//! Linux `AF_PACKET` raw layer-2 transport.
//!
//! Ported from `pkg/l2/raw_linux.go`.

use std::ffi::CString;
use std::io;
use std::mem;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;
use tokio::sync::Notify;

use super::Filter;
use crate::{L2Error, Result, Transport, ETH_HEADER_LEN};

/// `ETH_P_ALL`: deliver every protocol.
const ETH_P_ALL: u16 = 0x0003;
/// Largest frame read, matching the Go 1522-byte buffer (Ethernet + VLAN + CRC).
const MAX_FRAME: usize = 1522;

/// A real layer-2 transport over an `AF_PACKET` raw socket.
///
/// Requires `CAP_NET_RAW` (typically root). The Ethertype filter is optional
/// (e.g. `0x88B8` for GOOSE, `0x88BA` for Sampled Values); frames of other
/// Ethertypes are skipped, and VLAN-tagged frames are matched on their inner
/// Ethertype.
pub struct RawTransport {
    fd: AsyncFd<OwnedFd>,
    ifindex: u32,
    mac: Option<[u8; 6]>,
    filter: Filter,
    closed: AtomicBool,
    close_notify: Notify,
}

impl std::fmt::Debug for RawTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawTransport")
            .field("ifindex", &self.ifindex)
            .field("mac", &self.mac)
            .field("filter", &self.filter)
            .finish()
    }
}

impl RawTransport {
    /// Opens a raw socket bound to the named interface (Go `NewRawTransport`).
    ///
    /// `accept_types` lists the Ethertypes to deliver; an empty list delivers
    /// every frame.
    pub fn open(if_name: &str, accept_types: &[u16]) -> Result<Self> {
        let ifindex = if_index(if_name)?;
        // SAFETY: a plain socket(2) call with constant arguments; the returned
        // descriptor is immediately wrapped in OwnedFd, which closes it.
        let raw = unsafe {
            libc::socket(
                libc::AF_PACKET,
                libc::SOCK_RAW | libc::SOCK_NONBLOCK,
                i32::from(ETH_P_ALL.to_be()),
            )
        };
        if raw < 0 {
            return Err(L2Error::io("socket(AF_PACKET)", io::Error::last_os_error()));
        }
        // SAFETY: `raw` is a fresh descriptor this call owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };

        let mut ll: libc::sockaddr_ll = unsafe { mem::zeroed() };
        ll.sll_family = libc::AF_PACKET as u16;
        ll.sll_protocol = ETH_P_ALL.to_be();
        ll.sll_ifindex = ifindex as i32;
        // SAFETY: `fd` is valid and `ll` is a correctly initialised
        // sockaddr_ll of the length passed.
        let rc = unsafe {
            libc::bind(
                as_raw(&fd),
                &ll as *const libc::sockaddr_ll as *const libc::sockaddr,
                mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(L2Error::Interface {
                name: if_name.to_string(),
                source: io::Error::last_os_error(),
            });
        }

        let mac = hardware_address(as_raw(&fd), if_name);
        // SAFETY: `fd` is an OwnedFd this function owns, so the reactor has
        // exclusive use of it for the lifetime of the AsyncFd, and it stays
        // open until the AsyncFd is dropped.
        let fd =
            unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE | Interest::WRITABLE) }
                .map_err(|e| L2Error::io("register with the reactor", e.into()))?;

        Ok(Self {
            fd,
            ifindex,
            mac,
            filter: Filter::new(accept_types),
            closed: AtomicBool::new(false),
            close_notify: Notify::new(),
        })
    }

    /// The interface index this transport is bound to.
    pub fn if_index(&self) -> u32 {
        self.ifindex
    }

    /// The interface's hardware address, when it could be read.
    pub fn hardware_address(&self) -> Option<[u8; 6]> {
        self.mac
    }

    fn send_once(&self, frame: &[u8]) -> io::Result<usize> {
        let mut ll: libc::sockaddr_ll = unsafe { mem::zeroed() };
        ll.sll_family = libc::AF_PACKET as u16;
        ll.sll_ifindex = self.ifindex as i32;
        ll.sll_halen = 6;
        ll.sll_addr[..6].copy_from_slice(&frame[0..6]);
        let et = u16::from_be_bytes([frame[12], frame[13]]);
        ll.sll_protocol = et.to_be();
        // SAFETY: the socket is open, `frame` is a valid slice of the given
        // length, and `ll` is an initialised sockaddr_ll of the length passed.
        let n = unsafe {
            libc::sendto(
                self.fd.as_raw_fd_ref(),
                frame.as_ptr() as *const libc::c_void,
                frame.len(),
                0,
                &ll as *const libc::sockaddr_ll as *const libc::sockaddr,
                mem::size_of::<libc::sockaddr_ll>() as libc::socklen_t,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }

    fn recv_once(&self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: the socket is open and `buf` is a valid writable slice of the
        // length passed.
        let n = unsafe {
            libc::recv(
                self.fd.as_raw_fd_ref(),
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                0,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(n as usize)
    }
}

/// Helper so the `unsafe` blocks above read clearly.
trait RawFdRef {
    fn as_raw_fd_ref(&self) -> libc::c_int;
}
impl RawFdRef for AsyncFd<OwnedFd> {
    fn as_raw_fd_ref(&self) -> libc::c_int {
        use std::os::fd::AsRawFd;
        self.get_ref().as_raw_fd()
    }
}

fn as_raw(fd: &OwnedFd) -> libc::c_int {
    use std::os::fd::AsRawFd;
    fd.as_raw_fd()
}

fn if_index(if_name: &str) -> Result<u32> {
    let c = CString::new(if_name).map_err(|_| {
        L2Error::Unsupported(format!("interface name {if_name:?} contains a NUL byte"))
    })?;
    // SAFETY: `c` is a valid NUL-terminated C string that outlives the call.
    let idx = unsafe { libc::if_nametoindex(c.as_ptr()) };
    if idx == 0 {
        return Err(L2Error::Interface {
            name: if_name.to_string(),
            source: io::Error::last_os_error(),
        });
    }
    Ok(idx)
}

/// Reads the interface's MAC address with `SIOCGIFHWADDR`; best effort.
fn hardware_address(fd: libc::c_int, if_name: &str) -> Option<[u8; 6]> {
    let mut ifr: libc::ifreq = unsafe { mem::zeroed() };
    let bytes = if_name.as_bytes();
    if bytes.len() >= libc::IFNAMSIZ {
        return None;
    }
    for (i, b) in bytes.iter().enumerate() {
        ifr.ifr_name[i] = *b as libc::c_char;
    }
    // SAFETY: `fd` is a valid socket and `ifr` is an initialised ifreq.
    let rc = unsafe { libc::ioctl(fd, libc::SIOCGIFHWADDR, &mut ifr) };
    if rc < 0 {
        return None;
    }
    // SAFETY: on success the kernel filled ifr_hwaddr, whose sa_data holds the
    // 6-octet hardware address.
    let sa = unsafe { ifr.ifr_ifru.ifru_hwaddr };
    let mut mac = [0u8; 6];
    for (dst, src) in mac.iter_mut().zip(sa.sa_data.iter()) {
        *dst = *src as u8;
    }
    if mac == [0u8; 6] {
        None
    } else {
        Some(mac)
    }
}

#[async_trait]
impl Transport for RawTransport {
    async fn send(&self, frame: &[u8]) -> Result<()> {
        if frame.len() < ETH_HEADER_LEN {
            return Err(L2Error::FrameTooShort(frame.len()));
        }
        if self.closed.load(Ordering::Acquire) {
            return Err(L2Error::Closed);
        }
        // A zero source MAC is filled in with the interface's address, as the
        // macOS implementation did; the kernel would otherwise send zeroes.
        let owned;
        let frame = match self.mac {
            Some(mac) if frame[6..12] == [0u8; 6] => {
                let mut f = frame.to_vec();
                f[6..12].copy_from_slice(&mac);
                owned = f;
                owned.as_slice()
            }
            _ => frame,
        };
        loop {
            let mut guard = self
                .fd
                .writable()
                .await
                .map_err(|e| L2Error::io("wait for writability", e))?;
            match guard.try_io(|_| self.send_once(frame)) {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(e)) => return Err(L2Error::io("sendto", e)),
                Err(_would_block) => continue,
            }
        }
    }

    async fn receive(&self) -> Result<Vec<u8>> {
        let mut buf = vec![0u8; MAX_FRAME];
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Err(L2Error::Closed);
            }
            let readable = tokio::select! {
                r = self.fd.readable() => r,
                _ = self.close_notify.notified() => return Err(L2Error::Closed),
            };
            let mut guard = readable.map_err(|e| L2Error::io("wait for readability", e))?;
            match guard.try_io(|_| self.recv_once(&mut buf)) {
                Ok(Ok(n)) => {
                    if self.filter.wanted(&buf[..n]) {
                        return Ok(buf[..n].to_vec());
                    }
                    // Not a frame we want: keep waiting, as the Go loop did.
                }
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(Err(e)) => return Err(L2Error::io("recv", e)),
                Err(_would_block) => continue,
            }
        }
    }

    async fn close(&self) -> Result<()> {
        if self.closed.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        self.close_notify.notify_waiters();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_interface_is_reported() {
        let err = RawTransport::open("definitely-not-an-interface", &[0x88B8]).unwrap_err();
        assert!(
            matches!(err, L2Error::Interface { .. }),
            "expected an interface error, got {err}"
        );
    }

    #[tokio::test]
    async fn open_requires_privileges_or_succeeds() {
        // Binding AF_PACKET needs CAP_NET_RAW; in an unprivileged container the
        // socket call fails, which is the documented fallback path.
        match RawTransport::open("lo", &[]) {
            Ok(t) => {
                assert!(t.if_index() > 0);
                t.close().await.unwrap();
            }
            Err(L2Error::Io { op, .. }) => {
                assert_eq!(op, "socket(AF_PACKET)");
            }
            Err(e) => panic!("unexpected error: {e}"),
        }
    }
}
