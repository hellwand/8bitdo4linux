//! Brings a controller out of its bootloader: `firmware recover`.
//!
//! With a file, the bootloader itself does what can break the controller: the running bank is never written from here.
//! First the record is erased, so that no update of before is installed over the repair. Then the image goes into the
//! bank for updates and all of it is read back, and only then a new record is written, which the bootloader follows at
//! the next start, as after a normal update. An interruption before that changes nothing about what runs, and one after
//! it is repeated by the bootloader, so the way out is always the same: into the bootloader, and the same command again.
//!
//! In between the controller must not be started without LB and RB. With a damaged running bank and no record the
//! bootloader may read flash for hours, or start the damaged firmware if the other bank is right.

use super::*;

use eightbitdo_proto::update::{ENTER, boot};

const CONTROLLER: Target = Target::ControllerOnCable;
/// Where the running firmware may be damaged, see above.
const NOT_BEFORE: &str = "Do not start it without LB and RB before that";
/// The bootloader compares only the version of the second chip, so one that is half written stays so.
const OTHER_VERSION: &str = "If it still does not start with the same version: the chip for sticks, triggers and lights is \
                             only written if the version changes, so give this command 8BitDo's file of the other version \
                             first, and then the one that you want";

/// `firmware recover`.
#[derive(Debug, Clone, PartialEq)]
pub struct Recover {
    /// The content of the file, checked here. `None`: only leave the bootloader.
    pub file: Option<Vec<u8>>,
    /// Without it this only looks.
    pub confirm: bool,
}

type File<'a> = (&'a UpdateFile, boot::Recovery);

struct Found<'a> {
    file: Option<File<'a>>,
    node: Node,
    t: Box<dyn Transport>,
    /// See [`read_running`], here read byte by byte.
    before: Sums,
    /// The version of what is in the running bank, if it is a known original.
    original: Option<u16>,
    /// An update of before waits.
    waiting: bool,
}

fn read(t: &mut dyn Transport, requests: &[Request]) -> Result<Vec<u8>, Trouble> {
    let mut all = Vec::new();
    for r in requests {
        all.extend_from_slice(firmware::parse_read(&ask(t, r, TRIES)?).ok_or(Trouble::NoReply)?);
    }
    Ok(all)
}

/// `originals`: see [`boot::originals`].
fn look<'a>(
    checks: &mut Checks,
    bus: &mut dyn Bus,
    file: Option<Result<&'a UpdateFile, FileError>>,
    originals: &[(u16, Sums)],
    sink: &mut Sink,
) -> Option<Found<'a>> {
    let file = match file.map(|f| f.map(|f| (f, boot::Recovery::new(f)))) {
        None => None,
        Some(Ok((f, Some(r)))) => {
            checks.to = Some(f.version());
            let to = firmware_string(f.version());
            checks.add("file", true, format!("8BitDo's original firmware {to} for the controller"));
            Some((f, r))
        }
        Some(Ok((_, None))) => {
            checks.add("file", false, "this file is for the dongle, and only a controller can be repaired like this");
            return None;
        }
        Some(Err(e)) => {
            checks.add("file", false, e.to_string());
            return None;
        }
    };
    let (mut nodes, others): (Vec<_>, Vec<_>) = bus.nodes().into_iter().partition(|n| n.kind == Kind::Bootloader);
    // After the restart another controller would be taken for this one.
    let text = match (nodes.len(), others.iter().any(|n| n.kind == Kind::Config)) {
        (1, false) => None,
        (0, _) => Some(format!("no controller is in its bootloader. To get it there: {ENTER}")),
        _ => Some("more than one device is connected: unplug the dongle and every other controller".to_owned()),
    };
    if let Some(text) = text {
        checks.add("device", false, text);
        return None;
    }
    let node = nodes.remove(0);
    let mut t = match bus.open(&node) {
        Ok(t) => t,
        Err(e) => {
            checks.add("device", false, e);
            return None;
        }
    };
    match look_inside(checks, &mut *t, file.as_ref(), originals, sink) {
        Ok(Some((before, original, waiting))) => Some(Found { file, node, t, before, original, waiting }),
        Ok(None) => None,
        Err(e) => {
            let start = format!(
                "If the controller worked before it came into its bootloader, you can also just start it: {}",
                leave_bootloader(CONTROLLER)
            );
            let text = format!(
                "the device in the bootloader could not be read: {e}. Nothing was changed in it. {}. {start}",
                again()
            );
            checks.add("reading", false, text);
            None
        }
    }
}

