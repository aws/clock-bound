//! Error-bounded timestamps from the ClockBound daemon.
//!
//! While ClockBound is synchronized, true time is guaranteed to satisfy
//! `earliest <= true time <= latest`. The interval is the *window of uncertainty*.
//!
//! [`Client::now`] reads the clock parameters that the ClockBound daemon publishes
//! in shared memory and returns a [`TimeWindow`] without any system call or network traffic, so
//! it is cheap enough to call on a hot path.
//!
//! This crate is the client. The daemon that disciplines the clock and writes the shared memory
//! segment is a separate process, see [the ClockBound website](https://aws.github.io/clock-bound/).
//!
//! # The clock error bound
//!
//! The clock error bound is the measure of clock accuracy. It represents the maximum difference
//! between the local clock on your computer and reference time.
//!
//! Crucially, the clock error bound is not the offset against the sources ClockBound tracks.
//! Instead it reports the worst case: every source of error accumulated along the path from
//! the reference clock to your computer. That makes it a general metric for comparing timestamps
//! across nodes, independent of their location or synchronization protocol.
//!
//! ```text
//! clock_error_bound = (latest - earliest) / 2
//! ```
//!
//! # Using the `TimeWindow`
//!
//! The `TimeWindow`s of two events allow you to make conclusions about their ordering. If the windows do not overlap, the
//! event with the earlier window certainly happened first, even when the events were observed on
//! different hosts. If the windows overlap, the order is unknown, and an application that needs a
//! total order has to wait for the windows to separate, for example by sleeping until `latest` of
//! the first window has passed.
//!
//! See [the concepts page](https://aws.github.io/clock-bound/docs/concepts) for more on how the
//! bound is computed.
//!
//! # Quick start
//!
//! The example needs the ClockBound daemon to be running.
//!
//! ```no_run
//! use clock_bound::{Client, ClockStatus};
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! // Open the shared memory segments. Do this once and reuse the client within a thread.
//! let mut client = Client::new()?;
//!
//! let window = client.now()?;
//! match window.clock_status() {
//!     ClockStatus::Synchronized | ClockStatus::FreeRunning => {
//!         println!("true time is within [{:?}, {:?}]", window.earliest(), window.latest());
//!     }
//!     ClockStatus::Unknown | ClockStatus::Disrupted => {
//!         println!("the bound cannot be trusted, status: {:?}", window.clock_status());
//!     }
//! }
//! # Ok(())
//! # }
//! ```
//!
//! # Clock status
//!
//! Every [`TimeWindow`] carries a [`ClockStatus`] that says whether the window can be relied on:
//!
//! | Status | Meaning | Trust the window? |
//! | --- | --- | --- |
//! | [`Unknown`](ClockStatus::Unknown) | The state of the clock is unknown, for example right after the daemon starts, or because the daemon has not updated the segment for longer than its validity horizon. | No |
//! | [`Synchronized`](ClockStatus::Synchronized) | The daemon keeps the clock accurate. | Yes |
//! | [`FreeRunning`](ClockStatus::FreeRunning) | The clock is not being updated by the daemon, for example because it lost its time sources. The bound keeps growing to cover the drift. | Yes |
//! | [`Disrupted`](ClockStatus::Disrupted) | The clock was disrupted, for example by a VM pause or live migration, and the daemon has not recovered. | No |
//!
//! Check the status on every read. A window with an untrusted status may not contain true time.
//!
//! # Error handling
//!
//! Opening a client fails with an [`OpenError`], and reading the time fails with a [`NowError`].
//! Both are opaque: call `kind()` for a coarse [`OpenErrorKind`] or [`NowErrorKind`], and use
//! [`Display`](std::fmt::Display) and [`source`](std::error::Error::source) for the details.
//!
//! Two kinds are usually transient and worth retrying:
//! [`OpenErrorKind::SegmentNotInitialized`], which is returned when the daemon has not started or
//! is re-initializing its segment, and [`NowErrorKind::SegmentContended`].
//!
//! ```no_run
//! use clock_bound::{Client, OpenErrorKind};
//!
//! match Client::new() {
//!     Ok(_client) => { /* start reading the time */ }
//!     Err(error) => match error.kind() {
//!         OpenErrorKind::SegmentNotInitialized => {
//!             eprintln!("the daemon is not ready yet, retry later: {error}");
//!         }
//!         _ => eprintln!("cannot open ClockBound: {error}"),
//!     },
//! }
//! ```
//!
//! # Platform requirements
//!
//! - Linux on `x86_64` or `aarch64`.
//! - The ClockBound daemon must be running on the host. Without it the shared memory segment at
//!   [`SHM_DEFAULT_PATH`] does not exist, and [`Client::new`] fails. See
//!   [getting started](https://aws.github.io/clock-bound/getting-started) to install and run it.
//! - To detect clock disruptions in a VM, the daemon reads the VMClock device at
//!   [`VMCLOCK_DEFAULT_PATH`] (`/dev/vmclock0`), and the client needs read access to it. VMClock
//!   needs Amazon Linux 2 kernel 5.10.223-211.872.amzn2, Amazon Linux 2023 kernel
//!   6.1.102-108.177.amzn2023, or upstream Linux 6.13, or later. See
//!   [platforms](https://aws.github.io/clock-bound/docs/platforms) for details.
//!
//! See also [the clients page](https://aws.github.io/clock-bound/docs/clients) for the other
//! language clients, and [the protocol page](https://aws.github.io/clock-bound/docs/protocol) for
//! the shared memory layout.
//!
//! # Migrating from ClockBound 2.x
//!
//! The [`client`] module keeps the 2.x names working.
//! The `client` module's [`ClockBoundNowResult`](client::ClockBoundNowResult) has the public fields of
//! 2.x, and converts from a [`TimeWindow`] with `.into()`.
//!
//! New code should instead use [`Client`] and read a [`TimeWindow`] with its getters.
//!
//! # Feature flags
//!
//! Presently, none of the features are used in the client. The features are used in the daemon or
//! otherwise for testing, and bring no extra value to the client.
//! Only the client API available with no features enabled is covered by `SemVer`.
//! The features below are documented at a high level, but code within them carries no `SemVer`
//! guarantee.
//!
//! - `daemon`: builds the `clockbound` daemon and `cbctl` binaries, and exposes the daemon
//!   internals they use.
//! - `algorithm`: compiles the clock synchronization algorithm without daemon I/O or clock
//!   adjustment, for replay and analysis tooling.
//! - `env-filter`: lets an environment variable control the daemon's logging granularity.
//! - `test-utils`: exposes the shared memory writers used by testing tools.
//! - `test-side-by-side`: runs the daemon without changing the system clock, to compare against it.
//! - `time-string-parse`: lets analysis tooling parse the daemon's time types from strings.
//!
//! **Features are not part of the crate's stable API.** Their items, behavior, and even their names
//! may change or be removed in any minor release.

