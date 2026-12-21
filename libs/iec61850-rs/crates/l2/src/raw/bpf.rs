//! macOS Berkeley Packet Filter (`/dev/bpf*`) raw layer-2 transport.
//!
//! Ported from `pkg/l2/raw_darwin.go`.
//!
//! The ioctl request numbers are computed here with the BSD `_IOC` encoding
//! rather than taken from `libc`, so the crate does not depend on which BPF
//! constants a given `libc` release happens to re-export.

use std::ffi::CString;
use std::io;
use std::mem;
use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use async_trait::async_trait;
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;
use tokio::sync::Notify;

use super::Filter;
use crate::{L2Error, Result, Transport, ETH_HEADER_LEN};

// --- BSD ioctl request encoding -------------------------------------------

const IOC_VOID: libc::c_ulong = 0x2000_0000;
const IOC_OUT: libc::c_ulong = 0x4000_0000;
const IOC_IN: libc::c_ulong = 0x8000_0000;
const IOC_INOUT: libc::c_ulong = IOC_IN | IOC_OUT;
const BPF_GROUP: libc::c_ulong = b'B' as libc::c_ulong;

const fn ioc(
    inout: libc::c_ulong,
    group: libc::c_ulong,
    num: libc::c_ulong,
    len: usize,
) -> libc::c_ulong {
    inout | (((len as libc::c_ulong) & 0x1fff) << 16) | (group << 8) | num
}
const fn io_(num: libc::c_ulong) -> libc::c_ulong {
    ioc(IOC_VOID, BPF_GROUP, num, 0)
}
const fn ior(num: libc::c_ulong, len: usize) -> libc::c_ulong {
    ioc(IOC_OUT, BPF_GROUP, num, len)
}
const fn iow(num: libc::c_ulong, len: usize) -> libc::c_ulong {
    ioc(IOC_IN, BPF_GROUP, num, len)
}
const fn iowr(num: libc::c_ulong, len: usize) -> libc::c_ulong {
    ioc(IOC_INOUT, BPF_GROUP, num, len)
}

/// `BIOCGBLEN` — read the kernel buffer length.
const BIOCGBLEN: libc::c_ulong = ior(102, mem::size_of::<libc::c_uint>());
/// `BIOCSBLEN` — set the kernel buffer length.
const BIOCSBLEN: libc::c_ulong = iowr(102, mem::size_of::<libc::c_uint>());
/// `BIOCPROMISC` — put the interface in promiscuous mode.
const BIOCPROMISC: libc::c_ulong = io_(105);
/// `BIOCSETIF` — bind the device to an interface.
const BIOCSETIF: libc::c_ulong = iow(108, IFREQ_LEN);
/// `BIOCSRTIMEOUT` — set the read timeout.
const BIOCSRTIMEOUT: libc::c_ulong = iow(109, mem::size_of::<libc::timeval>());
/// `BIOCIMMEDIATE` — return reads as soon as a packet arrives.
const BIOCIMMEDIATE: libc::c_ulong = iow(112, mem::size_of::<libc::c_uint>());
/// `BIOCSHDRCMPLT` — the caller supplies a complete link-layer header.
const BIOCSHDRCMPLT: libc::c_ulong = iow(117, mem::size_of::<libc::c_uint>());
/// `BIOCSSEESENT` — whether locally sent packets are also received.
const BIOCSSEESENT: libc::c_ulong = iow(119, mem::size_of::<libc::c_uint>());

/// Size of `struct ifreq`, as the Go code's `[32]byte` scratch buffer assumed.
const IFREQ_LEN: usize = 32;
/// Interface name field length inside `struct ifreq`.
const IFNAMSIZ: usize = 16;

// --- struct bpf_hdr field offsets (macOS, 64-bit) -------------------------
//
//   struct BPF_TIMEVAL bh_tstamp;  // 2 x int32 = 8 bytes
//   bpf_u_int32        bh_caplen;  // offset 8
//   bpf_u_int32        bh_datalen; // offset 12
//   u_short            bh_hdrlen;  // offset 16
const BH_CAPLEN: usize = 8;
const BH_HDRLEN: usize = 16;
/// Smallest header that can be parsed.
const BPF_HDR_MIN: usize = 18;

