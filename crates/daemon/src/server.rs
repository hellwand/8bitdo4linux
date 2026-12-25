//! The Unix socket: JSON lines, see docs/socket-protocol.md.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eightbitdo_proto::update::UpdateFile;
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::access::Access;
use crate::hub::Hub;
use crate::input;
use crate::ops;
use crate::state::{Mode, PROTOCOL};
use crate::worker::{Handle, Job, OpJob};

/// A firmware file as hex is the longest by far.
const MAX_LINE: u64 = 2 * UpdateFile::MAX_LEN as u64 + 64 * 1024;
const MAX_CONNECTIONS: usize = 64;
/// So that one user cannot use up all connections.
const MAX_PER_USER: usize = 32;
const REFRESH_WAIT: Duration = Duration::from_secs(15);
/// Longest wait for a device operation (it may queue behind others; a macro upload takes a while).
const OP_WAIT: Duration = Duration::from_secs(300);
/// The same for a firmware update, which ends by itself. Far more than it should need; how long it takes was not
/// measured on a device yet.
const UPDATE_WAIT: Duration = Duration::from_secs(3600);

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
    // Open connections by user.
    let open: Arc<Mutex<HashMap<u32, usize>>> = Arc::default();
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let Ok(uid) = getsockopt(&stream, PeerCredentials).map(|c| c.uid()) else { continue };
        if !admit(&mut open.lock().expect("connection count"), uid) {
            let _ = reject(&stream, "busy", "too many connections");
            continue;
        }
        let (ctx, open) = (ctx.clone(), open.clone());
        std::thread::spawn(move || {
            let _ = connection(stream, &ctx);
            leave(&mut open.lock().expect("connection count"), uid);
        });
    }
    Ok(())
}

/// Counts a new connection of `uid`, or refuses it.
fn admit(open: &mut HashMap<u32, usize>, uid: u32) -> bool {
    if open.values().sum::<usize>() >= MAX_CONNECTIONS || open.get(&uid).is_some_and(|n| *n >= MAX_PER_USER) {
        return false;
    }
    *open.entry(uid).or_default() += 1;
    true
}

fn leave(open: &mut HashMap<u32, usize>, uid: u32) {
    if let Some(n) = open.get_mut(&uid) {
        *n -= 1;
        if *n == 0 {
            open.remove(&uid);
        }
    }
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
        let mut start_watch = false;
        let reply = match serde_json::from_str::<Request>(&line) {
            Err(e) => json!({"ok": false, "error": format!("bad request: {e}"), "code": "bad_request"}),
            Ok(req) => {
                let r = if req.args.first().map(String::as_str) == Some("watch") {
                    if !watching {
                        watching = true;
                        start_watch = true;
                    }
                    Ok(json!({"subscribed": true}))
                } else if req.args.first().map(String::as_str) == Some("input") {
                    input_target(&req.args, &ctx.hub).map(|target| {
                        if let Some(old) = subs.input.take() {
                            old.store(true, Ordering::Relaxed);
                        }
                        match target {
                            Some((id, motion)) => {
                                let v = json!({"subscribed": true, "device": id});
                                start_input = Some((id, motion));
                                v
                            }
                            None => json!({"unsubscribed": true}),
                        }
                    })
                } else {
                    let id = req.id;
                    let progress = |phase: &str, done: usize, total: usize| {
                        // total 0 = a stage without a count (calibration `centering`)
                        let ev = if total == 0 {
                            json!({"event": "progress", "id": id, "stage": phase})
                        } else {
                            json!({"event": "progress", "id": id, "phase": phase, "done": done, "total": total})
                        };
                        writer.line(&ev).is_ok()
                    };
                    dispatch(&req.args, ctx, &progress)
                };
                match r {
                    Ok(v) => json!({"id": req.id, "ok": true, "result": v}),
                    Err((code, msg)) => json!({"id": req.id, "ok": false, "error": msg, "code": code}),
                }
            }
        };
        writer.line(&reply)?;
        // After the reply: clients skip events until it arrives.
        if start_watch {
            spawn_watcher(ctx.clone(), writer.clone(), subs.closed.clone());
        }
        if let Some((id, motion)) = start_input {
            subs.input = Some(spawn_input(ctx.clone(), writer.clone(), id, motion));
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
        ctx.worker.wake(); // the last one: unsaved settings are committed
    });
}

