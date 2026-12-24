//! The switch-off time of a controller with the extra function for it (see [`eightbitdo_proto::switch_off`]).
//!
//! The controller acknowledges erases and writes that it did not do, and does not check where they go. So nothing is
//! sent unless the running firmware is recognised by all its checksums and the sector is empty or has a value of ours,
//! and only what is read back counts. Between erase and write the controller uses its standard, 15 minutes:
//! over the dongle, one that was not used for longer switches off right then, and the write does not arrive.

use eightbitdo_proto::commands;
use eightbitdo_proto::firmware::{Target, parse_checksum, parse_read};
use eightbitdo_proto::switch_off::{self, Stored, SwitchOff};
use eightbitdo_proto::ultimate2::parse_status;
use eightbitdo_proto::update::modules::SWITCH_OFF;
use serde_json::{Value, json};

use super::firmware::{Runs, ask, attached, runs};
use super::{OpError, Transport, execute};

const STANDARD: &str = "the controller switches off after its standard time, 15 minutes";

/// Is the controller behind the dongle? An error if its firmware does not have the function.
fn find(t: &mut dyn Transport) -> Result<bool, OpError> {
    let here = attached(t)?;
    let over_dongle = here.pid == Target::Dongle.pid();
    let (target, version, beta) = if over_dongle {
        let s = parse_status(&ask(t, commands::status())?).ok_or_else(|| OpError::device("unreadable status"))?;
        (Target::ControllerOverDongle, s.firmware, s.beta)
    } else {
        (Target::ControllerOnCable, here.firmware, here.beta)
    };
    match runs(t, target, version) {
        Ok(Runs::Known(f)) if !beta && f.contains(&&SWITCH_OFF) => Ok(over_dongle),
        Ok(_) => Err(OpError {
            code: "no_function",
            msg: "the firmware in the controller is not 8BitDo's 1.10 with the extra function \"switch-off time\", so the \
                  time cannot be set. How to install it: 8bitdo4linux firmware install --help"
                .into(),
        }),
        Err(e) => Err(e),
    }
}

fn stored(t: &mut dyn Transport, over_dongle: bool) -> Result<Stored, OpError> {
    let reply = ask(t, switch_off::read(over_dongle))?;
    parse_read(&reply).map(Stored::parse).ok_or_else(|| OpError::device("the controller refused to read the value"))
}

fn not_ours() -> OpError {
    OpError {
        code: "foreign_value",
        msg: "the place for the switch-off time in the controller holds something that this tool did not write, or a write \
              of it that was cut off. Nothing was changed. Most likely the controller switches off after its standard time, \
              15 minutes"
            .into(),
    }
}

/// `minutes` is `null` for never. `stored` is `false` if it is only the standard.
fn result(s: Stored) -> Result<Value, OpError> {
    match s {
        Stored::Nothing => Ok(json!({"minutes": 15, "stored": false})),
        Stored::Time(t) => Ok(json!({"minutes": t.minutes(), "stored": true})),
        Stored::Other => Err(not_ours()),
    }
}

pub fn get(t: &mut dyn Transport) -> Result<Value, OpError> {
    let over_dongle = find(t)?;
    result(stored(t, over_dongle)?)
}

/// Erases, and writes `want` if there is one. Never into a sector that was not read as empty.
fn change(t: &mut dyn Transport, over_dongle: bool, want: Option<SwitchOff>) -> Result<(), OpError> {
    let send = |t: &mut dyn Transport, r| execute(t, &[r], "write", &mut |_, _, _| {}).map(|_| ());
    send(t, switch_off::erase())?;
    if stored(t, over_dongle)? != Stored::Nothing {
        return Err(OpError::device("the controller did not erase the old value"));
    }
    want.map_or(Ok(()), |time| send(t, switch_off::write(time)))
}

/// Stores `want`, or with `None` nothing, which is the standard.
pub fn set(t: &mut dyn Transport, want: Option<SwitchOff>) -> Result<Value, OpError> {
    let over_dongle = find(t)?;
    let before = |e: OpError| OpError { msg: format!("nothing was changed: {}", e.msg), ..e };
    let old = stored(t, over_dongle).map_err(before)?;
    let sums = ask(t, switch_off::checksum(over_dongle)).map_err(before)?;
    let sums =
        parse_checksum(&sums).ok_or_else(|| before(OpError::device("the controller refused to read the place")))?;
    if old.sector_sums() != Some(sums) {
        return Err(not_ours());
    }
    let want = want.map_or((Stored::Nothing, None), |time| (Stored::Time(time), Some(time)));
    if old == want.0 {
        return result(old);
    }
    let done = change(t, over_dongle, want.1);
    let mut now = stored(t, over_dongle);
    if now == Ok(want.0) {
        return result(want.0); // also if only an answer was lost
    }
    if now == Ok(Stored::Other) {
        // The sector was ours before, so this is our own write. Left there, it would be refused from now on.
        _ = execute(t, &[switch_off::erase()], "write", &mut |_, _, _| {});
        now = stored(t, over_dongle);
    }
    let why = done.err().map_or_else(|| "the controller does not hold what was written".to_owned(), |e| e.msg);
    let is = match now {
        Ok(Stored::Time(_)) => "The time from before still counts".to_owned(),
        Ok(_) => format!("No time is stored now: {STANDARD}. Try it again"),
        Err(_) => {
            let new = want.1.and_then(SwitchOff::minutes).filter(|m| *m < 15);
            let new = new.map_or(String::new(), |m| format!("{m} min, the new time, or for more than "));
            let off = if over_dongle {
                format!(
                    ". If the controller switched itself off just now, it had not been used for more than {new}15 minutes, \
                     which count while a time is saved. Then the new time may be lost: switch the controller on, press a \
                     button and set the time again at once, or use the cable"
                )
            } else {
                String::new()
            };
            format!(
                "It could not be read back which time is stored now; without a complete one {STANDARD}. Look with \
                 \"8bitdo4linux settings switch-off get\"{off}"
            )
        }
    };
    Err(OpError::device(format!("the switch-off time was not changed as wanted: {why}. {is}")))
}

#[cfg(test)]
mod tests;
