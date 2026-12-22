//! Stick and trigger calibration on the controller's second chip (firmware analysis).
//!
//! `start` sends `60`; the chip then holds the sticks neutral and samples 32 rest positions, and
//! only after that does the ack come (seconds). `save` sends `61`. Which session is open is the
//! worker's business; here are only the two exchanges.

use std::time::{Duration, Instant};

use eightbitdo_proto::commands::{self, CalTarget};
use serde_json::json;

use super::{OpError, Outcome, Sink, Transport, execute};

/// How long the ack of `start` is awaited.
pub const START_WAIT: Duration = Duration::from_millis(commands::CAL_START_TIMEOUT_MS as u64);
/// Spacing of the `centering` progress events while waiting.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(1);

/// Sends `60` once (no retry: the chip's own re-send logic is on the other side) and waits up to
/// `wait` for the ack, reporting `centering` right away and then every `every`.
pub fn start(
    t: &mut dyn Transport,
    target: CalTarget,
    sink: &mut Sink,
    wait: Duration,
    every: Duration,
) -> Result<Outcome, OpError> {
    let req = commands::calibrate_start(target);
    while t.recv(Duration::ZERO)?.is_some() {}
    t.send(&req.report)?;
    sink("centering", 0, 0);
    let deadline = Instant::now() + wait;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(OpError::device(format!(
                "calibration start: no acknowledgement within {} s (the rest-position sampling needs all four \
                 sticks near the centre); nothing was retried. The controller may already be in calibration \
                 mode, with the sticks held neutral: start again, or power-cycle it",
                wait.as_secs()
            )));
        }
        match t.recv(left.min(every))? {
            Some(r) if req.ack.matches(&r) => break,
            Some(_) => {}
            None => sink("centering", 0, 0),
        }
    }
    Ok(Outcome { result: json!({"stage": "moving", "target": target.name()}), ..Outcome::default() })
}

/// Sends `61` and waits for its ack (status 05 is the success answer).
pub fn save(t: &mut dyn Transport, target: CalTarget, sink: &mut Sink) -> Result<Outcome, OpError> {
    execute(t, &[commands::calibrate_save(target)], "calibration save", sink)?;
    Ok(Outcome { result: json!({"saved": true, "target": target.name()}), changed: true, ..Outcome::default() })
}