/// Streams live positions of controller `id` until the returned flag is set.
fn spawn_input(ctx: Arc<Ctx>, w: Arc<Writer>, id: String, motion: bool) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    std::thread::spawn(move || input::watch(&ctx.hub, &id, motion, &flag, &mut |v| w.line(v).is_ok()));
    stop
}

type Failure = (&'static str, String);

/// `input watch [--motion] [--device <id>]`: the controller to stream and whether with motion (`Some`),
/// `input unwatch`: `None`.
fn input_target(args: &[String], hub: &Hub) -> Result<Option<(String, bool)>, Failure> {
    let (args, device) = split_device(args);
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["input", "watch", rest @ ..] if matches!(rest, [] | ["--motion"]) => {
            let (devices, motion) = (hub.get().1.devices, !rest.is_empty());
            let d = match (device, devices.as_slice()) {
                (Some(id), all) => {
                    all.iter().find(|d| d.id == id).ok_or_else(|| ("no_device", format!("no controller {id}")))?
                }
                (None, [d]) => d,
                (None, []) => return Err(("no_device", "no controller connected".into())),
                (None, _) => return Err(("bad_args", "several controllers connected; add --device <id>".into())),
            };
            if motion && d.mode != Mode::Dinput {
                return Err(("bad_args", "motion data is only available in D-input mode".into()));
            }
            Ok(Some((d.id.clone(), motion)))
        }
        ["input", "unwatch"] => Ok(None),
        _ => Err(("bad_args", "usage: input watch [--motion] [--device <id>] | input unwatch".into())),
    }
}

/// Splits a trailing `--device <id>` pair off the arguments.
fn split_device(args: &[String]) -> (&[String], Option<String>) {
    match args {
        [rest @ .., flag, id] if flag == "--device" => (rest, Some(id.clone())),
        _ => (args, None),
    }
}

