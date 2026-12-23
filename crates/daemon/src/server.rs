//! The Unix socket: JSON lines, see docs/socket-protocol.md.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::access::Access;
use crate::hub::Hub;
use crate::input;
use crate::ops;
use crate::state::PROTOCOL;
use crate::worker::{Handle, Job, OpJob};

const MAX_LINE: u64 = 64 * 1024;
const MAX_CONNECTIONS: usize = 64;
const REFRESH_WAIT: Duration = Duration::from_secs(15);
/// Longest wait for a device operation (it may queue behind others; a macro upload takes a while).
const OP_WAIT: Duration = Duration::from_secs(300);

pub struct Ctx {
    pub hub: Arc<Hub>,
    pub worker: Handle,
    pub access: Access,
}

pub fn serve(path: &Path, ctx: Arc<Ctx>) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = std::fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    // World-connectable: the decision is made per connection from SO_PEERCRED.
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o666))?;
    let open = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if open.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
            let _ = reject(&stream, "busy", "too many connections");
            continue;
        }
        open.fetch_add(1, Ordering::Relaxed);
        let (ctx, open) = (ctx.clone(), open.clone());
        std::thread::spawn(move || {
            let _ = connection(stream, &ctx);
            open.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

fn reject(mut s: &UnixStream, code: &str, msg: &str) -> io::Result<()> {
    writeln!(s, "{}", json!({"ok": false, "error": msg, "code": code}))
}

#[derive(Deserialize)]
struct Request {
    id: u64,
    args: Vec<String>,
}

struct Writer(Mutex<UnixStream>);

impl Writer {
    fn line(&self, v: &Value) -> io::Result<()> {
        let mut s = self.0.lock().expect("writer lock");
        let mut text = v.to_string();
        text.push('\n');
        s.write_all(text.as_bytes())
    }
}

/// Ends a connection's subscriptions, however the connection ends: a read or write error must not
/// leave the watcher and input threads behind.
struct Subscriptions<'a> {
    ctx: &'a Ctx,
    closed: Arc<AtomicBool>,
    /// Stop flag of this connection's `input watch`, if one runs.
    input: Option<Arc<AtomicBool>>,
}

impl Drop for Subscriptions<'_> {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::Relaxed);
        if let Some(stop) = &self.input {
            stop.store(true, Ordering::Relaxed);
        }
        self.ctx.hub.poke();
    }
}

fn connection(stream: UnixStream, ctx: &Arc<Ctx>) -> io::Result<()> {
    let uid = getsockopt(&stream, PeerCredentials).map_err(io::Error::from)?.uid();
    if let Err(msg) = ctx.access.check(uid) {
        return reject(&stream, "access_denied", &msg);
    }
    let writer = Arc::new(Writer(Mutex::new(stream.try_clone()?)));
    let mut subs = Subscriptions { ctx, closed: Arc::new(AtomicBool::new(false)), input: None };
    let mut watching = false;
    let mut reader = BufReader::new(stream);
    loop {
        let mut line = String::new();
        let n = (&mut reader).take(MAX_LINE).read_line(&mut line)?;
        if n == 0 || !line.ends_with('\n') {
            break; // EOF, or an over-long line: hang up
        }
        if line.trim().is_empty() {
            continue;
        }
        let mut start_input = None;
        let reply = match serde_json::from_str::<Request>(&line) {
            Err(e) => json!({"ok": false, "error": format!("bad request: {e}"), "code": "bad_request"}),
            Ok(req) => {
                let r = if req.args.first().map(String::as_str) == Some("watch") {
                    if !watching {
                        watching = true;
                        spawn_watcher(ctx.clone(), writer.clone(), subs.closed.clone());
                    }
                    Ok(json!({"subscribed": true}))
                } else if req.args.first().map(String::as_str) == Some("input") {
                    input_target(&req.args, &ctx.hub).map(|target| {
                        if let Some(old) = subs.input.take() {
                            old.store(true, Ordering::Relaxed);
                        }
                        match target {
                            Some(id) => {
                                let v = json!({"subscribed": true, "device": id});
                                start_input = Some(id);
                                v
                            }
                            None => json!({"unsubscribed": true}),
                        }
                    })
                } else {
                    let w = writer.clone();
                    let id = req.id;
                    let progress = Box::new(move |phase: &str, done: usize, total: usize| {
                        // total 0 = a stage without a count (calibration `centering`)
                        let ev = if total == 0 {
                            json!({"event": "progress", "id": id, "stage": phase})
                        } else {
                            json!({"event": "progress", "id": id, "phase": phase, "done": done, "total": total})
                        };
                        let _ = w.line(&ev);
                    });
                    dispatch(&req.args, ctx, progress)
                };
                match r {
                    Ok(v) => json!({"id": req.id, "ok": true, "result": v}),
                    Err((code, msg)) => json!({"id": req.id, "ok": false, "error": msg, "code": code}),
                }
            }
        };
        writer.line(&reply)?;
        if let Some(id) = start_input {
            subs.input = Some(spawn_input(ctx.clone(), writer.clone(), id));
        }
    }
    Ok(())
}

