//! The newest firmware versions, from the public list on the vendor's server, and the files that it names. Asked
//! only when the user presses the button for it. The answer is untrusted: its size and texts are limited, and what has
//! not the expected form is left out. A file counts only if it is one of those that this tool knows by their hash.
//! The vendor's app reports every download to the server; this one does not.
//!
//! HTTPS is libsoup's: GTK's own dependencies bring it along on Arch, every distribution has it, and the system
//! keeps its TLS, certificates and proxy settings current. An own TLS stack (ureq with rustls) would be larger
//! than the whole app.

use eightbitdo_proto::firmware::Target;
use eightbitdo_proto::update::{Known, UpdateFile, VENDOR};
use gtk::prelude::*;
use gtk::{gio, glib};
use serde::Deserialize;
use serde_json::Value;
use soup::prelude::*;
use std::sync::OnceLock;
use std::time::Duration;

/// The page names it before anything is asked.
pub const HOST: &str = "support.8bitdo.com";
/// How the list calls the controller and the dongle.
const TYPES: [u32; 2] = [94, 95];
/// For both answers together.
const TIMEOUT: Duration = Duration::from_secs(10);
/// For the list and the file, which has up to 145 KB.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// The real answers have less than 2 KB.
const MAX_ANSWER: usize = 256 * 1024;
const MAX_NOTES: usize = 1000;

/// For tests: a server on this computer instead of the vendor's.
#[doc(hidden)]
pub static TEST_SERVER: OnceLock<String> = OnceLock::new();
/// For tests: other files than the vendor's, which are not in this repository. The daemon has its own list.
#[doc(hidden)]
pub static TEST_FILES: OnceLock<Vec<Known>> = OnceLock::new();

/// A version in hundredths: 1.10 is 110, as the controller itself counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(u32);

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let digits = |s: &str, max| (1..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit());
        let (major, minor) = s.trim().split_once('.').filter(|(a, b)| digits(a, 3) && digits(b, 2))?;
        format!("{major}{minor:0<2}").parse().ok().map(Version)
    }
}

/// As the firmware itself counts.
impl From<u16> for Version {
    fn from(v: u16) -> Version {
        Version(v.into())
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0 % 100)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Release {
    pub version: Version,
    /// As year-month-day.
    pub date: Option<String>,
    /// Plain text in English, maybe empty.
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Unreachable,
    Timeout,
    Insecure,
    Status(u32),
    OddAnswer,
    /// The list does not name a file of this version on the same server.
    NoFile,
    /// Another file than the known one.
    WrongFile,
}

impl Problem {
    pub fn text(self) -> String {
        match self {
            Problem::Unreachable => format!("{HOST} cannot be reached. Is this computer online?"),
            Problem::Timeout => format!("{HOST} did not answer in time. Try again later."),
            Problem::Insecure => format!("No secure connection to {HOST} was possible, so nothing was sent."),
            Problem::Status(n) => format!("{HOST} answered with an error ({n}). Try again later."),
            Problem::OddAnswer => format!("{HOST} gave an answer that this app does not understand."),
            Problem::NoFile => format!("{HOST} does not offer a file of this version."),
            Problem::WrongFile => {
                format!("The file from {HOST} is not the one that this app knows for this version, so it is not used.")
            }
        }
    }
}

/// The newest version for the controller and for the dongle.
pub async fn newest() -> Result<[Release; 2], Problem> {
    newest_from(server(), TIMEOUT).await
}

fn server() -> String {
    TEST_SERVER.get().cloned().unwrap_or_else(|| format!("https://{HOST}"))
}

async fn newest_from(base: String, timeout: Duration) -> Result<[Release; 2], Problem> {
    in_time(timeout, move |c| {
        let [controller, dongle] = TYPES.map(|t| ask(&base, t, c).and_then(|a| parse(&a, t)));
        Ok([controller?, dongle?])
    })
    .await
}

/// The vendor's file of this version, checked.
pub async fn download(target: Target, version: Version) -> Result<Vec<u8>, Problem> {
    let known = TEST_FILES.get().map_or(&VENDOR[..], |f| f);
    download_from(server(), known, target, version).await
}

async fn download_from(
    base: String,
    known: &'static [Known],
    target: Target,
    version: Version,
) -> Result<Vec<u8>, Problem> {
    in_time(DOWNLOAD_TIMEOUT, move |c| {
        let firmware_type = TYPES[usize::from(target == Target::Dongle)];
        let list = entries(&ask(&base, firmware_type, c)?, firmware_type)?;
        let url = list.into_iter().find(|(r, _)| r.version == version).and_then(|(_, url)| url);
        // The slash ends the name of the host.
        let url = url.filter(|u| u.starts_with(&format!("{base}/"))).ok_or(Problem::NoFile)?;
        let message = soup::Message::new("GET", &url).map_err(|_| Problem::NoFile)?;
        let file = fetch(&message, UpdateFile::MAX_LEN, c)?;
        let checked = UpdateFile::parse_as(&file, known).map_err(|_| Problem::WrongFile)?;
        if (checked.target(), Version::from(checked.version())) != (target, version) {
            return Err(Problem::WrongFile);
        }
        Ok(file)
    })
    .await
}

/// Runs `work` on another thread, which gives up when the time is over.
async fn in_time<T: Send + 'static>(
    timeout: Duration,
    work: impl FnOnce(&gio::Cancellable) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    let cancel = gio::Cancellable::new();
    let c = cancel.clone();
    let work = gio::spawn_blocking(move || work(&c));
    match glib::future_with_timeout(timeout, work).await {
        Ok(done) => done.unwrap_or(Err(Problem::OddAnswer)), // it panicked
        Err(_) => {
            cancel.cancel();
            Err(Problem::Timeout)
        }
    }
}

