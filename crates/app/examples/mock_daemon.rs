//! Mock daemon for running the app without root or hardware.
//!
//!   EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --example mock_daemon
//!   EIGHTBITDO4LINUX_SOCKET=/tmp/mock.sock cargo run -p eightbitdo4linux-app --bin 8bitdo4linux-app
//!
//! Serves the version-1 socket protocol (docs/socket-protocol.md): version, status, refresh, watch.
//! The dongle's battery drains; a second device (cable, battery unknown) comes and goes.
//! Set MOCK_NO_DEVICES=1 for the empty state, MOCK_DENY=1 to answer every client with access_denied.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Shared {
    watchers: Vec<UnixStream>,
    started: Instant,
}

fn state(started: Instant) -> Value {
    if std::env::var_os("MOCK_NO_DEVICES").is_some() {
        return json!({"protocol": 1, "devices": []});
    }
    let t = started.elapsed().as_secs();
    let mut devices = vec![json!({
        "id": "410F57A651", "model": "ultimate2", "name": "8BitDo Ultimate 2 Wireless",
        "connection": "dongle", "battery_percent": 100u64.saturating_sub(t / 5).max(1),
        "charging": null, "firmware": "1.10", "colour": 1, "hidraw": "/dev/hidraw13"
    })];
    if (t / 15) % 2 == 1 {
        devices.push(json!({
            "id": "8103CACEF3", "model": "ultimate2", "name": "8BitDo Ultimate 2 Wireless",
            "connection": "cable", "battery_percent": null, "charging": null, "firmware": "1.08"
        }));
    }
    json!({"protocol": 1, "devices": devices})
}

fn send(s: &mut UnixStream, v: &Value) -> bool {
    writeln!(s, "{v}").is_ok()
}

fn serve(stream: UnixStream, shared: Arc<Mutex<Shared>>) {
    let mut out = stream.try_clone().expect("clone");
    if std::env::var_os("MOCK_DENY").is_some() {
        send(&mut out, &json!({"ok": false, "error": "access denied (mock)", "code": "access_denied"}));
        return;
    }
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        let Ok(req) = serde_json::from_str::<Value>(&line) else {
            send(&mut out, &json!({"ok": false, "error": "bad request", "code": "bad_request"}));
            continue;
        };
        let (Some(id), Some(args)) = (req["id"].as_u64(), req["args"].as_array()) else {
            send(&mut out, &json!({"ok": false, "error": "missing id/args", "code": "bad_request"}));
            continue;
        };
        let started = shared.lock().unwrap().started;
        match args.first().and_then(Value::as_str) {
            Some("version") => {
                send(&mut out, &json!({"id": id, "ok": true, "result": {"daemon": "mock", "protocol": 1}}))
            }
            Some("status" | "refresh") => send(&mut out, &json!({"id": id, "ok": true, "result": state(started)})),
            Some("watch") => {
                let ok = send(&mut out, &json!({"id": id, "ok": true, "result": {"subscribed": true}}))
                    && send(&mut out, &json!({"event": "state", "state": state(started)}));
                if ok {
                    shared.lock().unwrap().watchers.push(out.try_clone().expect("clone"));
                }
                ok
            }
            _ => send(&mut out, &json!({"id": id, "ok": false, "error": "unknown command", "code": "unknown_command"})),
        };
    }
}

fn main() {
    let path = std::env::var("EIGHTBITDO4LINUX_SOCKET").unwrap_or_else(|_| {
        eprintln!("set EIGHTBITDO4LINUX_SOCKET to a writable socket path");
        std::process::exit(2);
    });
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("bind");
    eprintln!("mock daemon listening on {path}");
    let shared = Arc::new(Mutex::new(Shared { watchers: Vec::new(), started: Instant::now() }));

    let bg = shared.clone();
    std::thread::spawn(move || {
        let mut last = Value::Null;
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let mut sh = bg.lock().unwrap();
            let st = state(sh.started);
            if st == last {
                continue;
            }
            last = st.clone();
            sh.watchers.retain_mut(|w| send(w, &json!({"event": "state", "state": st})));
        }
    });

    for stream in listener.incoming().flatten() {
        let sh = shared.clone();
        std::thread::spawn(move || serve(stream, sh));
    }
}