pub mod client;

// name to make it easier to keep typedefs of ClockBound 2.X types
mod client_impl;

mod error;

pub use client_impl::Client;
pub use client_impl::ClockStatus;
pub use client_impl::TimeWindow;
pub use error::{NowError, NowErrorKind, OpenError, OpenErrorKind};

#[cfg(feature = "daemon")]
pub mod cbctl;

mod shm;

mod vmclock;

pub use crate::shm::SHM_DEFAULT_PATH;
pub use crate::vmclock::shm::VMCLOCK_DEFAULT_PATH;

// Exposed only for the vmclock-write test tooling (vmclock-updater in tools and,
// temporarily, amazon-time-sync in test-daemon-component). Not part of the stable
// public API.
#[cfg(feature = "test-utils")]
pub mod test_utils {
    pub use crate::{
        shm::{ClockErrorBound, ClockErrorBoundGeneric, ClockErrorBoundLayoutVersion},
        vmclock::{
            shm::{VMClockClockStatus, VMClockShmBody},
            shm_writer::{VMClockShmWrite, VMClockShmWriter},
        },
    };
}

/// Re-export of the [`nix`](https://docs.rs/nix/0.26) crate, whose [`TimeSpec`] type is used by
/// [`TimeWindow`], so that clients don't need to depend on it themselves.
///
/// A new major version of `nix` is a breaking change for this crate.
///
/// [`TimeSpec`]: nix::sys::time::TimeSpec
pub use nix;

#[cfg(any(feature = "daemon", feature = "algorithm"))]
pub mod daemon;