fn ask(base: &str, firmware_type: u32, cancel: &gio::Cancellable) -> Result<Vec<u8>, Problem> {
    let url = format!("{base}/restapi/link/v1/client/firmware/select?firmware_type={firmware_type}&beta=0");
    let message = soup::Message::new("POST", &url).map_err(|_| Problem::Unreachable)?;
    message.set_request_body_from_bytes(Some("application/json"), Some(&glib::Bytes::from_static(b"")));
    fetch(&message, MAX_ANSWER, cancel)
}

/// The body of the answer.
fn fetch(message: &soup::Message, max: usize, cancel: &gio::Cancellable) -> Result<Vec<u8>, Problem> {
    // The user was told which server is asked, so no other one is.
    message.add_flags(soup::MessageFlags::NO_REDIRECT);
    let session = soup::Session::builder().user_agent(concat!("8bitdo4linux/", env!("CARGO_PKG_VERSION"))).build();
    let answer = session.send(message, Some(cancel)).map_err(|e| problem(&e))?;
    if message.status_code() != 200 {
        return Err(Problem::Status(message.status_code()));
    }
    let mut all = Vec::new();
    loop {
        let part = answer.read_bytes(16 * 1024, Some(cancel)).map_err(|e| problem(&e))?;
        if part.is_empty() {
            return Ok(all);
        }
        all.extend_from_slice(&part);
        if all.len() > max {
            return Err(Problem::OddAnswer);
        }
    }
}

fn problem(e: &glib::Error) -> Problem {
    if e.is::<gio::TlsError>() {
        Problem::Insecure
    } else if e.matches(gio::IOErrorEnum::TimedOut) {
        Problem::Timeout
    } else {
        Problem::Unreachable
    }
}

fn parse(answer: &[u8], firmware_type: u32) -> Result<Release, Problem> {
    // By number: nothing says that the list is sorted.
    let newest = entries(answer, firmware_type)?.into_iter().max_by_key(|(r, _)| r.version);
    newest.map(|(r, _)| r).ok_or(Problem::OddAnswer)
}

