//! A terminal display of the ClockBound v3 and v2 error bounds against the system clock.
//!
//! Once per interval it reads the v3 client, the v2 client, `CLOCK_REALTIME` and `ntp_adjtime`, then draws:
//! 1. the v3 error bar,
//! 2. the v2 error bar,
//! 3. a vertical line for the system clock.
//!
//! Every row is centered on the midpoint of the v3 bar. Earlier is left, later is right.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

use anyhow::Context;
use clap::{Parser, ValueEnum};
use nix::sys::time::TimeSpec;
use nix::time::{ClockId, clock_gettime};
use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis as ChartAxis, Block, Chart, Dataset, GraphType, Paragraph};
use ratatui::{DefaultTerminal, Frame};
use tools::adjtimex::KernelClock;
use tools::bars::{Axis, Interval};
use tools::client_generic::ClockStatus;
use {clock_bound as v3, clock_bound_client as v2};

const HISTORY_LEN: usize = 120;
const NANOS_PER_MICRO: f64 = 1_000.0;
const NANOS_PER_SEC: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, ValueEnum)]
enum Design {
    /// Three stacked bars with annotations.
    A,
    /// Design A plus a scrolling history of each clock's offset from the v3 midpoint.
    B,
}

#[derive(Parser, Debug)]
#[command(version, about, long_about = None)]
struct Args {
    /// Seconds between samples. Fractions are accepted.
    #[arg(short, long, default_value_t = 1.0, value_parser = parse_interval)]
    interval: f64,
    /// Fixed half width of the display in microseconds. Fits the data automatically if unset.
    #[arg(short, long, value_parser = parse_positive)]
    span_us: Option<f64>,
    #[arg(short, long, value_enum, default_value_t = Design::A)]
    design: Design,
    /// Draw synthetic data instead of reading the clocks. Needs no daemon.
    #[arg(long)]
    mock: bool,
}

fn parse_positive(value: &str) -> Result<f64, String> {
    let parsed: f64 = value.parse().map_err(|e| format!("{e}"))?;
    if parsed.is_finite() && parsed > 0.0 {
        Ok(parsed)
    } else {
        Err("must be a positive, finite number".to_string())
    }
}

fn parse_interval(value: &str) -> Result<f64, String> {
    let parsed = parse_positive(value)?;
    // `Duration::from_secs_f64` panics beyond its range.
    if Duration::try_from_secs_f64(parsed).is_ok() {
        Ok(parsed)
    } else {
        Err("interval is too large".to_string())
    }
}

/// One clock error bound, relative to nothing in particular: nanoseconds since the epoch.
#[derive(Debug, Clone, Copy)]
struct Bound {
    midpoint_ns: i64,
    ceb_ns: i64,
    status: ClockStatus,
}

impl Bound {
    fn from_window(earliest: TimeSpec, latest: TimeSpec, status: ClockStatus) -> Self {
        let midpoint = (latest + earliest) / 2;
        let bound = (latest - earliest) / 2;
        Self {
            midpoint_ns: timespec_to_nanos(midpoint),
            ceb_ns: timespec_to_nanos(bound),
            status,
        }
    }
}

impl Bound {
    /// The same bound `delay_ns` earlier.
    fn moved_back(self, delay_ns: i64) -> Self {
        Self {
            midpoint_ns: self.midpoint_ns - delay_ns,
            ..self
        }
    }
}

fn timespec_to_nanos(timespec: TimeSpec) -> i64 {
    timespec.tv_sec() * NANOS_PER_SEC + timespec.tv_nsec()
}

/// Monotonic instants read around the three timed calls. Each call is bracketed by the
/// instants on either side of it, and the instant after one call doubles as the instant
/// before the next, so there are only four `Instant::now` reads.
#[derive(Debug, Clone, Copy)]
struct Stamps {
    before_v3: Instant,
    after_v3: Instant,
    after_v2: Instant,
    after_realtime: Instant,
}

impl Stamps {
    /// The middle of each call, the best estimate of when it read its clock.
    fn call_midpoints(self) -> (Instant, Instant, Instant) {
        (
            midpoint(self.before_v3, self.after_v3),
            midpoint(self.after_v3, self.after_v2),
            midpoint(self.after_v2, self.after_realtime),
        )
    }
}

