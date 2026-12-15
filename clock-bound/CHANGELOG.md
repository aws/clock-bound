# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [3.0.0] - 2026-12-15

ClockBound 3.0 is a rewrite of the daemon and a new client API. The daemon no longer needs `chronyd`. It synchronizes
the system clock itself and publishes the clock error bound through a new shared memory layout. See the
[protocol](https://github.com/aws/clock-bound/blob/main/docs/protocol.md) and the website
(https://aws.github.io/clock-bound/) for details.

### Upgrading from 2.x
- `chronyd` is no longer required, and the daemon no longer talks to it. The daemon disciplines the system clock
  itself, so do not run another process that adjusts the clock.
- The `--log-dir` and `--disable-clock-disruption-support` options are gone. Logging and other settings now come from
  an optional TOML file passed with `-c`/`--configuration`.
- If the client and daemon must be upgraded separately, deploy the ClockBound 3.x daemon first, then upgrade the Client.
  The daemon writes two shared memory segments. `/var/run/clockbound/shm0` keeps the 2.x layout, so 2.x clients keep
  working. `/var/run/clockbound/shm1` is the new 3.x layout.
- 2.x client support is deprecated and will be removed in a future release. Migrate to the 3.x Rust or C (FFI)
  clients. The 3.x clients read only `shm1` and refuse a 2.x segment with `SegmentVersionNotSupported`.
- Rust client: `TimeWindow` fields are private, so use the getters. The old `Error` and `ErrorKind` types are replaced
  by `OpenError` and `NowError`, which are `#[non_exhaustive]`. `ClockBoundNowResult` is provided to ease migration
  from the 2.x client.
- C client: the FFI interface is simplified and error handling is improved. `CLOCKBOUND_ERR_CAUSALITY_BREACH` is
  kept in the header but deprecated, and nothing returns it.
- To help with the breaking changes from 2.x, use the types defined in the `clock_bound::client` module to build
  with your existing code. You only need to replace `clock_bound_client` with `clock_bound::client`.

### Added
- The `clockbound` daemon discovers and synchronizes from NTP servers and a PHC device when one is present.
- The daemon keeps the operating system clock synchronized and fills the shared memory segments with clock parameters.
- Configuration file support (`-c`/`--configuration`), `--check-configuration`, `-v`/`--verbose` and `--version`.
  See https://aws.github.io/clock-bound/docs/daemon/configuration for more information.
- Log streams written to the configured log directory, reopened on `SIGHUP` for rotation:
  - `sync.log`: a human-readable synchronization history, snapshotted every minute.
  - `ffevents.log`: raw sync data for expert replay analysis.
  - `sources.log`: a snapshot every 60 seconds of each time source.
  - More information on logs can be found here: https://aws.github.io/clock-bound/docs/daemon/logging
- The `cbctl` command-line utility:
  - `cbctl status`: clock status, current time and error bound, details of the last sync, and whether disruption
    support is on.
  - `cbctl sources`: the state of the daemon's time sources.
  - `cbctl waitsync`: blocks until the clock is synchronized. `--system-clock` waits until `CLOCK_REALTIME` is within
    the error bound (or 1 ms, whichever is smaller) of the daemon's time. It waits indefinitely by default, and
    `--timeout-seconds` sets a limit.
  - More information on `cbctl` can be found here: https://aws.github.io/clock-bound/docs/daemon/cbctl
- The ClockBound website: https://aws.github.io/clock-bound/
- The ClockBound client is now `Send` and `Sync`.

### Changed
- new crate, the client and daemon is now found in the `clock-bound` crate: https://crates.io/crates/clock-bound
- The clock synchronization algorithm is new. It uses a feed-forward clock synchronization algorithm to allow
  robust filtering while keeping a stable history of reference clock samples.
- The ClockBound client no longer has a dependency on the system clock.

### Deprecated
- ClockBound 2.x client support. (client code found in the `clock-bound-client` crate or the `clock-bound::client` module)

### Removed
- The `chronyd` dependency.
- The `--log-dir` and `--disable-clock-disruption-support` options.
- the legacy crates are now deprecated: `clock-bound-d`, `clock-bound-client`, `clock-bound-shm`, `clock-bound-vmclock`

## [3.0.0-rc.0] - 2026-11-02

### Added

- Added the ClockBound website. Check it out at https://aws.github.io/clock-bound/
- Added `cbctl status`, which prints the clock status, the current time and clock error bound, details of the last
  clock sync, and whether disruption support is on.
- Added `cbctl sources`, which shows the state of the daemon's time sources from the latest `sources.log` snapshot.
- Added `--system-clock` to `cbctl waitsync`. It waits until the system clock (`CLOCK_REALTIME`) is within the clock
  error bound (or 1 millisecond.. whichever is smaller) of the `clockbound` daemon's time
- New `sources.log` log stream, enabled with `[logging.sources]` in the configuration file. Every 60 seconds it writes
  a snapshot of each time source: type, identifier, poll rate, an inferred health status (`SYNCHRONIZED`,
  `FREE_RUNNING` or `UNKNOWN`), when it was last selected and deselected, lifetime request and response counts, and
  round-trip time and clock error bound statistics.
- Added `--version` to the `clockbound` daemon cli.

### Changed

- `cbctl waitsync` now waits indefinitely by default. Before, it timed out after 60 seconds.
  For old behavior, `--timeout-seconds` still sets a limit.
- The daemon steps the system clock (on startup) instead of slewing it when the offset is over 100 ms (was 500 ms).
  This caps the slew rate at about 2.5% and avoids the kernel's "Adjusting tsc more than 11%" warnings. When the
  system clock is outside this range, the daemon also sets `STA_UNSYNC` in the kernel.
- An NTP response is now properly logged as unsynchronized if it reports stratum 16 or an unknown leap indicator (RFC 5905).
- An NTP server that keeps sending unusable responses (for example, reporting that it is unsynchronized) now counts
  toward replacing a DNS source, the same as a server that doesn't respond. Before, these responses were silently
  treated as timeouts.
- Clock sync algorithm tuning: the EC2 link-local NTP source has its own parameters, PHC and link-local parameters
  were calibrated against month-long EC2 traces, samples are weighted by age, and samples rejected by the RTT filter
  no longer affect the offset estimate.
- `synchronization.log` is now written without a buffer, so entries reach disk right away. Before, they could sit in
  the buffer for several minutes.
- The `clockbound` daemon detects the AWS partition from IMDS on EC2 instances and uses the matching public Amazon
  Time Sync Service endpoint (`time.amazonaws.cn` in `aws-cn`, `time.aws.com` everywhere else). If detection does not
  finish within 10 minutes, the daemon falls back to `time.aws.com`.
- The local Amazon Time Sync Service source supports IPv6-only hosts.
- `clockbound.service` no longer runs the `configure_phc` script at startup, because it has system-wide side effects.
- `clockbound.logrotate` now rotates `sources.log`, and keeps 3 days of `ffevents.log` instead of 7.
- Added `assets/example-config-logging-only.toml`, a configuration that only turns on logging. It's the recommended
  starting point for Linux distribution packages.

### Fixed

- Fixed the shared memory writer so `shm0` and `shm1` are written with the stable `repr(C)` layout described in
  `protocol.md`. Before, the layout could depend on the compiler version or settings.
- Fixed an integer underflow when PHC counter reads come back out of order.

## [3.0.0-beta.1] - 2026-10-12

### Fixed

- Fixed NTP socket binding on dual-stack hosts so the socket address family matches the server being polled.
- Clarified the shared memory protocol (shm1): the oscillator period error is a unit-less relative error. The writer
  was updated to match.

### Changed

- The `clockbound` daemon now writes `maxerror` and `esterror` (set to the clock error bound) when adjusting the system
  clock
- Further tuning of the clock synchronization algorithm


## [3.0.0-beta.0] - 2026-08-24

### Added

- The `clockbound` daemon accepts an optional TOML configuration file via `-c`/`--configuration`. Without one, the
  daemon runs on built-in defaults and logs to stdout only. See `assets/example-config.toml` for a documented example.
- Added `--check-configuration`, which loads and validates the file passed with `-c`, reports whether it is usable, and
  exits without starting the daemon.
- Added `-v`/`--verbose` to raise the stdout log level from info to debug.
- Configurable log streams written to the configured log directory: `sync.log`, a human-readable clock synchronization
  history snapshotted every minute, and `ffevents.log`, raw sync data for deterministic expert replay analysis. The daemon
  reopens its log files on `SIGHUP` to support log rotation.
- Additional NTP sources can be supplied in the configuration file alongside the built-in ones, specified as an
  individual `server` (IPv4, IPv6, or hostname) or as a `pool` hostname that resolves to several servers. DNS pools are
  resolved and their member hosts tracked at runtime.
- Added a new `cbctl` command-line utility. `cbctl waitsync` blocks until the clock is synchronized

### Changed

- Replaced the `--log-dir` CLI parameter with `-c`/`--configuration`. A configuration that cannot be read, parsed, or
  validated is reported and the daemon exits with a non-zero exit code.
- Instance-type detection now uses local DMI data instead of an IMDS lookup
- EC2 time sync sources are installed based off platform auto-detection. No configuration necessary
- Renamed `tsc` to `counter` in logs.
- Reduced the size of the `clockbound` binary through release profile settings.

## [3.0.0-alpha.2] - 2026-05-28

### Fixed

- Fix link-local burst mode to delay the first poll after transitioning back to normal mode.

### Changed

- Fix broken URL links in the top-level README.md file.
- Add support for reading logs from `aws logs tail` in the ff-tester tool.
- Add support for writing repro logs to parquet in the ff-tester tool.
- Allow supplying dynamic codebuild runner in CI.

## [3.0.0-alpha.1] - 2025-12-02

### Changed

- Update client logic to align 'free-running' definition with daemon (60 seconds of stale shared memory segment instead of 5).
- Improved ShmError messages.
- Fix to local stratum interpretation during initialization.

## [3.0.0-alpha.0] - 2025-11-24

### Added

- The `clockbound` daemon auto-detects and synchronizes from NTP time servers and a PHC device if available.
- The `clockbound` daemon supports the VMClock device for EC2 instances running on Linux.
- The `clockbound` daemon maintains the operating system clock synchronized as well as populating its shared memory
  segment with clock estimates.
- The `clockbound` daemon now writes to two distinct shared memory paths: `/var/run/clockbound/shm0` and `/var/run/clockbound/shm1`.
- The ClockBound 3.x clients (Rust and FFI) solely rely on the content of the shared memory segment to return the clock
  status, as well as the current time and associated clock error bound as `earliest/latest` timestamps.

### Changed

- The FFI interface for ClockBound 3.0 clients has been simplified, and error management improved.
- The shared memory segment written to at `/var/run/clockbound/shm1` follows a new layout. See
  [protocol](https://github.com/aws/clock-bound/blob/main/docs/protocol.md) details.

### Deprecated

- The support for ClockBound 2.x clients is deprecated and will be removed in a future release.

### Removed

- The `clockbound` daemon does not require `chronyd`.
- The `clockbound` daemon only accepts the following CLI parameters: `--log-dir`

## [2.0.3] - 2025-08-13

### Changed

- Updates the polling rate of clockbound to be once every 100 milliseconds.

## [2.0.2] - 2025-07-30

### Removed

- In dependency 'clock-bound-vmclock', the Cargo.toml no longer specifies logging level filter features for the
  'tracing' crate.

## [2.0.1] - 2025-05-26

### Changed

- Fix bug in clock status transitions after a clock disruption.
- Log more details when ChronyClient query_tracking fails.
- Documentation:
  - Update clock status documentation.
  - Update finite state machine image to match the underlying source code.

## [2.0.0] - 2025-04-21

### Added

- VMClock is utilized for being informed of clock disruptions. By default, ClockBound requires VMClock.
- CLI option `--disable-clock-disruption-support`. Using this option disables clock disruption support and causes
  ClockBound to skip the VMClock requirement.
- ClockBound shared memory format version 2. This new shared memory format is not backwards compatible with the shared
  memory format used in prior ClockBound releases. See [PROTOCOL.md](../docs/PROTOCOL.md) for more details.

### Changed

- The default ClockBound shared memory path has changed from `/var/run/clockbound/shm` to `/var/run/clockbound/shm0`.

### Removed

- Support for writing ClockBound shared memory format version 1.
- Support for reading ClockBound shared memory format version 1.

## [1.0.0] - 2024-04-05

### Changed

- The communication mechanism used in the ClockBound daemon with clients has changed from using Unix datagram socket to
  using shared memory.
- The communication mechanism used to communicate between the ClockBound daemon and Chrony has changed from UDP to Unix
  datagram socket.
- ClockBound daemon must be run as the chrony user so that it can communicate with Chrony.
- Types used in the API have changed with this release.

### Removed

- Removed support for ClockBound clients that are using the _clock-bound-c_ library which communicates with the
  ClockBound daemon using Unix datagram socket.
- Prior to 1.0.0, client functions now(), before(), after() and timing() were supported. With this release, before(),
  after() and timing() have been removed.

## [0.1.4] - 2023-11-16

### Added

- ClockBound now supports [reading error bound from a PHC device](https://github.com/amzn/amzn-drivers/tree/master/kernel/linux/ena) as exposed from ENA driver
- Bump tokio dependency from 1.18.4 to 1.18.5

## [0.1.3] - 2023-01-11

### Added

- Bump tokio dependency from 1.17.0 to 1.18.4

## [0.1.2] - 2022-03-11

### Added

- Daemon now correctly handles queries originating from abstract sockets.

## [0.1.1] - 2021-12-28

### Added

- Client support for the `timing` call.

## [0.1.0] - 2021-11-02

### Added

- Initial working version