fn spawn_watcher(ctx: Arc<Ctx>, w: Arc<Writer>, closed: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        // Counted while subscribed: the worker polls the active slot only for watchers, and
        // starts at once instead of at its next deadline.
        ctx.hub.add_watcher();
        ctx.worker.wake();
        let mut seen = 0;
        let mut first = true;
        while !closed.load(Ordering::Relaxed) {
            let (seq, state) =
                if first { ctx.hub.get() } else { ctx.hub.wait_changed(seen, &closed, Duration::from_secs(10)) };
            if first || seq != seen {
                first = false;
                seen = seq;
                if w.line(&json!({"event": "state", "state": state})).is_err() {
                    break;
                }
            }
        }
        ctx.hub.remove_watcher();
    });
}

/// Streams live positions of controller `id` until the returned flag is set.
fn spawn_input(ctx: Arc<Ctx>, w: Arc<Writer>, id: String) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || input::watch(&ctx.hub, &id, &flag, &mut |v| w.line(v).is_ok()));
    stop
}

type Failure = (&'static str, String);

/// `input watch [--device <id>]`: the controller to stream (`Some`), `input unwatch`: `None`.
fn input_target(args: &[String], hub: &Hub) -> Result<Option<String>, Failure> {
    let (args, device) = split_device(args);
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["input", "watch"] => {
            let devices = hub.get().1.devices;
            match (device, devices.len()) {
                (Some(id), _) if devices.iter().any(|d| d.id == id) => Ok(Some(id)),
                (Some(id), _) => Err(("no_device", format!("no controller {id}"))),
                (None, 1) => Ok(Some(devices[0].id.clone())),
                (None, 0) => Err(("no_device", "no controller connected".into())),
                (None, _) => Err(("bad_args", "several controllers connected; add --device <id>".into())),
            }
        }
        ["input", "unwatch"] => Ok(None),
        _ => Err(("bad_args", "usage: input watch [--device <id>] | input unwatch".into())),
    }
}

/// Splits a trailing `--device <id>` pair off the arguments.
fn split_device(args: &[String]) -> (&[String], Option<String>) {
    match args {
        [rest @ .., flag, id] if flag == "--device" => (rest, Some(id.clone())),
        _ => (args, None),
    }
}

