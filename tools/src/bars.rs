//! Text layout for the error bar display. Everything here is pure so it can be unit tested
//! without a terminal.

const BAR_LEFT: char = '├';
const BAR_RIGHT: char = '┤';
const BAR_FILL: char = '─';
const MIDPOINT: char = '●';
const CENTER_GUIDE: char = '┆';
const CLOCK_LINE: char = '│';

/// An interval of time in nanoseconds relative to the center of the display.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    pub earliest_ns: i64,
    pub latest_ns: i64,
}

impl Interval {
    #[must_use]
    pub fn from_midpoint_and_bound(midpoint_ns: i64, ceb_ns: i64) -> Self {
        Self {
            earliest_ns: midpoint_ns - ceb_ns,
            latest_ns: midpoint_ns + ceb_ns,
        }
    }

    #[must_use]
    pub fn midpoint_ns(self) -> i64 {
        self.earliest_ns + (self.latest_ns - self.earliest_ns) / 2
    }

    /// The largest distance from the center that this interval reaches.
    #[must_use]
    pub fn max_extent_ns(self) -> i64 {
        self.earliest_ns.abs().max(self.latest_ns.abs())
    }
}

/// Maps nanoseconds relative to the center onto character columns. The center of the display
/// is the middle column. Values beyond the half span clamp to the edges.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Axis {
    half_span_ns: f64,
    width: usize,
}

impl Axis {
    /// Smallest half span, so a zero-width bar does not divide by zero.
    const MIN_HALF_SPAN_NS: f64 = 1_000.0;
    /// Headroom added around the widest value when the span is chosen automatically.
    const AUTO_MARGIN: f64 = 1.2;

    /// Fits the axis to `max_extent_ns` plus a margin.
    #[must_use]
    pub fn auto(width: usize, max_extent_ns: i64) -> Self {
        #[allow(clippy::cast_precision_loss, reason = "display scale only")]
        let extent = max_extent_ns as f64 * Self::AUTO_MARGIN;
        Self::with_half_span_ns(width, extent)
    }

    #[must_use]
    pub fn with_half_span_ns(width: usize, half_span_ns: f64) -> Self {
        Self {
            half_span_ns: half_span_ns.max(Self::MIN_HALF_SPAN_NS),
            width: width.max(1),
        }
    }

    #[must_use]
    pub fn half_span_ns(self) -> f64 {
        self.half_span_ns
    }

    #[must_use]
    pub fn column(self, relative_ns: i64) -> usize {
        let last = self.width - 1;
        #[allow(clippy::cast_precision_loss, reason = "display scale only")]
        let fraction = (relative_ns as f64 / self.half_span_ns).clamp(-1.0, 1.0);
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "the value is clamped to 0..=last"
        )]
        let column = (f64::midpoint(fraction, 1.0) * last as f64).round() as usize;
        column.min(last)
    }

    fn blank_row(self) -> Vec<char> {
        let mut row = vec![' '; self.width];
        row[self.column(0)] = CENTER_GUIDE;
        row
    }

    /// Draws `├────●────┤` for the interval, with the dot on its midpoint.
    #[must_use]
    pub fn bar(self, interval: Interval) -> String {
        let mut row = self.blank_row();
        let left = self.column(interval.earliest_ns);
        let right = self.column(interval.latest_ns);
        for cell in &mut row[left..=right] {
            *cell = BAR_FILL;
        }
        row[left] = BAR_LEFT;
        row[right] = BAR_RIGHT;
        row[self.column(interval.midpoint_ns())] = MIDPOINT;
        row.into_iter().collect()
    }

    /// Draws a single vertical line at `relative_ns`.
    #[must_use]
    pub fn line(self, relative_ns: i64) -> String {
        let mut row = self.blank_row();
        row[self.column(relative_ns)] = CLOCK_LINE;
        row.into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn center_is_the_middle_column() {
        let axis = Axis::with_half_span_ns(11, 10_000.0);
        assert_eq!(axis.column(0), 5);
        assert_eq!(axis.column(-10_000), 0);
        assert_eq!(axis.column(10_000), 10);
    }

    #[test]
    fn out_of_range_values_clamp_to_the_edges() {
        let axis = Axis::with_half_span_ns(11, 10_000.0);
        assert_eq!(axis.column(-1_000_000), 0);
        assert_eq!(axis.column(1_000_000), 10);
    }

    #[test]
    fn symmetric_bar_is_centered() {
        let axis = Axis::with_half_span_ns(11, 10_000.0);
        let bar = axis.bar(Interval::from_midpoint_and_bound(0, 4_000));
        assert_eq!(bar, "   ├─●─┤   ");
    }

    #[test]
    fn line_marks_one_column() {
        let axis = Axis::with_half_span_ns(11, 10_000.0);
        assert_eq!(axis.line(10_000), "     ┆    │");
        assert_eq!(axis.line(0), "     │     ");
    }

    #[test]
    fn auto_axis_has_a_floor() {
        assert_eq!(Axis::auto(10, 0).half_span_ns(), Axis::MIN_HALF_SPAN_NS);
    }
}
