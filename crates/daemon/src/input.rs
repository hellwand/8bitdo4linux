//! Live stick and trigger positions for `input watch` (docs/socket-protocol.md).
//!
//! Each subscription opens its own reader of the controller's gamepad evdev node, next to the
//! drain of evdev.rs (several readers of a node do not disturb each other; never a grab), so nothing
//! runs while nobody subscribes. Values are normalised here from the node's absinfo: sticks -1..1
//! per axis (y positive = down, as evdev reports it), triggers 0..1. They are what games see: the
//! controller applies the active profile's dead zone and outer limit in firmware.
//!
//! In D-input mode the reports themselves are read, from the hidraw node: only they have the buttons
//! P1, P2, L4 and R4 under their names, and motion.

use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsFd, AsRawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use eightbitdo_proto::dinput;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use serde_json::{Value, json};

use crate::hub::Hub;
use crate::state::Mode;

const EV_SYN: u16 = 0;
const EV_KEY: u16 = 1;
const EV_ABS: u16 = 3;
const SYN_REPORT: u16 = 0;
const SYN_DROPPED: u16 = 3;
const ABS_X: u16 = 0x00;
const ABS_Y: u16 = 0x01;
const ABS_Z: u16 = 0x02;
const ABS_RX: u16 = 0x03;
const ABS_RY: u16 = 0x04;
const ABS_RZ: u16 = 0x05;
const ABS_GAS: u16 = 0x09;
const ABS_BRAKE: u16 = 0x0a;
const ABS_HAT0X: u16 = 0x10;
const ABS_HAT0Y: u16 = 0x11;
/// Bytes of the key state bitmap up to the last code of [`KEYS`].
const KEY_BYTES: usize = 0x224 / 8;

/// Digital buttons by the name printed on the controller, with their evdev key code; the position
/// is the bit in [`Sample::buttons`]. xpad calls X BTN_NORTH and Y BTN_WEST (0x133, 0x134).
const KEYS: [(&str, u16); 15] = [
    ("A", 0x130),
    ("B", 0x131),
    ("X", 0x133),
    ("Y", 0x134),
    ("LB", 0x136),
    ("RB", 0x137),
    ("Select", 0x13a),
    ("Start", 0x13b),
    ("Home", 0x13c),
    ("L3", 0x13d),
    ("R3", 0x13e),
    ("Up", 0x220),
    ("Down", 0x221),
    ("Left", 0x222),
    ("Right", 0x223),
];
/// Only in D-input mode; their bits follow those of [`KEYS`].
const EXTRA_KEYS: [&str; 4] = ["P1", "P2", "L4", "R4"];
const UP: usize = 11;
const LEFT: usize = 13;
/// Bytes of the EV_ABS capability bitmap (ABS_MAX = 0x3f).
const ABS_BITS: usize = 8;

/// At most ~30 samples per second go to a client.
pub const MIN_INTERVAL: Duration = Duration::from_millis(33);
/// How often an idle stream looks whether its client unsubscribed.
const STOP_CHECK: Duration = Duration::from_millis(500);

/// Axis codes in sample order (left x, left y, right x, right y, left trigger, right trigger),
/// from the node's EV_ABS capability bits. xpad reports the triggers as ABS_Z/ABS_RZ, HID gamepads
/// often as ABS_BRAKE/ABS_GAS. `None` for nodes that are not a gamepad (keyboard, mouse).
pub fn pick_axes(abs_bits: &[u8]) -> Option<[u16; 6]> {
    let has = |c: u16| abs_bits.get(usize::from(c / 8)).is_some_and(|b| b & (1 << (c % 8)) != 0);
    if ![ABS_X, ABS_Y, ABS_RX, ABS_RY].into_iter().all(has) {
        return None;
    }
    let (lt, rt) = if has(ABS_Z) && has(ABS_RZ) {
        (ABS_Z, ABS_RZ)
    } else if has(ABS_BRAKE) && has(ABS_GAS) {
        (ABS_BRAKE, ABS_GAS)
    } else {
        return None;
    };
    Some([ABS_X, ABS_Y, ABS_RX, ABS_RY, lt, rt])
}