/// All versions in the list with the addresses of their files.
fn entries(answer: &[u8], firmware_type: u32) -> Result<Vec<(Release, Option<String>)>, Problem> {
    #[derive(Deserialize)]
    struct Answer {
        code: i64,
        data: Vec<Value>,
    }
    #[derive(Deserialize)]
    struct Item {
        firmware_type: u32,
        file_version: String,
        #[serde(default)]
        beta: i64,
    }
    let a: Answer = serde_json::from_slice(answer).ok().filter(|a: &Answer| a.code == 200).ok_or(Problem::OddAnswer)?;
    let release = |v: &Value| {
        let i = Item::deserialize(v).ok().filter(|i| i.firmware_type == firmware_type && i.beta == 0)?;
        let version = Version::parse(&i.file_version)?;
        let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or_default();
        let date = text("created_at").get(..10).filter(|d| is_date(d)).map(str::to_owned);
        let url = v.get("fileURL").and_then(Value::as_str).map(str::to_owned);
        Some((Release { version, date, notes: notes(text("readme_en")) }, url))
    };
    Ok(a.data.iter().filter_map(release).collect())
}

fn is_date(s: &str) -> bool {
    s.bytes().enumerate().all(|(i, b)| if matches!(i, 4 | 7) { b == b'-' } else { b.is_ascii_digit() })
}

/// The release notes without empty lines and control characters, cut if they are too long.
fn notes(s: &str) -> String {
    let lines: Vec<String> = s
        .lines()
        .map(|l| l.chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned())
        .filter(|l| !l.is_empty())
        .collect();
    let all = lines.join("\n");
    match all.char_indices().nth(MAX_NOTES) {
        Some((at, _)) => format!("{}\u{2026}", &all[..at]),
        None => all,
    }
}

#[cfg(test)]
#[path = "../../proto/src/update/synthetic.rs"]
mod synthetic;
#[cfg(test)]
mod tests {
    use super::*;
    use eightbitdo_proto::update::sha256;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    fn item(version: &str) -> Value {
        json!({"created_at": "2026-05-13", "fileName": "x", "firmware_type": 94, "file_version": version,
            "fileURL": "https://example.invalid/x.dat", "readme": "?", "readme_en": "1. One.\r\n2. Two.", "beta": 0})
    }

    fn answer(items: &[Value]) -> Vec<u8> {
        json!({"code": 200, "message": "", "data": items}).to_string().into_bytes()
    }

    #[test]
    fn versions_count_in_hundredths() {
        let v = |s| Version::parse(s).unwrap();
        assert!(v("1.10") > v("1.09") && v("2.00") > v("1.99"));
        assert_eq!((v("1.1"), v("1.10").to_string(), v("1.06").to_string()), (v("1.10"), "1.10".into(), "1.06".into()));
        for odd in ["", "1", "1.", ".1", "1.100", "1.-1", "+1.10", "1.10b", "9999.10", "1.1.0", "\u{661}.10"] {
            assert_eq!(Version::parse(odd), None, "{odd}");
        }
    }

    /// Why: an update must not be missed, or an old one offered, because of the order of the list.
    #[test]
    fn the_newest_is_the_highest_number_wherever_it_stands() {
        for order in [["1.09", "1.11", "1.10"], ["1.11", "1.10", "1.09"], ["1.09", "1.10", "1.11"]] {
            let r = parse(&answer(&order.map(item)), 94).unwrap();
            assert_eq!(r.version.to_string(), "1.11", "{order:?}");
            assert_eq!((r.date.as_deref(), r.notes.as_str()), (Some("2026-05-13"), "1. One.\n2. Two."));
        }
    }

