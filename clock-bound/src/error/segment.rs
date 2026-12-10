//! The shared memory segments an error can be about.
use std::fmt;

/// A shared memory segment read by the [`Client`](crate::Client).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Segment {
    /// The segment written by the ClockBound daemon.
    ClockBound,
    /// The segment exposed by the VMClock device.
    VMClock,
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Segment::ClockBound => f.write_str("ClockBound"),
            Segment::VMClock => f.write_str("VMClock"),
        }
    }
}
