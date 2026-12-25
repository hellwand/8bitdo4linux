//! The state object of the socket protocol (docs/socket-protocol.md).

use eightbitdo_proto::profile::LedEffect;
use serde::Serialize;

pub const PROTOCOL: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Connection {
    Dongle,
    Cable,
    /// Not determinable without sending more than the battery query.
    Unknown,
}

/// What the controller was switched on as.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Xinput,
    /// Only its input reports are read; nothing is ever sent to it.
    Dinput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceState {
    pub id: String,
    pub model: &'static str,
    pub name: &'static str,
    pub mode: Mode,
    pub connection: Connection,
    pub battery_percent: Option<u8>,
    pub charging: Option<bool>,
    pub firmware: Option<String>,
    pub colour: Option<u8>,
    pub hidraw: String,
    /// Null until a profile operation has read the controller's configuration.
    pub profiles: Option<ProfilesSummary>,
    /// Counts the commands that may have changed a setting of an extra function, also those that failed.
    pub extra_rev: u32,
    /// Open calibration session, else null.
    pub calibration: Option<CalibrationState>,
}

/// A calibration session of the daemon (the controller is in calibration mode meanwhile).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CalibrationState {
    /// `both`, `sticks` or `triggers`.
    pub target: &'static str,
    /// Unix time in seconds when the session started.
    pub since: u64,
}

/// Active slot and slot names, as of the last profile read or write.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ProfilesSummary {
    /// Active slot 0..2, `null` if the controller reports none.
    pub active: Option<u8>,
    /// One entry per slot; `null` for a slot without a valid profile.
    pub names: Vec<Option<String>>,
    /// Counts device changes so watchers see a state event after every write.
    pub rev: u32,
    /// The LED effect as last read (the star button changes it on the controller); `null` before
    /// the first read.
    pub led: Option<LedEffect>,
    /// The controller uses settings that are not in its flash yet (`settings set --live`).
    pub unsaved: bool,
    /// Is the active slot the one in its flash? `false`: only until power-off (`profile activate` without
    /// `--persist`). `null`: not known.
    pub active_saved: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct State {
    pub protocol: u32,
    pub devices: Vec<DeviceState>,
}