/// The checks of the device, with the end of [`Found`]. `None`: it is no controller. All of it reads only.
fn look_inside(
    checks: &mut Checks,
    t: &mut dyn Transport,
    file: Option<&File>,
    originals: &[(u16, Sums)],
    sink: &mut Sink,
) -> Result<Option<(Sums, Option<u16>, bool)>, Trouble> {
    let product = boot::parse_product(&ask(t, &boot::product(), TRIES)?).ok_or(Trouble::NoReply)?;
    if product != CONTROLLER.pid() {
        let text = if product == Target::Dongle.pid() {
            "this is a dongle, and only a controller can be repaired like this. Nothing was changed in it: unplug it and plug \
             it in again"
        } else {
            "this is neither the controller nor the dongle that this tool knows. Nothing was changed in it"
        };
        checks.add("product", false, text);
        return Ok(None);
    }
    checks.target = Some(CONTROLLER);
    checks.add("product", true, "a controller is in its bootloader");

    let record = boot::read_record();
    let record = read(t, &record)?;
    let waiting = Record::parse([&record, &[]]).is_some_and(|r| r.is_waiting());
    let (ok, text) = match (waiting, file) {
        (false, _) => (true, "none is waiting to be installed"),
        (true, Some(_)) => (true, "one from before is waiting; it is thrown away first"),
        (true, None) => (
            false,
            "an update is waiting in the controller, and is installed when it leaves the bootloader. Nobody knows whether \
             it is complete, so give this command 8BitDo's file, which replaces it",
        ),
    };
    checks.add("no other update", ok, text);

    let blocks = boot::read_running();
    let mut before = Sums::new();
    for (i, reads) in blocks.iter().enumerate() {
        let data = read(t, reads)?;
        before.push((crc16_modbus(&data), data.iter().map(|&b| u32::from(b)).sum()));
        sink("check", i + 1, blocks.len());
    }
    let original = originals.iter().find(|(_, sums)| *sums == before).map(|(version, _)| *version);
    checks.from = original;
    let is = original.map(firmware_string);
    let text = match (is, file) {
        (Some(is), Some((f, _))) if original == Some(f.version()) => format!(
            "the installed firmware is 8BitDo's {is}, the same as the file. The chip for sticks, triggers and lights is only \
             written if the version changes: if that is what does not work, install the other version first"
        ),
        (Some(is), _) => format!("the installed firmware is 8BitDo's {is}"),
        (None, Some(_)) => "the installed firmware is damaged or not a known original; it is replaced".into(),
        (None, None) => format!(
            "the installed firmware is damaged or not a known original of 8BitDo. Give this command 8BitDo's file to \
             replace it. If you know that it works: {}",
            leave_bootloader(CONTROLLER)
        ),
    };
    checks.add("installed firmware", original.is_some() || file.is_some(), text);
    Ok(Some((before, original, waiting)))
}

/// Looks at the controller that is in its bootloader, and with `confirm` installs `file` or, without one, only leaves.
pub fn recover(
    bus: &mut dyn Bus,
    file: Option<Result<&UpdateFile, FileError>>,
    confirm: bool,
    originals: &[(u16, Sums)],
    gate: &Gate,
    sink: &mut Sink,
) -> Result<Value, OpError> {
    let sink: &mut Sink = &mut percents(sink);
    let mut checks = Checks::default();
    let found = look(&mut checks, bus, file, originals, sink);
    conclude("recover", checks, confirm, found, |mut f| match f.file.take() {
        Some(file) => repair(bus, f, file, gate, sink),
        None => leave(bus, f, gate, sink),
    })
}

/// What to do after any end before the record is complete.
fn again() -> String {
    format!("Run the same command again. If it does not find the controller: {ENTER}, and run it again")
}

/// Erases the sector and writes all of it.
fn write(t: &mut dyn Transport, part: &boot::Part, on: &mut dyn FnMut() -> Result<(), Stop>) -> Result<(), Stop> {
    ask(t, &part.erase, TRIES)?;
    for w in &part.writes {
        on()?;
        ask(t, w, TRIES)?;
    }
    Ok(())
}

/// Erases the record, and brings the image into the bank for updates and reads all of it back.
fn fill(
    t: &mut dyn Transport,
    r: &boot::Recovery,
    waiting: &mut bool,
    gate: &Gate,
    sink: &mut Sink,
) -> Result<(), Stop> {
    let go_on = || if gate.is_cancelled() { Err(Stop::Cancelled) } else { Ok(()) };
    go_on()?;
    for _ in 0..TRIES {
        ask(t, &r.record.erase, TRIES)?;
        *waiting = read(t, &r.record.reads)?.iter().any(|b| *b != 0xFF);
        if !*waiting {
            break;
        }
    }
    if *waiting {
        return Err(Stop::Differs);
    }
    // The first block goes first and comes last: until all is there the bank is not right, and the bootloader starts no
    // damaged firmware because of it.
    if let Some(first) = r.blocks.first() {
        ask(t, &first.erase, TRIES)?;
    }
    let total = r.blocks.iter().map(|b| b.writes.len()).sum();
    let mut done = 0;
    for b in r.blocks.iter().rev() {
        go_on()?;
        write(t, b, &mut || {
            done += 1;
            sink("transfer", done, total);
            go_on()
        })?;
    }
    for (i, b) in r.blocks.iter().rev().enumerate() {
        go_on()?;
        if read(t, &b.reads)? != b.data {
            write(t, b, &mut || Ok(()))?;
            if read(t, &b.reads)? != b.data {
                return Err(Stop::Differs);
            }
        }
        sink("verify", i + 1, r.blocks.len());
    }
    go_on()
}

