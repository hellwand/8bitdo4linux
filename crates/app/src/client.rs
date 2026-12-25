//! Client of the daemon socket (docs/socket-protocol.md): line parsing, connection loop with
//! bounded backoff. Runs in its own thread; the UI receives [`ClientEvent`]s over a channel.

use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

pub const DEFAULT_SOCKET: &str = "/run/8bitdo4linux/8bitdo4linux.sock";
pub const SOCKET_ENV: &str = "EIGHTBITDO4LINUX_SOCKET";
/// Highest protocol version this client understands.
pub const SUPPORTED_PROTOCOL: u32 = 1;
const MAX_BACKOFF: Duration = Duration::from_secs(5);
const WATCH_ID: u64 = 1;
const VERSION_ID: u64 = 2;

pub fn socket_path() -> PathBuf {
    match std::env::var_os(SOCKET_ENV) {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => PathBuf::from(DEFAULT_SOCKET),
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct State {
    #[serde(default)]
    pub protocol: u32,
    #[serde(default)]
    pub devices: Vec<Device>,
    /// Version of the daemon, not part of its state object: added by [`spawn`]'s connection.
    #[serde(skip)]
    pub daemon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Device {
    pub id: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub connection: Connection,
    #[serde(default)]
    pub battery_percent: Option<u8>,
    #[serde(default)]
    pub charging: Option<bool>,
    #[serde(default)]
    pub firmware: Option<String>,
    /// Profile summary the daemon adds to the state (shape not fixed yet): compared as a whole to
    /// notice changes, e.g. the active slot switched on the controller.
    #[serde(default)]
    pub profiles: Option<Value>,
    /// Counts the commands that may have changed a setting of an extra function.
    #[serde(default)]
    pub extra_rev: Option<u64>,
    /// Calibration session in progress (`null` when none).
    #[serde(default)]
    pub calibration: Option<Calibration>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Calibration {
    pub target: String,
    #[serde(default)]
    pub since: u64,
}

/// What the controller was switched on as. Daemons up to 0.2.0 do not tell, and know X-input only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Battery and live input only; the daemon refuses every command.
    Dinput,
    #[default]
    #[serde(other)]
    Xinput,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Connection {
    Dongle,
    Cable,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorReply {
    pub message: String,
    pub code: Option<String>,
}

impl ErrorReply {
    pub fn is_access_denied(&self) -> bool {
        self.code.as_deref() == Some("access_denied")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    Response {
        id: Option<u64>,
        outcome: Result<Value, ErrorReply>,
    },
    State(State),
    /// `{"event":"progress","id":N,...}` of a long-running command.
    Progress(Progress),
    /// `{"event":"input",...}` after `input watch`; `None` while the controller is not connected.
    Input(Option<InputSample>),
    /// An event this client does not know; ignored.
    OtherEvent(String),
}

/// Progress event of a long-running command (docs/socket-protocol.md: events carrying the request
/// `id`). Only `id` is specified; `message`, `done` and `total` are used when present.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub id: Option<u64>,
    pub message: Option<String>,
    /// Named stage of a multi-stage command (`calibrate start`: "centering").
    pub stage: Option<String>,
    /// What `done` and `total` count.
    pub phase: Option<String>,
    pub done: Option<u64>,
    pub total: Option<u64>,
}

impl Progress {
    /// 0.0..=1.0 if the daemon reported `done` and `total`.
    pub fn fraction(&self) -> Option<f64> {
        match (self.done, self.total) {
            (Some(d), Some(t)) if t > 0 => Some((d as f64 / t as f64).clamp(0.0, 1.0)),
            _ => None,
        }
    }
}

/// Live positions as games see them (`input watch`): sticks -1..1 per axis (y positive = down),
/// triggers 0..1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
pub struct InputSample {
    pub left: [f64; 2],
    pub right: [f64; 2],
    pub lt: f64,
    pub rt: f64,
    /// Buttons held down, as bits of a macro step.
    #[serde(default, rename = "buttons", deserialize_with = "button_keys")]
    pub keys: u16,
    /// Home is held too; macros have no code for it.
    #[serde(skip)]
    pub home: bool,
    /// P1, P2, L4 and R4, which only D-input mode reports.
    #[serde(skip)]
    pub extra: [bool; 4],
    /// Time of the change in milliseconds, for differences only.
    #[serde(default)]
    pub ms: u64,
}

fn button_keys<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    Vec::<String>::deserialize(d).map(|names| crate::macro_steps::keys_from_names(&names))
}

pub fn parse_line(line: &str) -> Result<Frame, String> {
    let v: Value = serde_json::from_str(line.trim()).map_err(|e| format!("invalid JSON: {e}"))?;
    let obj = v.as_object().ok_or("not a JSON object")?;
    if let Some(ev) = obj.get("event").and_then(Value::as_str) {
        if ev == "state" {
            let st = obj.get("state").ok_or("state event without state")?;
            let st = State::deserialize(st).map_err(|e| format!("bad state: {e}"))?;
            return Ok(Frame::State(st));
        }
        if ev == "progress" {
            return Ok(Frame::Progress(Progress {
                id: obj.get("id").and_then(Value::as_u64),
                message: obj.get("message").and_then(Value::as_str).map(str::to_owned),
                stage: obj.get("stage").and_then(Value::as_str).map(str::to_owned),
                phase: obj.get("phase").and_then(Value::as_str).map(str::to_owned),
                done: obj.get("done").and_then(Value::as_u64),
                total: obj.get("total").and_then(Value::as_u64),
            }));
        }
        if ev == "input" {
            if obj.get("connected").and_then(Value::as_bool) == Some(false) {
                return Ok(Frame::Input(None));
            }
            let mut s = InputSample::deserialize(&v).map_err(|e| format!("bad input: {e}"))?;
            let buttons = obj.get("buttons").and_then(Value::as_array);
            let held = ["Home", "P1", "P2", "L4", "R4"].map(|n| buttons.is_some_and(|b| b.iter().any(|b| b == n)));
            let [home, extra @ ..] = held;
            (s.home, s.extra) = (home, extra);
            return Ok(Frame::Input(Some(s)));
        }
        return Ok(Frame::OtherEvent(ev.to_owned()));
    }
    let ok = obj.get("ok").and_then(Value::as_bool).ok_or("neither event nor response")?;
    let id = obj.get("id").and_then(Value::as_u64);
    let outcome = if ok {
        Ok(obj.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(ErrorReply {
            message: obj.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_owned(),
            code: obj.get("code").and_then(Value::as_str).map(str::to_owned),
        })
    };
    Ok(Frame::Response { id, outcome })
}

/// Why there is no live connection; the UI maps each to an empty state with advice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    NotRunning,
    AccessDenied,
    /// Daemon speaks a newer protocol than this app.
    Incompatible(u32),
    Other(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClientEvent {
    Connecting,
    State(State),
    Problem(Problem),
}

pub fn classify_connect_error(e: &std::io::Error) -> Problem {
    match e.kind() {
        ErrorKind::NotFound | ErrorKind::ConnectionRefused => Problem::NotRunning,
        ErrorKind::PermissionDenied => Problem::AccessDenied,
        _ => Problem::Other(e.to_string()),
    }
}

/// 250 ms, doubling, capped at 5 s.
pub fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(250u64.saturating_mul(1u64 << attempt.min(10))).min(MAX_BACKOFF)
}

/// Starts the client thread. It ends when the receiver is dropped.
pub fn spawn(path: PathBuf) -> async_channel::Receiver<ClientEvent> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("daemon-client".into())
        .spawn(move || run(&path, &tx))
        .expect("spawn client thread");
    rx
}

fn run(path: &std::path::Path, tx: &async_channel::Sender<ClientEvent>) {
    let mut attempt = 0u32;
    let mut last: Option<ClientEvent> = None;
    // Sends only when the event differs from the previous one, so retries do not redraw the UI.
    let emit = |ev: ClientEvent, last: &mut Option<ClientEvent>| -> bool {
        if last.as_ref() == Some(&ev) {
            return true;
        }
        *last = Some(ev.clone());
        tx.send_blocking(ev).is_ok()
    };
    loop {
        if last.is_none() && !emit(ClientEvent::Connecting, &mut last) {
            return;
        }
        match UnixStream::connect(path) {
            Ok(stream) => {
                let mut got_state = false;
                let ended = session(stream, &mut |ev| {
                    got_state |= matches!(ev, ClientEvent::State(_));
                    emit(ev, &mut last)
                });
                if got_state {
                    attempt = 0;
                }
                match ended {
                    Ended::ReceiverGone => return,
                    Ended::Closed => {
                        // Daemon went away: forget everything shown so far.
                        last = None;
                    }
                    Ended::Problem(p) => {
                        if !emit(ClientEvent::Problem(p), &mut last) {
                            return;
                        }
                    }
                }
            }
            Err(e) => {
                if !emit(ClientEvent::Problem(classify_connect_error(&e)), &mut last) {
                    return;
                }
            }
        }
        std::thread::sleep(backoff(attempt));
        attempt = attempt.saturating_add(1);
    }
}

enum Ended {
    ReceiverGone,
    Closed,
    Problem(Problem),
}

fn session(stream: UnixStream, emit: &mut dyn FnMut(ClientEvent) -> bool) -> Ended {
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(e) => return Ended::Problem(Problem::Other(e.to_string())),
    };
    // The version first: its answer then is there before the first state.
    for (id, cmd) in [(VERSION_ID, "version"), (WATCH_ID, "watch")] {
        if writeln!(writer, "{}", json!({"id": id, "args": [cmd]})).is_err() {
            return Ended::Closed;
        }
    }
    let mut daemon = None;
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { return Ended::Closed };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(frame) = parse_line(&line) else { continue };
        let ev = match frame {
            Frame::State(st) if st.protocol > SUPPORTED_PROTOCOL => {
                return Ended::Problem(Problem::Incompatible(st.protocol));
            }
            Frame::State(st) => ClientEvent::State(State { daemon: daemon.clone(), ..st }),
            Frame::Response { id: Some(VERSION_ID), outcome } => {
                // Only for display: a daemon that cannot tell still works.
                daemon = outcome.ok().and_then(|v| v.get("daemon")?.as_str().map(str::to_owned));
                continue;
            }
            Frame::Response { outcome: Err(e), .. } if e.is_access_denied() => {
                return Ended::Problem(Problem::AccessDenied);
            }
            Frame::Response { outcome: Err(e), .. } => return Ended::Problem(Problem::Other(e.message)),
            Frame::Response { .. } | Frame::Progress(_) | Frame::Input(_) | Frame::OtherEvent(_) => continue,
        };
        if !emit(ev) {
            return Ended::ReceiverGone;
        }
    }
    Ended::Closed
}

/// Why a request did not produce a result.
#[derive(Debug, Clone, PartialEq)]
pub enum RpcError {
    /// The daemon answered `ok: false`.
    Remote(ErrorReply),
    /// Connection or framing problem.
    Transport(String),
}

impl RpcError {
    /// Text for a toast: the daemon's own message.
    pub fn message(&self) -> String {
        match self {
            RpcError::Remote(e) => e.message.clone(),
            RpcError::Transport(t) => format!("Connection to the daemon failed: {t}"),
        }
    }
    pub fn code(&self) -> Option<&str> {
        match self {
            RpcError::Remote(e) => e.code.as_deref(),
            RpcError::Transport(_) => None,
        }
    }
}

/// Longest wait for one reply line. Longer than the daemon waits for an operation (300 s, it may
/// queue behind others): the daemon must be the one to give up, or a write reported as failed
/// could still happen.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(310);

/// One request on its own connection (the watch connection stays untouched). Progress events
/// carrying `id` are passed to `on_progress` (assumption: the daemon sends them on the
/// connection that issued the request).
pub fn request(
    path: &std::path::Path,
    id: u64,
    args: &[String],
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Value, RpcError> {
    let transport = |e: std::io::Error| RpcError::Transport(e.to_string());
    let stream = UnixStream::connect(path).map_err(transport)?;
    stream.set_read_timeout(Some(REQUEST_TIMEOUT)).map_err(transport)?;
    let mut writer = stream.try_clone().map_err(transport)?;
    writeln!(writer, "{}", json!({"id": id, "args": args})).map_err(transport)?;
    for line in BufReader::new(stream).lines() {
        let line = line.map_err(transport)?;
        if line.trim().is_empty() {
            continue;
        }
        match parse_line(&line) {
            Ok(Frame::Response { id: rid, outcome }) if rid == Some(id) || rid.is_none() => {
                return outcome.map_err(RpcError::Remote);
            }
            Ok(Frame::Progress(p)) if p.id == Some(id) => on_progress(p),
            _ => {}
        }
    }
    Err(RpcError::Transport("connection closed before the reply".into()))
}

/// A running `input watch` on its own connection. Dropping it closes the connection, which ends
/// the subscription in the daemon.
pub struct InputWatch(UnixStream);

impl Drop for InputWatch {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

/// Subscribes to the live positions of a controller (`device` with several). The receiver gets
/// every sample (`None` = controller not connected) and closes when the stream ends.
pub fn watch_input(
    path: &std::path::Path,
    device: Option<&str>,
) -> std::io::Result<(InputWatch, async_channel::Receiver<Option<InputSample>>)> {
    let stream = UnixStream::connect(path)?;
    let mut args = vec!["input", "watch"];
    if let Some(d) = device {
        args.extend(["--device", d]);
    }
    writeln!(&stream, "{}", json!({"id": WATCH_ID, "args": args}))?;
    let reader = stream.try_clone()?;
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new().name("daemon-input".into()).spawn(move || {
        for line in BufReader::new(reader).lines() {
            match line.as_deref().map(parse_line) {
                Ok(Ok(Frame::Input(s))) => {
                    if tx.send_blocking(s).is_err() {
                        return;
                    }
                }
                Ok(Ok(Frame::Response { outcome: Err(_), .. })) | Err(_) => return,
                _ => {}
            }
        }
    })?;
    Ok((InputWatch(stream), rx))
}

/// Messages of a background job.
#[derive(Debug, Clone, PartialEq)]
pub enum JobMsg {
    Progress(Progress),
    /// One result per executed command (fewer than requested if `stop_on_error` cut it short).
    Done(Vec<Result<Value, RpcError>>),
}

/// Runs the commands one after another on a worker thread; the receiver gets progress and,
/// last, `Done`.
pub fn spawn_job(path: PathBuf, cmds: Vec<Vec<String>>, stop_on_error: bool) -> async_channel::Receiver<JobMsg> {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(100);
    let (tx, rx) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("daemon-job".into())
        .spawn(move || {
            let mut results = Vec::new();
            for (i, args) in cmds.iter().enumerate() {
                let id = NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let r = request(&path, id, args, &mut |mut p| {
                    // The bar runs once for all commands together.
                    if let (Some(d), Some(t)) = (&mut p.done, &mut p.total) {
                        *d += i as u64 * *t;
                        *t *= cmds.len() as u64;
                    }
                    let _ = tx.send_blocking(JobMsg::Progress(p));
                });
                let failed = r.is_err();
                results.push(r);
                if failed && stop_on_error {
                    break;
                }
            }
            let _ = tx.send_blocking(JobMsg::Done(results));
        })
        .expect("spawn job thread");
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE: &str = r#"{"protocol":1,"devices":[{"id":"A1B2C3D4E5","model":"ultimate2","name":"8BitDo Ultimate 2 Wireless","connection":"dongle","battery_percent":62,"charging":null,"firmware":"1.10","colour":1,"hidraw":"/dev/hidraw13","future":{"x":1}}],"extra":true}"#;

    #[test]
    fn state_object_with_unknown_fields_parses() {
        let line = format!(r#"{{"event":"state","state":{STATE}}}"#);
        let Frame::State(st) = parse_line(&line).unwrap() else { panic!("not a state") };
        assert_eq!(st.protocol, 1);
        let d = &st.devices[0];
        assert_eq!(d.id, "A1B2C3D4E5");
        assert_eq!(d.connection, Connection::Dongle);
        assert_eq!(d.battery_percent, Some(62));
        assert_eq!(d.charging, None);
        assert_eq!(d.firmware.as_deref(), Some("1.10"));
    }

    #[test]
    fn null_battery_and_firmware_mean_unknown_not_zero() {
        let line = r#"{"event":"state","state":{"protocol":1,"devices":[{"id":"a","model":"m","name":"n","connection":"cable","battery_percent":null,"charging":true,"firmware":null}]}}"#;
        let Frame::State(st) = parse_line(line).unwrap() else { panic!() };
        assert_eq!(st.devices[0].battery_percent, None);
        assert_eq!(st.devices[0].firmware, None);
        assert_eq!(st.devices[0].charging, Some(true));
        assert_eq!(st.devices[0].connection, Connection::Cable);
    }

    #[test]
    fn unknown_connection_kind_does_not_break_parsing() {
        let line = r#"{"event":"state","state":{"protocol":1,"devices":[{"id":"a","connection":"bluetooth"}]}}"#;
        let Frame::State(st) = parse_line(line).unwrap() else { panic!() };
        assert_eq!(st.devices[0].connection, Connection::Unknown);
    }

    /// Why: a daemon that does not tell the mode, or tells one that this app does not know, has a controller
    /// with settings; taking it for one in D-input mode would hide them.
    #[test]
    fn only_a_controller_that_says_so_is_in_dinput_mode() {
        for (mode, want) in [
            ("", Mode::Xinput),
            (r#","mode":"xinput""#, Mode::Xinput),
            (r#","mode":"dinput""#, Mode::Dinput),
            (r#","mode":"other""#, Mode::Xinput),
        ] {
            let d = format!(r#"{{"id":"a","connection":"dongle"{mode}}}"#);
            assert_eq!(serde_json::from_str::<Device>(&d).unwrap().mode, want, "{d}");
        }
    }

    #[test]
    fn error_response_keeps_code_and_message() {
        let f = parse_line(r#"{"id":1,"ok":false,"error":"nope","code":"access_denied"}"#).unwrap();
        let Frame::Response { id, outcome: Err(e) } = f else { panic!() };
        assert_eq!(id, Some(1));
        assert!(e.is_access_denied());
        assert_eq!(e.message, "nope");
    }

    #[test]
    fn error_without_id_or_code_is_accepted() {
        let f = parse_line(r#"{"ok":false,"error":"old daemon"}"#).unwrap();
        let Frame::Response { id: None, outcome: Err(e) } = f else { panic!() };
        assert!(!e.is_access_denied());
    }

    #[test]
    fn success_response_and_unknown_event() {
        assert_eq!(
            parse_line(r#"{"id":1,"ok":true,"result":{"subscribed":true}}"#).unwrap(),
            Frame::Response { id: Some(1), outcome: Ok(json!({"subscribed": true})) }
        );
        assert_eq!(parse_line(r#"{"event":"future","id":3}"#).unwrap(), Frame::OtherEvent("future".into()));
        assert_eq!(
            parse_line(r#"{"event":"progress","id":3,"message":"Writing","done":2,"total":8}"#).unwrap(),
            Frame::Progress(Progress {
                id: Some(3),
                message: Some("Writing".into()),
                done: Some(2),
                total: Some(8),
                ..Default::default()
            })
        );
        assert_eq!(
            parse_line(r#"{"event":"progress","id":3}"#).unwrap(),
            Frame::Progress(Progress { id: Some(3), ..Default::default() })
        );
    }

    #[test]
    fn stage_progress_is_parsed() {
        let f = parse_line(r#"{"event":"progress","id":9,"stage":"centering"}"#).unwrap();
        assert_eq!(f, Frame::Progress(Progress { id: Some(9), stage: Some("centering".into()), ..Default::default() }));
    }

    /// The live view draws from these fields; a lost controller must read as "no position", not
    /// as a stick resting in the centre.
    #[test]
    fn input_events_parse_and_disconnected_is_none() {
        let f = parse_line(
            r#"{"event":"input","device":"A","connected":true,"left":[0.5,-1.0],"right":[0.0,0.012],"lt":0.2,"rt":1.0,"buttons":["A","Home"],"ms":77}"#,
        );
        let want = InputSample {
            left: [0.5, -1.0],
            right: [0.0, 0.012],
            lt: 0.2,
            rt: 1.0,
            keys: 0x2000,
            home: true,
            extra: [false; 4],
            ms: 77,
        };
        assert_eq!(f.unwrap(), Frame::Input(Some(want)));
        assert_eq!(parse_line(r#"{"event":"input","device":"A","connected":false}"#).unwrap(), Frame::Input(None));
    }

    #[test]
    fn garbage_is_an_error() {
        assert!(parse_line("not json").is_err());
        assert!(parse_line("[1]").is_err());
        assert!(parse_line(r#"{"hello":1}"#).is_err());
    }

    #[test]
    fn backoff_is_bounded_at_five_seconds() {
        assert_eq!(backoff(0), Duration::from_millis(250));
        assert_eq!(backoff(1), Duration::from_millis(500));
        assert_eq!(backoff(4), Duration::from_secs(4));
        assert_eq!(backoff(5), Duration::from_secs(5));
        assert_eq!(backoff(u32::MAX), Duration::from_secs(5));
    }

    #[test]
    fn connect_errors_map_to_advice() {
        let e = |k| std::io::Error::from(k);
        assert_eq!(classify_connect_error(&e(ErrorKind::NotFound)), Problem::NotRunning);
        assert_eq!(classify_connect_error(&e(ErrorKind::ConnectionRefused)), Problem::NotRunning);
        assert_eq!(classify_connect_error(&e(ErrorKind::PermissionDenied)), Problem::AccessDenied);
    }

    #[test]
    fn client_follows_server_and_reconnects() {
        use std::os::unix::net::UnixListener;
        let dir = std::env::temp_dir().join(format!("8bd-app-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.sock");
        let rx = spawn(path.clone());
        assert_eq!(rx.recv_blocking().unwrap(), ClientEvent::Connecting);
        assert_eq!(rx.recv_blocking().unwrap(), ClientEvent::Problem(Problem::NotRunning));
        let listener = UnixListener::bind(&path).unwrap();
        // The second daemon does not know `version`: no reason to drop the connection.
        for (version, daemon) in [
            (r#"{"id":2,"ok":true,"result":{"daemon":"0.1.4","protocol":1}}"#, Some("0.1.4")),
            (r#"{"id":2,"ok":false,"error":"unknown","code":"unknown_command"}"#, None),
        ] {
            let (mut s, _) = listener.accept().unwrap();
            let mut reqs = BufReader::new(s.try_clone().unwrap()).lines();
            assert!(reqs.next().unwrap().unwrap().contains(r#""version""#));
            assert!(reqs.next().unwrap().unwrap().contains(r#""watch""#));
            writeln!(s, "{version}").unwrap();
            writeln!(s, r#"{{"id":1,"ok":true,"result":{{"subscribed":true}}}}"#).unwrap();
            writeln!(s, r#"{{"event":"state","state":{STATE}}}"#).unwrap();
            let mut got = rx.recv_blocking().unwrap();
            if got == ClientEvent::Connecting || matches!(got, ClientEvent::Problem(_)) {
                got = rx.recv_blocking().unwrap();
            }
            assert!(
                matches!(got, ClientEvent::State(ref st) if st.devices.len() == 1 && st.daemon.as_deref() == daemon)
            );
            drop(s); // server closes: client must come back
        }
        drop(rx);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