    #[test]
    fn what_does_not_fit_is_left_out() {
        let with = |key: &str, v: Value| {
            let mut i = item("1.20");
            i[key] = v;
            i
        };
        let bad = [
            with("beta", json!(1)),
            with("firmware_type", json!(95)),
            with("file_version", json!("newest")),
            with("file_version", json!(1.2)),
            json!("text"),
            Value::Null,
        ];
        for b in bad {
            assert_eq!(parse(&answer(&[b.clone(), item("1.10")]), 94).unwrap().version.to_string(), "1.10", "{b}");
            assert_eq!(parse(&answer(&[b]), 94), Err(Problem::OddAnswer));
        }
        // Without date or notes it is a version all the same.
        for (key, v) in
            [("created_at", json!("soon")), ("created_at", json!("2026-05-\u{e4}\u{e4}")), ("readme_en", json!(7))]
        {
            assert_eq!(parse(&answer(&[with(key, v)]), 94).unwrap().version.to_string(), "1.20");
        }
        for odd in
            [&b"<html>"[..], b"", b"[]", br#"{"code":500,"data":[]}"#, br#"{"code":200}"#, br#"{"code":200,"data":[]}"#]
        {
            assert_eq!(parse(odd, 94), Err(Problem::OddAnswer));
        }
    }

    #[test]
    fn notes_are_short_and_have_no_control_characters() {
        assert_eq!(notes("a\u{1b}[1m\u{0}b\r\n\r\n  c "), "a[1mb\nc");
        assert_eq!(notes(&"\u{e4}".repeat(5000)).chars().count(), MAX_NOTES + 1);
    }

    /// A server on this computer that gives these answers in turn, and what it was asked.
    fn server(answers: Vec<Vec<u8>>) -> (String, mpsc::Receiver<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || serve(&l, answers, &tx));
        (url, rx)
    }

    fn serve(l: &TcpListener, answers: Vec<Vec<u8>>, asked: &mpsc::Sender<String>) {
        for a in answers {
            let (mut s, _) = l.accept().unwrap();
            let (mut head, mut b) = (Vec::new(), [0]);
            while !head.ends_with(b"\r\n\r\n") && s.read(&mut b).unwrap() == 1 {
                head.push(b[0]);
            }
            let _ = asked.send(String::from_utf8(head).unwrap());
            let _ = s.write_all(&a);
            if a.is_empty() {
                std::thread::sleep(Duration::from_secs(3)); // it never answers
            }
        }
    }

    fn http(status: &str, body: &[u8]) -> Vec<u8> {
        let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
        [head.as_bytes(), body].concat()
    }

    fn get(url: String, timeout: Duration) -> Result<[Release; 2], Problem> {
        let c = glib::MainContext::new();
        c.with_thread_default(|| c.block_on(newest_from(url, timeout))).unwrap()
    }

    #[test]
    fn asks_for_both_lists_and_tells_nothing_about_the_user() {
        let mut dongle = item("1.06");
        dongle["firmware_type"] = json!(95);
        let (url, asked) = server(vec![http("200 OK", &answer(&[item("1.10")])), http("200 OK", &answer(&[dongle]))]);
        let r = get(url, TIMEOUT).unwrap();
        assert_eq!(r.map(|r| r.version.to_string()), ["1.10", "1.06"]);
        for t in TYPES {
            let head = asked.recv().unwrap().to_lowercase();
            let mut lines = head.lines();
            let path = format!("post /restapi/link/v1/client/firmware/select?firmware_type={t}&beta=0 http/1.1");
            assert_eq!(lines.next(), Some(path.as_str()));
            let mut names: Vec<_> = lines.filter_map(|l| l.split_once(':').map(|(n, _)| n)).collect();
            names.sort_unstable();
            assert_eq!(
                names,
                ["accept-encoding", "connection", "content-length", "content-type", "host", "user-agent"]
            );
            assert!(head.contains("content-length: 0\r\n"));
            assert!(head.contains(concat!("user-agent: 8bitdo4linux/", env!("CARGO_PKG_VERSION"), "\r\n")));
        }
    }

    #[test]
    fn every_failure_is_told_apart() {
        let one = |a: Vec<u8>| get(server(vec![a]).0, TIMEOUT).unwrap_err();
        assert_eq!(one(http("503 Busy", b"")), Problem::Status(503));
        assert_eq!(one(http("200 OK", b"<html>")), Problem::OddAnswer);
        assert_eq!(one(http("200 OK", &vec![b' '; MAX_ANSWER + 1])), Problem::OddAnswer, "too long");
        assert_eq!(get(server(vec![vec![]]).0, Duration::from_millis(300)), Err(Problem::Timeout));
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert_eq!(get(format!("http://{closed}"), TIMEOUT), Err(Problem::Unreachable));
        assert_eq!(Problem::Unreachable.text(), "support.8bitdo.com cannot be reached. Is this computer online?");
    }

