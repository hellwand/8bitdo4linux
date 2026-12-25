//! What the lights around the sticks show with the extra function for it, see
//! [`RINGS`](crate::update::modules::RINGS) (no I/O). Where it is stored: [`crate::extra`].
//!
//! The second chip draws the lights itself, but for its effect [`EFFECT`], with which it draws nothing. Then the
//! function sends it what to show. That effect is a setting in the second chip, set with the same command as the others
//! and kept over power-off.

use crate::extra::RECORD_LEN;
use crate::profile::{Colour, LedEffect};

/// The lighting effect with which the second chip shows what the function sends. Without the function: dark.
pub const EFFECT: LedEffect = LedEffect::Other(7);

/// What the lights do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// All colours go around the rings.
    Rainbow = 1,
    /// A light with a tail goes through both rings.
    Comet = 2,
    /// Each button starts a wave.
    Sparks = 3,
    /// So much of a ring is lit as the battery has.
    Battery = 4,
    /// Each ring shows its stick, or else its trigger, or else its buttons. Only since version 2 of the function.
    Sticks = 5,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Rainbow, Kind::Comet, Kind::Sparks, Kind::Battery, Kind::Sticks];

    /// Those that the function can show. `older`: its version 1.
    pub fn shown_by(older: bool) -> &'static [Kind] {
        if older { &[Kind::Rainbow, Kind::Comet, Kind::Sparks, Kind::Battery] } else { &Self::ALL }
    }

    /// For the command line and the socket.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Rainbow => "rainbow",
            Kind::Comet => "comet",
            Kind::Sparks => "sparks",
            Kind::Battery => "battery",
            Kind::Sticks => "sticks",
        }
    }
    pub fn by_name(name: &str) -> Option<Kind> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }
}

/// A part of the whole range, stored as a byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Percent(u8);

impl Percent {
    /// 0 to 100.
    pub fn new(percent: u8) -> Option<Percent> {
        (percent <= 100).then(|| Percent(((u16::from(percent) * 255 + 50) / 100) as u8))
    }
    /// Rounded, if it is not from [`Self::new`].
    pub fn get(self) -> u8 {
        ((u16::from(self.0) * 100 + 127) / 255) as u8
    }
}

/// What can be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rings {
    pub kind: Kind,
    /// 0 stands still, but for [`Kind::Sparks`]. Means nothing for [`Kind::Battery`] and [`Kind::Sticks`].
    pub speed: Percent,
    pub brightness: Percent,
    /// The first colour: the comet, the wave, the full part of the battery, what is moved or pressed. [`Kind::Rainbow`] has its own ones.
    pub color: Colour,
    /// The second one: everything else.
    pub color2: Colour,
}

impl Rings {
    /// What an effect has if nothing else is asked for.
    pub fn standard(kind: Kind) -> Rings {
        let (speed, brightness, color, color2) = match kind {
            Kind::Rainbow => (10, 100, 0xFF_FFFF, 0),
            Kind::Comet => (20, 100, 0xFF_6000, 0x00_0010),
            Kind::Sparks => (30, 80, 0x40_C0FF, 0x08_0008),
            Kind::Battery => (15, 50, 0x00_FF20, 0x18_0000),
            Kind::Sticks => (15, 100, 0x40_C0FF, 0x00_0010),
        };
        let percent = |p| Percent::new(p).expect("up to 100");
        Rings {
            kind,
            speed: percent(speed),
            brightness: percent(brightness),
            color: Colour(color),
            color2: Colour(color2),
        }
    }

    pub(crate) fn record(self) -> [u8; RECORD_LEN] {
        let mut b = [0xFF; RECORD_LEN];
        b[..4].copy_from_slice(b"RNG1");
        b[4..8].copy_from_slice(&[self.kind as u8, self.speed.0, self.brightness.0, 0]);
        for (at, colour) in [(8, self.color), (11, self.color2)] {
            let (r, g, blue) = colour.rgb();
            b[at..at + 3].copy_from_slice(&[g, r, blue]);
        }
        let sum: u16 = b[4..14].iter().map(|&b| u16::from(b)).sum();
        b[14..16].copy_from_slice(&(!sum).to_le_bytes());
        b
    }

    /// `None` for everything that [`Self::record`] does not make.
    pub(crate) fn parse(data: &[u8]) -> Option<Rings> {
        let b = data.get(..16)?;
        let colour = |at: usize| Colour::from_rgb(b[at + 1], b[at], b[at + 2]);
        let kind = Kind::ALL.into_iter().find(|k| *k as u8 == b[4])?;
        let (speed, brightness) = (Percent(b[5]), Percent(b[6]));
        let rings = Rings { kind, speed, brightness, color: colour(8), color2: colour(11) };
        (rings.record() == data).then_some(rings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value that is shown as another one than what was set would look like a fault, and be written again and again.
    #[test]
    fn every_percent_comes_back() {
        assert!((0..=100).all(|p| Percent::new(p).unwrap().get() == p) && Percent::new(101).is_none());
        assert_eq!((Percent::new(0).unwrap().0, Percent::new(100).unwrap().0), (0, 255));
    }

    /// The record that ran in the emulator: the colours are G R B there.
    #[test]
    fn the_record_is_the_tested_one() {
        let rings = Rings { speed: Percent(48), ..Rings::standard(Kind::Comet) };
        let sum: u16 = 2 + 48 + 255 + 0x60 + 0xFF + 0x10;
        let [a, b] = (!sum).to_le_bytes();
        let want = [b'R', b'N', b'G', b'1', 2, 48, 255, 0, 0x60, 0xFF, 0, 0, 0, 0x10, a, b];
        assert_eq!(rings.record()[..16], want);
        assert_eq!(rings.record()[16..], [0xFF; 16]);
    }
}
