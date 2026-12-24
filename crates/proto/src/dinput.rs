//! The input report of the Ultimate 2 Wireless in D-input mode over the dongle: controls, battery and
//! motion in one report of 34 bytes. Nothing has to be sent for it.
//!
//! The layout agrees with SDL's 8BitDo driver (zlib) and was checked on a controller (firmware 1.10, dongle
//! 1.06), except the left stick, which was not moved then.

/// How the report descriptor starts: a gamepad with the report ID 1.
pub const DESCRIPTOR_HEAD: [u8; 8] = [0x05, 0x01, 0x09, 0x05, 0xa1, 0x01, 0x85, 0x01];
pub const REPORT_LEN: usize = 34;

/// Buttons by the name printed on the controller (P1 is the right paddle, P2 the left one), with their
/// bit in bytes 8 to 10.
const BUTTONS: [(&str, u32); 15] = [
    ("A", 1 << 0),
    ("B", 1 << 1),
    ("P1", 1 << 2),
    ("X", 1 << 3),
    ("Y", 1 << 4),
    ("P2", 1 << 5),
    ("LB", 1 << 6),
    ("RB", 1 << 7),
    // 8 and 9: LT and RT, which are also there as values
    ("Select", 1 << 10),
    ("Start", 1 << 11),
    ("Home", 1 << 12),
    ("L3", 1 << 13),
    ("R3", 1 << 14),
    ("L4", 1 << 16),
    ("R4", 1 << 17),
];

/// The D-pad directions with their values in byte 1: 0 is up, then clockwise; 15 is released.
const DPAD: [(&str, [u8; 3]); 4] = [("Up", [7, 0, 1]), ("Right", [1, 2, 3]), ("Down", [3, 4, 5]), ("Left", [5, 6, 7])];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Report {
    /// Sticks as -1..1 per axis, y down; triggers as 0..1.
    pub left: [f64; 2],
    pub right: [f64; 2],
    pub lt: f64,
    pub rt: f64,
    dpad: u8,
    buttons: u32,
    /// Percent; `None` while the dongle does not know it yet.
    pub battery: Option<u8>,
    accel: [i16; 3],
    gyro: [i16; 3],
}

/// 127 is the centre.
fn axis(v: u8) -> f64 {
    let d = f64::from(v) - 127.0;
    if d > 0.0 { d / 128.0 } else { d / 127.0 }
}

/// `None` if it is some other report.
pub fn parse(r: &[u8]) -> Option<Report> {
    if r.len() != REPORT_LEN || r[0] != 0x01 {
        return None;
    }
    let vector = |at: usize| [0, 2, 4].map(|i| i16::from_le_bytes([r[at + i], r[at + i + 1]]));
    Some(Report {
        left: [axis(r[2]), axis(r[3])],
        right: [axis(r[4]), axis(r[5])],
        rt: f64::from(r[6]) / 255.0,
        lt: f64::from(r[7]) / 255.0,
        dpad: r[1] & 0x0f,
        buttons: u32::from_le_bytes([r[8], r[9], r[10], 0]),
        battery: Some(r[14] & 0x7f).filter(|p| (1..=100).contains(p)),
        accel: vector(15),
        gyro: vector(21),
    })
}

impl Report {
    /// Names of the digital buttons that are held down.
    pub fn held(&self) -> impl Iterator<Item = &'static str> {
        let (buttons, dpad) = (self.buttons, self.dpad);
        let pressed = BUTTONS.into_iter().filter(move |(_, bit)| buttons & bit != 0).map(|(n, _)| n);
        pressed.chain(DPAD.into_iter().filter(move |(_, at)| at.contains(&dpad)).map(|(n, _)| n))
    }

    /// Rotation around x, y and z in degrees per second, where x points to the right, y up and z to the
    /// player (controller flat on the table). Right-handed: x is positive when the top edge goes up.
    pub fn gyro(&self) -> [f64; 3] {
        turned(self.gyro).map(|v| v * 2000.0 / 32767.0)
    }

    /// Acceleration along the same axes in g; at rest 1 on the axis that points up.
    pub fn accel(&self) -> [f64; 3] {
        turned(self.accel).map(|v| v / 4096.0)
    }
}

