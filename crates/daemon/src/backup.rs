//! `backup` and `restore`: the whole controller in one file. What is in it and the order of the writes are
//! in `eightbitdo_proto::backup`, which the app uses too.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use clap::Args;
use eightbitdo_proto::backup::{Backup, Restore, Store, quoted};
use eightbitdo_proto::kept::{Kept, Reading, any_endless};
use eightbitdo_proto::profile::{LedEffect, STOP_ENDLESS};
use eightbitdo_proto::rings;
use nix::errno::Errno;
use nix::fcntl::{AT_FDCWD, RenameFlags, renameat2};

use crate::cli::request;

const NEED_24G: &str = "macros can only be read and saved while the switch on the controller is at 2.4G";

#[derive(Args)]
pub struct BackupArgs {
    /// The file to write; an existing one is never replaced
    file: PathBuf,
    /// Controller id (only needed with several controllers)
    #[arg(long)]
    device: Option<String>,
}

#[derive(Args)]
pub struct RestoreArgs {
    /// A file written by `backup` or by the app
    file: PathBuf,
    /// Only show what would change
    #[arg(long, conflicts_with = "confirm")]
    dry_run: bool,
    /// Replace what is on the controller
    #[arg(long)]
    confirm: bool,
    /// Also if the backup is of the profiles for the other position of the controller's switch (2.4 GHz or
    /// Bluetooth)
    #[arg(long)]
    other_store: bool,
    /// Do not save what is on the controller first
    #[arg(long)]
    no_copy: bool,
    /// Controller id (only needed with several controllers)
    #[arg(long)]
    device: Option<String>,
}

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

/// Reads all that belongs into a backup. Also returns the id of the controller, for all that follows: without
/// one the daemon takes whichever is there. And whether a macro on it repeats without end.
fn read(socket: &Path, device: Option<&str>) -> Result<(Backup, String, bool), String> {
    let status = request(socket, args(&["status"]), None, false)?;
    let all = status["devices"].as_array().map_or(&[][..], Vec::as_slice);
    let d = match (device, all) {
        (Some(id), _) => all.iter().find(|d| d["id"] == id).ok_or(format!("no controller {id}"))?,
        (None, [one]) => one,
        (None, []) => return Err("no 8BitDo controller found".into()),
        (None, _) => return Err("several controllers are connected; choose one with --device".into()),
    };
    let id = d["id"].as_str().ok_or("the controller has no id")?;
    let call = |a| request(socket, a, Some(id), true);
    let all = call(args(&["profile", "get", "all"]))?;
    let reading = Reading::start(&all, None)?;
    let steps = reading.commands().into_iter().map(call).collect::<Result<Vec<_>, _>>()?;
    let contents = reading.finish(&steps)?;
    let led = call(args(&["settings", "led", "get"]))?;
    let model = d["model"].as_str().unwrap_or_default();
    let b = Backup::new(contents, &led, model, d["firmware"].as_str(), SystemTime::now())?;
    Ok((b, id.to_owned(), any_endless(&all)))
}

/// Writes a new file: all of it or nothing, and never over another one.
fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let mut part = path.as_os_str().to_owned();
    part.push(format!(".part-{}", std::process::id()));
    let write = || {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&part)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        match renameat2(AT_FDCWD, part.as_os_str(), AT_FDCWD, path, RenameFlags::RENAME_NOREPLACE) {
            // Some network drives cannot do that. Then the name is taken first, only now that all is written.
            Err(Errno::EINVAL | Errno::ENOSYS | Errno::EOPNOTSUPP) => {
                OpenOptions::new().write(true).create_new(true).open(path)?;
                fs::rename(&part, path).inspect_err(|_| _ = fs::remove_file(path))
            }
            r => r.map_err(io::Error::from),
        }
    };
    write().inspect_err(|_| _ = fs::remove_file(&part))
}

fn with_path(path: &Path) -> impl Fn(io::Error) -> String {
    move |e| match e.kind() {
        io::ErrorKind::AlreadyExists => format!("{} exists already; choose another name", path.display()),
        _ => format!("{}: {e}", path.display()),
    }
}

