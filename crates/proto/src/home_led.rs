//! The brightness of the Home LED of a controller that has the extra function for it, see
//! [`HOME_LED`](crate::update::modules::HOME_LED) (no I/O). Where it is stored: [`crate::extra`].
//!
//! Its record: "HOME", the time that the LED is on, of 2000 parts, and that with all bits inverted. Without a valid one
//! the LED is as in the original. 0 is dark while the controller is linked or on the cable; while it searches or
//! pairs, the LED never has less than 1 %.

use crate::extra::RECORD_LEN;

/// A brightness that can be stored, in percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HomeLed(u8);

impl HomeLed {
    /// 0 to 100.
    pub fn new(percent: u8) -> Option<HomeLed> {
        (percent <= 100).then_some(HomeLed(percent))
    }
    pub fn percent(self) -> u8 {
        self.0
    }

    pub(crate) fn all() -> impl Iterator<Item = HomeLed> {
        (0..=100).map(HomeLed)
    }

    pub(crate) fn record(self) -> [u8; RECORD_LEN] {
        crate::extra::word_record(b"HOME", u16::from(self.0) * 20)
    }
}