fn midpoint(earlier: Instant, later: Instant) -> Instant {
    earlier + later.saturating_duration_since(earlier) / 2
}

/// What the sources returned, untouched, with the instants around the calls. Only the calls
/// and the four `Instant::now` reads happen between the readings. Everything else is left for
/// afterwards.
struct RawSample {
    v3: Result<v3::TimeWindow, v3::NowError>,
    v2: Result<v2::ClockBoundNowResult, v2::ClockBoundError>,
    realtime: nix::Result<TimeSpec>,
    stamps: Stamps,
    kernel: Result<KernelClock, tools::adjtimex::Error>,
}

impl RawSample {
    /// Converts the readings and moves the v2 and system clock readings back to the middle of
    /// the v3 call, as if all three were taken at once.
    ///
    /// A reading made `d` after the reference describes a clock that has advanced by `d`
    /// (`CLOCK_MONOTONIC` runs at the rate of true time to within the drift the bounds
    /// already cover), so subtracting `d` gives its value at the reference. The bar widths
    /// are not changed.
    fn into_sample(self) -> Sample {
        let (v3_mid, v2_mid, realtime_mid) = self.stamps.call_midpoints();
        let v2_delay_ns = nanos_between(v3_mid, v2_mid);
        let system_delay_ns = nanos_between(v3_mid, realtime_mid);
        Sample {
            v3: self
                .v3
                .map(|w| Bound::from_window(w.earliest(), w.latest(), w.clock_status().into()))
                .map_err(|e| format!("{e:?}")),
            v2: self
                .v2
                .map(|r| Bound::from_window(r.earliest, r.latest, r.clock_status.into()))
                .map(|bound| bound.moved_back(v2_delay_ns))
                .map_err(|e| format!("{e:?}")),
            realtime: self
                .realtime
                .map(|ts| timespec_to_nanos(ts) - system_delay_ns)
                .map_err(|e| format!("clock_gettime failed: {e}")),
            kernel: self.kernel.map_err(|e| e.to_string()),
            v2_delay_ns,
            system_delay_ns,
        }
    }
}

/// Nanoseconds from `earlier` to `later`, saturating at the `i64` limits.
fn nanos_between(earlier: Instant, later: Instant) -> i64 {
    i64::try_from(later.saturating_duration_since(earlier).as_nanos()).unwrap_or(i64::MAX)
}

/// Everything read in one tick. A source that failed carries its message instead.
#[derive(Debug, Clone)]
struct Sample {
    v3: Result<Bound, String>,
    v2: Result<Bound, String>,
    /// `CLOCK_REALTIME` in nanoseconds since the epoch.
    realtime: Result<i64, String>,
    /// Only the offset and frequency annotations come from here.
    kernel: Result<KernelClock, String>,
    /// How long after the middle of the v3 call the middle of the v2 call was. Already
    /// corrected for.
    v2_delay_ns: i64,
    /// How long after the middle of the v3 call the middle of the `clock_gettime` call was.
    /// Already corrected for.
    system_delay_ns: i64,
}

/// Where samples come from.
enum Source {
    Live {
        v3: Box<v3::Client>,
        v2: Box<v2::ClockBoundClient>,
    },
    Mock {
        tick: u32,
    },
}

impl Source {
    /// Opens the clients. Fails if the ClockBound shared memory is not available.
    fn open(mock: bool) -> anyhow::Result<Self> {
        if mock {
            return Ok(Self::Mock { tick: 0 });
        }
        Ok(Self::Live {
            v3: Box::new(v3::Client::new().map_err(|e| anyhow::anyhow!("v3 client: {e:?}"))?),
            v2: Box::new(
                v2::ClockBoundClient::new().map_err(|e| anyhow::anyhow!("v2 client: {e:?}"))?,
            ),
        })
    }