/// Runs one request. `progress` is called on this thread, never on the worker's: a client that
/// does not read would otherwise block the worker, and with it every other client. It says whether the client is
/// still there.
fn dispatch(args: &[String], ctx: &Ctx, progress: &dyn Fn(&str, usize, usize) -> bool) -> Result<Value, Failure> {
    let cmd = args.first().map(String::as_str).ok_or(("bad_args", "empty args".to_string()))?;
    let no_extra =
        |n: usize| if args.len() > n { Err(("bad_args", format!("{cmd}: unexpected arguments"))) } else { Ok(()) };
    match cmd {
        "version" => {
            no_extra(1)?;
            Ok(json!({"daemon": eightbitdo_proto::VERSION, "protocol": PROTOCOL}))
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
        "firmware" if args.get(1).is_some_and(|a| a == "cancel") => {
            no_extra(2)?;
            Ok(json!({"cancelled": ctx.worker.update.cancel()}))
        }
        other => {
            let (args, device) = split_device(args);
            match ops::parse(args).map_err(|e| (e.code, e.msg))? {
                None => Err(("unknown_command", format!("unknown command: {other}"))),
                Some(op) => {
                    let update = &ctx.worker.update;
                    let updates = op.is_update();
                    if updates && device.is_some() {
                        // It would sound as if several could be connected.
                        return Err(("bad_args", "this command takes no --device: connect only one".into()));
                    }
                    if if updates { !update.start() } else { update.is_busy() } {
                        return Err(("device_busy", "a firmware update is running".into()));
                    }
                    let (done, rx) = channel();
                    let (steps, step) = channel::<(String, usize, usize)>();
                    let sink = Box::new(move |phase: &str, done: usize, total: usize| {
                        let _ = steps.send((phase.to_owned(), done, total));
                    });
                    let abandoned = Arc::new(AtomicBool::new(false));
                    let job = OpJob { device, op, progress: sink, done, abandoned: abandoned.clone() };
                    ctx.worker.submit(Job::Op(Box::new(job)));
                    let deadline = Instant::now() + if updates { UPDATE_WAIT } else { OP_WAIT };
                    loop {
                        match step.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                            // Nobody is left who could see how it ends. Refused if it is too late.
                            Ok((phase, done, total)) => {
                                if !progress(&phase, done, total) && updates {
                                    update.cancel();
                                }
                            }
                            Err(RecvTimeoutError::Disconnected) => break, // the job is over, with its result sent
                            Err(RecvTimeoutError::Timeout) => {
                                abandoned.store(true, Ordering::Relaxed);
                                if updates {
                                    update.cancel();
                                }
                                break;
                            }
                        }
                    }
                    match rx.try_recv() {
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

    fn test_ctx() -> (Arc<Ctx>, std::sync::mpsc::Receiver<Job>) {
        let gid = nix::unistd::getgid();
        let group = nix::unistd::Group::from_gid(gid).unwrap().unwrap().name;
        let (worker, jobs) = crate::worker::Handle::for_test();
        (Arc::new(Ctx { hub: Arc::new(hub_with(&["A"])), worker, access: Access::new(Some(group)) }), jobs)
    }

    /// The worker serves every client; one that never reads must only hang its own connection.
    #[test]
    fn a_client_that_does_not_read_cannot_block_the_worker() {
        let (ctx, jobs) = test_ctx();
        let (mut client, server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || connection(server, &ctx));
        client.write_all(b"{\"id\":1,\"args\":[\"profile\",\"list\"]}\n").unwrap();
        let Job::Op(mut job) = jobs.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("not an operation") };
        let (finished, rx) = channel();
        std::thread::spawn(move || {
            (0..20_000).for_each(|i| (job.progress)("read", i, 20_000)); // far more than a socket buffer
            finished.send(()).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(5)).expect("the worker is blocked by the client");
        drop(client);
    }

    /// Progress first, then the result, and nothing lost in between.
    #[test]
    fn progress_and_result_arrive_in_order() {
        let (ctx, jobs) = test_ctx();
        let (mut client, server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || connection(server, &ctx));
        client.write_all(b"{\"id\":1,\"args\":[\"profile\",\"list\"]}\n").unwrap();
        let Job::Op(mut job) = jobs.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("not an operation") };
        (job.progress)("read", 1, 2);
        job.done.send(Ok(json!("fine"))).unwrap();
        drop(job);
        let lines: Vec<Value> =
            BufReader::new(client).lines().take(2).map(|l| serde_json::from_str(&l.unwrap()).unwrap()).collect();
        assert_eq!((&lines[0]["done"], &lines[1]["result"]), (&json!(1), &json!("fine")));
    }

    fn install_line() -> Vec<u8> {
        let file = "00".repeat(UpdateFile::MAX_LEN);
        format!("{}\n", json!({"id": 1, "args": ["firmware", "install", file, "--confirm"]})).into_bytes()
    }

    /// Ctrl-C on the command line ends the client. Nobody would see how it ends, and in time nothing is lost.
    #[test]
    fn an_update_is_cancelled_when_its_client_goes_away() {
        let (ctx, jobs) = test_ctx();
        let update = ctx.worker.update.clone();
        let (mut client, server) = UnixStream::pair().unwrap();
        std::thread::spawn(move || connection(server, &ctx));
        client.write_all(&install_line()).unwrap();
        let Job::Op(mut job) = jobs.recv_timeout(Duration::from_secs(5)).unwrap() else { panic!("not an operation") };
        assert!(matches!(&job.op, ops::Op::FirmwareInstall(i) if i.confirm && i.file.len() == UpdateFile::MAX_LEN));
        (job.progress)("transfer", 1, 100);
        std::thread::sleep(Duration::from_millis(100));
        drop(client);
        let cancelled = (0..100).any(|_| {
            (job.progress)("transfer", 2, 100);
            std::thread::sleep(Duration::from_millis(20));
            update.is_cancelled()
        });
        assert!(cancelled && update.is_busy(), "until the worker has ended it");
    }

    /// The worker is busy with the update, so a cancel must not wait for it, and nothing may queue up behind it.
    #[test]
    fn during_an_update_everything_but_the_cancel_is_refused() {
        let (ctx, jobs) = test_ctx();
        let call = |args: &[&str]| {
            let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
            dispatch(&args, &ctx, &|_, _, _| true)
        };
        assert_eq!(call(&["firmware", "cancel"]), Ok(json!({"cancelled": false})));
        assert_eq!(call(&["firmware", "install", "00", "--device", "A"]).unwrap_err().0, "bad_args");
        assert_eq!(call(&["firmware", "recover", "--device", "A"]).unwrap_err().0, "bad_args");
        assert!(ctx.worker.update.start(), "a refused call does not count as one");
        let update = [&["firmware", "install", "00"][..], &["firmware", "recover", "--confirm"]];
        for args in [&["profile", "list"][..], &["rumble", "hold", "0", "0"]].into_iter().chain(update) {
            assert_eq!(call(args).unwrap_err().0, "device_busy", "{args:?}");
        }
        assert!(jobs.try_recv().is_err());
        assert_eq!(call(&["firmware", "cancel"]), Ok(json!({"cancelled": true})));
        assert!(call(&["status"]).is_ok());
    }

    #[test]
    fn one_user_cannot_use_up_all_connections() {
        let mut open = HashMap::new();
        assert_eq!((0..100).filter(|_| admit(&mut open, 1000)).count(), MAX_PER_USER);
        assert!(admit(&mut open, 1001), "another user still gets in");
        leave(&mut open, 1000);
        assert!(admit(&mut open, 1000) && !admit(&mut open, 1000));
    }

    /// A leaked watcher keeps the worker polling the controller for nobody.
    #[test]
    fn a_connection_that_ends_with_an_error_ends_its_watcher() {
        let (ctx, _jobs) = test_ctx();
        let hub = ctx.hub.clone();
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
                mode: Mode::Xinput,
                connection: Connection::Dongle,
                battery_percent: None,
                charging: None,
                firmware: None,
                colour: None,
                hidraw: "/dev/hidraw13".into(),
                profiles: None,
                extra_rev: 0,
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
        assert_eq!(input_target(&a(&["input", "watch"]), &one), Ok(Some(("A".into(), false))));
        assert_eq!(input_target(&a(&["input", "unwatch"]), &one), Ok(None));
        assert_eq!(input_target(&a(&["input", "watch", "--device", "B"]), &one).unwrap_err().0, "no_device");
        let two = hub_with(&["A", "B"]);
        assert_eq!(input_target(&a(&["input", "watch"]), &two).unwrap_err().0, "bad_args");
        assert_eq!(input_target(&a(&["input", "watch", "--device", "B"]), &two), Ok(Some(("B".into(), false))));
        assert_eq!(input_target(&a(&["input", "watch"]), &hub_with(&[])).unwrap_err().0, "no_device");
        assert_eq!(input_target(&a(&["input", "start"]), &one).unwrap_err().0, "bad_args");
    }

    /// Motion is in no X-input report: waiting for it there would show nothing and say nothing.
    #[test]
    fn motion_is_refused_in_xinput_mode() {
        let args = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let watch = args(&["input", "watch", "--motion", "--device", "A"]);
        let hub = hub_with(&["A"]);
        let (code, msg) = input_target(&watch, &hub).unwrap_err();
        assert!(code == "bad_args" && msg.contains("D-input"), "{msg}");
        let mut state = hub.get().1;
        state.devices[0].mode = Mode::Dinput;
        hub.set(state);
        assert_eq!(input_target(&watch, &hub), Ok(Some(("A".into(), true))));
    }
}
