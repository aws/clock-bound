//! Regression test: a client opened after the daemon upgrades the shared memory segment to a
//! backward compatible layout (minimum version 3, maximum version 4) must be able to read it.

use clock_bound::Client;
use std::io::Write;

/// Size of the `ShmHeader` in bytes.
const HEADER_SIZE: usize = 16;
/// Size of the V3 `ClockErrorBound` payload in bytes.
const V3_PAYLOAD_SIZE: usize = 88;

/// `ShmHeader` followed by a V3 payload and `extra` zero bytes of newer fields.
fn segment(version_word: u16, extra: usize) -> Vec<u8> {
    let segsize = HEADER_SIZE + V3_PAYLOAD_SIZE + extra;
    let mut b = Vec::with_capacity(segsize);
    b.extend_from_slice(&0x414D_5A4E_u32.to_ne_bytes()); // magic 0
    b.extend_from_slice(&0x4342_0200_u32.to_ne_bytes()); // magic 1
    b.extend_from_slice(&u32::try_from(segsize).unwrap().to_ne_bytes()); // segsize
    b.extend_from_slice(&version_word.to_ne_bytes()); // (min << 8) | max
    b.extend_from_slice(&2_u16.to_ne_bytes()); // generation
    b.extend_from_slice(&0_u64.to_ne_bytes()); // as-of TSC
    b.extend_from_slice(&1_i64.to_ne_bytes()); // as-of tv_sec
    b.extend_from_slice(&0_i64.to_ne_bytes()); // as-of tv_nsec
    b.extend_from_slice(&i64::MAX.to_ne_bytes()); // void-after tv_sec
    b.extend_from_slice(&0_i64.to_ne_bytes()); // void-after tv_nsec
    b.extend_from_slice(&0_u64.to_ne_bytes()); // period
    b.extend_from_slice(&0_u64.to_ne_bytes()); // period error
    b.extend_from_slice(&1000_i64.to_ne_bytes()); // bound
    b.extend_from_slice(&0_u64.to_ne_bytes()); // disruption marker
    b.extend_from_slice(&0_u32.to_ne_bytes()); // max drift
    b.extend_from_slice(&1_i32.to_ne_bytes()); // clock status: Synchronized
    b.extend_from_slice(&[0, 0, 0]); // disruption support, period shift, period err shift
    b.resize(segsize, 0);
    b
}

#[test]
fn backward_compatible_layout_accepted_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let cb = dir.path().join("shm1");
    // The VMClock path does not need to exist: the segment reports disruption support disabled.
    let vm = dir.path().join("vmclock");
    let (cb, vm) = (cb.to_str().unwrap(), vm.to_str().unwrap());

    // Today's daemon: V3 segment.
    std::fs::write(cb, segment(0x0303, 0)).unwrap();
    let mut old = Client::new_with_paths(cb, vm).expect("open V3 segment");
    assert!(old.now().is_ok());

    // Upgraded daemon rewrites the segment in place: min 3, max 4, 8 bytes larger.
    let mut f = std::fs::OpenOptions::new().write(true).open(cb).unwrap();
    f.write_all(&segment(0x0304, 8)).unwrap();
    drop(f);

    // Already-open client keeps working.
    assert!(old.now().is_ok());

    // A client opened after the upgrade can read the backward compatible layout.
    let mut new = Client::new_with_paths(cb, vm).expect("open backward compatible segment");
    assert!(new.now().is_ok());
}