/// `BPF_WORDALIGN` on Darwin (4-byte alignment).
const fn bpf_word_align(x: usize) -> usize {
    (x + 3) & !3
}

/// A real layer-2 transport on macOS built on the Berkeley Packet Filter.
///
/// It needs read/write access to the BPF devices (root, or the `access_bpf`
/// group that Wireshark's ChmodBPF installs). The interface is put in
/// promiscuous mode so multicast GOOSE / SV frames are delivered.
/// `accept_types` filters by Ethertype; VLAN-tagged frames are matched on their
/// inner Ethertype.
pub struct RawTransport {
    fd: AsyncFd<OwnedFd>,
    if_name: String,
    mac: Option<[u8; 6]>,
    filter: Filter,
    /// Kernel buffer, sized by `BIOCGBLEN`, plus frames already parsed out of
    /// a read that returned several records.
    state: Mutex<ReadState>,
    closed: AtomicBool,
    close_notify: Notify,
}

#[derive(Debug)]
struct ReadState {
    buf: Vec<u8>,
    pending: std::collections::VecDeque<Vec<u8>>,
}

impl std::fmt::Debug for RawTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawTransport")
            .field("if_name", &self.if_name)
            .field("mac", &self.mac)
            .field("filter", &self.filter)
            .finish()
    }
}

impl RawTransport {
    /// Opens a BPF device bound to the named interface
    /// (Go `NewRawTransport`).
    pub fn open(if_name: &str, accept_types: &[u16]) -> Result<Self> {
        if if_name.len() >= IFNAMSIZ {
            return Err(L2Error::Unsupported(format!(
                "interface name {if_name:?} is too long"
            )));
        }
        let fd = open_bpf_device()?;
        let raw = as_raw(&fd);

        // Enlarge the kernel buffer; best effort, as in Go.
        let mut blen: libc::c_uint = 1 << 16;
        let _ = ioctl_ptr(raw, BIOCSBLEN, &mut blen as *mut _ as *mut libc::c_void);

        let mut ifr = [0u8; IFREQ_LEN];
        ifr[..if_name.len()].copy_from_slice(if_name.as_bytes());
        ioctl_ptr(raw, BIOCSETIF, ifr.as_mut_ptr() as *mut libc::c_void).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                L2Error::Interface {
                    name: if_name.to_string(),
                    source: e,
                }
            } else {
                L2Error::io("bpf BIOCSETIF", e)
            }
        })?;

        let mut one: libc::c_uint = 1;
        ioctl_ptr(raw, BIOCIMMEDIATE, &mut one as *mut _ as *mut libc::c_void)
            .map_err(|e| L2Error::io("bpf BIOCIMMEDIATE", e))?;
        ioctl_ptr(raw, BIOCSHDRCMPLT, &mut one as *mut _ as *mut libc::c_void)
            .map_err(|e| L2Error::io("bpf BIOCSHDRCMPLT", e))?;

        // Best effort, exactly as the Go code discarded these results.
        let mut zero: libc::c_uint = 0;
        let _ = ioctl_ptr(raw, BIOCSSEESENT, &mut zero as *mut _ as *mut libc::c_void);
        let _ = ioctl_ptr(raw, BIOCPROMISC, std::ptr::null_mut());
        let mut tv = libc::timeval {
            tv_sec: 0,
            tv_usec: 300_000,
        };
        let _ = ioctl_ptr(raw, BIOCSRTIMEOUT, &mut tv as *mut _ as *mut libc::c_void);

        ioctl_ptr(raw, BIOCGBLEN, &mut blen as *mut _ as *mut libc::c_void)
            .map_err(|e| L2Error::io("bpf BIOCGBLEN", e))?;

        set_nonblocking(raw).map_err(|e| L2Error::io("set O_NONBLOCK", e))?;
        let mac = hardware_address(if_name);
        // SAFETY: `fd` is an OwnedFd this function owns, so the reactor has
        // exclusive use of it for the lifetime of the AsyncFd, and it stays
        // open until the AsyncFd is dropped.
        let fd =
            unsafe { AsyncFd::register_with_interest(fd, Interest::READABLE | Interest::WRITABLE) }
                .map_err(|e| L2Error::io("register with the reactor", e.into()))?;

        Ok(Self {
            fd,
            if_name: if_name.to_string(),
            mac,
            filter: Filter::new(accept_types),
            state: Mutex::new(ReadState {
                buf: vec![0u8; blen as usize],
                pending: std::collections::VecDeque::new(),
            }),
            closed: AtomicBool::new(false),
            close_notify: Notify::new(),
        })
    }

    /// The interface's hardware address, when it could be read.
    pub fn hardware_address(&self) -> Option<[u8; 6]> {
        self.mac
    }

    /// Splits one BPF read into frames, keeping those the filter wants.
    fn split_records(&self, buf: &[u8], n: usize, out: &mut std::collections::VecDeque<Vec<u8>>) {
        let mut off = 0usize;
        while off + BPF_HDR_MIN <= n {
            let caplen = u32::from_ne_bytes([
                buf[off + BH_CAPLEN],
                buf[off + BH_CAPLEN + 1],
                buf[off + BH_CAPLEN + 2],
                buf[off + BH_CAPLEN + 3],
            ]) as usize;
            let hdrlen =
                u16::from_ne_bytes([buf[off + BH_HDRLEN], buf[off + BH_HDRLEN + 1]]) as usize;
            let start = off + hdrlen;
            if caplen == 0 || start + caplen > n {
                break;
            }
            let pkt = &buf[start..start + caplen];
            if self.filter.wanted(pkt) {
                out.push_back(pkt.to_vec());
            }
            off = bpf_word_align(start + caplen);
        }
    }
}