/// From the axes of the sensor to those of [`Report::gyro`].
fn turned([x, y, z]: [i16; 3]) -> [f64; 3] {
    [-f64::from(y), f64::from(z), -f64::from(x)]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorded(name: &str) -> Report {
        let lines = include_str!("../tests/fixtures/dinput-reports.txt").lines();
        let hex = lines.filter_map(|l| l.split_once('\t')).find(|(n, _)| *n == name).expect(name).1;
        let bytes: Vec<u8> =
            (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()).collect();
        parse(&bytes).unwrap()
    }

    /// Why: a paddle taken for X, or LT for RT, would light up the wrong button. Each was pressed alone.
    #[test]
    fn every_recorded_button_is_only_itself() {
        for name in [
            "A", "B", "X", "Y", "LB", "RB", "Select", "Start", "Home", "L3", "R3", "Up", "Right", "Down", "Left", "P1",
            "P2", "L4", "R4",
        ] {
            let r = recorded(name);
            assert_eq!(r.held().collect::<Vec<_>>(), [name]);
            assert_eq!((r.left, r.right, r.lt, r.rt), ([0.0; 2], [0.0; 2], 0.0, 0.0), "{name}");
        }
        assert_eq!(recorded("Up+Right").held().collect::<Vec<_>>(), ["Up", "Right"]);
        let (lt, rt) = (recorded("LT"), recorded("RT"));
        assert_eq!((lt.lt, lt.rt, rt.lt, rt.rt), (1.0, 0.0, 0.0, 1.0));
        assert_eq!(lt.held().count() + rt.held().count(), 0, "they are values");
    }

    /// Why: a stick at rest that is not exactly 0 looks like a drifting one.
    #[test]
    fn sticks_rest_at_zero_and_reach_both_ends() {
        let r = recorded("rest");
        assert_eq!((r.left, r.right, r.held().count()), ([0.0; 2], [0.0; 2], 0));
        assert_eq!(recorded("right stick right").right, [1.0, 10.0 / 128.0]);
        assert_eq!((axis(0), axis(255)), (-1.0, 1.0));
    }

    #[test]
    fn the_battery_is_unknown_until_the_dongle_knows_it() {
        assert_eq!(recorded("rest").battery, Some(93));
        let mut raw = [0u8; REPORT_LEN];
        raw[0] = 1;
        for (byte, percent) in [(0, None), (100, Some(100)), (101, None), (0x80 | 62, Some(62)), (0x80, None)] {
            raw[14] = byte;
            assert_eq!(parse(&raw).unwrap().battery, percent, "{byte:#x}");
        }
    }

    /// Why: anything else on such a node would be shown as buttons and as a battery level.
    #[test]
    fn other_reports_are_left_alone() {
        let mut raw = [0u8; 64];
        raw[0] = 1;
        assert!(parse(&raw).is_none() && parse(&raw[..12]).is_none() && parse(&[]).is_none());
        raw[0] = 2;
        assert!(parse(&raw[..REPORT_LEN]).is_none());
    }

    /// The controller lay flat for "rest". The others: its top edge goes down, its right grip goes down, it
    /// is turned to the right.
    #[test]
    fn motion_has_the_axes_and_signs_of_the_description() {
        let r = recorded("rest");
        let [x, y, z] = r.accel();
        assert!(x.abs() < 0.05 && (y - 1.0).abs() < 0.05 && z.abs() < 0.15, "{:?}", r.accel());
        assert!(r.gyro().iter().all(|v| v.abs() < 1.0), "{:?}", r.gyro());
        let largest = |name: &str, i: usize| {
            let g = recorded(name).gyro();
            assert!(g.iter().all(|v| v.abs() <= g[i].abs()), "{name}: {g:?}");
            g[i]
        };
        assert!(largest("top edge down", 0) < -20.0);
        assert!(largest("right grip down", 2) < -20.0);
        assert!(largest("turned right", 1) < -20.0);
    }
}
