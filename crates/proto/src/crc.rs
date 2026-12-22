/// CRC-16/MODBUS (poly 0xA001 reflected, init 0xFFFF, no final XOR), as used in the
/// header of every data-carrying OUT packet (over `data[18 .. 18+len]`).
pub fn crc16_modbus(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xA001 } else { crc >> 1 };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Standard check value of CRC-16/MODBUS; a wrong polynomial or init would make every
    /// profile/firmware write chunk be rejected by the device.
    #[test]
    fn check_value() {
        assert_eq!(crc16_modbus(b"123456789"), 0x4B37);
    }

    /// Captured: a read request whose data area is the 0xCC MSVC fill (45 bytes) carries
    /// CRC 0x4F5B (see protocol-observed.md, section 2).
    #[test]
    fn captured_cc_fill() {
        assert_eq!(crc16_modbus(&[0xCC; 45]), 0x4F5B);
    }

    #[test]
    fn empty_is_init() {
        assert_eq!(crc16_modbus(&[]), 0xFFFF);
    }
}