/// Range of one axis from its absinfo.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Range {
    pub min: i32,
    pub max: i32,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// A stick axis as -1..1 over its absinfo range.
pub fn stick(v: i32, r: Range) -> f64 {
    if r.max <= r.min {
        return 0.0;
    }
    let f = 2.0 * (f64::from(v) - f64::from(r.min)) / (f64::from(r.max) - f64::from(r.min)) - 1.0;
    round3(f.clamp(-1.0, 1.0))
}

/// A trigger as 0..1 over its absinfo range.
pub fn trigger(v: i32, r: Range) -> f64 {
    if r.max <= r.min {
        return 0.0;
    }
    round3(((f64::from(v) - f64::from(r.min)) / (f64::from(r.max) - f64::from(r.min))).clamp(0.0, 1.0))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub left: [f64; 2],
    pub right: [f64; 2],
    pub lt: f64,
    pub rt: f64,
    /// Pressed digital buttons, bits by position in [`button_names`].
    pub buttons: u32,
    /// Only in D-input mode, for a client that asked for it.
    pub motion: Option<Motion>,
}

/// See [`dinput::Report::gyro`] and [`dinput::Report::accel`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    pub gyro: [f64; 3],
    pub accel: [f64; 3],
}

fn button_names() -> impl Iterator<Item = &'static str> {
    KEYS.into_iter().map(|(n, _)| n).chain(EXTRA_KEYS)
}

fn report_sample(r: &dinput::Report, motion: bool) -> Sample {
    let held = r.held().filter_map(|h| button_names().position(|n| n == h));
    Sample {
        left: r.left.map(round3),
        right: r.right.map(round3),
        lt: round3(r.lt),
        rt: round3(r.rt),
        buttons: held.fold(0, |b, i| b | 1 << i),
        motion: motion.then(|| Motion { gyro: r.gyro().map(round3), accel: r.accel().map(round3) }),
    }
}

/// The six axes of a gamepad node: codes, ranges and current raw values.
#[derive(Debug, Clone)]
pub struct Axes {
    pub codes: [u16; 6],
    pub ranges: [Range; 6],
    pub values: [i32; 6],
    pub buttons: u32,
}

impl Axes {
    pub fn new(codes: [u16; 6]) -> Self {
        Self { codes, ranges: [Range::default(); 6], values: [0; 6], buttons: 0 }
    }

    fn set(&mut self, code: u16, value: i32) {
        if let Some(i) = self.codes.iter().position(|c| *c == code) {
            self.values[i] = value;
        }
        // The D-pad comes as a hat (-1, 0, 1) from xpad, as keys from some HID gamepads.
        match code {
            ABS_HAT0X => self.hat(LEFT, value),
            ABS_HAT0Y => self.hat(UP, value),
            _ => {}
        }
    }

    /// `first` is the button for negative values, the one after it for positive ones.
    fn hat(&mut self, first: usize, value: i32) {
        self.press(first, value < 0);
        self.press(first + 1, value > 0);
    }

    fn press(&mut self, bit: usize, down: bool) {
        self.buttons = self.buttons & !(1 << bit) | u32::from(down) << bit;
    }

    fn key(&mut self, code: u16, down: bool) {
        if let Some(i) = KEYS.iter().position(|(_, c)| *c == code) {
            self.press(i, down);
        }
    }

    pub fn sample(&self) -> Sample {
        let (v, r) = (&self.values, &self.ranges);
        Sample {
            left: [stick(v[0], r[0]), stick(v[1], r[1])],
            right: [stick(v[2], r[2]), stick(v[3], r[3])],
            lt: trigger(v[4], r[4]),
            rt: trigger(v[5], r[5]),
            buttons: self.buttons,
            motion: None,
        }
    }
}

/// Holds back samples: only changes go out, and not more often than [`MIN_INTERVAL`], except
/// pressed and released buttons, which go out at once.
#[derive(Debug, Default)]
pub struct Limiter {
    sent: Option<(Sample, Instant)>,
}