    fn sample(&mut self) -> Sample {
        match self {
            Self::Live { v3, v2 } => {
                // Back to back, with nothing in between, so the readings are as close in time
                // as possible.
                let before_v3 = Instant::now();
                let v3_result = v3.now();
                let after_v3 = Instant::now();
                let v2_result = v2.now();
                let after_v2 = Instant::now();
                // The cheap vDSO read goes before `ntp_adjtime`, which is a full syscall.
                let realtime = clock_gettime(ClockId::CLOCK_REALTIME);
                let after_realtime = Instant::now();
                let kernel = KernelClock::read();
                RawSample {
                    v3: v3_result,
                    v2: v2_result,
                    realtime,
                    stamps: Stamps {
                        before_v3,
                        after_v3,
                        after_v2,
                        after_realtime,
                    },
                    kernel,
                }
                .into_sample()
            }
            Self::Mock { tick } => {
                *tick += 1;
                mock_sample(*tick)
            }
        }
    }
}

/// Deterministic wandering data for `--mock`.
fn mock_sample(tick: u32) -> Sample {
    let phase = f64::from(tick) / 8.0;
    #[allow(clippy::cast_possible_truncation, reason = "mock values are small")]
    let wobble = |scale: f64, offset: f64| (scale * (phase + offset).sin()) as i64;
    let base = 1_700_000_000_000_000_000_i64;
    Sample {
        v3: Ok(Bound {
            midpoint_ns: base,
            ceb_ns: 30_000 + wobble(8_000.0, 0.0),
            status: ClockStatus::Synchronized,
        }),
        v2: Ok(Bound {
            midpoint_ns: base + wobble(6_000.0, 1.0),
            ceb_ns: 45_000 + wobble(8_000.0, 2.0),
            status: ClockStatus::Synchronized,
        }),
        realtime: Ok(base + wobble(10_000.0, 3.0)),
        kernel: Ok(KernelClock {
            time_ns: base,
            offset_ns: wobble(2_000.0, 4.0),
            freq_ppm: 12.0 + (phase / 4.0).sin(),
        }),
        v2_delay_ns: 3_000,
        system_delay_ns: 3_200,
    }
}

/// A sample re-expressed relative to the v3 midpoint, ready to draw.
#[derive(Debug, Clone)]
struct Frame3 {
    v3: Interval,
    v2: Result<Interval, String>,
    system_ns: Result<i64, String>,
    v3_status: ClockStatus,
    v2_status: Option<ClockStatus>,
    kernel: Result<KernelClock, String>,
    v2_delay_ns: i64,
    system_delay_ns: i64,
}

impl Frame3 {
    /// Returns `None` when there is no v3 reading to center on.
    fn from_sample(sample: Sample) -> Result<Self, String> {
        let v3 = sample.v3?;
        let center = v3.midpoint_ns;
        let relative = |bound: Bound| {
            Interval::from_midpoint_and_bound(bound.midpoint_ns - center, bound.ceb_ns)
        };
        Ok(Self {
            v3: relative(v3),
            v3_status: v3.status,
            v2_status: sample.v2.as_ref().ok().map(|bound| bound.status),
            v2: sample.v2.map(relative),
            system_ns: sample.realtime.map(|realtime| realtime - center),
            kernel: sample.kernel,
            v2_delay_ns: sample.v2_delay_ns,
            system_delay_ns: sample.system_delay_ns,
        })
    }

    fn max_extent_ns(&self) -> i64 {
        let v2 = self
            .v2
            .as_ref()
            .map_or(0, |interval| interval.max_extent_ns());
        let system = self.system_ns.as_ref().map_or(0, |ns| ns.abs());
        self.v3.max_extent_ns().max(v2).max(system)
    }
}

#[allow(clippy::cast_precision_loss, reason = "display only")]
fn micros(ns: i64) -> f64 {
    ns as f64 / NANOS_PER_MICRO
}

fn interval_note(interval: Interval) -> String {
    format!(
        "earliest {:+.1} us   latest {:+.1} us   midpoint {:+.1} us   ±{:.1} us",
        micros(interval.earliest_ns),
        micros(interval.latest_ns),
        micros(interval.midpoint_ns()),
        micros((interval.latest_ns - interval.earliest_ns) / 2),
    )
}

/// Past offsets from the v3 midpoint, oldest first, in microseconds.
#[derive(Debug, Default)]
struct History {
    v2: VecDeque<f64>,
    system: VecDeque<f64>,
}

