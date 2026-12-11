//! ClockBound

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

// Re-export nix for convenience, so clients don't need to specify it in their Cargo.toml.
// `nix` is part of our public interface via `TimeWindow`.
pub use nix;

#[cfg(any(feature = "daemon", feature = "algorithm"))]
pub mod daemon;