/// Writes the record until it reads back right.
fn write_record(t: &mut dyn Transport, record: &boot::Part) -> Result<(), Stop> {
    for _ in 0..TRIES {
        write(t, record, &mut || Ok(()))?;
        if read(t, &record.reads)? == record.data {
            return Ok(());
        }
    }
    Err(Stop::Differs)
}

fn repair(bus: &mut dyn Bus, f: Found, (file, recovery): File, gate: &Gate, sink: &mut Sink) -> End {
    let Found { node, mut t, before, original, mut waiting, .. } = f;
    let filled = fill(&mut *t, &recovery, &mut waiting, gate, sink);
    let why = |stop| match stop {
        Stop::Cancelled => "cancelled".to_owned(),
        Stop::Trouble(e) => e.to_string(),
        Stop::Differs => "the controller does not hold what was written".to_owned(),
    };
    let filled = match filled {
        Ok(()) if !gate.no_return() => Err(Stop::Cancelled),
        filled => filled,
    };
    if let Err(stop) = filled {
        let state = if matches!(stop, Stop::Cancelled) { "cancelled" } else { "stopped" };
        let old =
            if waiting { "An update from before may still wait in it and is installed when it starts. " } else { "" };
        // Without a file it does not leave the bootloader while an update waits.
        let start = original.filter(|_| !waiting).map_or_else(
            || NOT_BEFORE.to_owned(),
            |v| {
                format!(
                    "Or let it start its old firmware {} with \"8bitdo4linux firmware recover --confirm\", without a file",
                    firmware_string(v)
                )
            },
        );
        let text = format!(
            "nothing was installed: {}. The firmware that was in the controller is unchanged. {old}{}. {start}",
            why(stop),
            again()
        );
        return end(state, text);
    }
    sink("installing", 0, 0);
    if let Err(stop) = write_record(&mut *t, &recovery.record) {
        let mut text = format!(
            "the new firmware is completely in the controller, but it is not known whether it will be installed: {}. {}",
            why(stop),
            again()
        );
        if original.is_none() {
            text = format!("{text}. {NOT_BEFORE}");
        }
        return end("unclear", text);
    }
    // Without an answer it is restarting already.
    _ = ask(&mut *t, &boot::leave(), 1);
    drop(t);
    sink("restarting", 0, 0);
    let e = after(bus, file, &node, (&before, original.is_some()), true, sink);
    match e.state {
        // Mostly because of the buttons, and then it needs no restart by hand, which nobody here has tried.
        "bootloader" => end(
            "bootloader",
            format!(
                "the controller is still in its bootloader. The new firmware is completely in it, but may not be installed \
                 yet. Let go of LB and RB, leave the cable in, and run the same command again. If that ends like this \
                 again: {}. {}",
                leave_bootloader(CONTROLLER),
                update::RESCUE
            ),
        ),
        "unknown" if original == Some(file.version()) => end("unknown", format!("{} {OTHER_VERSION}", e.text)),
        _ => e,
    }
}

/// Only leaves. What starts then is a known original, and no update is waiting.
fn leave(bus: &mut dyn Bus, f: Found, gate: &Gate, sink: &mut Sink) -> End {
    let Found { node, mut t, before, original, .. } = f;
    let version = original.unwrap_or_default();
    if !gate.no_return() {
        return end("cancelled", format!("cancelled; the controller is still in its bootloader. {}", again()));
    }
    _ = ask(&mut *t, &boot::leave(), 1);
    drop(t);
    sink("restarting", 0, 0);
    let is = firmware_string(version);
    match come_back(bus, (CONTROLLER, version), &node, sink) {
        Some(b) if b.running == before && b.chip => {
            let text = format!("the controller has left its bootloader and runs 8BitDo's firmware {is}{}", dark(&b));
            end("left", text)
        }
        Some(b) if b.running == before => end(
            "left_incomplete",
            format!(
                "the controller has left its bootloader and runs 8BitDo's firmware {is}, but the chip for sticks, triggers \
                 and lights does not answer. Restart the controller; if that does not help, install the other version and \
                 then this one again"
            ),
        ),
        Some(_) => end("unclear", format!("a controller is there, but not with the firmware of before: {COMPARE}")),
        None if bus.nodes().iter().any(|n| n.kind == Kind::Bootloader) => end(
            "bootloader",
            "the controller is still in its bootloader, and nothing was changed in it. Let go of LB and RB, and run the \
             same command again. If that does not help, give it 8BitDo's file",
        ),
        None => end(
            "unknown",
            format!(
                "the controller did not come back within {} seconds. Nothing was changed in it. Restart it: {}. {} \
                 {OTHER_VERSION}",
                RETURN_WAIT.as_secs(),
                restart_how(CONTROLLER),
                update::RESCUE
            ),
        ),
    }
}

#[cfg(test)]
mod tests;
