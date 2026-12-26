//! What the lights around the sticks show with the extra function for it, see
//! [`RINGS`](crate::update::modules::RINGS) (no I/O). Where it is stored: [`crate::extra`].
//!
//! The second chip draws the lights itself, but for its effect [`EFFECT`] and the five after it, with which it draws
//! nothing. Then the function sends it what to show, see [`shown`]. That effect is a setting in the second chip, set with
//! the same command as the others and kept over power-off.
//!
//! Since version 3 of the function the star button on the controller goes through all effects, as soon as a record is
//! stored: Dynamic, Fire Ring, Custom, Off, [`Kind::ALL`], Dynamic. It never changes the record.

use crate::extra::RECORD_LEN;
use crate::profile::{Colour, LedEffect};

/// The lighting effect with which the second chip shows the effect of the record. Without the function: dark.
pub const EFFECT: LedEffect = LedEffect::Other(7);

/// The version of the function since which it has [`Kind::Sticks`].
const STICKS_SINCE: u8 = 2;
/// The version of the function since which the star button goes through its effects, and the lights breathe after 5
/// minutes without input. Before that they went dark then, but not with a cable.
pub const STAR_SINCE: u8 = 3;
/// The version of the function since which [`Kind::Sparks`] are flashes that come by themselves. Before that each button
/// started a wave, with other standard colours.
pub const FLASHES_SINCE: u8 = 4;

/// Is this lighting effect [`EFFECT`], or one that the star button sets for a [`Kind`]? The second chip draws nothing
/// with any of them, whatever firmware runs.
pub fn is_ours(led: LedEffect) -> bool {
    matches!(led, LedEffect::Other(7..=12))
}

/// The lighting effect that the star button sets for `kind`.
pub fn by_star(kind: Kind) -> LedEffect {
    LedEffect::Other(7 + kind as u8)
}

/// What version `version` of the function shows with the lighting effect `led` if `stored` is its record. The star button
/// can choose another effect than the one of the record. That one has its standard, and the brightness of the record.
pub fn shown(led: LedEffect, stored: Option<Rings>, version: u8) -> Option<Rings> {
    let stored = stored?;
    let kind = match led {
        EFFECT => stored.kind,
        LedEffect::Other(n @ 8..=12) if version >= STAR_SINCE => Kind::ALL[usize::from(n) - 8],
        _ => return None,
    };
    let standard = Rings { brightness: stored.brightness, ..Rings::standard_in(version, kind) };
    Some(if kind == stored.kind { stored } else { standard })
}

/// What the lights do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// All colours go around the rings.
    Rainbow = 1,
    /// A light with a tail goes through both rings.
    Comet = 2,
    /// Short flashes at random places. Before version 4 of the function: each button starts a wave.
    Sparks = 3,
    /// So much of a ring is lit as the battery has.
    Battery = 4,
    /// Each ring shows its stick, or else its trigger, or else its buttons. Only since version 2 of the function.
    Sticks = 5,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Rainbow, Kind::Comet, Kind::Sparks, Kind::Battery, Kind::Sticks];

    /// Those that this version of the function can show.
    pub fn shown_by(version: u8) -> &'static [Kind] {
        if version < STICKS_SINCE { &[Kind::Rainbow, Kind::Comet, Kind::Sparks, Kind::Battery] } else { &Self::ALL }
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
    /// 0 stands still. For [`Kind::Sparks`] it is how many there are, and with 0 there is still one now and then; before
    /// version 4 of the function it was how fast the wave is. Means nothing for [`Kind::Battery`] and [`Kind::Sticks`].
    pub speed: Percent,
    pub brightness: Percent,
    /// The first colour: the comet, the flash or the wave, the full part of the battery, what is moved or pressed. [`Kind::Rainbow`] has its own ones.
    pub color: Colour,
    /// The second one: everything else.
    pub color2: Colour,
}

impl Rings {
    /// What an effect has if nothing else is asked for, in version `version` of the function.
    pub fn standard_in(version: u8, kind: Kind) -> Rings {
        let new = Rings::standard(kind);
        match kind {
            Kind::Sparks if version < FLASHES_SINCE => {
                Rings { color: Colour(0x40_C0FF), color2: Colour(0x08_0008), ..new }
            }
            _ => new,
        }
    }

    /// The same in the newest version.
    pub fn standard(kind: Kind) -> Rings {
        let (speed, brightness, color, color2) = match kind {
            Kind::Rainbow => (10, 100, 0xFF_FFFF, 0),
            Kind::Comet => (20, 100, 0xFF_6000, 0x00_0010),
            Kind::Sparks => (30, 80, 0xFF_E0A0, 0x08_0200),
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

    /// Why: with 8 to 12 the star button chose the effect. Called off, or shown as the stored one, the user would switch it
    /// on or save it again for nothing. An older version of the function draws nothing then.
    #[test]
    fn the_star_button_can_show_another_effect_than_the_stored_one() {
        let mine = Rings { speed: Percent(48), brightness: Percent(100), ..Rings::standard(Kind::Comet) };
        for version in 1..=4 {
            assert_eq!(shown(EFFECT, Some(mine), version), Some(mine));
            for (n, kind) in (8..).zip(Kind::ALL) {
                let other = Rings { brightness: Percent(100), ..Rings::standard_in(version, kind) };
                let want = if kind == Kind::Comet { mine } else { other };
                let led = LedEffect::Other(n);
                assert!(by_star(kind) == led && is_ours(led) && shown(led, None, version).is_none());
                assert_eq!(shown(led, Some(mine), version), (version >= 3).then_some(want), "{n}");
            }
        }
        for led in [LedEffect::Dynamic, LedEffect::Off, LedEffect::Other(5), LedEffect::Other(13)] {
            assert!(!is_ours(led) && shown(led, Some(mine), 4).is_none());
        }
    }

    /// Why: these are the colours that each version has in its code. The rings of an older one do not get the new ones
    /// because this program knows them.
    #[test]
    fn only_the_sparks_look_different_in_an_older_version() {
        for kind in Kind::ALL {
            let [old, new] = [3, 4].map(|v| Rings::standard_in(v, kind));
            assert_eq!(old != new, kind == Kind::Sparks, "{kind:?}");
            assert_eq!((old.speed, old.brightness, new), (new.speed, new.brightness, Rings::standard(kind)));
        }
        assert_eq!(Rings::standard_in(3, Kind::Sparks).color, Colour(0x40_C0FF));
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
