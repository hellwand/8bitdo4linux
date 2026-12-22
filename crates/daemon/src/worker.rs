//! The single worker that owns all device I/O.
//!
//! One thread, one poll loop over: a wake pipe (jobs from socket clients), the kernel uevent
//! netlink socket (hotplug), and the uhid fds of the virtual battery devices. Battery sampling
//! is a small per-device state machine driven by deadlines, so nothing blocks for seconds.
//! Later commands (profiles, firmware) become further [`Job`]s executed here; while one runs,
//! sampling is simply not scheduled (the loop is busy), which is the intended "polling pauses".

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::socket::{AddressFamily, MsgFlags, NetlinkAddr, SockFlag, SockProtocol, SockType, bind, recv, socket};

use crate::hidraw::{self, HidrawInfo};
use crate::hub::Hub;
use crate::model::{self, Model, Reading};
use crate::smooth::median;
use crate::state::{Connection, DeviceState, PROTOCOL, State};
use crate::uhid::UhidBattery;

/// Reads per sample, spacing between them, and spacing between samples.
const READS_PER_SAMPLE: usize = 3;
const READ_SPACING: Duration = Duration::from_secs(2);
const SAMPLE_INTERVAL: Duration = Duration::from_secs(60);
const REPLY_TIMEOUT: Duration = Duration::from_millis(1000);
/// Hotplug events are coalesced; sysfs is rescanned this long after the last one.
const RESCAN_DELAY: Duration = Duration::from_millis(300);
/// Safety net in case a uevent was missed.
const FULL_RESCAN: Duration = Duration::from_secs(30);

pub enum Job {
    /// Sample all devices now; the sender is signalled when every sample finished.
    Refresh(Sender<()>),
}

/// Handle for other threads to submit jobs.
pub struct Handle {
    tx: Sender<Job>,
    wake: UnixStream,
}

impl Handle {
    pub fn submit(&self, job: Job) {
        if self.tx.send(job).is_ok() {
            let _ = (&self.wake).write(&[1]);
        }
    }
}

pub struct Options {
    /// Create the virtual battery device (needs /dev/uhid).
    pub uhid: bool,
}

struct Dev {
    id: String,
    model: &'static dyn Model,
    node: PathBuf,
    connection: Connection,
    /// Samples in progress: raw reads so far and how many attempts were made.
    reads: Vec<u8>,
    attempts: usize,
    sampling: bool,
    next: Instant,
    battery: Option<u8>,
    last: Option<Reading>,
    uhid: Option<UhidBattery>,
    uhid_failed: bool,
}

impl Dev {
    fn new(id: String, model: &'static dyn Model, info: &HidrawInfo) -> Self {
        Self {
            id,
            model,
            node: info.node.clone(),
            // Telling dongle from cable needs more than the read-only battery query
            // (both are 2dc8:310b with identical strings); not guessed.
            connection: Connection::Unknown,
            reads: Vec::new(),
            attempts: 0,
            sampling: true,
            next: Instant::now(),
            battery: None,
            last: None,
            uhid: None,
            uhid_failed: false,
        }
    }

    fn restart_sampling(&mut self) {
        self.reads.clear();
        self.attempts = 0;
        self.sampling = true;
        self.next = Instant::now();
    }

    fn state(&self) -> DeviceState {
        DeviceState {
            id: self.id.clone(),
            model: self.model.key(),
            name: self.model.name(),
            connection: self.connection,
            battery_percent: self.battery,
            charging: match self.connection {
                Connection::Cable => Some(true),
                Connection::Dongle => Some(false),
                Connection::Unknown => None,
            },
            firmware: self.last.as_ref().map(|r| r.firmware.clone()),
            colour: self.last.as_ref().map(|r| r.colour),
            hidraw: self.node.display().to_string(),
        }
    }
}

pub struct Worker {
    hub: Arc<Hub>,
    rx: Receiver<Job>,
    wake: UnixStream,
    netlink: Option<OwnedFd>,
    devs: BTreeMap<String, Dev>,
    opts: Options,
    rescan_at: Option<Instant>,
    next_full_rescan: Instant,
    waiting: Vec<Sender<()>>,
}

