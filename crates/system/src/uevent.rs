//! Kernel uevents, for state sysfs changes without an inotify event.
//!
//! A power supply going online or offline raises no inotify event on its
//! sysfs file, so the idle manager used to sample `/sys/class/power_supply`
//! every two seconds to notice a charger. The kernel announces the same
//! change as a `change` uevent on the `power_supply` subsystem, broadcast on
//! `NETLINK_KOBJECT_UEVENT` group 1, which any unprivileged process may read.
//! Blocking on that socket wakes only when a supply reports something: a
//! plug, an unplug, and the battery's occasional status updates.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

/// The kernel's own broadcast group (udev's rebroadcast is group 2).
const KERNEL_GROUP: u32 = 1;

/// A bound uevent socket.
pub struct Listener {
    fd: OwnedFd,
    buf: Vec<u8>,
}

impl Listener {
    /// Open and bind the socket. Fails where netlink is unavailable (a
    /// sandbox that forbids `AF_NETLINK`), which callers answer by sampling.
    pub fn open() -> io::Result<Self> {
        // SAFETY: plain syscall with no pointer arguments.
        let raw = unsafe {
            libc::socket(
                libc::AF_NETLINK,
                libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
                libc::NETLINK_KOBJECT_UEVENT,
            )
        };
        if raw < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a fresh descriptor nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw) };
        // SAFETY: an all-zero sockaddr_nl is a valid value of the type.
        let mut addr: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        addr.nl_groups = KERNEL_GROUP;
        // SAFETY: `addr` is a valid sockaddr_nl and the length matches it.
        let rc = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                std::ptr::from_ref(&addr).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Self {
            fd,
            buf: vec![0; 8192],
        })
    }

    /// Block until a uevent for `subsystem` arrives.
    pub fn wait_for(&mut self, subsystem: &str) -> io::Result<()> {
        loop {
            // SAFETY: `buf` is writable for its whole length.
            let n = unsafe {
                libc::recv(
                    self.fd.as_raw_fd(),
                    self.buf.as_mut_ptr().cast(),
                    self.buf.len(),
                    0,
                )
            };
            if n < 0 {
                let err = io::Error::last_os_error();
                match err.raw_os_error() {
                    Some(libc::EINTR) => continue,
                    // The socket buffer overflowed and events were lost:
                    // report it as a change, since one may be among them.
                    Some(libc::ENOBUFS) => return Ok(()),
                    _ => return Err(err),
                }
            }
            if is_subsystem(&self.buf[..n as usize], subsystem) {
                return Ok(());
            }
        }
    }
}

/// Whether a raw uevent (`action@devpath\0KEY=value\0…`) names `subsystem`.
fn is_subsystem(msg: &[u8], subsystem: &str) -> bool {
    let want = format!("SUBSYSTEM={subsystem}");
    msg.split(|b| *b == 0).any(|field| field == want.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subsystem_is_a_whole_field() {
        let msg = b"change@/devices/LNXSYSTM:00/ACPI0003:00/power_supply/AC\0ACTION=change\0SUBSYSTEM=power_supply\0POWER_SUPPLY_ONLINE=1\0";
        assert!(is_subsystem(msg, "power_supply"));
        assert!(!is_subsystem(msg, "power"));
        assert!(!is_subsystem(b"add@/x\0SUBSYSTEM=usb\0", "power_supply"));
    }
}
