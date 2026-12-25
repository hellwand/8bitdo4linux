//! The switch-off time of a controller that has the extra function for it, see
//! [`SWITCH_OFF`](crate::update::modules::SWITCH_OFF) (no I/O). Where it is stored: [`crate::extra`].
//!
//! Its record: "OFF1", the limit in steps of 100 ms, and the limit with all bits inverted. Without a valid one it is 15
//! minutes, as in the original.

use crate::extra::RECORD_LEN;

/// A switch-off time that can be stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitchOff(u16);

impl SwitchOff {
    pub const MAX_MINUTES: u16 = 109;
    /// The counter of the firmware has 16 bits, so it is never above this.
    pub const NEVER: SwitchOff = SwitchOff(u16::MAX);

    /// 1 to [`Self::MAX_MINUTES`].
    pub fn after(minutes: u16) -> Option<SwitchOff> {
        (1..=Self::MAX_MINUTES).contains(&minutes).then(|| SwitchOff(minutes * 600 - 1))
    }
    /// `None`: never.
    pub fn minutes(self) -> Option<u16> {
        (self != Self::NEVER).then(|| (self.0 + 1) / 600)
    }

    pub(crate) fn all() -> impl Iterator<Item = SwitchOff> {
        (1..=Self::MAX_MINUTES).filter_map(Self::after).chain([Self::NEVER])
    }

    pub(crate) fn record(self) -> [u8; RECORD_LEN] {
        crate::extra::word_record(b"OFF1", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Below 1 minute the controller would hardly stay on, and 110 minutes do not fit into the counter.
    #[test]
    fn only_full_minutes_in_the_range_exist() {
        assert!([0, 110, u16::MAX].iter().all(|m| SwitchOff::after(*m).is_none()));
        assert!((1..=109).all(|m| SwitchOff::after(m).unwrap().minutes() == Some(m)));
        assert_eq!(SwitchOff::NEVER.minutes(), None);
        assert_eq!((SwitchOff::after(1).unwrap().0, SwitchOff::after(109).unwrap().0), (599, 65399));
    }
}