pub fn spawn(hub: Arc<Hub>, opts: Options) -> std::io::Result<Handle> {
    let (tx, rx) = channel();
    let (wake_r, wake_w) = UnixStream::pair()?;
    wake_r.set_nonblocking(true)?;
    let netlink = open_uevent_socket()
        .map_err(|e| eprintln!("8bitdo4linux: no uevent socket ({e}); falling back to periodic rescans"))
        .ok();
    let mut w = Worker {
        hub,
        rx,
        wake: wake_r,
        netlink,
        devs: BTreeMap::new(),
        opts,
        rescan_at: Some(Instant::now()),
        next_full_rescan: Instant::now() + FULL_RESCAN,
        waiting: Vec::new(),
    };
    std::thread::Builder::new().name("worker".into()).spawn(move || w.run())?;
    Ok(Handle { tx, wake: wake_w })
}

/// Kernel uevents (multicast group 1): `add@/devices/...\0ACTION=add\0SUBSYSTEM=hidraw\0...`.
fn open_uevent_socket() -> nix::Result<OwnedFd> {
    let fd = socket(
        AddressFamily::Netlink,
        SockType::Datagram,
        SockFlag::SOCK_CLOEXEC | SockFlag::SOCK_NONBLOCK,
        SockProtocol::NetlinkKObjectUEvent,
    )?;
    bind(std::os::fd::AsRawFd::as_raw_fd(&fd), &NetlinkAddr::new(0, 1))?;
    Ok(fd)
}

/// Is this uevent datagram about a hidraw node?
fn is_hidraw_event(msg: &[u8]) -> bool {
    msg.split(|&b| b == 0).any(|f| f == b"SUBSYSTEM=hidraw")
}

impl Worker {
    fn run(&mut self) {
        loop {
            self.wait_for_events();
            self.drain_wake();
            self.drain_netlink();
            self.rescan_if_due();
            self.sample_due();
            self.finish_refreshes();
            self.publish();
        }
    }

    fn next_deadline(&self) -> Option<Instant> {
        self.devs.values().map(|d| d.next).chain(self.rescan_at).chain(std::iter::once(self.next_full_rescan)).min()
    }

    fn wait_for_events(&mut self) {
        let timeout =
            self.next_deadline().map_or(Duration::from_secs(30), |d| d.saturating_duration_since(Instant::now()));
        let ms = u16::try_from(timeout.as_millis().min(60_000)).unwrap_or(u16::MAX);
        let ids: Vec<String> = self.devs.iter().filter(|(_, d)| d.uhid.is_some()).map(|(k, _)| k.clone()).collect();
        let ready: Vec<bool>;
        {
            let mut fds = vec![PollFd::new(self.wake.as_fd(), PollFlags::POLLIN)];
            if let Some(nl) = &self.netlink {
                fds.push(PollFd::new(nl.as_fd(), PollFlags::POLLIN));
            }
            let base = fds.len();
            for id in &ids {
                fds.push(PollFd::new(self.devs[id].uhid.as_ref().expect("filtered").as_fd(), PollFlags::POLLIN));
            }
            let _ = poll(&mut fds, PollTimeout::from(ms));
            ready = fds[base..]
                .iter()
                .map(|f| {
                    f.revents()
                        .is_some_and(|r| r.intersects(PollFlags::POLLIN | PollFlags::POLLHUP | PollFlags::POLLERR))
                })
                .collect();
        }
        for (id, r) in ids.iter().zip(ready) {
            if r && let Some(d) = self.devs.get_mut(id)
                && let Some(u) = d.uhid.as_mut()
                && let Err(e) = u.handle_kernel_event()
            {
                eprintln!("8bitdo4linux: uhid for {id}: {e}; recreating on next sample");
                d.uhid = None;
            }
        }
    }

    fn drain_wake(&mut self) {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        while let Ok(job) = self.rx.try_recv() {
            match job {
                Job::Refresh(done) => {
                    self.devs.values_mut().for_each(Dev::restart_sampling);
                    self.waiting.push(done);
                }
            }
        }
    }

    fn drain_netlink(&mut self) {
        let Some(nl) = &self.netlink else { return };
        let mut buf = [0u8; 8192];
        while let Ok(n) = recv(std::os::fd::AsRawFd::as_raw_fd(nl), &mut buf, MsgFlags::MSG_DONTWAIT) {
            if n == 0 {
                break;
            }
            if is_hidraw_event(&buf[..n]) {
                self.rescan_at = Some(Instant::now() + RESCAN_DELAY);
            }
        }
    }

