//! Pure protocol layer for the 8BitDo vendor HID config channel (no I/O).
//!
//! Source of the facts: the reverse-engineering notes of the Ultimate 2 Wireless
//! (framing, CRC, command list). Every packet is 64 bytes including report ID.

pub mod backup;
pub mod commands;
mod crc;
pub mod dinput;
pub mod extra;
pub mod firmware;
pub mod frame;
pub mod home_led;
pub mod kept;
pub mod macros;
pub mod plan;
pub mod profile;
pub mod rings;
pub mod switch_off;
pub mod ultimate2;
pub mod update;

pub use crc::crc16_modbus;

/// Version of this build for display: `0.1.5` for a release, `0.1.5-dev (fc4d272)` or
/// `0.1.5-dev (fc4d272, modified)` for a development build (build.rs). Not for ordering.
pub const VERSION: &str = env!("EIGHTBITDO4LINUX_VERSION");

pub fn is_dev_build() -> bool {
    VERSION != env!("CARGO_PKG_VERSION")
}
