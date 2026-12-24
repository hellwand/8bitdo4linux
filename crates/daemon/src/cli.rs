//! CLI side of the profile / settings / macro / rumble / firmware commands: they mirror the socket
//! commands one to one (`profile get 0` is `["profile","get","0"]`); human-readable output by
//! default, the daemon's JSON result with `--json`.

use std::io::{IsTerminal, Read};
use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use eightbitdo_proto::macros::{MacroFile, MacroUpload};
use eightbitdo_proto::profile::{Output, is_endless};
use eightbitdo_proto::update::{UpdateFile, modules};
use serde_json::Value;

use crate::client::Client;

#[derive(Args)]
pub struct Common {
    /// Print the daemon's JSON result unchanged
    #[arg(long)]
    json: bool,
    /// Controller id (only needed with several controllers)
    #[arg(long)]
    device: Option<String>,
}

#[derive(Subcommand)]
pub enum ProfileCmd {
    /// List the three slots
    List(#[command(flatten)] Common),
    /// The active slot as the controller reports it
    Active(#[command(flatten)] Common),
    /// Switch the active slot (0..2 or `none`); holds until power-off unless --persist
    Activate {
        /// 0, 1, 2 or none
        slot: String,
        /// Also save it to the controller's flash (a flash write cycle)
        #[arg(long)]
        persist: bool,
        #[command(flatten)]
        common: Common,
    },
    /// Show one slot (0..2) or `all`
    Get {
        slot: String,
        #[command(flatten)]
        common: Common,
    },
    /// Write a slot from Slot JSON (as printed by `profile get --json`, `.profile` part)
    ///
    /// The JSON does not contain the steps of macros. For another slot set `macros.marker` in it to 0, which
    /// leaves the macros out, and add them with `macro upload`.
    Set {
        slot: String,
        data: String,
        #[command(flatten)]
        common: Common,
    },
    /// Delete a slot
    Delete {
        slot: String,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Subcommand)]
pub enum SettingsCmd {
    /// Change fields of a slot with a JSON merge patch, e.g. '{"sticks":{"left_start":38}}'
    Set {
        slot: String,
        patch: String,
        /// Show it at once, save it to the controller's flash some seconds after the last change
        #[arg(long)]
        live: bool,
        /// Show it at once and do not save it: gone at power-off unless `settings commit` follows
        #[arg(long, conflicts_with = "live")]
        no_commit: bool,
        #[command(flatten)]
        common: Common,
    },
    /// Save what the controller uses now to its flash (after `set --live` or `--no-commit`)
    Commit(#[command(flatten)] Common),
    /// After how many minutes without a button the controller switches off (needs the extra function "switch-off")
    ///
    /// One value for the controller: all profiles, 2.4 GHz and Bluetooth. It needs 8BitDo's firmware 1.10 with the extra
    /// function (`firmware install --help`), and stays when another firmware is installed, which ignores it. A new time counts at
    /// once: a controller that was not used for longer switches off. Not tried on a controller yet.
    ///
    /// Over the dongle, press a button right before you set the time: 15 minutes count while it is saved, and a controller
    /// that was not used for longer switches off then and loses the time.
    #[command(subcommand)]
    SwitchOff(SwitchOffCmd),
    /// LED effect: get | dynamic | hotwheel | custom | off
    Led {
        what: String,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Subcommand)]
pub enum SwitchOffCmd {
    /// Show the time
    Get(#[command(flatten)] Common),
    /// Set it: 1 to 109 minutes, or `never`
    ///
    /// `never` still ends with an empty battery, with Home and when the link is lost.
    ///
    /// Over the dongle, press a button right before: a controller that was not used for more than 15 minutes switches off
    /// while the time is saved, and the time is lost. With the cable it stays on.
    Set {
        /// 1 to 109, or never
        time: String,
        #[command(flatten)]
        common: Common,
    },
    /// Back to the standard, 15 minutes
    Default(#[command(flatten)] Common),
}

#[derive(Subcommand)]
pub enum MacroCmd {
    /// Upload a macro from the vendor app's .ini file
    Upload {
        slot: String,
        index: String,
        name: String,
        /// Output that triggers it, e.g. P1, A, Lb
        trigger: String,
        file: PathBuf,
        #[command(flatten)]
        common: Common,
    },
    /// Read a stored macro back
    Read {
        slot: String,
        index: String,
        #[command(flatten)]
        common: Common,
    },
    /// Delete a macro
    Delete {
        slot: String,
        index: String,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Subcommand)]
pub enum RumbleCmd {
    /// Run the motors (strength 0-255 each) for a time in ms, then stop
    Test {
        left: String,
        right: String,
        ms: String,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Subcommand)]
pub enum CalibrateCmd {
    /// Start calibrating: both | sticks | triggers (the controller then ignores the sticks)
    Start {
        target: String,
        #[command(flatten)]
        common: Common,
    },
    /// Save the calibration of the running session
    Save(#[command(flatten)] Common),
    /// End the session in the daemon without saving
    Abort(#[command(flatten)] Common),
    /// Guided: start, wait for Enter while you move sticks and triggers, save
    Run {
        target: String,
        #[command(flatten)]
        common: Common,
    },
}

#[derive(Args)]
#[command(args_conflicts_with_subcommands = true)]
pub struct FirmwareArgs {
    #[command(subcommand)]
    cmd: Option<FirmwareCmd>,
    /// Compare the running firmware with 8BitDo's of the same version (only reads, 1-2 seconds)
    #[arg(long)]
    compare: bool,
    #[command(flatten)]
    common: Common,
}

#[derive(Subcommand)]
pub enum FirmwareCmd {
    /// Install an original 8BitDo firmware file (.dat). Without --confirm it only checks everything
    ///
    /// The controller has to be connected with the cable and charged to 50 % or more, the dongle needs the controller
    /// switched off. Ctrl-C keeps the old firmware until the installation starts; from then on nothing can stop it.
    /// Tried on a controller, not on a dongle yet.
    ///
    /// --with puts an extra function of this project into 8BitDo's file, on this computer. There is one: `switch-off`, the
    /// time after which the controller switches itself off (then: `settings switch-off set 30`). Only for the
    /// controller, with 8BitDo's 1.10 as the file and already installed. The result is not 8BitDo's firmware any more, and it was
    /// NOT TRIED ON A CONTROLLER YET, only in an emulator. If the controller does not start with it, the way back is `firmware
    /// recover`, not tried either. To take the function out, install the same file without --with.
    Install {
        /// 8BitDo's file, unmodified
        file: PathBuf,
        /// Put this extra function into it: switch-off (not tried on a controller yet)
        #[arg(long, value_name = "FUNCTION")]
        with: Vec<String>,
        /// Only check, change nothing (the default)
        #[arg(long, conflicts_with = "confirm")]
        dry_run: bool,
        /// Install it
        #[arg(long)]
        confirm: bool,
        /// Also if the file has the installed version or an older one
        #[arg(long)]
        allow_same_or_older: bool,
        /// Also if the installed firmware is not a known original of 8BitDo
        #[arg(long)]
        allow_modified: bool,
        /// Print the daemon's JSON result unchanged
        #[arg(long)]
        json: bool,
    },
    /// Look at a controller that is in its bootloader ("8BitDo Boot"), and with --confirm bring it out of there
    ///
    /// With a file it installs that original 8BitDo firmware (.dat). Without one it only leaves the bootloader, if the
    /// firmware in the controller is an original and no update is waiting. To get there: unplug the cable and the
    /// dongle, hold Home for about 12 seconds, then hold LB and RB while you plug the cable in. After an interruption
    /// do the same and run the command again. For a controller only. Not tried on a device yet.
    Recover {
        file: Option<PathBuf>,
        /// Do it
        #[arg(long)]
        confirm: bool,
        /// Print the daemon's JSON result unchanged
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
pub struct ResetArgs {
    /// Do not ask
    #[arg(long)]
    yes: bool,
    #[command(flatten)]
    common: Common,
}

fn s(v: &str) -> String {
    v.to_string()
}

pub fn profile(socket: &Path, cmd: ProfileCmd) -> Result<(), String> {
    match cmd {
        ProfileCmd::List(c) => run(socket, vec![s("profile"), s("list")], &c, render_list),
        ProfileCmd::Active(c) => run(socket, vec![s("profile"), s("active")], &c, render_active),
        ProfileCmd::Activate { slot, persist, common } => {
            let mut args = vec![s("profile"), s("activate"), slot];
            if persist {
                args.push(s("--persist"));
            }
            run(socket, args, &common, render_activate)
        }
        ProfileCmd::Get { slot, common } => run(socket, vec![s("profile"), s("get"), slot], &common, render_get),
        ProfileCmd::Set { slot, data, common } => {
            run(socket, vec![s("profile"), s("set"), slot, data], &common, render_write)
        }
        ProfileCmd::Delete { slot, common } => {
            run(socket, vec![s("profile"), s("delete"), slot], &common, render_write)
        }
    }
}

pub fn settings(socket: &Path, cmd: SettingsCmd) -> Result<(), String> {
    match cmd {
        SettingsCmd::Set { slot, patch, live, no_commit, common } => {
            let mut args = vec![s("settings"), s("set"), slot, patch];
            if live {
                args.push(s("--live"));
            } else if no_commit {
                args.push(s("--no-commit"));
            }
            run(socket, args, &common, |v| {
                render_write(v);
                if v["saved"] == false {
                    let when = if live { "saved in a few seconds" } else { "until power-off or `settings commit`" };
                    println!("not in the controller's flash yet: {when}");
                }
            })
        }
        SettingsCmd::Commit(c) => {
            run(socket, vec![s("settings"), s("commit")], &c, |_| println!("saved to the controller's flash"))
        }
        SettingsCmd::SwitchOff(cmd) => {
            let (args, common) = match cmd {
                SwitchOffCmd::Get(c) => (vec![s("get")], c),
                SwitchOffCmd::Set { time, common } => (vec![s("set"), time], common),
                SwitchOffCmd::Default(c) => (vec![s("default")], c),
            };
            let args = [vec![s("settings"), s("switch-off")], args].concat();
            run(socket, args, &common, |v| println!("{}", switch_off_text(v)))
        }
        SettingsCmd::Led { what, common } => run(socket, vec![s("settings"), s("led"), what], &common, render_led),
    }
}

pub fn macros(socket: &Path, cmd: MacroCmd) -> Result<(), String> {
    match cmd {
        MacroCmd::Upload { slot, index, name, trigger, file, common } => {
            let bytes = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            let up = MacroUpload {
                slot: slot.parse().map_err(|_| "slot must be 0, 1 or 2".to_string())?,
                index: index.parse().map_err(|_| "index must be 0..3".to_string())?,
                name,
                trigger: parse_output(&trigger)?,
                file: MacroFile::parse_ini(&bytes).map_err(|e| format!("{}: {e}", file.display()))?,
            };
            let json = serde_json::to_string(&up).map_err(|e| e.to_string())?;
            run(socket, vec![s("macro"), s("upload"), json], &common, |v| {
                println!(
                    "macro {} of slot {}: {} steps written, verified: {}",
                    v["index"],
                    v["slot"],
                    v["steps"],
                    yes_no(&v["verified"])
                );
            })
        }
        MacroCmd::Read { slot, index, common } => {
            run(socket, vec![s("macro"), s("read"), slot, index], &common, render_macro)
        }
        MacroCmd::Delete { slot, index, common } => {
            run(socket, vec![s("macro"), s("delete"), slot, index], &common, |v| {
                println!("macro {} of slot {} deleted, verified: {}", v["index"], v["slot"], yes_no(&v["verified"]));
            })
        }
    }
}

pub fn rumble(socket: &Path, cmd: RumbleCmd) -> Result<(), String> {
    let RumbleCmd::Test { left, right, ms, common } = cmd;
    run(socket, vec![s("rumble"), s("test"), left, right, ms], &common, |v| {
        println!("rumbled left {} right {} for {} ms", v["left"], v["right"], v["ms"]);
    })
}

pub fn calibrate(socket: &Path, cmd: CalibrateCmd) -> Result<(), String> {
    match cmd {
        CalibrateCmd::Start { target, common } => run(socket, vec![s("calibrate"), s("start"), target], &common, |v| {
            println!("calibration started ({}): move the sticks and triggers, then `calibrate save`", t(&v["target"]));
        }),
        CalibrateCmd::Save(c) => run(socket, vec![s("calibrate"), s("save")], &c, render_saved),
        CalibrateCmd::Abort(c) => run(socket, vec![s("calibrate"), s("abort")], &c, |v| {
            if v["aborted"] == true {
                println!(
                    "session ended, nothing saved (the controller may stay in calibration mode until it is saved or power-cycled)"
                );
            } else {
                println!("no calibration session was open");
            }
        }),
        CalibrateCmd::Run { target, common } => {
            run(socket, vec![s("calibrate"), s("start"), target], &common, |_| {})?;
            println!(
                "Calibration running. Rotate both sticks fully several times, press both triggers fully, then press Enter."
            );
            let mut line = String::new();
            if !matches!(std::io::stdin().read_line(&mut line), Ok(n) if n > 0) {
                let _ = run(socket, vec![s("calibrate"), s("abort")], &common, |_| {});
                return Err("no input; session ended without saving".into());
            }
            run(socket, vec![s("calibrate"), s("save")], &common, render_saved)
        }
    }
}

fn render_saved(v: &Value) {
    println!("calibration saved ({})", t(&v["target"]));
}

fn switch_off_text(v: &Value) -> String {
    match (v["minutes"].as_u64(), v["stored"] == true) {
        (Some(1), true) => s("the controller switches off after 1 minute"),
        (Some(m), true) => format!("the controller switches off after {m} minutes"),
        (Some(m), false) => format!("the controller switches off after {m} minutes, the standard"),
        (None, _) => s("the controller does not switch off by itself, only with an empty battery or a lost link"),
    }
}

/// Reads a firmware file and gives it as hex.
fn firmware_file(file: &Path) -> Result<String, String> {
    let failed = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    // Not a file of any size: it goes to the daemon in one line.
    let mut bytes = Vec::new();
    let opened = std::fs::File::open(file).map_err(|e| failed(&e))?;
    opened.take(UpdateFile::MAX_LEN as u64 + 1).read_to_end(&mut bytes).map_err(|e| failed(&e))?;
    // The daemon checks it again.
    UpdateFile::parse(&bytes).map_err(|e| failed(&e))?;
    Ok(hex::encode(bytes))
}

fn update(socket: &Path, cmd: FirmwareCmd) -> Result<(), String> {
    let (args, confirm, json, note, hint) = match cmd {
        FirmwareCmd::Install { file, with, confirm, allow_same_or_older, allow_modified, json, .. } => {
            let names = modules::ALL.map(|m| m.name).join(", ");
            if let Some(w) = with.iter().find(|w| modules::by_name(w).is_none()) {
                return Err(format!("there is no extra function \"{w}\", only: {names}"));
            }
            let mut args = vec![s("firmware"), s("install"), firmware_file(&file)?];
            if !with.is_empty() && !json {
                eprintln!("{}\n", modules::WARNING);
            }
            args.extend(with.into_iter().flat_map(|w| [s("--with"), w]));
            let flags = [
                (confirm, "--confirm"),
                (allow_same_or_older, "--allow-same-or-older"),
                (allow_modified, "--allow-modified"),
            ];
            args.extend(flags.iter().filter(|(on, _)| *on).map(|(_, flag)| s(flag)));
            let note = "This takes about half a minute, at most some minutes. Do not unplug anything and close other programs that use the controller.\n\
                        Until \"installing\" shows up, Ctrl-C stops it and the old firmware stays. After that nothing can stop it.";
            let hint = "Add --confirm to install it. Make a backup of your profiles before: 8bitdo4linux backup <file>";
            (args, confirm, json, note, hint)
        }
        FirmwareCmd::Recover { file, confirm, json } => {
            let mut args = vec![s("firmware"), s("recover")];
            args.extend(file.as_deref().map(firmware_file).transpose()?);
            args.extend(confirm.then(|| s("--confirm")));
            let note = "Let go of LB and RB now. This may take some minutes. Leave the cable in and press nothing on the controller.";
            let hint = match file {
                Some(_) => "Add --confirm to install it",
                None => "Add --confirm to leave the bootloader and start this firmware",
            };
            (args, confirm, json, note, hint)
        }
    };
    if confirm && !json {
        eprintln!("{note}");
    }
    let v = request(socket, args, None, !json)?;
    if json {
        println!("{v}");
    } else {
        print!("{}", update_text(&v, hint));
    }
    match v["state"].as_str() {
        Some("installed" | "left") => Ok(()),
        Some("checked") if v["ready"] == true => Ok(()),
        Some("checked") => Err("not possible like this".into()),
        _ => Err("it was not completed".into()),
    }
}

/// The checks of a dry run, with `hint` if all is fine, or how it ended.
fn update_text(v: &Value, hint: &str) -> String {
    let text = t(&v["text"]);
    if v["state"] != "checked" {
        return format!("{text}\n");
    }
    let mut out = String::new();
    for c in v["checks"].as_array().into_iter().flatten() {
        out += &format!("{:<8}{}: {}\n", if c["ok"] == true { "ok" } else { "PROBLEM" }, t(&c["check"]), t(&c["text"]));
    }
    out += &format!("{text}\n");
    if v["ready"] == true {
        out += &format!("{hint}\n");
    }
    out
}

pub fn firmware(socket: &Path, a: FirmwareArgs) -> Result<(), String> {
    if let Some(cmd) = a.cmd {
        return update(socket, cmd);
    }
    let mut args = vec![s("firmware")];
    if a.compare {
        args.push(s("compare"));
    }
    run(socket, args, &a.common, |v| {
        println!("controller: {}", firmware_text(&v["controller"]));
        println!("dongle:     {}", firmware_text(&v["dongle"]));
        if a.compare {
            println!("(a match is no proof, and the controller's second chip cannot be compared)");
        }
    })
}

/// One device of the `firmware` and `firmware compare` results.
fn firmware_text(v: &Value) -> String {
    if v.is_null() {
        return s("not in use (cable)");
    }
    let version = v["version"].as_str().unwrap_or("unknown version");
    match v["result"].as_str() {
        None if v["beta"] == true => format!("{version} (beta)"),
        None => s(version),
        Some("original") => format!("matches the original {version}"),
        Some("extended") => {
            // A newer daemon may know others.
            let name = |v: &Value| v.as_str().map(|n| modules::by_name(n).map_or_else(|| s(n), |m| s(m.title)));
            let functions: Vec<_> = v["functions"].as_array().into_iter().flatten().filter_map(name).collect();
            format!("8BitDo's {version} with extra functions: {}", functions.join(", "))
        }
        Some("modified") => format!("differs from the original {version}"),
        Some("unknown") => format!("{version}, no original known here to compare with"),
        Some(_) => format!("{version}, not compared: reading it failed"),
    }
}

pub fn reset(socket: &Path, a: ResetArgs) -> Result<(), String> {
    if !a.yes {
        eprint!("Type yes to reset all profiles, macros, motion and lighting (stick calibration is not touched): ");
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).map_err(|e| e.to_string())?;
        if line.trim() != "yes" {
            return Err("cancelled, nothing changed".into());
        }
    }
    run(socket, vec![s("reset"), s("--confirm")], &a.common, |v| {
        println!(
            "reset: {} slots cleared, motion {}, LED {}, {} macro(s) erased, verified: {}",
            v["slots_cleared"],
            t(&v["motion"]),
            t(&v["led"]),
            v["macros_erased"],
            yes_no(&v["verified"])
        );
    })
}

fn parse_output(text: &str) -> Result<Output, String> {
    if let Ok(n) = text.parse::<u32>() {
        return Ok(Output::from_raw(n));
    }
    serde_json::from_value(Value::String(text.to_string())).map_err(|_| format!("unknown output name: {text}"))
}

/// Sends the request, shows progress on a terminal, prints the result.
fn run(socket: &Path, args: Vec<String>, c: &Common, render: impl FnOnce(&Value)) -> Result<(), String> {
    let v = request(socket, args, c.device.as_deref(), !c.json)?;
    if c.json {
        println!("{v}");
    } else {
        render(&v);
    }
    Ok(())
}

/// Sends the request, shows progress on a terminal if wanted, returns the result.
pub fn request(socket: &Path, mut args: Vec<String>, device: Option<&str>, progress: bool) -> Result<Value, String> {
    if let Some(d) = device {
        args.extend([s("--device"), s(d)]);
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let show = progress && std::io::stderr().is_terminal();
    let mut shown = false;
    let r = Client::connect(socket)
        .and_then(|mut cl| {
            cl.call_with(&refs, &mut |p| {
                if show {
                    shown = true;
                    match p["stage"].as_str() {
                        Some("centering") => eprint!("\rcentring: keep the sticks still ...  "),
                        Some("installing") => {
                            eprint!("\ninstalling: do not unplug or switch off anything now, and press no button ...")
                        }
                        Some(st) => eprint!("\r{st} ...  "),
                        None => {
                            eprint!("\r{} {}/{}   ", p["phase"].as_str().unwrap_or("working"), p["done"], p["total"])
                        }
                    }
                }
            })
        })
        .map_err(|e| e.to_string())?;
    if shown {
        eprintln!();
    }
    r
}

/// A JSON value as plain text (strings without quotes).
fn t(v: &Value) -> String {
    v.as_str().map_or_else(|| v.to_string(), str::to_string)
}

/// An output of the button map: its name, or "A+B" for several at once.
fn output(v: &Value) -> String {
    let Ok(o) = serde_json::from_value::<Output>(v.clone()) else { return t(v) };
    let name = |o: &Output| match o {
        Output::Other(n) => format!("{n:#x}"),
        o => format!("{o:?}"),
    };
    o.parts().iter().map(name).collect::<Vec<_>>().join("+")
}

fn cycles(v: &Value) -> String {
    match v.as_u64().and_then(|n| u32::try_from(n).ok()) {
        Some(n) if is_endless(n) => "repeats without end".to_owned(),
        _ => format!("{v} cycles"),
    }
}

fn yes_no(v: &Value) -> &'static str {
    if v == &Value::Bool(true) { "yes" } else { "NO" }
}

fn render_list(v: &Value) {
    println!("platform: {}   active slot: {}", t(&v["gamepad_mode"]), v["cur_slot"]);
    for sl in v["slots"].as_array().into_iter().flatten() {
        let mark = if sl["slot"] == v["cur_slot"] { "*" } else { " " };
        match sl["name"].as_str() {
            Some(n) if sl["valid"] == true => println!("{mark} slot {}: {n}  ({} macros)", sl["slot"], sl["macros"]),
            None if sl["valid"] == true => println!("{mark} slot {}: (no name)  ({} macros)", sl["slot"], sl["macros"]),
            _ => println!("{mark} slot {}: (empty)", sl["slot"]),
        }
    }
}

fn render_active(v: &Value) {
    match v["slot"].as_u64() {
        Some(n) => println!("active slot: {n}"),
        None => println!("factory default: no profile slot active (controller reports {})", v["raw"]),
    }
}

fn render_activate(v: &Value) {
    let what = v["active"].as_u64().map_or("none".to_string(), |n| format!("slot {n}"));
    let saved = if v["persisted"] == true { "saved to flash" } else { "not saved to flash (until power-off)" };
    println!("active: {what}, {saved}, verified by read-back: {}", yes_no(&v["verified"]));
}

fn level(v: &Value) -> String {
    v.as_f64().map_or("?".into(), |f| format!("{}", (f * 5.0).round()))
}

fn render_get(v: &Value) {
    let Some(p) = v.get("profile") else {
        // `profile get all`: the whole object, nothing to summarise
        println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        return;
    };
    let name = p["name"].as_str().map_or("(none)".to_string(), str::to_string);
    println!("slot {}: {name}   valid: {}", v["slot"], yes_no(&Value::Bool(p["marker"] == 0x2020_0911u32)));
    println!("  rumble level:  left {}  right {}", level(&p["rumble"]["left"]), level(&p["rumble"]["right"]));
    let st = &p["sticks"];
    println!(
        "  sticks:        left {}..{}  right {}..{}",
        st["left_start"], st["left_end"], st["right_start"], st["right_end"]
    );
    let tr = &p["triggers"];
    println!("  triggers:      left {}..{}  right {}..{}", tr["lt_start"], tr["lt_end"], tr["rt_start"], tr["rt_end"]);
    println!("  feature bits:  0x{:x}", p["special"]["features"].as_u64().unwrap_or(0));
    let m = &p["motion"];
    println!("  motion:        {} target {} sensitivity {}", t(&m["method"]), t(&m["target"]), m["sensitivity"]);
    let outs: Vec<String> = p["map"]["outputs"].as_array().into_iter().flatten().map(output).collect();
    println!("  button map:    {}", outs.join(" "));
    println!("  (use --json for every field)");
}

fn render_write(v: &Value) {
    let n = v["writes"].as_array().map_or(0, Vec::len);
    match v["plan"].as_str() {
        Some("empty") => println!("nothing to write: the controller already has this"),
        Some(plan) => println!("written ({plan}, {n} write(s)), verified by read-back: {}", yes_no(&v["verified"])),
        None => println!("{v}"),
    }
}

fn render_led(v: &Value) {
    match v.get("verified") {
        Some(ok) => println!("LED effect: {} (verified: {})", t(&v["effect"]), yes_no(ok)),
        None => println!("LED effect: {}", t(&v["effect"])),
    }
}

fn render_macro(v: &Value) {
    println!(
        "macro {} of slot {}: {} on {}, {}, interval {} ms, {} steps",
        v["index"],
        v["slot"],
        t(&v["name"]),
        t(&v["trigger"]),
        cycles(&v["cycles"]),
        v["interval_ms"],
        v["steps"].as_array().map_or(0, Vec::len)
    );
    for st in v["steps"].as_array().into_iter().flatten() {
        println!(
            "  {:>5} ms  keys {:#06x}  trig {:#06x}  L {:#06x}  R {:#06x}",
            st["ms"],
            st["keys"].as_u64().unwrap_or(0),
            st["trigger"].as_u64().unwrap_or(0),
            st["left_joy"].as_u64().unwrap_or(0),
            st["right_joy"].as_u64().unwrap_or(0)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Why: `{"Other":12288}` does not tell what the button does. Names stay as `settings set` takes them.
    #[test]
    fn the_button_map_names_combinations() {
        let shown = [json!("Lb"), json!({"Other": 0x3000}), json!({"Other": 0x8000_2000_u32}), json!("NewName")];
        assert_eq!(shown.map(|v| output(&v)), ["Lb", "A+B", "A+0x80000000", "NewName"]);
    }

    /// Why: only a complete comparison may sound like one, and a match is not called more than that.
    #[test]
    fn the_firmware_results_say_what_is_known() {
        let device = |result| firmware_text(&json!({"version": "1.10", "result": result}));
        assert_eq!(device("original"), "matches the original 1.10");
        assert_eq!(device("modified"), "differs from the original 1.10");
        let ours = json!({"version": "1.10", "result": "extended", "functions": ["switch-off", "new"]});
        assert_eq!(firmware_text(&ours), "8BitDo's 1.10 with extra functions: switch-off time, new");
        for (result, says) in [("unknown", "no original known"), ("failed", "reading it failed")] {
            let text = device(result);
            assert!(text.contains(says) && !text.contains("the original"), "{text}");
        }
        assert_eq!(firmware_text(&json!({"version": "1.10", "beta": true})), "1.10 (beta)");
        assert_eq!(firmware_text(&json!({"version": null})), "unknown version");
        assert_eq!(firmware_text(&Value::Null), "not in use (cable)");
    }

    /// Why: a dry run has to show what is in the way, and must not sound like an update.
    #[test]
    fn a_dry_run_shows_every_check() {
        let mut v = json!({"state": "checked", "ready": false, "text": "not possible; nothing was changed", "checks": [
            {"check": "file", "ok": true, "text": "fine"}, {"check": "version", "ok": false, "text": "older"},
        ]});
        let text = update_text(&v, "Add --confirm");
        assert_eq!(text, "ok      file: fine\nPROBLEM version: older\nnot possible; nothing was changed\n");
        v["ready"] = json!(true);
        assert!(update_text(&v, "Add --confirm").contains("--confirm"));
        let ended = json!({"state": "stopped", "text": "nothing was installed"});
        assert_eq!(update_text(&ended, "Add --confirm"), "nothing was installed\n");
    }

    /// Why: "never" and the standard come without a stored number, and must not look like 0 or like a value of the user.
    #[test]
    fn the_switch_off_time_says_where_it_comes_from() {
        let text = |minutes: Value, stored| switch_off_text(&json!({"minutes": minutes, "stored": stored}));
        assert!(text(json!(15), false).ends_with("15 minutes, the standard"));
        assert!(text(json!(15), true).ends_with("after 15 minutes"));
        assert!(text(json!(1), true).ends_with("after 1 minute"));
        assert!(text(Value::Null, true).contains("does not switch off by itself"));
    }

    #[test]
    fn a_macro_without_end_is_called_so() {
        let shown = [json!(3), json!(0), json!(u32::MAX)];
        assert_eq!(shown.map(|v| cycles(&v)), ["3 cycles", "repeats without end", "repeats without end"]);
    }
}