impl Limiter {
    /// The sample to send now, if it differs from the last one sent and the interval has passed.
    pub fn take(&mut self, s: Sample, now: Instant) -> Option<Sample> {
        match self.sent {
            Some((last, _)) if last == s => None,
            Some((last, at)) if last.buttons == s.buttons && now < at + MIN_INTERVAL => None,
            _ => {
                self.sent = Some((s, now));
                Some(s)
            }
        }
    }

    /// The buttons of the last sample sent.
    fn buttons(&self) -> Option<u32> {
        self.sent.map(|(s, _)| s.buttons)
    }

    /// How long until a held-back change may go out; `None` if nothing is held back.
    pub fn wait(&self, s: Sample, now: Instant) -> Option<Duration> {
        match self.sent {
            Some((last, at)) if last != s => Some((at + MIN_INTERVAL).saturating_duration_since(now)),
            _ => None,
        }
    }
}

/// Why [`stream`] returned.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The node went away (controller or dongle unplugged).
    Gone,
    /// Unsubscribed, or the client is gone.
    Stopped,
}

/// Event type, code and value of one `struct input_event` (its last 8 bytes on every ABI).
fn parse_event(rec: &[u8]) -> (u16, u16, i32) {
    let n = rec.len();
    (
        u16::from_ne_bytes([rec[n - 8], rec[n - 7]]),
        u16::from_ne_bytes([rec[n - 6], rec[n - 5]]),
        i32::from_ne_bytes([rec[n - 4], rec[n - 3], rec[n - 2], rec[n - 1]]),
    )
}

