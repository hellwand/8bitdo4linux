//! 64-byte report framing of the config channel (interface 2, usage page 0xFF7A).

use crate::crc16_modbus;

/// Length of every report including the report ID.
pub const REPORT_LEN: usize = 64;
/// Report ID of host -> device packets.
pub const OUT_ID: u8 = 0x81;
/// Report ID of device -> host packets.
pub const IN_ID: u8 = 0x02;
/// Channel byte: controller config/runtime (also answered via the dongle).
pub const CH_CONTROLLER: u8 = 0x04;

/// Header fields of an OUT packet (little-endian on the wire).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Header {
    pub channel: u8,
    pub cmd: u8,
    pub sub: u8,
    pub arg: u16,
    pub len: u16,
    pub total: u32,
    pub offset: u32,
}

/// Builds an OUT packet. The CRC is computed over `data` (zero for `len`-only commands
/// when `data` is empty). Unused bytes are zero (the host's uninitialised bytes are ignored
/// by the device).
pub fn build_out(h: Header, data: &[u8]) -> [u8; REPORT_LEN] {
    assert!(data.len() <= REPORT_LEN - 18, "payload does not fit one report");
    let mut p = [0u8; REPORT_LEN];
    p[0] = OUT_ID;
    p[1] = h.channel;
    p[2] = h.cmd;
    p[3] = h.sub;
    p[4..6].copy_from_slice(&h.arg.to_le_bytes());
    p[6..8].copy_from_slice(&h.len.to_le_bytes());
    let crc = if data.is_empty() { 0 } else { crc16_modbus(data) };
    p[8..10].copy_from_slice(&crc.to_le_bytes());
    p[10..14].copy_from_slice(&h.total.to_le_bytes());
    p[14..18].copy_from_slice(&h.offset.to_le_bytes());
    p[18..18 + data.len()].copy_from_slice(data);
    p
}

/// True if `report` is a channel-4 reply to command `cmd`/`sub` (`02 04 04 00 <cmd> <sub>`).
pub fn is_reply(report: &[u8], cmd: u8, sub: u8) -> bool {
    report.len() >= 6 && report[0] == IN_ID && report[1] == CH_CONTROLLER && report[4] == cmd && report[5] == sub
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The status request is `81 04 21 01 00 00 06` followed by zeros (captured, tools/status.py).
    #[test]
    fn status_request_bytes() {
        let p = crate::ultimate2::status_request();
        assert_eq!(&p[..8], &[0x81, 0x04, 0x21, 0x01, 0, 0, 0x06, 0]);
        assert!(p[8..].iter().all(|&b| b == 0));
        assert_eq!(p.len(), 64);
    }

    #[test]
    fn crc_goes_to_bytes_8_9_le() {
        let p = build_out(Header { channel: 4, cmd: 1, len: 45, ..Header::default() }, &[0xCC; 45]);
        assert_eq!(&p[8..10], &0x4F5Bu16.to_le_bytes());
        assert_eq!(p[18], 0xCC);
    }
}
