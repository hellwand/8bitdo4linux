mod access;
mod backup;
mod cli;
mod client;
mod evdev;
mod hidraw;
mod hub;
mod input;
mod model;
mod ops;
mod server;
mod smooth;
mod state;
mod uhid;
mod worker;

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use clap::{Parser, Subcommand};
use nix::sys::signal::{SigSet, Signal};
use serde_json::Value;

const DEFAULT_SOCKET: &str = "/run/8bitdo4linux/8bitdo4linux.sock";
/// Longest wait for the worker when the daemon is stopped.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(30);

#[derive(Parser)]
#[command(version = eightbitdo_proto::VERSION, about = "8BitDo controller daemon and CLI")]
struct Cli {
    /// Socket path
    #[arg(long, global = true, default_value = DEFAULT_SOCKET)]
    socket: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the daemon (system service, root)
    Daemon {
        /// Also allow members of this group
        #[arg(long, env = "EIGHTBITDO4LINUX_GROUP")]
        group: Option<String>,
        /// Do not create the virtual UPower battery device
        #[arg(long)]
        no_uhid: bool,
    },
    /// Show connected controllers
    Status {
        #[arg(long)]
        json: bool,
        /// Read the controller directly (single read, no daemon)
        #[arg(long)]
        direct: bool,
    },
    /// Print state changes as JSON lines
    Watch,
    /// Print live stick (-1..1) and trigger (0..1) positions as JSON lines
    Input {
        /// Controller id (only needed with several controllers)
        #[arg(long)]
        device: Option<String>,
        /// Add motion data: rotation in degrees/s, acceleration in g (only in D-input mode)
        #[arg(long)]
        motion: bool,
    },
    /// Sample the battery of all controllers now
    Refresh,
    /// Profile slots on the controller (via the daemon)
    #[command(subcommand)]
    Profile(cli::ProfileCmd),
    /// Settings of a slot and the LED effect (via the daemon)
    #[command(subcommand)]
    Settings(cli::SettingsCmd),
    /// Macros (via the daemon)
    #[command(subcommand, name = "macro")]
    Macro(cli::MacroCmd),
    /// Rumble motor test (via the daemon)
    #[command(subcommand)]
    Rumble(cli::RumbleCmd),
    /// Stick and trigger calibration (via the daemon)
    #[command(subcommand)]
    Calibrate(cli::CalibrateCmd),
    /// Firmware versions of controller and dongle (via the daemon)
    Firmware(cli::FirmwareArgs),
    /// Reset all profiles, macros, motion and lighting (not the stick calibration)
    Reset(cli::ResetArgs),
    /// Save all profiles with their macros, the active profile and the LED effect to one file
    Backup(backup::BackupArgs),
    /// Put a file of `backup` back on the controller (shows what would change; --confirm writes it)
    Restore(backup::RestoreArgs),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let r = match cli.cmd {
        Cmd::Daemon { group, no_uhid } => daemon(&cli.socket, group, !no_uhid),
        Cmd::Status { json, direct: true } => direct(json),
        Cmd::Status { json, direct: false } => call(&cli.socket, &["status"]).map(|v| print_state(&v, json)),
        Cmd::Refresh => call(&cli.socket, &["refresh"]).map(|v| print_state(&v, false)),
        Cmd::Watch => watch(&cli.socket, &["watch"]),
        Cmd::Input { device, motion } => {
            let mut args = vec!["input", "watch"];
            args.extend(motion.then_some("--motion"));
            args.extend(device.iter().flat_map(|d| ["--device", d]));
            watch(&cli.socket, &args)
        }
        Cmd::Profile(c) => cli::profile(&cli.socket, c),
        Cmd::Settings(c) => cli::settings(&cli.socket, c),
        Cmd::Macro(c) => cli::macros(&cli.socket, c),
        Cmd::Rumble(c) => cli::rumble(&cli.socket, c),
        Cmd::Calibrate(c) => cli::calibrate(&cli.socket, c),
        Cmd::Firmware(a) => cli::firmware(&cli.socket, a),
        Cmd::Reset(a) => cli::reset(&cli.socket, a),
        Cmd::Backup(a) => backup::backup(&cli.socket, a),
        Cmd::Restore(a) => backup::restore(&cli.socket, a),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("8bitdo4linux: {e}");
            ExitCode::FAILURE
        }
    }
}

