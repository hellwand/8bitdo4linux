//! Keeps the controller's own input devices (gamepad, keyboard/mouse) open and drained.
//!
//! The Ultimate 2 dongle sends every vendor reply only after its gamepad (EP 0x84) and
//! keyboard/mouse (EP 0x82) IN endpoints are empty, and waits for that without a timeout. The
//! kernel reads those endpoints only while some process has the matching evdev node open. With
//! no game running, the first vendor command therefore hangs the dongle; its watchdog resets it
//! after about 3 s, the controller loses the link and powers off. Holding the nodes open keeps
//! the endpoints drained. Several readers of an evdev node do not disturb each other (no grab).

use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::fd::AsFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

/// The USB device directory of a hid device: `…/1-2.4.3/1-2.4.3:1.2/0003:2DC8:310B.004A`.
pub fn usb_device_of(hid_sysdev: &Path) -> Option<&Path> {
    hid_sysdev.parent()?.parent()
}

fn children(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).collect()).unwrap_or_default()
}

fn name_starts(p: &Path, prefix: &str) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(prefix))
}

/// `event*` names under `<iface>/input/input*/` and `<iface>/<hid>/input/input*/` of every
/// interface (`<usb>:<cfg>.<n>`) of the USB device.
pub fn event_nodes(usb_dev: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for iface in children(usb_dev)
        .into_iter()
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.contains(':')))
    {
        let mut parents = vec![iface.clone()];
        parents.extend(children(&iface));
        for parent in parents {
            for input in children(&parent.join("input")).into_iter().filter(|p| name_starts(p, "input")) {
                for ev in children(&input).into_iter().filter(|p| name_starts(p, "event")) {
                    if let Some(n) = ev.file_name().and_then(|n| n.to_str()) {
                        out.push(n.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Opens every evdev node of the USB device behind `hid_sysdev`: the files and the errors.
fn open_nodes(hid_sysdev: &Path) -> (Vec<File>, Vec<String>) {
    let Some(usb) = usb_device_of(hid_sysdev) else { return (Vec::new(), vec!["no USB device found".into()]) };
    let (mut files, mut errors) = (Vec::new(), Vec::new());
    for n in event_nodes(usb) {
        let path = Path::new("/dev/input").join(&n);
        match OpenOptions::new().read(true).custom_flags(nix::libc::O_NONBLOCK).open(&path) {
            Ok(f) => files.push(f),
            Err(e) => errors.push(format!("{}: {e}", path.display())),
        }
    }
    (files, errors)
}

fn start_drain(files: Vec<File>) -> usize {
    let n = files.len();
    if n > 0 {
        let _ = std::thread::Builder::new().name("evdev-drain".into()).spawn(move || drain(files));
    }
    n
}

/// Opens the evdev nodes of the USB device behind `hid_sysdev` and drains them in a thread that
/// ends when the device goes away. Returns how many nodes are held.
pub fn hold(hid_sysdev: &Path) -> usize {
    let (files, errors) = open_nodes(hid_sysdev);
    errors.iter().for_each(|e| eprintln!("8bitdo4linux: cannot hold {e}"));
    start_drain(files)
}

/// Like [`hold`], but all or nothing: for one-shot commands without the daemon, which must not
/// talk to the controller unless every endpoint is drained (see the module comment).
pub fn hold_all(hid_sysdev: &Path) -> Result<usize, String> {
    let (files, errors) = open_nodes(hid_sysdev);
    if !errors.is_empty() || files.is_empty() {
        let why = if errors.is_empty() { "no input nodes found".to_string() } else { errors.join("; ") };
        return Err(why);
    }
    Ok(start_drain(files))
}

fn drain(mut files: Vec<File>) {
    let mut buf = [0u8; 4096];
    while !files.is_empty() {
        let revents: Vec<PollFlags> = {
            let mut fds: Vec<PollFd> = files.iter().map(|f| PollFd::new(f.as_fd(), PollFlags::POLLIN)).collect();
            if poll(&mut fds, PollTimeout::from(1000u16)).is_err() {
                return;
            }
            fds.iter().map(|f| f.revents().unwrap_or(PollFlags::empty())).collect()
        };
        let mut gone = vec![false; files.len()];
        for (i, r) in revents.iter().enumerate() {
            if r.intersects(PollFlags::POLLERR | PollFlags::POLLHUP | PollFlags::POLLNVAL) {
                gone[i] = true;
            } else if r.contains(PollFlags::POLLIN) {
                loop {
                    match files[i].read(&mut buf) {
                        Ok(0) => {
                            gone[i] = true;
                            break;
                        }
                        Ok(_) => {}
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(_) => {
                            gone[i] = true;
                            break;
                        }
                    }
                }
            }
        }
        let mut i = 0;
        files.retain(|_| {
            let keep = !gone[i];
            i += 1;
            keep
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real layout: xpad on interface 0 (input directly below the interface), keyboard and
    /// mouse on interface 1 (below the hid device). Both must be held, or the dongle can hang.
    #[test]
    fn finds_gamepad_and_keyboard_nodes_of_all_interfaces() {
        let root = std::env::temp_dir().join(format!("8b4l-evdev-{}", std::process::id()));
        let usb = root.join("1-2.4.3");
        for p in [
            "1-2.4.3:1.0/input/input132/event29",
            "1-2.4.3:1.1/0003:2DC8:310B.0069/input/input133/event30",
            "1-2.4.3:1.1/0003:2DC8:310B.0069/input/input134/event31",
            "1-2.4.3:1.2/0003:2DC8:310B.006A/hidraw/hidraw13",
            "power",
        ] {
            fs::create_dir_all(usb.join(p)).unwrap();
        }
        let hid = usb.join("1-2.4.3:1.2/0003:2DC8:310B.006A");
        assert_eq!(usb_device_of(&hid), Some(usb.as_path()));
        assert_eq!(event_nodes(&usb), ["event29", "event30", "event31"]);
        fs::remove_dir_all(&root).unwrap();
    }
}
