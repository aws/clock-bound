//! Read-only access to the kernel clock state through `ntp_adjtime`.
use libc::{STA_NANO, ntp_adjtime, timex};

/// The kernel `freq` field has a 16-bit fractional part: 1 ppm is `2^16`.
const TIMEX_FREQ_PER_PPM: f64 = 65_536.0;
const NANOS_PER_SEC: i64 = 1_000_000_000;
const NANOS_PER_MICRO: i64 = 1_000;

#[derive(Debug, thiserror::Error)]
#[error("ntp_adjtime failed: {0}")]
pub struct Error(errno::Errno);

/// A snapshot of the kernel clock, with every field converted to a readable unit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KernelClock {
    /// `CLOCK_REALTIME` as nanoseconds since the Unix epoch.
    pub time_ns: i64,
    /// The remaining phase offset the kernel has yet to slew out, in nanoseconds.
    pub offset_ns: i64,
    /// The kernel frequency correction in parts per million.
    pub freq_ppm: f64,
}

impl KernelClock {
    /// Reads the kernel clock with `modes == 0`, so nothing is modified.
    ///
    /// # Errors
    /// Returns an error if `ntp_adjtime` fails.
    pub fn read() -> Result<Self, Error> {
        // # Safety
        // `timex` is a plain C struct for which all-zero bytes are a valid value.
        let mut tx: timex = unsafe { std::mem::zeroed() };
        // # Safety
        // `tx` is a valid, initialized `timex` that lives for the duration of the call.
        if unsafe { ntp_adjtime(&raw mut tx) } == -1 {
            return Err(Error(errno::errno()));
        }
        Ok(Self::from_timex(&tx))
    }

    fn from_timex(tx: &timex) -> Self {
        // The kernel reports `offset` and `time.tv_usec` in nanoseconds only when
        // `STA_NANO` is set, else in microseconds.
        let nano = tx.status & STA_NANO != 0;
        let to_ns = |value: i64| {
            if nano { value } else { value * NANOS_PER_MICRO }
        };
        #[allow(clippy::cast_precision_loss, reason = "freq is a small scaled value")]
        let freq_ppm = tx.freq as f64 / TIMEX_FREQ_PER_PPM;
        Self {
            time_ns: tx.time.tv_sec * NANOS_PER_SEC + to_ns(tx.time.tv_usec),
            offset_ns: to_ns(tx.offset),
            freq_ppm,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timex_with(status: i32, offset: i64, usec: i64, freq: i64) -> timex {
        // # Safety
        // `timex` is a plain C struct for which all-zero bytes are a valid value.
        let mut tx: timex = unsafe { std::mem::zeroed() };
        tx.status = status;
        tx.offset = offset;
        tx.time.tv_sec = 10;
        tx.time.tv_usec = usec;
        tx.freq = freq;
        tx
    }

    #[test]
    fn nanosecond_mode_is_not_rescaled() {
        let clock = KernelClock::from_timex(&timex_with(STA_NANO, 1_500, 7, 3 * 65_536));
        assert_eq!(clock.time_ns, 10 * NANOS_PER_SEC + 7);
        assert_eq!(clock.offset_ns, 1_500);
        assert!((clock.freq_ppm - 3.0).abs() < f64::EPSILON);
    }

    #[test]
    fn microsecond_mode_is_scaled_to_nanoseconds() {
        let clock = KernelClock::from_timex(&timex_with(0, -2, 7, -98_304));
        assert_eq!(clock.time_ns, 10 * NANOS_PER_SEC + 7_000);
        assert_eq!(clock.offset_ns, -2_000);
        assert!((clock.freq_ppm + 1.5).abs() < f64::EPSILON);
    }
}
