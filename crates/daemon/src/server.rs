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

fn connection(stream: UnixStream, ctx: &Arc<Ctx>) -> io::Result<()> {
    let uid = getsockopt(&stream, PeerCredentials).map_err(io::Error::from)?.uid();
    if let Err(msg) = ctx.access.check(uid) {
        return reject(&stream, "access_denied", &msg);
    }
    let writer = Arc::new(Writer(Mutex::new(stream.try_clone()?)));
    let closed = Arc::new(AtomicBool::new(false));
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
        let reply = match serde_json::from_str::<Request>(&line) {
            Err(e) => json!({"ok": false, "error": format!("bad request: {e}"), "code": "bad_request"}),
            Ok(req) => {
                let r = if req.args.first().map(String::as_str) == Some("watch") {
                    if !watching {
                        watching = true;
                        spawn_watcher(ctx.clone(), writer.clone(), closed.clone());
                    }
                    Ok(json!({"subscribed": true}))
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
    }
    closed.store(true, Ordering::Relaxed);
    ctx.hub.poke();
    Ok(())
}

fn spawn_watcher(ctx: Arc<Ctx>, w: Arc<Writer>, closed: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let mut seen = 0;
        let mut first = true;
        while !closed.load(Ordering::Relaxed) {
            let (seq, state) = if first { ctx.hub.get() } else { ctx.hub.wait_changed(seen, Duration::from_secs(10)) };
            if first || seq != seen {
                first = false;
                seen = seq;
                if w.line(&json!({"event": "state", "state": state})).is_err() {
                    break;
                }
            }
        }
    });
}

type Failure = (&'static str, String);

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
}