fn as_raw(fd: &OwnedFd) -> libc::c_int {
    use std::os::fd::AsRawFd;
    fd.as_raw_fd()
}

fn ioctl_ptr(fd: libc::c_int, req: libc::c_ulong, arg: *mut libc::c_void) -> io::Result<()> {
    // SAFETY: `fd` is a valid descriptor and each caller passes a pointer to a
    // correctly sized, initialised value for the request being issued (or null
    // for the void request BIOCPROMISC).
    let rc = unsafe { libc::ioctl(fd, req, arg) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn set_nonblocking(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: plain fcntl calls on a valid descriptor.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    let rc = unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) };
    if rc < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Walks `/dev/bpf0..255` for a device this process may open, reporting the
/// permission problem clearly when every device is denied.
fn open_bpf_device() -> Result<OwnedFd> {
    let mut last: Option<io::Error> = None;
    for i in 0..256 {
        let path = CString::new(format!("/dev/bpf{i}")).expect("device path has no NUL");
        // SAFETY: `path` is a valid NUL-terminated C string that outlives the call.
        let raw = unsafe { libc::open(path.as_ptr(), libc::O_RDWR) };
        if raw >= 0 {
            // SAFETY: `raw` is a fresh descriptor this call owns.
            return Ok(unsafe { OwnedFd::from_raw_fd(raw) });
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EBUSY) => {
                last = Some(err);
                continue; // in use by another capture; try the next device
            }
            Some(libc::EACCES) | Some(libc::EPERM) => {
                return Err(L2Error::Unsupported(format!(
                    "no permission to open /dev/bpf* (run as root or install ChmodBPF): {err}"
                )));
            }
            Some(libc::ENOENT) => {
                last = Some(err);
                break;
            }
            _ => {
                last = Some(err);
                continue;
            }
        }
    }
    Err(L2Error::Unsupported(format!(
        "no free BPF device: {}",
        last.map(|e| e.to_string())
            .unwrap_or_else(|| "none found".into())
    )))
}