fn describe(slot: Option<&Kept>) -> String {
    let Some(k) = slot else { return "(empty)".into() };
    match k.slot.macros.used().len() {
        0 => quoted(&k.slot),
        1 => format!("{} with 1 macro", quoted(&k.slot)),
        n => format!("{} with {n} macros", quoted(&k.slot)),
    }
}

fn active_text(active: Option<usize>) -> String {
    active.map_or_else(|| "none".into(), |n| format!("slot {n}"))
}

fn led_text(led: LedEffect) -> String {
    match led {
        led if rings::is_ours(led) => "ring light".into(),
        LedEffect::Other(n) => format!("unknown ({n})"),
        led => format!("{led:?}"),
    }
}

/// Says which macros a backup lacks, and why.
fn warn_missing(b: &Backup) {
    for (slot, name) in b.missing() {
        eprintln!("warning: macro {name:?} of slot {slot} is NOT in the file");
    }
    if !b.missing().is_empty() {
        match b.store {
            Store::Bluetooth => eprintln!("{NEED_24G}"),
            Store::Radio => eprintln!("saving it to the controller was interrupted, so its steps are not there"),
        }
    }
}

pub fn backup(socket: &Path, a: BackupArgs) -> Result<(), String> {
    if a.file.symlink_metadata().is_ok() {
        return Err(with_path(&a.file)(io::ErrorKind::AlreadyExists.into()));
    }
    let (b, ..) = read(socket, a.device.as_deref())?;
    b.check().map_err(|e| format!("nothing was saved, because this could not be restored: {e}"))?;
    write_new(&a.file, &b.to_text()).map_err(with_path(&a.file))?;
    println!("saved the profiles for {} to {}", b.store.text(), a.file.display());
    for (n, s) in b.slots.iter().enumerate() {
        println!("  slot {n}: {}", describe(s.as_ref()));
    }
    println!("  active: {}   LED effect: {}", active_text(b.active), led_text(b.led));
    if let LedEffect::Other(_) = b.led {
        println!("  this LED effect is not in the file: restoring it sets the effect to Off");
    }
    println!("not in the file: pairings, calibration, and the profiles for the other position of the switch");
    warn_missing(&b);
    Ok(())
}

/// Where the state before a restore is kept.
fn copies() -> Result<PathBuf, String> {
    let absolute = |k| std::env::var_os(k).map(PathBuf::from).filter(|p| p.is_absolute());
    let data = absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|h| h.join(".local/share")));
    let dir = data.ok_or("neither XDG_DATA_HOME nor HOME is set")?.join("8bitdo4linux/backups");
    fs::create_dir_all(&dir).map_err(with_path(&dir))?;
    Ok(dir)
}

/// Saves what the controller holds before it is replaced.
fn keep_copy(now: &Backup) -> Result<PathBuf, String> {
    now.check()?;
    let time = now.saved.trim_end_matches(" UTC").replace(' ', "-").replace(':', "");
    let dir = copies()?;
    for n in 1.. {
        let number = if n == 1 { String::new() } else { format!("-{n}") };
        let path = dir.join(format!("before-restore-{time}{number}.json"));
        match write_new(&path, &now.to_text()) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            r => return r.map(|()| path.clone()).map_err(with_path(&path)),
        }
    }
    unreachable!("there is always a free number")
}

