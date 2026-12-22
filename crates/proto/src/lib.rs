//! Pure protocol layer for the 8BitDo vendor HID config channel (no I/O).
//!
//! Source of the facts: the reverse-engineering notes of the Ultimate 2 Wireless
//! (framing, CRC, command list). Every packet is 64 bytes including report ID.

pub mod commands;
mod crc;
pub mod frame;
pub mod macros;
pub mod plan;
pub mod profile;
pub mod ultimate2;

pub use crc::crc16_modbus;