fn daemon(socket: &std::path::Path, group: Option<String>, uhid: bool) -> Result<(), String> {
    // Before the first thread, which hands it on to all others.
    let stop = SigSet::from_iter([Signal::SIGTERM, Signal::SIGINT]);
    stop.thread_block().map_err(|e| e.to_string())?;
    let hub = Arc::new(hub::Hub::new());
    let worker = worker::spawn(hub.clone(), worker::Options { uhid }).map_err(|e| e.to_string())?;
    let ctx = Arc::new(server::Ctx { hub, worker, access: access::Access::new(group) });
    let c = ctx.clone();
    std::thread::spawn(move || {
        let _ = stop.wait();
        // Else the worker would go on with it until the time below is over. Too late for that, it may end anywhere.
        c.worker.update.cancel();
        let (done, rx) = channel();
        c.worker.submit(worker::Job::Shutdown(done));
        let _ = rx.recv_timeout(SHUTDOWN_WAIT);
        std::process::exit(0);
    });
    eprintln!("8bitdo4linux {} listening on {}", eightbitdo_proto::VERSION, socket.display());
    server::serve(socket, ctx).map_err(|e| format!("socket {}: {e}", socket.display()))
}

fn call(socket: &std::path::Path, args: &[&str]) -> Result<Value, String> {
    client::Client::connect(socket).and_then(|mut c| c.call(args)).map_err(|e| e.to_string())?
}

fn watch(socket: &std::path::Path, args: &[&str]) -> Result<(), String> {
    let mut c = client::Client::connect(socket).map_err(|e| e.to_string())?;
    c.call(args).map_err(|e| e.to_string())??;
    while let Some(v) = c.read_line().map_err(|e| e.to_string())? {
        match writeln!(std::io::stdout(), "{v}") {
            Ok(()) => {}
            // The reader has seen enough (`| head`).
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("daemon closed the connection".into())
}

fn print_state(state: &Value, json: bool) {
    if json {
        println!("{state}");
        return;
    }
    let devices = state["devices"].as_array().cloned().unwrap_or_default();
    if devices.is_empty() {
        println!("no 8BitDo controller found");
    }
    for d in devices {
        let s = |k: &str| d[k].as_str().unwrap_or("?").to_string();
        println!("{}  [{}]", s("name"), s("id"));
        println!("  connection: {}", s("connection"));
        if d["mode"] == "dinput" {
            println!(
                "  mode:       D-input (no settings; for X-input hold Home until it is off, then press Home alone)"
            );
        }
        match d["battery_percent"].as_u64() {
            Some(p) => println!("  battery:    {p} %{}", if d["charging"] == true { " (charging)" } else { "" }),
            None => println!("  battery:    unknown"),
        }
        println!("  firmware:   {}", d["firmware"].as_str().unwrap_or("unknown"));
    }
}

/// Read-only single battery read without the daemon. The controller's input nodes are held open
/// first (see evdev.rs): without that the dongle can hang and power the controller off.
fn direct(json: bool) -> Result<(), String> {
    let mut devices = Vec::new();
    for info in hidraw::scan() {
        let Some((m, mode)) = model::find(&info) else { continue };
        let id = if info.uniq.is_empty() { info.node.display().to_string() } else { info.uniq.clone() };
        if mode == state::Mode::Dinput {
            let percent =
                worker::battery_from_input(&info.node).map_err(|e| format!("read {}: {e}", info.node.display()))?;
            devices.push(serde_json::json!({
                "id": id, "model": m.key(), "name": m.name(), "mode": mode, "connection": "dongle",
                "battery_percent": percent, "charging": null, "firmware": null, "colour": null,
                "hidraw": info.node.display().to_string(), "profiles": null, "calibration": null,
            }));
            continue;
        }
        evdev::hold_all(&info.sysdev).map_err(|e| {
            format!(
                "refusing to query {} without holding its input nodes open ({e}); \
                 this needs root, use the daemon instead (8bitdo4linux status)",
                info.node.display()
            )
        })?;
        let mut f = hidraw::open(&info.node, &info.sysdev).map_err(|e| format!("open {}: {e}", info.node.display()))?;
        let r = hidraw::query(&mut f, &m.battery_request(), Duration::from_secs(2), |r| m.parse_battery(r))
            .map_err(|e| format!("read {}: {e}", info.node.display()))?;
        devices.push(serde_json::json!({
            "id": id, "model": m.key(), "name": m.name(), "mode": mode, "connection": "unknown",
            "battery_percent": r.as_ref().map(|r| r.percent), "charging": null,
            "firmware": r.as_ref().map(|r| r.firmware.clone()), "colour": r.as_ref().map(|r| r.colour),
            "hidraw": info.node.display().to_string(), "profiles": null, "calibration": null,
        }));
    }
    print_state(&serde_json::json!({"protocol": state::PROTOCOL, "devices": devices}), json);
    Ok(())
}