pub fn restore(socket: &Path, a: RestoreArgs) -> Result<(), String> {
    let file = File::open(&a.file).map_err(with_path(&a.file))?;
    let file = Backup::read(file).map_err(|e| format!("{}: {e}", a.file.display()))?;
    let (now, device, endless) = read(socket, a.device.as_deref())?;
    let plan = Restore::new(&now, &file)?;
    show(&now, &file, &plan);
    if endless && plan.changed.contains(&true) {
        println!("{STOP_ENDLESS}");
    }
    let other = now.store != file.store;
    if other {
        println!(
            "The backup is of the profiles for {}, but the switch on the controller is at the one for {}.",
            file.store.text(),
            now.store.text()
        );
    }
    if a.dry_run {
        return Ok(());
    }
    if other && !a.other_store {
        return Err("nothing changed; move the switch, or add --other-store to replace those profiles".into());
    }
    if !a.confirm {
        return Err("nothing changed; add --confirm to replace what is on the controller".into());
    }
    let lost = (0..now.slots.len()).any(|n| plan.changed[n] && now.slots[n].is_some());
    if lost && !a.no_copy {
        let path = keep_copy(&now).map_err(|e| {
            format!("nothing changed, because no copy of the controller could be saved (--no-copy does without): {e}")
        })?;
        println!("what was on the controller is in {}", path.display());
        warn_missing(&now);
    }
    let (mut replies, mut error) = (Vec::new(), None);
    for c in plan.commands() {
        match request(socket, c.clone(), Some(&device), true) {
            Ok(v) => replies.push(Some(v)),
            Err(e) => {
                replies.push(None);
                error = Some(e);
                break;
            }
        }
    }
    let o = plan.outcome(&replies.iter().map(Option::as_ref).collect::<Vec<_>>());
    if o.complete {
        match plan.left_out_count() {
            0 => println!("restored and verified by read-back"),
            1 => println!("restored without 1 macro (named above); the rest is verified by read-back"),
            n => println!("restored without {n} macros (named above); the rest is verified by read-back"),
        }
        return Ok(());
    }
    let reason = error.unwrap_or_else(|| "reading back showed something else than was written".into());
    let parts = [
        ("restored", &o.done),
        ("empty, or still as before", &o.unsure),
        ("NOT complete (empty, or with incomplete macros)", &o.broken),
        ("still as before", &o.untouched),
    ];
    let mut text = format!("the restore is not complete: {reason}");
    for (what, slots) in parts.iter().filter(|(_, s)| !s.is_empty()) {
        let list: Vec<String> = slots.iter().map(|n| n.to_string()).collect();
        text += &format!("\n  slot {}: {what}", list.join(", "));
    }
    Err(text + "\nrestore the same file again to repair it; until then the active slot and the LED effect may be wrong")
}

fn show(now: &Backup, file: &Backup, plan: &Restore) {
    let firmware = file.firmware.as_deref().unwrap_or("unknown");
    println!("backup of {}, firmware {firmware}, profiles for {}", file.saved, file.store.text());
    let mut need_24g = false;
    for (n, (old, new)) in now.slots.iter().zip(&file.slots).enumerate() {
        if !plan.changed[n] {
            println!("  slot {n}: {} stays as it is", describe(old.as_ref()));
        } else {
            println!("  slot {n}: {} is replaced by {}", describe(old.as_ref()), describe(new.as_ref()));
        }
        if !plan.lost[n].is_empty() {
            println!("    its {} will be lost and cannot be copied", macros_text(&plan.lost[n]));
        }
        let in_file = |m: &String| new.as_ref().is_some_and(|k| !k.missing.contains(m));
        let (out_of_reach, not_in_file): (Vec<_>, Vec<_>) = plan.left_out[n].iter().cloned().partition(in_file);
        if !out_of_reach.is_empty() {
            println!("    without the {}", macros_text(&out_of_reach));
        }
        if !not_in_file.is_empty() {
            println!("    without the {} (not in the backup)", macros_text(&not_in_file));
        }
        need_24g |= !plan.lost[n].is_empty() || !out_of_reach.is_empty();
    }
    println!("  active: {}", change_text(active_text(now.active), active_text(file.active)));
    println!("  LED effect: {}", change_text(led_text(now.led), led_text(file.led)));
    if need_24g {
        println!("{NEED_24G}");
    }
}

fn macros_text(names: &[String]) -> String {
    let list: Vec<String> = names.iter().map(|m| format!("{m:?}")).collect();
    format!("macro{} {}", if names.len() == 1 { "" } else { "s" }, list.join(", "))
}

fn change_text(old: String, new: String) -> String {
    if old == new { format!("{new} stays") } else { format!("{old} -> {new}") }
}