/// Reads an interface's MAC address from the routing table via `getifaddrs`.
fn hardware_address(if_name: &str) -> Option<[u8; 6]> {
    let mut head: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `head` is a valid out-pointer; on success the list is freed below.
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return None;
    }
    let mut found = None;
    let mut cur = head;
    while !cur.is_null() {
        // SAFETY: `cur` is a non-null node of the list getifaddrs built.
        let node = unsafe { &*cur };
        if !node.ifa_name.is_null() && !node.ifa_addr.is_null() {
            // SAFETY: ifa_name is a NUL-terminated C string owned by the list.
            let name = unsafe { std::ffi::CStr::from_ptr(node.ifa_name) };
            // SAFETY: ifa_addr points to a sockaddr whose family tells us how
            // to interpret it.
            let family = unsafe { (*node.ifa_addr).sa_family } as i32;
            if name.to_str() == Ok(if_name) && family == libc::AF_LINK {
                // SAFETY: AF_LINK means ifa_addr is a sockaddr_dl.
                let dl = unsafe { &*(node.ifa_addr as *const libc::sockaddr_dl) };
                let nlen = dl.sdl_nlen as usize;
                let alen = dl.sdl_alen as usize;
                if alen == 6 && nlen + alen <= dl.sdl_data.len() {
                    let mut mac = [0u8; 6];
                    for i in 0..6 {
                        mac[i] = dl.sdl_data[nlen + i] as u8;
                    }
                    if mac != [0u8; 6] {
                        found = Some(mac);
                    }
                }
                break;
            }
        }
        cur = node.ifa_next;
    }
    // SAFETY: `head` came from getifaddrs and is freed exactly once.
    unsafe { libc::freeifaddrs(head) };
    found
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
        // A zero source MAC is replaced with the interface's hardware address.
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
            let res = guard.try_io(|inner| {
                use std::os::fd::AsRawFd;
                // SAFETY: the descriptor is open and `frame` is a valid slice
                // of the length passed.
                let n = unsafe {
                    libc::write(
                        inner.get_ref().as_raw_fd(),
                        frame.as_ptr() as *const libc::c_void,
                        frame.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            });
            match res {
                Ok(Ok(_)) => return Ok(()),
                Ok(Err(e)) if e.kind() == io::ErrorKind::Interrupted => continue,
                Ok(Err(e)) => return Err(L2Error::io("write", e)),
                Err(_would_block) => continue,
            }
        }
    }

    async fn receive(&self) -> Result<Vec<u8>> {
        loop {
            if self.closed.load(Ordering::Acquire) {
                return Err(L2Error::Closed);
            }
            // Drain anything a previous read already parsed out.
            {
                let mut st = self.state.lock().expect("bpf state lock poisoned");
                if let Some(f) = st.pending.pop_front() {
                    return Ok(f);
                }
            }

            let readable = tokio::select! {
                r = self.fd.readable() => r,
                _ = self.close_notify.notified() => return Err(L2Error::Closed),
            };
            let mut guard = readable.map_err(|e| L2Error::io("wait for readability", e))?;

            let mut st = self.state.lock().expect("bpf state lock poisoned");
            let ReadState { buf, pending } = &mut *st;
            let res = guard.try_io(|inner| {
                use std::os::fd::AsRawFd;
                // SAFETY: the descriptor is open and `buf` is a valid writable
                // slice of the length passed.
                let n = unsafe {
                    libc::read(
                        inner.get_ref().as_raw_fd(),
                        buf.as_mut_ptr() as *mut libc::c_void,
                        buf.len(),
                    )
                };
                if n < 0 {
                    Err(io::Error::last_os_error())
                } else {
                    Ok(n as usize)
                }
            });
            match res {
                Ok(Ok(n)) => {
                    self.split_records(buf, n, pending);
                    if let Some(f) = pending.pop_front() {
                        return Ok(f);
                    }
                }
                Ok(Err(e))
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Ok(Err(e)) => return Err(L2Error::io("read", e)),
                Err(_would_block) => {}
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
    fn ioctl_request_numbers_match_bsd_encoding() {
        // Spot-check against the values in <net/bpf.h> on macOS.
        assert_eq!(BIOCPROMISC, 0x2000_4269);
        assert_eq!(BIOCIMMEDIATE, 0x8004_4270);
        assert_eq!(BIOCSHDRCMPLT, 0x8004_4275);
        assert_eq!(BIOCSSEESENT, 0x8004_4277);
        assert_eq!(BIOCGBLEN, 0x4004_4266);
        assert_eq!(BIOCSBLEN, 0xC004_4266);
        assert_eq!(BIOCSETIF, 0x8020_426C);
    }

    #[test]
    fn word_align() {
        assert_eq!(bpf_word_align(0), 0);
        assert_eq!(bpf_word_align(1), 4);
        assert_eq!(bpf_word_align(4), 4);
        assert_eq!(bpf_word_align(5), 8);
    }

    #[test]
    fn name_too_long_is_rejected() {
        let err = RawTransport::open("an-interface-name-way-too-long", &[]).unwrap_err();
        assert!(matches!(err, L2Error::Unsupported(_)), "got {err}");
    }
}
