//! The state object of the socket protocol (docs/socket-protocol.md).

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceState {
    pub id: String,
    pub model: &'static str,
    pub name: &'static str,
    pub connection: Connection,
    pub battery_percent: Option<u8>,
    pub charging: Option<bool>,
    pub firmware: Option<String>,
    pub colour: Option<u8>,
    pub hidraw: String,
    /// Null until a profile operation has read the controller's configuration.
    pub profiles: Option<ProfilesSummary>,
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct State {
    pub protocol: u32,
    pub devices: Vec<DeviceState>,
}