    /// Why: the user was told which server is asked.
    #[test]
    fn a_redirect_is_not_followed() {
        let (other, asked) = server(vec![http("200 OK", &answer(&[item("1.10")]))]);
        let to = format!("HTTP/1.1 302 Found\r\nLocation: {other}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        assert_eq!(get(server(vec![to.into_bytes()]).0, TIMEOUT), Err(Problem::Status(302)));
        assert!(asked.try_recv().is_err());
    }

    /// Downloads controller 1.10 from a server whose list has this address of the file, and what was asked for after
    /// the list.
    fn download(url: impl Fn(&str) -> String, file: &[u8], known: Vec<Known>) -> (Result<Vec<u8>, Problem>, String) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        let mut item = item("1.10");
        item["fileURL"] = json!(url(&base));
        let (tx, asked) = mpsc::channel();
        let answers = [http("200 OK", &answer(&[item])), http("200 OK", file)];
        std::thread::spawn(move || serve(&l, answers.to_vec(), &tx));
        let c = glib::MainContext::new();
        let work = download_from(base, known.leak(), Target::ControllerOnCable, Version(110));
        let r = c.with_thread_default(|| c.block_on(work)).unwrap();
        (r, asked.try_iter().skip(1).collect())
    }

    fn known(file: &[u8], target: Target, version: u16) -> Vec<Known> {
        vec![Known { target, version, sha256: sha256(file).leak() }]
    }

    #[test]
    fn the_known_file_is_taken_from_the_address_in_the_list() {
        let file = synthetic::file(0x6012, 110, 1);
        let known = known(&file, Target::ControllerOnCable, 110);
        let (r, asked) = download(|base| format!("{base}/bd-uploads/a.dat"), &file, known);
        assert!(r.unwrap() == file);
        assert!(asked.starts_with("GET /bd-uploads/a.dat HTTP/1.1\r\n"), "{asked}");
    }

    /// Why: a file that is not the expected one must not even reach the daemon, and the user was told which
    /// server is asked.
    #[test]
    fn no_other_file_and_no_other_server_is_taken() {
        let file = synthetic::file(0x6012, 110, 1);
        let cable = Target::ControllerOnCable;
        let there = |base: &str| format!("{base}/a.dat");
        let wrong = |sent: &[u8], known| download(there, sent, known).0.unwrap_err();
        assert_eq!(wrong(&synthetic::file(0x6012, 110, 2), known(&file, cable, 110)), Problem::WrongFile);
        assert_eq!(wrong(&file[..1000], known(&file, cable, 110)), Problem::WrongFile);
        assert_eq!(wrong(&vec![0; UpdateFile::MAX_LEN + 1], known(&file, cable, 110)), Problem::OddAnswer, "too long");
        // Known, but not what was chosen.
        for (pid, target, version) in [(0x6012, cable, 109), (0x6013, Target::Dongle, 110)] {
            let other = synthetic::file(pid, version, 1);
            assert_eq!(wrong(&other, known(&other, target, version)), Problem::WrongFile);
        }
        let elsewhere: [fn(&str) -> String; 4] = [
            |_| "https://example.invalid/a.dat".into(),
            |base| format!("{base}.example.invalid/a.dat"),
            |base| format!("{base}@example.invalid/a.dat"),
            |_| "/a.dat".into(),
        ];
        for url in elsewhere {
            let (r, asked) = download(url, &file, known(&file, cable, 110));
            assert_eq!((r, asked.as_str()), (Err(Problem::NoFile), ""));
        }
    }

    /// A server that does not speak TLS (or not with a valid certificate) gets no request.
    #[test]
    fn without_tls_nothing_is_asked() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}");
            let _ = s.read(&mut [0; 2000]);
        });
        assert_eq!(get(url, TIMEOUT), Err(Problem::Insecure));
    }
}
