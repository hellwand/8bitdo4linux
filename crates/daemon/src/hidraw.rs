//! Finding and talking to hidraw nodes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

/// What sysfs tells about one hidraw node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidrawInfo {
    pub node: PathBuf,
    /// Canonical sysfs path of the hid device (`…/<usb>:<cfg>.<if>/0003:VID:PID.N`).
    pub sysdev: PathBuf,
    pub bus: u16,
    pub vid: u16,
    pub pid: u16,
    pub uniq: String,
    /// First bytes of the report descriptor.
    pub rdesc_head: [u8; 8],
}

/// Parses `HID_ID=0003:00002DC8:0000310B` and `HID_UNIQ=` out of a hid device's uevent.
pub fn parse_uevent(uevent: &str) -> Option<(u16, u16, u16, String)> {
    let mut id = None;
    let mut uniq = String::new();
    for line in uevent.lines() {
        if let Some(v) = line.strip_prefix("HID_ID=") {
            let mut p = v.split(':').map(|x| u32::from_str_radix(x, 16).ok());
            id = Some((p.next()??, p.next()??, p.next()??));
        } else if let Some(v) = line.strip_prefix("HID_UNIQ=") {
            uniq = v.trim().to_string();
        }
    }
    let (bus, vid, pid) = id?;
    Some((u16::try_from(bus).ok()?, u16::try_from(vid).ok()?, u16::try_from(pid).ok()?, uniq))
}

const CLASS: &str = "/sys/class/hidraw";

pub fn scan() -> Vec<HidrawInfo> {
    scan_in(Path::new(CLASS))
}

pub fn scan_in(root: &Path) -> Vec<HidrawInfo> {
    let Ok(dir) = fs::read_dir(root) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        let name = entry.file_name();
        let dev = entry.path().join("device");
        let Ok(uevent) = fs::read_to_string(dev.join("uevent")) else { continue };
        let Some((bus, vid, pid, uniq)) = parse_uevent(&uevent) else { continue };
        let mut rdesc_head = [0u8; 8];
        let Ok(mut f) = File::open(dev.join("report_descriptor")) else { continue };
        if f.read_exact(&mut rdesc_head).is_err() {
            continue;
        }
        let sysdev = fs::canonicalize(&dev).unwrap_or(dev);
        out.push(HidrawInfo { node: Path::new("/dev").join(name), sysdev, bus, vid, pid, uniq, rdesc_head });
    }
    out.sort_by(|a, b| a.node.cmp(&b.node));
    out
}

/// For commands: only if `node` still belongs to the hid device `sysdev` that a scan found there. The
/// number of a node that is gone is used again, maybe for a device that must not get any command.
pub fn open(node: &Path, sysdev: &Path) -> io::Result<File> {
    open_in(Path::new(CLASS), node, sysdev)
}

fn open_in(root: &Path, node: &Path, sysdev: &Path) -> io::Result<File> {
    let file = OpenOptions::new().read(true).write(true).open(node)?;
    // After opening: a hid device never comes back under its old path, so the file is of this one too.
    let now = fs::canonicalize(root.join(node.file_name().unwrap_or_default()).join("device"))?;
    if now != sysdev {
        return Err(io::Error::other("another device has this node now"));
    }
    Ok(file)
}

/// Only for reading: a write to this file fails.
pub fn open_to_read(node: &Path) -> io::Result<File> {
    File::open(node)
}

/// Sends `request`, then waits up to `timeout` for a report accepted by `accept`. Other
/// reports (stale replies, input) are skipped. `Ok(None)` means no matching reply.
pub fn query<T>(
    file: &mut File,
    request: &[u8],
    timeout: Duration,
    accept: impl FnMut(&[u8]) -> Option<T>,
) -> io::Result<Option<T>> {
    file.write_all(request)?;
    receive(file, timeout, accept)
}

/// The second half of [`query`], for reports that come without being asked for.
pub fn receive<T>(
    file: &mut File,
    timeout: Duration,
    mut accept: impl FnMut(&[u8]) -> Option<T>,
) -> io::Result<Option<T>> {
    let deadline = Instant::now() + timeout;
    let mut buf = [0u8; 64];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        let ms = u16::try_from(left.as_millis().max(1)).unwrap_or(u16::MAX);
        let mut fds = [PollFd::new(file.as_fd(), PollFlags::POLLIN)];
        if poll(&mut fds, PollTimeout::from(ms)).map_err(io::Error::from)? == 0 {
            return Ok(None);
        }
        let n = file.read(&mut buf)?;
        if let Some(v) = accept(&buf[..n]) {
            return Ok(Some(v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Verbatim from the real dongle: the same vendor/product as the cable, bus USB.
    #[test]
    fn parses_real_uevent() {
        let u = "DRIVER=hid-generic\nHID_ID=0003:00002DC8:0000310B\nHID_NAME=8BitDo 8BitDo Ultimate 2 Wireless Controller for PC\nHID_PHYS=usb-0000:76:00.0-2.4.3/input2\nHID_UNIQ=A1B2C3D4E5\n";
        assert_eq!(parse_uevent(u), Some((3, 0x2dc8, 0x310b, "A1B2C3D4E5".into())));
    }

    /// Why: between two scans a node can go to another device, e.g. to the same controller in D-input mode.
    #[test]
    fn a_node_is_opened_for_commands_only_for_the_device_found_there() {
        let root = std::env::temp_dir().join(format!("8bitdo4linux-reused-node-{}", std::process::id()));
        let class = root.join("class/hidraw5");
        for dir in ["a.1", "a.2", "class/hidraw5"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let root = fs::canonicalize(&root).unwrap();
        let (node, old, new) = (root.join("hidraw5"), root.join("a.1"), root.join("a.2"));
        fs::write(&node, "").unwrap();
        let open = || open_in(&root.join("class"), &node, &old);
        std::os::unix::fs::symlink(&old, class.join("device")).unwrap();
        let same = open();
        fs::remove_file(class.join("device")).unwrap();
        let gone = open();
        std::os::unix::fs::symlink(&new, class.join("device")).unwrap();
        let reused = open();
        fs::remove_dir_all(&root).unwrap();
        assert!(same.is_ok() && gone.is_err());
        assert_eq!(reused.unwrap_err().to_string(), "another device has this node now");
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_uevent("HID_ID=zz:1:2\n"), None);
        assert_eq!(parse_uevent("nothing\n"), None);
    }
}
