# tools

Manual tools for exercising and inspecting ClockBound. Unlike the tests in
[`test-daemon-component`](../test-daemon-component/) and [`test-system`](../test-system/),
these programs don't pass or fail. They change clock state, simulate devices, or report
measurements.

Each tool is its own binary in `src/bin`. Code shared between them lives in the crate's
library:

- `client_generic` wraps the ClockBound v2 client (the published `clock-bound-client`
  2.x crate) and the v3 client behind one type. It uses the v2 crate on purpose, to
  check v2 clients against a v3 daemon.
- `phc` reads timestamps and clock error bounds from the PHC and compares other clocks
  against it.

| Binary | What it does |
|---|---|
| [`adjust-clock`](#adjust-clock) | Applies a phase correction and skew to the kernel clock via `ClockAdjust` |
| [`step-clock`](#step-clock) | Steps `CLOCK_REALTIME` by a phase correction |
| [`vmclock-updater`](#vmclock-updater) | Writes a simulated VMClock device at `/dev/vmclock0` |
| [`clock-bound-now`](#clock-bound-now) | Prints the bounds from the ClockBound SHM segment as JSON |
| [`clock-bound-phc-offset`](#clock-bound-phc-offset) | Prints the offset of a clock from the PHC as JSON |
| [`clock-bound-vmclock-client-test`](#clock-bound-vmclock-client-test) | Loops forever printing the error-bounded time from the ClockBound client |

## Building with Cargo

Run the following command to build every tool.

```sh
cargo build --release -p tools
```

The build artifacts show up at `./target/release/<binary>`.

## adjust-clock

`adjust-clock` is a lightweight wrapper over our internal `ClockState` component's
`adjust_clock` function. It allows for the user to supply a given phase correction and
skew, just like the internal parameters of the program, in order to pass these values
to the kernel via `adjtimex` system call.

It can be useful for testing of the clock adjustment component itself, validating that
the phase correction and skew are applied correctly if the CLOCK_REALTIME is compared
with a separate reference source (e.g. if I supply a `skew` of 0 but a
`phase_correction` of 1000 nanoseconds, I should see that CLOCK_MONOTONIC_RAW and
CLOCK_REALTIME eventually reach an offset of +1000 nanoseconds after the call)

### Prerequisites

The program must be run as a user with sufficient permissions to adjust the clock
(generally `root`).

Currently only Linux is supported.

### Running

You can run the command like below, and the output should look similar:

```
$ ./target/release/adjust-clock --phase-correction-seconds 0.5
Applied +0.5 second phase correction to kernel PLL (smooth slew).
```

## step-clock

`step-clock` is a lightweight wrapper over our internal `ClockState` component's
`step_clock` function. It allows for the user to supply a given phase correction, which
is applied to `CLOCK_REALTIME` via a step.

**DO NOT USE THIS IF IN AN ENVIRONMENT WHICH HAS OTHER SOFTWARE WHICH DO NOT EXPECT CLOCK_REALTIME TO BE STEPPED, UNLESS YOU KNOW WHAT YOU ARE DOING!**

It can be useful for testing of the clock stepping functionality itself - e.g. if I
supply a `--phase-correction-seconds` of `10.0`, I should expect the clock to be stepped
10 seconds forward in time.

### Prerequisites

The program must be run as a user with sufficient permissions to adjust the clock
(generally `root`).

Currently only Linux is supported.

### Running

You can run the command like below, and the output should look similar:

```
$ ./target/release/step-clock --phase-correction-seconds 5.0
Initial time is 2025-10-06T20:38:17.704638277Z
Applied +5 second phase correction to kernel to step CLOCK_REALTIME.
Final time is 2025-10-06T20:38:22.704708241Z
```

## vmclock-updater

Allows a user to simulate various VMClock states to validate the expected behavior in
ClockBound.

The vmclock-updater creates or updates a file at path `/dev/vmclock0` which adheres to
the same data layout of VMClock.

### Prerequisites

The real VMClock device on Linux at path `/dev/vmclock0` must not exist.

If the VMClock device (`ptp_vmclock`) was built and installed as a loadable module and
not built-in, then you can remove it by running `sudo rmmod ptp_vmclock`.

If the VMClock device (`ptp_vmclock`) is built-in, then this vmclock-updater test tool
cannot be used unless the Linux kernel is rebuilt without `ptp_vmclock` built-in.

### Running

```sh
cd target/release/
./vmclock-updater --help
```

The output should look something like the following:

```sh
$ sudo ./vmclock-updater --disruption-marker=4
Successfully wrote the following VMClockShmBody to the VMClock shared memory segment: VMClockShmBody { counter_id: 0, counter_value: 0, counter_period_frac_sec: 0, counter_period_error_rate_frac_sec: 0, utc_time_sec: 0, utc_time_frac_sec: 0, utc_time_maxerror_picosec: 0, tai_offset_sec: 0, counter_value_leapsecond: 0, tai_time_sec_leapsecond: 0, leapsecond_direction: 0, clock_status: Unknown, disruption_marker: 4 }
```

## clock-bound-now

Reads the SHM segment and the VMClock marker and outputs the earliest and latest
timestamps (in nanoseconds), the status of the clock, and the "error bound" itself. It
outputs this to stdout as JSON to be used in scripts.

### Prerequisites

The ClockBound daemon should be running, or a valid SHM segment/VMClock path must be
supplied otherwise.

### Running

You can run the command like below, and the output should look similar:

```
$ ./target/release/clock-bound-now --client-version (v2|v3)
{"timestamp":"2025-11-17T22:57:30.108786Z","level":"INFO","fields":{"bound":642300,"earliest":1763420250108133684,"latest":1763420250109418284,"clock_status":"Synchronized"},"target":"clock_bound_now"}
```

## clock-bound-phc-offset

Compares offsets of specified clocks against PHC timestamp reads.

### Prerequisites

AWS EC2 instance is required.

On non-Amazon Linux distributions, the ENA Linux driver will need to be installed and
configured with support for the PHC enabled:

- https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/configure-ec2-ntp.html#connect-to-the-ptp-hardware-clock
- https://github.com/amzn/amzn-drivers/tree/master/kernel/linux/ena

The PTP hardware clock (PHC) device must have read permissions for the user that is
running the program.

```sh
sudo chmod 644 /dev/ptp0
```

### Running

```sh
cd target/release/
sudo ./clock-bound-phc-offset --clock real-time
```

Example output:

```
{"timestamp":"2025-11-19T18:58:07.662842Z","level":"INFO","fields":{"message":"OffsetRttAndCeb { offset_and_rtt: ClockOffsetAndRtt { offset: Duration(0.000_007_372), rtt: Duration(0.000_007_997) }, ceb: Duration(0.000_020_808) }"},"target":"clock_bound_phc_offset"}
```

## clock-bound-vmclock-client-test

Loops forever, periodically obtaining the error-bounded timestamps. It uses the Rust
ClockBound client, which obtains its clock-related information from the ClockBound
daemon and VMClock.

### Prerequisites

The ClockBound daemon must be running for the program to work.

The VMClock kernel driver must be installed and available for the program to work.

See the [ClockBound daemon documentation](../docs/clockbound-daemon.md) for details on
how to get the ClockBound daemon running and how to setup VMClock.

### Running

```
cd target/release/
./clock-bound-vmclock-client-test
```

The output should look something like the following:

```
$ ./clock-bound-vmclock-client-test
When clockbound_now was called true time was somewhere within 1741625616.796875258 and 1741625616.797993658 seconds since Jan 1 1970. The clock status is Synchronized.
When clockbound_now was called true time was somewhere within 1741625617.796951539 and 1741625617.798072223 seconds since Jan 1 1970. The clock status is Synchronized.
When clockbound_now was called true time was somewhere within 1741625618.797036462 and 1741625618.798159432 seconds since Jan 1 1970. The clock status is Synchronized.
```

To stop the program, type `Ctrl-C` which will send a SIGINT to the program and cause it
to exit.
