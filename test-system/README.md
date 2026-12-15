# test-system

Tests that run against a ClockBound daemon from the outside, through its client and
system interfaces: the shared memory segment, the client API, the daemon's command
line, and the system clock.

Every test is a subcommand of a single `test-system` binary. The logic for each one
lives in `src/command/<name>.rs`.

This crate intentionally does not depend on the `daemon` feature of `clock-bound`.
It tests the `clockbound` binary from a customer's point of view, so it uses only
what a customer has: the client API, the command line, and the files the daemon
writes. Values the tests expect, such as log file names, are written out in the
tests rather than imported from the daemon's code.

| Subcommand | What it tests | Run in CI |
|---|---|---|
| [`shmv3-error-bound-validation`](#shmv3-error-bound-validation) | The error bounds ClockBound advertises in SHMv3 contain true time, checked against an NTP-disciplined `CLOCK_REALTIME` | yes |
| [`configuration`](#configuration) | The daemon's configuration handling | yes |
| [`v2-client`](#v2-client) | The published ClockBound 2.x client crate (`clock-bound-client` 2.x) | yes |
| [`v2-client-migration`](#v2-client-migration) | The ClockBound 2.x client API names still compile and work | compile check only |
| [`cbctl-sources`](#cbctl-sources) | The `cbctl sources` command, with the EC2 default sources, configured sources that never answer, and the sources stream off | yes |
| [`cbctl-status`](#cbctl-status) | The `cbctl status` command | yes |
| [`cbctl-waitsync`](#cbctl-waitsync) | The `cbctl waitsync` command | yes |
| `log-schema` | The daemon's log files match their schema | placeholder |
| [`system-clock`](#system-clock) | At startup, the daemon steps large clock offsets and slews small ones. While it runs, it slews any offset | yes |
| [`v3-client`](#v3-client) | The ClockBound 3.x client API | yes |

## Running in CI

This runs with a reserved fleet dedicated for system tests. This is to workaround the fact that
managed fleets from codebuild can run on AL2 images, which causes GLIBC breakages with modern
github versions. This means that an upcoming CR will add a convention to allow for safe
testing of clockbound daemons.

## Building with Cargo

Run the following command to build the test binary.

```sh
cargo build --profile test-release -p test-system
```

`test-system` refuses to run a test in a build that aborts on panic, such as
`--release`: tests that stop chronyd or move the clock restore the host only on
unwind.

The build artifact is `./target/test-release/test-system`. List the subcommands
with:

```sh
./target/test-release/test-system --help
```

## shmv3-error-bound-validation

Validates that the clock error bounds ClockBound publishes in its SHMv3 shared memory
segment are correct, meaning they contain true time.

The test needs an independent estimate of true time to check the bounds against. It
uses `CLOCK_REALTIME`, kept in sync by a separate NTP client (chrony is a proxy for that
in CI). ClockBound is compiled with the `test-side-by-side` feature, so it does NOT
modify the system clock. That keeps `CLOCK_REALTIME` independent of the daemon
under test. The test passes if `CLOCK_REALTIME` always falls within the advertised bounds.

Caveat: This test should be thought as something more akin to a smoke test. It only
catches if failures if a bug is introduced that egregiously breaks the ClockState component.
Higher fidelity tests are caught with a combination of the ff-tester as well as long running
stability tests.

### How it works

The test reads the ClockBound SHM before and after reading CLOCK_REALTIME, producing a
pair of bound windows that bracket the realtime measurement. The primary assertion is:

```
before.earliest <= CLOCK_REALTIME <= after.latest
```

### Prerequisites

- An EC2 instance with access to the link-local NTP source (`169.254.169.123`)
- An NTP client (e.g., chrony) running and synchronized
- ClockBound daemon running (built with `daemon,test-side-by-side` features)

### Building

```sh
# Build the test binary
cargo build --profile test-release -p test-system

# Build clockbound with side-by-side mode
cargo build --bin clockbound --features "daemon,test-side-by-side" --release
```

### Running

```sh
# Start clockbound
sudo ./target/release/clockbound &

# Run the test (5 minute measurement, 10s warmup)
./target/test-release/test-system shmv3-error-bound-validation \
  --sampling-loop-duration 300 \
  --warmup-secs 10
```

### Output

The test produces:

- A JSON artifact with all individual bound checks and aggregate results
- A summary logged at `info` level to stderr (see [Logging](#logging))
- Exit code 0 on pass, 1 on failure

### Failure modes

| Outcome | Condition |
|---------|-----------|
| `Passed` | All combined assertions held |
| `NoSamplesCollected` | No valid samples were collected (SHM not responding) |
| `CombinedBoundAssertionFailure` | Realtime escaped the combined bound window |
| `ClockStateInvalid` | >10% of samples had invalid clock state (Unknown/Disrupted) |

## configuration

Starts the `clockbound` daemon against configurations it writes to a temporary
directory, and asserts on what the daemon does: that a rejected configuration reaches
stderr rendered rather than escaped and stops startup with exit code 2; that an
accepted one produces the stream files it asked for and no others; and that `-v` makes
debug records visible where the default level does not.

Each case runs as its own test and the run reports every case, so one failure does not
hide the others. The usual test-harness flags (a name filter, `--list`,
`--test-threads`) work after `configuration`.

### Prerequisites

None.

### Running

```sh
cargo build --profile test-release -p test-system
cargo build --release --bin clockbound --features daemon
```

The build artifacts should show up at

```
./target/test-release/test-system
./target/release/clockbound
```

You can run the command like below, and the output should look similar:

```
➜  ./target/test-release/test-system configuration --clockbound ./target/release/clockbound

running 10 tests
test missing_file_is_reported_on_stderr                 ... ok
test invalid_syntax_points_at_the_offending_line        ... ok
test every_semantic_violation_is_listed                 ... ok
test only_the_enabled_stream_is_written                 ... ok
test no_stream_enabled_writes_no_stream_files           ... ok
test every_stream_enabled_writes_them_all               ... ok
test verbose_makes_debug_records_visible                ... ok
test debug_records_are_hidden_without_verbose           ... ok
test checking_a_valid_configuration_reports_it_valid    ... ok
test checking_a_bad_configuration_reports_the_violation ... ok

test result: ok. 10 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 4.52s

```

Pass `--clockbound <path>` to run against a daemon binary built elsewhere.

## v2-client

Tests the published ClockBound 2.x client crate (`clock-bound-client` 2.x,
`ClockBoundClient`) against a daemon that the test starts and stops itself. It stops
chronyd, then checks in order that:

1. `ClockBoundClient::new` fails with `SegmentNotInitialized` before the daemon has ever run.
2. `ClockBoundClient::new` succeeds within 2 seconds of the daemon starting.
3. Within 2 seconds of the client being created, reads return `Synchronized`. Reads
   continue to return `Synchronized` while the daemon runs.
4. After the daemon is stopped, reads keep succeeding and return `Synchronized` until
   they return `FreeRunning`. That must happen within 5 seconds of the stop.

## v2-client-migration

Uses the ClockBound 2.x client API names from `clock_bound::client`
(`ClockBoundClient`, `ClockBoundError`, `ClockBoundErrorKind`, `ClockBoundNowResult`,
`CLOCKBOUND_SHM_DEFAULT_PATH`, `VMCLOCK_SHM_DEFAULT_PATH`). It is the Rust client
example as it was before the example moved to the crate-root names.

Its main purpose is a compile check: `test-system` is a workspace member, so
`cargo build` and `cargo make` fail if a change to the `clock-bound` crate breaks code
written against the 2.x API. Do not migrate it to the new names. For an example of the
current API, see [`examples/client/rust`](../examples/client/rust/).

### Prerequisites

To run the program (not just build it), the ClockBound daemon must be running and the
VMClock kernel driver must be available.

See the [ClockBound daemon documentation](../docs/clockbound-daemon.md) for details on
how to get the ClockBound daemon running.

See the [VMClock documentation](../docs/clockbound-daemon.md#vmclock) for how to get the
VMClock kernel driver installed.

### Running

```sh
cd target/test-release/
./test-system v2-client-migration
```

The output should look something like the following:

```sh
$ ./test-system v2-client-migration
2024-03-07T19:34:00.475Z  INFO test_system::command::v2_client_migration: clockbound now: true time is within [earliest, latest] seconds since Jan 1 1970 earliest=1709840040.474890494 latest=1709840040.475674190 clock_status=Synchronized
2024-03-07T19:34:08.634Z  INFO test_system::command::v2_client_migration: timed calls to clockbound now duration_seconds=8.158869083999999 call_count=100000000 tps=12256600
```

## cbctl-sources

Tests the `cbctl sources` command against a daemon that the test starts itself. It stops
chronyd, then runs the cases below in order. Each case starts a fresh daemon with the sources
stream in `/var/log/clockbound-test-cbctl-sources`, waits for the periodic `sources.log`
snapshots, then checks that the `cbctl sources` table matches the snapshot its footer names and that the
snapshot describes the sources the daemon was given.

Each case's daemon configuration is `test-system/assets/cbctl-sources/<case>.toml`, embedded in
the binary at build time, so the test needs no files beside it.

| Case | Daemon configuration | Checks |
|---|---|---|
| `default_sources_are_listed` | No configured sources | Amazon Time Sync is synchronized and selected; 1 to 5 `time.aws.com` pool rows are listed; after the daemon stops, `cbctl sources` warns that the snapshot is stale |
| `configured_servers_that_never_answer_are_listed` | Servers `192.0.2.1` and `192.0.2.2`, which never answer | Each configured server appears exactly once, unanswered, never selected, with its requests growing |
| `disabled_sources_stream_is_reported` | Sources stream off | `cbctl sources` exits with code 1 and reports that `sources.log` was not found |

Every snapshot must also hold these invariants: responses never exceed requests, counters never
go backwards, identifiers are unique, and at most one source is selected. Without `--log-dir`,
`cbctl sources` must not find the logs. That check is skipped, with a warning, when
`/var/log/clockbound/sources.log` already exists on the host.

The first failure stops the run, and so do Ctrl-C, SIGTERM and SIGHUP. Either way ClockBound is
stopped, and chronyd is started again (or left as it was, with `--restore-prior-chronyd-state`).
Each case clears the log directory when it starts, and a copy of each case's daemon logs and
configuration is kept in `cbctl-sources/<case>/`. The run takes about 7 minutes, since the daemon
writes a snapshot every 60 seconds.

```sh
sudo ./target/test-release/test-system cbctl-sources \
  --clockbound ./target/release/clockbound \
  --cbctl ./target/release/cbctl
```

## cbctl-status

Tests the `cbctl status` command against a daemon that the test starts itself. It stops
chronyd, then checks in order that:

1. Before the daemon has ever run, `cbctl status` exits with code 1 and reports on stderr
   that the shared memory segment was not found.
2. Within 2 seconds of the daemon starting, `cbctl status` exits with code 0 and
   prints nothing to stderr.
3. Its output has the layout of a valid clock status: every line in order, labels aligned,
   and each value in its rendered format. The layout of any clock status (`SYNCHRONIZED`,
   `FREE_RUNNING`, `DISRUPTED` or `UNKNOWN`) is accepted. The values are not checked.

chronyd is started again when the test ends, whether it passes or fails. A failed check
exits with code 1. Before it starts, the test deletes `/var/run/clockbound/shm0`,
`/var/run/clockbound/shm1`, and the daemon log directory (`--log-directory`, default
`/var/log/clockbound`).

## cbctl-waitsync

Tests the `cbctl waitsync` command against a daemon that the test starts itself. It stops
chronyd, then checks in order that:

1. When the `--timeout-seconds` flag is passed an invalid argument (e.g. `-t abc`), the command exits with code 2 (fatal). Also checks stderr for the expected `invalid value` message.
2. When the daemon isn't running and no shared memory segment exists, waitsync times out, exiting with code 1 (timeout). Also checks stderr for the expected `cbctl waitsync: not ready after` message. This is tested with and without `--system-clock`.
3. When the daemon is running and a sufficient timeout (120s) is provided, the command succeeds with exit code 0 (synchronized). This is tested with and without `--system-clock`.
4. After the daemon is stopped, its shared memory segment is left in place but no longer updated. waitsync waits for an update that never comes and exits with code 1 (timeout). Also checks stderr for the expected `cbctl waitsync: not ready after` message. This is tested with and without `--system-clock`.

This test stops at the first failed check.

chronyd is started again when the test ends, whether it passes or fails. A failed check
exits with code 1. Before it starts, the test deletes `/var/run/clockbound/shm0`,
`/var/run/clockbound/shm1`, and the daemon log directory (`--log-directory`, default
`/var/log/clockbound`).

### Prerequisites

- Root, to stop and start chronyd with `systemctl`, signal the daemon, and delete its files.
- On a virtualized EC2 instance, `/dev/vmclock0` must exist. Otherwise every case exits 2.
- Build `test-system` with `--profile test-release`, not `--release`. The release profile aborts on panic, so the cleanup that restarts chronyd would not run.

### Running

​```sh
cargo build -p test-system --profile test-release
cargo build --release --bin clockbound --bin cbctl --features daemon
sudo ./target/release/test-system cbctl-waitsync \
  --clockbound ./target/release/clockbound \
  --cbctl ./target/release/cbctl
​```

`--verbose` runs the daemon with `--verbose`. `--restore-prior-chronyd-state` only restarts chronyd if it was running before the test.

## system-clock

Injects a step into `CLOCK_REALTIME`, starts a fresh daemon, and checks that the
daemon steps ±450 ms offsets and slews ±75 ms ones, then brings the clock inside
the client's error bound and within 1 ms of its midpoint. The first failure
stops the run, and so do Ctrl-C, SIGTERM and SIGHUP (SIGKILL skips the cleanup).
Each case's daemon logs are copied to `system-clock/<case>/`.

Two more cases inject ±450 ms once a fresh daemon runs with the clock inside the
bound, and check that the daemon slews them.

The test sees the daemon from outside. It compares the daemon's step with the
injected step within a tolerance, and gives the clock time to get inside the
bound, since the daemon steps with its initial clock parameters and each check
uses the client's latest bound.

### system-clock prerequisites

- A disposable EC2 instance, and root. The test moves the clock, stops chronyd,
  and deletes `/var/run/clockbound/shm0`, `shm1` and the daemon's log directory.
- chronyd as the only time daemon, with ClockBound stopped. The test starts
  chronyd again when it ends, which brings the clock back. With
  `--restore-prior-chronyd-state`, a chronyd that was stopped stays stopped, so
  the clock isn't brought back.
- `test-system` built with `--profile test-release`, as "Building with Cargo"
  explains.

### Building system-clock

```sh
cargo build --release --bin clockbound --features daemon
cargo build --profile test-release --bin test-system
```

### Running system-clock

From the repository root, with a configuration that turns on
`synchronization.log`:

```sh
sudo ./target/test-release/test-system system-clock \
  --configuration clock-bound/assets/example-config-logging-only.toml
```

## v3-client

Tests the ClockBound 3.x client (`clock_bound::Client`) against a daemon that the test
starts and stops itself. It stops chronyd, then checks in order that:

1. `Client::new` fails with `SegmentNotInitialized` before the daemon has ever run.
2. `Client::new` succeeds within 2 seconds of the daemon starting.
3. While the daemon runs, reads return `Synchronized`.
4. After the daemon is stopped, reads keep succeeding and return `Synchronized` until
   they return `FreeRunning`. That must happen within 60 seconds of the stop.
5. Within 2 seconds of the daemon starting again, reads on the same client return
   `Synchronized`. Reads continue to return `Synchronized` while the daemon runs.

## Logging

Every subcommand reports through `tracing`. Log lines go to stderr, so redirecting stdout does not
capture them. The default level is `info`. Set `RUST_LOG` to change it, for example
`RUST_LOG=test_system=debug`.

The `configuration` subcommand is the exception for its test results. Those come from the
`libtest-mimic` harness and are written to stdout.