impl History {
    fn push(&mut self, frame: &Frame3) {
        let push = |series: &mut VecDeque<f64>, value: Option<f64>| {
            // A failed source leaves a gap, kept as NaN so the x positions stay aligned.
            series.push_back(value.unwrap_or(f64::NAN));
            if series.len() > HISTORY_LEN {
                series.pop_front();
            }
        };
        push(
            &mut self.v2,
            frame.v2.as_ref().ok().map(|i| micros(i.midpoint_ns())),
        );
        push(
            &mut self.system,
            frame.system_ns.as_ref().ok().map(|ns| micros(*ns)),
        );
    }

    fn points(series: &VecDeque<f64>) -> Vec<(f64, f64)> {
        #[allow(clippy::cast_precision_loss, reason = "index is small")]
        series
            .iter()
            .enumerate()
            .filter(|(_, y)| y.is_finite())
            .map(|(x, y)| (x as f64, *y))
            .collect()
    }
}

struct App {
    args: Args,
    source: Source,
    latest: Result<Frame3, String>,
    history: History,
}

impl App {
    fn tick(&mut self) {
        let frame = Frame3::from_sample(self.source.sample());
        if let Ok(frame) = &frame {
            self.history.push(frame);
        }
        self.latest = frame;
    }

    fn draw(&self, frame: &mut Frame) {
        let area = frame.area();
        let Ok(data) = &self.latest else {
            let message = self.latest.as_ref().err().map_or("", String::as_str);
            let text = format!("ClockBound v3 read failed: {message}\nq to quit");
            frame.render_widget(Paragraph::new(text).block(Block::bordered()), area);
            return;
        };
        match self.args.design {
            Design::A => self.draw_bars(frame, area, data),
            Design::B => {
                let [top, bottom] =
                    Layout::vertical([Constraint::Length(15), Constraint::Min(8)]).areas(area);
                self.draw_bars(frame, top, data);
                self.draw_history(frame, bottom);
            }
        }
    }

    fn axis_for(&self, width: u16, data: &Frame3) -> Axis {
        let width = usize::from(width.saturating_sub(2));
        match self.args.span_us {
            Some(span_us) => Axis::with_half_span_ns(width, span_us * NANOS_PER_MICRO),
            None => Axis::auto(width, data.max_extent_ns()),
        }
    }

    fn draw_bars(&self, frame: &mut Frame, area: Rect, data: &Frame3) {
        let [v3, v2, system, status] = Layout::vertical([
            Constraint::Length(4),
            Constraint::Length(4),
            Constraint::Length(4),
            Constraint::Min(3),
        ])
        .areas(area);
        let axis = self.axis_for(area.width, data);

        let v3_note = format!("{:?}   {}", data.v3_status, interval_note(data.v3));
        render_row(
            frame,
            v3,
            "ClockBound v3",
            &axis.bar(data.v3),
            &v3_note,
            Color::Green,
        );

        let (v2_bar, v2_note) = match &data.v2 {
            Ok(interval) => (
                axis.bar(*interval),
                format!(
                    "{:?}   {}   (call +{:.1} us, corrected)",
                    data.v2_status.unwrap_or(ClockStatus::Unknown),
                    interval_note(*interval),
                    micros(data.v2_delay_ns),
                ),
            ),
            Err(message) => (axis.line(0).replace(['│', '┆'], " "), message.clone()),
        };
        render_row(frame, v2, "ClockBound v2", &v2_bar, &v2_note, Color::Cyan);

        let (system_bar, system_note) = match &data.system_ns {
            Ok(ns) => (
                axis.line(*ns),
                format!(
                    "{:+.1} us from the v3 midpoint   (call +{:.1} us, corrected)",
                    micros(*ns),
                    micros(data.system_delay_ns),
                ),
            ),
            Err(message) => (axis.line(0).replace(['│', '┆'], " "), message.clone()),
        };
        render_row(
            frame,
            system,
            "System clock",
            &system_bar,
            &system_note,
            Color::Yellow,
        );

        let kernel_note = match &data.kernel {
            Ok(kernel) => format!(
                "kernel offset {:+} ns   freq {:+.3} ppm   half width ±{:.1} us   q to quit",
                kernel.offset_ns,
                kernel.freq_ppm,
                axis.half_span_ns() / NANOS_PER_MICRO,
            ),
            Err(message) => message.clone(),
        };
        frame.render_widget(Paragraph::new(kernel_note).block(Block::bordered()), status);
    }