fn dispatch(args: &[String], ctx: &Ctx, progress: ops::BoxedSink) -> Result<Value, Failure> {
    let cmd = args.first().map(String::as_str).ok_or(("bad_args", "empty args".to_string()))?;
    let no_extra =
        |n: usize| if args.len() > n { Err(("bad_args", format!("{cmd}: unexpected arguments"))) } else { Ok(()) };
    match cmd {
        "version" => {
            no_extra(1)?;
            Ok(json!({"daemon": env!("CARGO_PKG_VERSION"), "protocol": PROTOCOL}))
        }
        "status" => {
            no_extra(1)?;
            Ok(json!(ctx.hub.get().1))
        }
        "refresh" => {
            no_extra(1)?;
            let (tx, rx) = channel();
            ctx.worker.submit(Job::Refresh(tx));
            let _ = rx.recv_timeout(REFRESH_WAIT); // on timeout: return what we have
            Ok(json!(ctx.hub.get().1))
        }
        other => {
            let (args, device) = split_device(args);
            match ops::parse(args).map_err(|e| (e.code, e.msg))? {
                None => Err(("unknown_command", format!("unknown command: {other}"))),
                Some(op) => {
                    let (done, rx) = channel();
                    ctx.worker.submit(Job::Op(Box::new(OpJob { device, op, progress, done })));
                    match rx.recv_timeout(OP_WAIT) {
                        Ok(r) => r.map_err(|e| (e.code, e.msg)),
                        Err(_) => Err(("device_busy", "the device operation did not finish in time".to_string())),
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wire format that all clients (CLI, later the GTK app) depend on.
    #[test]
    fn request_shape() {
        let r: Request = serde_json::from_str(r#"{"id":7,"args":["status"]}"#).unwrap();
        assert_eq!((r.id, r.args), (7, vec!["status".to_string()]));
        assert!(serde_json::from_str::<Request>(r#"{"args":["status"]}"#).is_err());
    }

    /// `--device` selects among several controllers and must not leak into the command's own arguments.
    #[test]
    fn device_flag_is_split_off_the_end() {
        let a: Vec<String> = ["profile", "get", "0", "--device", "ABC"].map(String::from).to_vec();
        let (rest, dev) = split_device(&a);
        assert_eq!((rest.len(), dev.as_deref()), (3, Some("ABC")));
        let (rest, dev) = split_device(&a[..3]);
        assert_eq!((rest.len(), dev), (3, None));
    }

    /// A leaked watcher keeps the worker polling the controller for nobody.
    #[test]
    fn a_connection_that_ends_with_an_error_ends_its_watcher() {
        let gid = nix::unistd::getgid();
        let group = nix::unistd::Group::from_gid(gid).unwrap().unwrap().name;
        let hub = Arc::new(hub_with(&["A"]));
        let ctx = Arc::new(Ctx {
            hub: hub.clone(),
            worker: crate::worker::Handle::for_test(),
            access: Access::new(Some(group)),
        });
        let (mut client, server) = UnixStream::pair().unwrap();
        let conn = std::thread::spawn(move || connection(server, &ctx));
        client.write_all(b"{\"id\":1,\"args\":[\"watch\"]}\n").unwrap();
        let until = |want: bool| {
            (0..100).any(|_| {
                std::thread::sleep(std::time::Duration::from_millis(20));
                hub.watched() == want
            })
        };
        assert!(until(true));
        client.write_all(b"\xff\xfe\n").unwrap(); // not UTF-8: the read fails
        assert!(conn.join().unwrap().is_err());
        assert!(until(false), "the watcher is still subscribed");
    }

    fn hub_with(ids: &[&str]) -> Hub {
        use crate::state::{Connection, DeviceState, PROTOCOL, State};
        let devices = ids
            .iter()
            .map(|id| DeviceState {
                id: id.to_string(),
                model: "ultimate2",
                name: "8BitDo Ultimate 2 Wireless",
                connection: Connection::Dongle,
                battery_percent: None,
                charging: None,
                firmware: None,
                colour: None,
                hidraw: "/dev/hidraw13".into(),
                profiles: None,
                calibration: None,
            })
            .collect();
        let hub = Hub::new();
        hub.set(State { protocol: PROTOCOL, devices });
        hub
    }

    /// The stream is per controller: with one it is implied, with several the client must say
    /// which, and an unknown id is refused instead of waiting for a device that never comes.
    #[test]
    fn input_watch_selects_one_controller() {
        let a = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let one = hub_with(&["A"]);
        assert_eq!(input_target(&a(&["input", "watch"]), &one), Ok(Some("A".into())));
        assert_eq!(input_target(&a(&["input", "unwatch"]), &one), Ok(None));
        assert_eq!(input_target(&a(&["input", "watch", "--device", "B"]), &one).unwrap_err().0, "no_device");
        let two = hub_with(&["A", "B"]);
        assert_eq!(input_target(&a(&["input", "watch"]), &two).unwrap_err().0, "bad_args");
        assert_eq!(input_target(&a(&["input", "watch", "--device", "B"]), &two), Ok(Some("B".into())));
        assert_eq!(input_target(&a(&["input", "watch"]), &hub_with(&[])).unwrap_err().0, "no_device");
        assert_eq!(input_target(&a(&["input", "start"]), &one).unwrap_err().0, "bad_args");
    }
}
