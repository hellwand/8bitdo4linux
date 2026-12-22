//! Socket client used by the CLI.

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use serde_json::{Value, json};

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    next_id: u64,
}

impl Client {
    pub fn connect(path: &Path) -> io::Result<Self> {
        let s = UnixStream::connect(path).map_err(|e| {
            io::Error::new(e.kind(), format!("cannot connect to {} ({e}); is the daemon running?", path.display()))
        })?;
        Ok(Self { writer: s.try_clone()?, reader: BufReader::new(s), next_id: 1 })
    }

    pub fn read_line(&mut self) -> io::Result<Option<Value>> {
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        serde_json::from_str(&line).map(Some).map_err(io::Error::other)
    }

    /// Sends a request and returns the `result`, or the daemon's error message.
    pub fn call(&mut self, args: &[&str]) -> io::Result<Result<Value, String>> {
        self.call_with(args, &mut |_| {})
    }

    /// Like [`Client::call`], handing `progress` events of this request to `on_progress`.
    pub fn call_with(
        &mut self,
        args: &[&str],
        on_progress: &mut dyn FnMut(&Value),
    ) -> io::Result<Result<Value, String>> {
        let id = self.next_id;
        self.next_id += 1;
        writeln!(self.writer, "{}", json!({"id": id, "args": args}))?;
        loop {
            let Some(v) = self.read_line()? else {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "daemon closed the connection"));
            };
            // Events (progress carries the request id, but is not the answer) come first.
            if v.get("event").is_some() {
                if v["event"] == "progress" && v["id"] == id {
                    on_progress(&v);
                }
                continue;
            }
            // Access errors carry no matching id.
            if v["id"] == id || v.get("id").is_none() && v["ok"] == false {
                return Ok(if v["ok"] == true {
                    Ok(v["result"].clone())
                } else {
                    Err(v["error"].as_str().unwrap_or("unknown error").to_string())
                });
            }
        }
    }
}