    fn draw_history(&self, frame: &mut Frame, area: Rect) {
        let v2 = History::points(&self.history.v2);
        let system = History::points(&self.history.system);
        let datasets = vec![
            Dataset::default()
                .name("v2 midpoint")
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(Color::Cyan))
                .data(&v2),
            Dataset::default()
                .name("system clock")
                .marker(Marker::Braille)
                .graph_type(GraphType::Line)
                .style(Style::default().fg(Color::Yellow))
                .data(&system),
        ];
        let bound = self
            .history
            .v2
            .iter()
            .chain(&self.history.system)
            .filter(|y| y.is_finite())
            .fold(1.0_f64, |max, y| max.max(y.abs()))
            * 1.2;
        #[allow(clippy::cast_precision_loss, reason = "constant is small")]
        let x_max = HISTORY_LEN as f64;
        let chart = Chart::new(datasets)
            .block(Block::bordered().title("Offset from the v3 midpoint (us), oldest on the left"))
            .x_axis(ChartAxis::default().bounds([0.0, x_max]))
            .y_axis(ChartAxis::default().bounds([-bound, bound]).labels([
                format!("{:.0}", -bound),
                "0".into(),
                format!("{bound:.0}"),
            ]));
        frame.render_widget(chart, area);
    }
}

fn render_row(frame: &mut Frame, area: Rect, title: &str, bar: &str, note: &str, color: Color) {
    let lines = vec![
        Line::from(Span::styled(bar.to_owned(), Style::default().fg(color))),
        Line::from(note.to_owned()),
    ];
    frame.render_widget(
        Paragraph::new(lines).block(Block::bordered().title(title.to_owned())),
        area,
    );
}

fn run(terminal: &mut DefaultTerminal, mut app: App) -> anyhow::Result<()> {
    let interval = Duration::from_secs_f64(app.args.interval);
    loop {
        app.tick();
        terminal.draw(|frame| app.draw(frame))?;
        let deadline = Instant::now() + interval;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            if !event::poll(remaining)? {
                continue;
            }
            // Redraw on resize without waiting for the next sample.
            match event::read()? {
                Event::Key(key) if key.kind == KeyEventKind::Press => {
                    let ctrl_c = key.modifiers.contains(KeyModifiers::CONTROL)
                        && key.code == KeyCode::Char('c');
                    if ctrl_c || matches!(key.code, KeyCode::Char('q') | KeyCode::Esc) {
                        return Ok(());
                    }
                }
                Event::Resize(..) => {
                    terminal.draw(|frame| app.draw(frame))?;
                }
                _ => {}
            }
        }
    }
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let source = Source::open(args.mock).context("could not open the ClockBound clients")?;
    let app = App {
        args,
        source,
        latest: Err("waiting for the first sample".to_string()),
        history: History::default(),
    };
    let mut terminal = ratatui::init();
    let result = run(&mut terminal, app);
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nanos_between_measures_forward_and_saturates_backward() {
        let start = Instant::now();
        let later = start + Duration::from_micros(7);
        assert_eq!(nanos_between(start, later), 7_000);
        assert_eq!(nanos_between(later, start), 0);
    }

    #[test]
    fn call_midpoints_bracket_each_call() {
        let start = Instant::now();
        let at = |us| start + Duration::from_micros(us);
        let stamps = Stamps {
            before_v3: at(0),
            after_v3: at(10),
            after_v2: at(40),
            after_realtime: at(42),
        };
        let (v3_mid, v2_mid, realtime_mid) = stamps.call_midpoints();
        assert_eq!(nanos_between(start, v3_mid), 5_000);
        assert_eq!(nanos_between(v3_mid, v2_mid), 20_000);
        assert_eq!(nanos_between(v3_mid, realtime_mid), 36_000);
    }

    #[test]
    fn moved_back_shifts_the_midpoint_only() {
        let bound = Bound {
            midpoint_ns: 1_000,
            ceb_ns: 50,
            status: ClockStatus::Synchronized,
        };
        let moved = bound.moved_back(300);
        assert_eq!(moved.midpoint_ns, 700);
        assert_eq!(moved.ceb_ns, 50);
    }
}