    fn rescan_if_due(&mut self) {
        let now = Instant::now();
        let hotplug = self.rescan_at.is_some_and(|t| t <= now);
        if !hotplug && now < self.next_full_rescan {
            return;
        }
        self.rescan_at = None;
        self.next_full_rescan = now + FULL_RESCAN;

        let mut found: BTreeMap<String, (&'static dyn Model, HidrawInfo)> = BTreeMap::new();
        for info in hidraw::scan() {
            if let Some(m) = model::find(&info) {
                let id = if info.uniq.is_empty() { info.node.display().to_string() } else { info.uniq.clone() };
                found.insert(id, (m, info));
            }
        }
        // Gone: dropping the Dev closes its uhid fd, which destroys the virtual device.
        self.devs.retain(|id, _| {
            let keep = found.contains_key(id);
            if !keep {
                eprintln!("8bitdo4linux: {id} disappeared");
            }
            keep
        });
        for (id, (m, info)) in found {
            match self.devs.get_mut(&id) {
                Some(d) => d.node = info.node, // the node changes when the device hot-switches
                None => {
                    eprintln!("8bitdo4linux: {} {id} at {}", m.name(), info.node.display());
                    self.devs.insert(id.clone(), Dev::new(id, m, &info));
                }
            }
        }
    }

    fn sample_due(&mut self) {
        let now = Instant::now();
        let uhid_enabled = self.opts.uhid;
        for d in self.devs.values_mut() {
            if d.next > now {
                continue;
            }
            sample_step(d, uhid_enabled);
        }
    }

    fn finish_refreshes(&mut self) {
        if !self.waiting.is_empty() && self.devs.values().all(|d| !d.sampling) {
            self.waiting.drain(..).for_each(|s| {
                let _ = s.send(());
            });
        }
    }

    fn publish(&self) {
        let state = State { protocol: PROTOCOL, devices: self.devs.values().map(Dev::state).collect() };
        self.hub.set(state);
    }
}

/// One read of the sampling state machine; after the last read of a sample the median is
/// published (and sent to the virtual battery device).
fn sample_step(d: &mut Dev, uhid_enabled: bool) {
    d.attempts += 1;
    let got = read_battery(d);
    if let Some(r) = got {
        d.reads.push(r.percent);
        d.last = Some(r);
    }
    // No reply at all on the first try (e.g. cable): do not spend two more timeouts.
    let give_up = d.reads.is_empty();
    if d.attempts < READS_PER_SAMPLE && !give_up {
        d.next = Instant::now() + READ_SPACING;
        return;
    }
    if let Some(p) = median(&d.reads) {
        d.battery = Some(p);
        if uhid_enabled {
            update_uhid(d, p);
        }
    } else {
        d.battery = None;
    }
    d.reads.clear();
    d.attempts = 0;
    d.sampling = false;
    d.next = Instant::now() + SAMPLE_INTERVAL;
}

fn read_battery(d: &Dev) -> Option<Reading> {
    let mut f = hidraw::open(&d.node).map_err(|e| eprintln!("8bitdo4linux: open {}: {e}", d.node.display())).ok()?;
    hidraw::query(&mut f, &d.model.battery_request(), REPLY_TIMEOUT, |r| d.model.parse_battery(r))
        .map_err(|e| eprintln!("8bitdo4linux: read {}: {e}", d.node.display()))
        .ok()
        .flatten()
}

fn update_uhid(d: &mut Dev, percent: u8) {
    let charging = d.connection == Connection::Cable;
    if d.uhid.is_none() && !d.uhid_failed {
        let name = format!("{} (battery)", d.model.name());
        match UhidBattery::create(&name, &d.id, d.model.virtual_product_id()) {
            Ok(u) => d.uhid = Some(u),
            Err(e) => {
                eprintln!("8bitdo4linux: cannot create the virtual battery device: {e}");
                d.uhid_failed = true;
            }
        }
    }
    if let Some(u) = d.uhid.as_mut()
        && let Err(e) = u.report(percent, charging)
    {
        eprintln!("8bitdo4linux: battery report failed: {e}");
        d.uhid = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_hidraw_uevents_only() {
        let hid = b"add@/devices/x/hidraw/hidraw7\0ACTION=add\0SUBSYSTEM=hidraw\0MAJOR=243\0";
        let usb = b"add@/devices/x\0ACTION=add\0SUBSYSTEM=usb\0";
        assert!(is_hidraw_event(hid));
        assert!(!is_hidraw_event(usb));
    }
}
