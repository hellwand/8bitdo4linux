//! Smoothing of the noisy battery value.
//!
//! The controller's "battery percent" jumps by +-4 between consecutive reads (measured:
//! 61, 64, 60, 60 while Bluetooth reported 64). One sample is the median of a few reads,
//! so a single outlier cannot move the published value.

/// Median of `reads` (lower middle for an even count); `None` if empty.
pub fn median(reads: &[u8]) -> Option<u8> {
    let mut v = reads.to_vec();
    v.sort_unstable();
    v.get(v.len().checked_sub(1)? / 2).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The measured sequence from the real controller: the outlier 64 must not win.
    #[test]
    fn rejects_a_single_jump() {
        assert_eq!(median(&[60, 64, 60]), Some(60));
        assert_eq!(median(&[61, 64, 60]), Some(61));
    }

    #[test]
    fn handles_missing_reads() {
        assert_eq!(median(&[]), None);
        assert_eq!(median(&[55]), Some(55));
        assert_eq!(median(&[50, 60]), Some(50));
    }
}