/// Time of one `struct input_event` in milliseconds (a timeval in front of the event).
fn event_ms(rec: &[u8]) -> u64 {
    let word = std::mem::size_of::<nix::libc::c_long>();
    let n = |b: &[u8]| b.iter().rev().fold(0u64, |v, x| v << 8 | u64::from(*x)); // little-endian targets
    n(&rec[..word]) * 1000 + n(&rec[word..2 * word]) / 1000
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Reads the (non-blocking) node `fd`, keeps `axes` current and hands rate-limited samples to
/// `emit` (false = client gone) with the time of the event in milliseconds, the first one at once. `resync` re-reads all axes after the
/// kernel dropped events (SYN_DROPPED).
pub fn stream(
    fd: impl AsFd,
    axes: &mut Axes,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(&Sample, u64) -> bool,
    resync: &mut dyn FnMut(&mut Axes),
) -> End {
    let rec = std::mem::size_of::<nix::libc::input_event>();
    let mut buf = vec![0u8; rec * 64];
    let mut lim = Limiter::default();
    let first = axes.sample();
    lim.take(first, Instant::now());
    let mut ms_now = now_ms();
    if !emit(&first, ms_now) {
        return End::Stopped;
    }
    loop {
        if stop.load(Ordering::Relaxed) {
            return End::Stopped;
        }
        let wait = lim.wait(axes.sample(), Instant::now()).unwrap_or(STOP_CHECK);
        let ms = u16::try_from(wait.as_millis()).unwrap_or(u16::MAX);
        let revents = {
            let mut fds = [PollFd::new(fd.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fds, PollTimeout::from(ms)).is_err() {
                return End::Gone;
            }
            fds[0].revents().unwrap_or(PollFlags::empty())
        };
        if revents.contains(PollFlags::POLLIN) {
            loop {
                match nix::unistd::read(fd.as_fd(), &mut buf) {
                    Ok(0) => return End::Gone,
                    Ok(n) => {
                        for r in buf[..n - n % rec].chunks_exact(rec) {
                            ms_now = event_ms(r);
                            match parse_event(r) {
                                (EV_ABS, code, value) => axes.set(code, value),
                                (EV_KEY, code, value) => axes.key(code, value != 0),
                                // Per report, not per read: a short press may start and end in one.
                                (EV_SYN, SYN_REPORT, _) if lim.buttons() != Some(axes.buttons) => {
                                    if let Some(s) = lim.take(axes.sample(), Instant::now())
                                        && !emit(&s, ms_now)
                                    {
                                        return End::Stopped;
                                    }
                                }
                                (EV_SYN, SYN_DROPPED, _) => resync(axes),
                                _ => {}
                            }
                        }
                    }
                    Err(nix::errno::Errno::EAGAIN) => break,
                    Err(nix::errno::Errno::EINTR) => {}
                    Err(_) => return End::Gone,
                }
            }
        } else if revents.intersects(PollFlags::POLLERR | PollFlags::POLLHUP | PollFlags::POLLNVAL) {
            return End::Gone;
        }
        if let Some(s) = lim.take(axes.sample(), Instant::now())
            && !emit(&s, ms_now)
        {
            return End::Stopped;
        }
    }
}

/// The same as [`stream`] for the hidraw node `fd` in D-input mode. Reports come all the time, so a change
/// that was held back goes out with one of the next.
pub fn stream_reports(
    fd: impl AsFd,
    motion: bool,
    stop: &AtomicBool,
    emit: &mut dyn FnMut(&Sample, u64) -> bool,
) -> End {
    let mut buf = [0u8; 64];
    let mut lim = Limiter::default();
    while !stop.load(Ordering::Relaxed) {
        let mut fds = [PollFd::new(fd.as_fd(), PollFlags::POLLIN)];
        match poll(&mut fds, PollTimeout::from(STOP_CHECK.as_millis() as u16)) {
            Ok(0) | Err(nix::errno::Errno::EINTR) => continue,
            Ok(_) => {}
            Err(_) => return End::Gone,
        }
        let n = match nix::unistd::read(fd.as_fd(), &mut buf) {
            Ok(0) => return End::Gone,
            Ok(n) => n,
            Err(nix::errno::Errno::EAGAIN | nix::errno::Errno::EINTR) => continue,
            Err(_) => return End::Gone,
        };
        if let Some(r) = dinput::parse(&buf[..n])
            && let Some(s) = lim.take(report_sample(&r, motion), Instant::now())
            && !emit(&s, now_ms())
        {
            break;
        }
    }
    End::Stopped
}

/// `EVIOCGBIT(EV_ABS)`: which absolute axes the node has.
fn abs_bits(f: &File) -> io::Result<[u8; ABS_BITS]> {
    let mut bits = [0u8; ABS_BITS];
    let req = nix::request_code_read!(b'E', 0x20 + EV_ABS, ABS_BITS);
    // SAFETY: the kernel writes at most ABS_BITS bytes (the length is part of the request).
    let r = unsafe { nix::libc::ioctl(f.as_raw_fd(), req, bits.as_mut_ptr()) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(bits) }
}

/// `EVIOCGABS(code)`: struct input_absinfo (value, minimum, maximum, fuzz, flat, resolution).
fn absinfo(f: &File, code: u16) -> io::Result<[i32; 6]> {
    let mut info = [0i32; 6];
    let req = nix::request_code_read!(b'E', 0x40 + code, std::mem::size_of_val(&info));
    // SAFETY: `info` has the size of struct input_absinfo, which the request names.
    let r = unsafe { nix::libc::ioctl(f.as_raw_fd(), req, info.as_mut_ptr()) };
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(info) }
}

/// Current value, min and max of every axis, and the buttons held right now.
fn read_state(f: &File, axes: &mut Axes) -> io::Result<()> {
    let mut keys = [0u8; KEY_BYTES + 1];
    let req = nix::request_code_read!(b'E', 0x18, std::mem::size_of_val(&keys)); // EVIOCGKEY
    // SAFETY: the kernel writes at most the length the request names.
    if unsafe { nix::libc::ioctl(f.as_raw_fd(), req, keys.as_mut_ptr()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    for (_, code) in KEYS {
        axes.key(code, keys[usize::from(code / 8)] & (1 << (code % 8)) != 0);
    }
    for hat in [ABS_HAT0X, ABS_HAT0Y] {
        let v = absinfo(f, hat)?[0];
        if v != 0 {
            axes.set(hat, v);
        }
    }
    for i in 0..axes.codes.len() {
        let info = absinfo(f, axes.codes[i])?;
        axes.values[i] = info[0];
        axes.ranges[i] = Range { min: info[1], max: info[2] };
    }
    Ok(())
}

/// The gamepad evdev node of the controller behind `hidraw` (`/dev/hidrawN`), opened read-only and
/// non-blocking, with its axes read.
fn open_gamepad(hidraw: &Path) -> Option<(File, Axes)> {
    let sysdev = std::fs::canonicalize(Path::new("/sys/class/hidraw").join(hidraw.file_name()?).join("device")).ok()?;
    let usb = crate::evdev::usb_device_of(&sysdev)?;
    for n in crate::evdev::event_nodes(usb) {
        let path = Path::new("/dev/input").join(&n);
        let Ok(f) = OpenOptions::new().read(true).custom_flags(nix::libc::O_NONBLOCK).open(&path) else { continue };
        let Some(codes) = abs_bits(&f).ok().and_then(|b| pick_axes(&b)) else { continue };
        let mut axes = Axes::new(codes);
        if read_state(&f, &mut axes).is_ok() {
            return Some((f, axes));
        }
    }
    None
}

pub fn sample_event(device: &str, s: &Sample, ms: u64) -> Value {
    let buttons: Vec<&str> =
        button_names().enumerate().filter(|(i, _)| s.buttons & (1 << i) != 0).map(|(_, n)| n).collect();
    let mut v = json!({"event": "input", "device": device, "connected": true,
        "left": s.left, "right": s.right, "lt": s.lt, "rt": s.rt, "buttons": buttons, "ms": ms});
    if let Some(m) = &s.motion {
        v["motion"] = json!({"gyro": m.gyro, "accel": m.accel});
    }
    v
}

/// Streams device `id` (with `motion`, if its mode has that) to `send` until `stop` is set or `send` fails. Survives unplug and
/// replug: `{"connected":false}` once while the gamepad node is missing, then samples again.
pub fn watch(hub: &Hub, id: &str, motion: bool, stop: &AtomicBool, send: &mut dyn FnMut(&Value) -> bool) {
    let mut connected = None;
    while !stop.load(Ordering::Relaxed) {
        let (seq, state) = hub.get();
        let device = state.devices.iter().find(|d| d.id == id);
        let node = device.map(|d| PathBuf::from(&d.hidraw));
        let mut emit = |s: &Sample, ms| send(&sample_event(id, s, ms));
        let end = if device.is_some_and(|d| d.mode == Mode::Dinput) {
            let open = |n: &Path| OpenOptions::new().read(true).custom_flags(nix::libc::O_NONBLOCK).open(n).ok();
            node.as_deref().and_then(open).map(|f| stream_reports(&f, motion, stop, &mut emit))
        } else {
            node.as_deref().and_then(open_gamepad).map(|(f, mut axes)| {
                stream(&f, &mut axes, stop, &mut emit, &mut |a| {
                    let _ = read_state(&f, a);
                })
            })
        };
        match end {
            Some(End::Stopped) => return,
            Some(End::Gone) => connected = Some(true),
            None => {}
        }
        if connected != Some(false) {
            connected = Some(false);
            if !send(&json!({"event": "input", "device": id, "connected": false})) {
                return;
            }
        }
        // The device is back after a state change (relink, new hidraw node); retry each second too,
        // its evdev nodes may appear a little later.
        hub.wait_changed(seq, stop, Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::{UnixDatagram, UnixStream};
    use std::sync::mpsc::channel;

    const XPAD_STICK: Range = Range { min: -32768, max: 32767 };
    const XPAD_TRIGGER: Range = Range { min: 0, max: 255 };

    /// Clients draw without knowing absinfo, so the daemon must map every driver's range to the
    /// same scale: xpad's centre is 0, its ends are the full circle, a trigger at rest is 0.
    #[test]
    fn normalises_over_the_absinfo_range() {
        assert_eq!(stick(0, XPAD_STICK), 0.0);
        assert_eq!(stick(-32768, XPAD_STICK), -1.0);
        assert_eq!(stick(32767, XPAD_STICK), 1.0);
        assert_eq!(stick(16384, XPAD_STICK), 0.5);
        assert_eq!(stick(128, Range { min: 0, max: 255 }), 0.004, "a 0..255 HID stick centres too");
        assert_eq!(trigger(0, XPAD_TRIGGER), 0.0);
        assert_eq!(trigger(255, XPAD_TRIGGER), 1.0);
        assert_eq!(trigger(51, XPAD_TRIGGER), 0.2);
        assert_eq!(stick(5, Range { min: 0, max: 0 }), 0.0, "a broken absinfo must not divide by zero");
        assert_eq!(trigger(900, XPAD_TRIGGER), 1.0, "out-of-range values are clamped");
    }

    fn bits(codes: &[u16]) -> [u8; ABS_BITS] {
        let mut b = [0u8; ABS_BITS];
        for c in codes {
            b[usize::from(c / 8)] |= 1 << (c % 8);
        }
        b
    }

    /// The axes come from the node's capabilities, not from a guess: xpad's Z/RZ triggers, a HID
    /// gamepad's brake/gas, and the keyboard/mouse nodes of the same dongle are skipped.
    #[test]
    fn picks_the_gamepad_axes_from_the_capabilities() {
        let xpad = bits(&[ABS_X, ABS_Y, ABS_Z, ABS_RX, ABS_RY, ABS_RZ, 0x10, 0x11]);
        assert_eq!(pick_axes(&xpad), Some([ABS_X, ABS_Y, ABS_RX, ABS_RY, ABS_Z, ABS_RZ]));
        let hid = bits(&[ABS_X, ABS_Y, ABS_RX, ABS_RY, ABS_GAS, ABS_BRAKE]);
        assert_eq!(pick_axes(&hid), Some([ABS_X, ABS_Y, ABS_RX, ABS_RY, ABS_BRAKE, ABS_GAS]));
        assert_eq!(pick_axes(&bits(&[])), None, "keyboard or mouse node");
        assert_eq!(pick_axes(&bits(&[ABS_X, ABS_Y, ABS_Z])), None, "one stick is not a gamepad");
    }

    /// The ioctl numbers must be the kernel's (linux/input.h), or the axes come back as garbage:
    /// EVIOCGBIT(EV_ABS, 8) = 0x80084523, EVIOCGABS(ABS_X) = 0x80184540.
    #[test]
    #[allow(clippy::unnecessary_cast)] // c_ulong is u64 only on 64-bit targets
    fn ioctl_request_codes_match_linux_input_h() {
        assert_eq!(nix::request_code_read!(b'E', 0x20 + EV_ABS, ABS_BITS) as u64, 0x8008_4523);
        assert_eq!(nix::request_code_read!(b'E', 0x40 + ABS_X, std::mem::size_of::<[i32; 6]>()) as u64, 0x8018_4540);
    }

    fn at(x: f64) -> Sample {
        Sample { left: [x, 0.0], right: [0.0, 0.0], lt: 0.0, rt: 0.0, buttons: 0, motion: None }
    }

    /// A drifting stick changes every few milliseconds; the socket must not carry more than ~30
    /// lines a second, nor repeat a position nobody moved.
    #[test]
    fn limiter_sends_only_changes_and_at_most_every_33_ms() {
        let mut l = Limiter::default();
        let t = Instant::now();
        assert_eq!(l.take(at(0.1), t), Some(at(0.1)));
        assert_eq!(l.take(at(0.1), t + Duration::from_secs(1)), None, "unchanged");
        assert_eq!(l.wait(at(0.1), t), None);
        assert_eq!(l.take(at(0.2), t + Duration::from_millis(10)), None, "too soon");
        assert_eq!(l.wait(at(0.2), t + Duration::from_millis(10)), Some(Duration::from_millis(23)));
        assert_eq!(l.take(at(0.2), t + MIN_INTERVAL), Some(at(0.2)), "the held-back change goes out");
    }

    fn record(ty: u16, code: u16, value: i32) -> Vec<u8> {
        let mut r = vec![0u8; std::mem::size_of::<nix::libc::input_event>()];
        let n = r.len();
        r[n - 8..n - 6].copy_from_slice(&ty.to_ne_bytes());
        r[n - 6..n - 4].copy_from_slice(&code.to_ne_bytes());
        r[n - 4..].copy_from_slice(&value.to_ne_bytes());
        r
    }

    fn xpad_axes() -> Axes {
        let mut a = Axes::new([ABS_X, ABS_Y, ABS_RX, ABS_RY, ABS_Z, ABS_RZ]);
        a.ranges = [XPAD_STICK, XPAD_STICK, XPAD_STICK, XPAD_STICK, XPAD_TRIGGER, XPAD_TRIGGER];
        a
    }

    /// Events of the node reach the client normalised; the stream ends as "gone" when the node
    /// closes (unplug), so the watcher can wait for the controller to come back.
    #[test]
    fn stream_applies_events_and_ends_when_the_node_goes_away() {
        let (node, mut kernel) = UnixStream::pair().unwrap();
        node.set_nonblocking(true).unwrap();
        let (tx, rx) = channel();
        let feeder = std::thread::spawn(move || {
            let mut b = record(EV_ABS, ABS_X, 32767);
            b.extend(record(EV_ABS, ABS_Z, 255));
            b.extend(record(EV_SYN, 0, 0));
            std::thread::sleep(Duration::from_millis(50));
            kernel.write_all(&b).unwrap();
            std::thread::sleep(Duration::from_millis(100));
        });
        let stop = AtomicBool::new(false);
        let end = stream(&node, &mut xpad_axes(), &stop, &mut |s, _| tx.send(*s).is_ok(), &mut |_| {});
        feeder.join().unwrap();
        assert_eq!(end, End::Gone);
        let got: Vec<Sample> = rx.try_iter().collect();
        assert_eq!(got.first(), Some(&at(0.0)));
        assert_eq!(got.last(), Some(&Sample { lt: 1.0, ..at(1.0) }));
    }

    /// A client that hung up or unsubscribed must not keep a reader running.
    #[test]
    fn stream_stops_when_the_client_is_gone_or_unsubscribes() {
        let (node, mut kernel) = UnixStream::pair().unwrap();
        node.set_nonblocking(true).unwrap();
        let stop = AtomicBool::new(false);
        let mut sent = 0;
        let mut client_gone_after_first = |_: &Sample, _: u64| {
            sent += 1;
            sent < 2
        };
        let w = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            kernel.write_all(&record(EV_ABS, ABS_Y, -32768)).unwrap();
            kernel
        });
        let end = stream(&node, &mut xpad_axes(), &stop, &mut client_gone_after_first, &mut |_| {});
        assert_eq!((end, sent), (End::Stopped, 2));
        let _kernel = w.join().unwrap();

        stop.store(true, Ordering::Relaxed);
        let t = Instant::now();
        assert_eq!(stream(&node, &mut xpad_axes(), &stop, &mut |_, _| true, &mut |_| {}), End::Stopped);
        assert!(t.elapsed() < STOP_CHECK, "an unsubscribed idle stream ends at once");
    }

    /// A macro is recorded from these events: a tap shorter than the sample interval, read in one
    /// go, must still arrive as press and release with the kernel's times.
    #[test]
    fn a_short_button_tap_arrives_as_press_and_release_with_their_times() {
        let (node, mut kernel) = UnixStream::pair().unwrap();
        node.set_nonblocking(true).unwrap();
        let at = |ms: i64, mut r: Vec<u8>| {
            r[..8].copy_from_slice(&(ms / 1000).to_ne_bytes());
            r[8..16].copy_from_slice(&(ms % 1000 * 1000).to_ne_bytes());
            r
        };
        let mut b = Vec::new();
        for (ms, ty, code, v) in [
            (5000, EV_KEY, 0x130, 1),
            (5000, EV_SYN, 0, 0),
            (5012, EV_KEY, 0x130, 0),
            (5012, EV_ABS, ABS_HAT0Y, -1),
            (5012, EV_SYN, 0, 0),
        ] {
            b.extend(at(ms, record(ty, code, v)));
        }
        kernel.write_all(&b).unwrap();
        drop(kernel);
        let mut got = Vec::new();
        let mut emit = |s: &Sample, ms: u64| {
            got.push((sample_event("X", s, ms)["buttons"].clone(), ms));
            true
        };
        stream(&node, &mut xpad_axes(), &AtomicBool::new(false), &mut emit, &mut |_| {});
        assert_eq!(got[1..], [(json!(["A"]), 5000), (json!(["Up"]), 5012)]);
    }

    /// After dropped events the positions are read again instead of staying stale.
    #[test]
    fn syn_dropped_resyncs_the_axes() {
        let (node, mut kernel) = UnixStream::pair().unwrap();
        node.set_nonblocking(true).unwrap();
        kernel.write_all(&record(EV_SYN, SYN_DROPPED, 0)).unwrap();
        drop(kernel);
        let mut resyncs = 0;
        let stop = AtomicBool::new(false);
        stream(&node, &mut xpad_axes(), &stop, &mut |_, _| true, &mut |a| {
            resyncs += 1;
            a.values[4] = 255;
        });
        assert_eq!(resyncs, 1);
    }

    fn recorded(name: &str) -> Vec<u8> {
        let lines = include_str!("../../proto/tests/fixtures/dinput-reports.txt").lines();
        let hex = lines.filter_map(|l| l.split_once('\t')).find(|(n, _)| *n == name).expect(name).1;
        (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect()
    }

    /// The events for these reports, each read on its own as from hidraw, and how the stream ended.
    fn events(names: &[&str], motion: bool) -> (Vec<Value>, End) {
        let (node, kernel) = UnixDatagram::pair().unwrap();
        node.set_nonblocking(true).unwrap();
        names.iter().for_each(|n| _ = kernel.send(&recorded(n)).unwrap());
        kernel.send(&[]).unwrap(); // reads as the end
        let mut got = Vec::new();
        let end = stream_reports(&node, motion, &AtomicBool::new(false), &mut |s, ms| {
            got.push(sample_event("X", s, ms));
            true
        });
        (got, end)
    }

    /// Only D-input mode has the four extra buttons under names of their own; a client must not see them as
    /// others, and a tap must not get lost between two samples.
    #[test]
    fn dinput_reports_arrive_as_samples_with_the_extra_buttons() {
        let names = ["rest", "P1", "rest", "P2", "L4", "R4", "Up+Right", "LB"];
        let (got, end) = events(&names, false);
        let buttons: Vec<&Value> = got.iter().map(|e| &e["buttons"]).collect();
        let want = [json!([]), json!(["P1"]), json!([]), json!(["P2"]), json!(["L4"]), json!(["R4"])];
        assert_eq!(buttons[..6], want.each_ref()[..]);
        assert_eq!(buttons[6..], [&json!(["Up", "Right"]), &json!(["LB"])]);
        assert_eq!(end, End::Gone);
        assert_eq!((&got[0]["left"], &got[0]["lt"]), (&json!([0.0, 0.0]), &json!(0.0)));
        assert!(got[0]["ms"].as_u64().unwrap() > 0);
        assert!(got.iter().all(|e| e.get("motion").is_none()), "not asked for");
        assert_eq!(events(&["RT"], false).0[0]["rt"], 1.0);
        assert_eq!(events(&["right stick right"], false).0[0]["right"], json!([1.0, 0.078]));
    }

    /// Noise changes the motion in every report: it goes out with ~30 samples per second, not 1000.
    #[test]
    fn motion_comes_on_request_and_is_rate_limited() {
        let (got, _) = events(&["rest", "turned right", "top edge down"], true);
        assert_eq!(got.len(), 1);
        let up = got[0]["motion"]["accel"][1].as_f64().unwrap();
        assert!((up - 1.0).abs() < 0.05, "{}", got[0]);
        assert_eq!(got[0]["motion"]["gyro"].as_array().unwrap().len(), 3);
    }

    /// The node must be closed as soon as nobody looks: 1000 reports per second flow while it is open.
    #[test]
    fn a_dinput_stream_stops_with_its_client() {
        let (node, kernel) = UnixDatagram::pair().unwrap();
        for n in ["A", "B"] {
            kernel.send(&recorded(n)).unwrap();
        }
        let mut sent = 0;
        let end = stream_reports(&node, false, &AtomicBool::new(false), &mut |_, _| {
            sent += 1;
            false
        });
        assert_eq!((end, sent), (End::Stopped, 1));
        assert_eq!(stream_reports(&node, false, &AtomicBool::new(true), &mut |_, _| true), End::Stopped);
    }
}
