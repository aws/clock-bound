# test-daemon-component

Tests that exercise ClockBound daemon components in-process. Each test links the
`clock-bound` crate with the `daemon` feature and drives a daemon component (an IO
source, the clock adjuster, the DNS pool IO loop) directly, without a running
`clockbound` daemon.

Every test is a subcommand of a single `test-daemon-component` binary. The logic for
each one lives in `src/command/<name>.rs`.

| Subcommand | What it tests | Run in CI |
|---|---|---|
| [`amazon-time-sync`](#amazon-time-sync) | The Amazon Time Sync NTP runner | yes |
| [`ntp-source`](#ntp-source) | The `NTPSource` runner | yes |
| [`ntp-socket`](#ntp-socket) | The `ConnectedSocket` UDP socket used by NTP IO | yes |
| [`pool`](#pool) | The daemon's IO loop for DNS-backed NTP pools | yes |
| [`phc`](#phc) | The PHC runner | yes |
| [`vmclock`](#vmclock) | The VMClock runner | yes |
| [`adjust-clock`](#adjust-clock) | `ClockAdjust` phase and frequency correction | no, needs permission to adjust the clock |

## Building with Cargo

Run the following command to build the test binary.

```sh
cargo build --release -p test-daemon-component
```

The build artifact is `./target/release/test-daemon-component`. List the subcommands with:

```sh
./target/release/test-daemon-component --help
```

## amazon-time-sync

Validates the implementation of the Amazon Time Sync NTP runner. The Amazon Time Sync
NTP runner sends NTP packets to the AWS Amazon Time Sync address.

### Prerequisites

This program must be run on an AWS instance or a computer where `169.254.169.123:123`
is mapped to an NTP server to complete successfully.

### Running

```sh
cd target/release/
./test-daemon-component amazon-time-sync
```

The output should look something like the following:

```sh
$ ./test-daemon-component amazon-time-sync
Lets get a NTP packet!
It looks like we got an ntp packet 
Some(
    Event {
        counter_pre: Time {
            instant: 1755135610916260,
            _marker: PhantomData<clock_bound::daemon::time::tsc::Tsc>,
        },
        counter_post: Time {
            instant: 1755135611903996,
            _marker: PhantomData<clock_bound::daemon::time::tsc::Tsc>,
        },
        ntp_data: NtpData {
            server_recv_time: Time {
                instant: 1759936069727275701000000,
                _marker: PhantomData<clock_bound::daemon::time::instant::Utc>,
            },
            server_send_time: Time {
                instant: 1759936069727290229000000,
                _marker: PhantomData<clock_bound::daemon::time::instant::Utc>,
            },
            root_delay: Diff {
                duration: 30517578125,
                _marker: PhantomData<clock_bound::daemon::time::instant::Utc>,
            },
            root_dispersion: Diff {
                duration: 15258789062,
                _marker: PhantomData<clock_bound::daemon::time::instant::Utc>,
            },
            stratum: 1,
        },
    },
)
```

## ntp-source

Validates the implementation of the `NTPSource` runner. The `NTPSource` runner sends
NTP packets to a specified NTP host's IP address.

This test creates two `NTPSource`s using our default public time IPs, and confirms that
packets are retrieved from both sources.

### Prerequisites

This program must be run on an instance with internet access.

### Running

```sh
cd target/release/
./test-daemon-component ntp-source
```

The output should look something like the following:

```sh
$ ./test-daemon-component ntp-source
NTP Source creation complete!
Lets get NTP packets!
Packet received from host (1 / 2)
Packet received from host (2 / 2)
TEST COMPLETE
```

## ntp-socket
Validates `ConnectedSocket`, the connected UDP socket used by the NTP IO sources. The test
checks that the kernel assigns a concrete local address and port on connect, that the socket
exchanges datagrams with its peer, that datagrams from other peers are dropped, and that
connecting to the Amazon Time Sync address picks a non-loopback source address. Connecting
a UDP socket sends no packet.
### Prerequisites
The host must have a route to `169.254.169.123`, as on an AWS instance.
### Running
```sh
cd target/release/
./test-daemon-component ntp-socket
```
The output should look something like the following:
```sh
$ ./test-daemon-component ntp-socket
  loopback: local_addr=127.0.0.1:40218 peer_addr=127.0.0.1:46426
  filtering: datagram from a non-peer was dropped
  route: local_addr=10.39.222.78:51624 peer_addr=169.254.169.123:123
ntp_socket: all checks passed
```
## pool

An end-to-end exercise of the daemon's IO loop for DNS-backed NTP pools: real DNS
resolution of the pool domain, dynamic source spawning, live NTP requests to the
resolved servers, and NTP events flowing back out. See the module docs in
`src/command/pool.rs` for the pass criteria.

### Prerequisites

This program must be run on an instance with internet access. `--run-ipv6-tests`
additionally needs working IPv6 egress, and `--partition-resolver` needs an EC2 host
(Nitro or Xen) with IMDS reachable.

### Running

```sh
cd target/release/
./test-daemon-component pool
./test-daemon-component pool --run-ipv6-tests
./test-daemon-component pool --partition-resolver time.aws.com
```

## phc

Validates the implementation of the PHC runner.

Upon startup, the PHC runner attempts to locate a PTP hardware clock (PHC) on the host.
If a PTP hardware clock is found, then the PHC runner will periodically read the time
and clock error bound from it.

### Prerequisites

AWS EC2 instance is required.

On non-Amazon Linux distributions, the ENA Linux driver will need to be installed and
configured with support for the PHC enabled:

- https://docs.aws.amazon.com/AWSEC2/latest/UserGuide/configure-ec2-ntp.html#connect-to-the-ptp-hardware-clock
- https://github.com/amzn/amzn-drivers/tree/master/kernel/linux/ena

The PTP hardware clock (PHC) device must have read permissions for the user that is
running the test.

```sh
sudo chmod 644 /dev/ptp0
```

### Running

```sh
cd target/release/
./test-daemon-component phc
```

The output should look something like the following:

```sh
[ec2-user@ip-172-31-31-154 ~]$ ./test-daemon-component phc
Lets get PHC samples!
PHC event received.
Ok(
    Phc {
        counter_pre: TscCount(
            1425415815539165,
        ),
        counter_post: TscCount(
            1425415815545741,
        ),
        data: PhcData {
            time: Instant(
                1763144203.339_967_033,
            ),
            clock_error_bound: Duration(
                0.000_016_188,
            ),
        },
    },
)
500 msec
[...]
Expected poll interval duration: 500ms
Actual poll interval duration (i.e. measured amount): 499.986555ms
Margin of error allowed for poll interval duration: 30ms
Poll interval duration difference between actual and expected: 13.445µs
PHC test is successful.
```

## vmclock

Validates the implementation of the VMClock runner. The VMClock runner loads the
VMClock shared memory file and polls the file for clock disruption events.

### Prerequisites

This program must be run on an AWS instance that supports the vmclock device.

### Running

```sh
cd target/release/
./test-daemon-component vmclock
```

The output should look something like the following:

```sh
$ ./test-daemon-component vmclock
Attempting to create vmclock runner using /dev/vmclock0 file.
VMClock running initiation and polling test PASSED.
```

## adjust-clock

Validates that the phase correction and frequency correction utilities implemented in
`ClockAdjust` work as expected. **To ensure valid results, ensure that no time sync
daemon is currently disciplining the clock.**

It asserts the following:

- We can modify the frequency of the clock via ClockAdjust. We expect the rate of
  CLOCK_REALTIME to approximately match our inputs, with some room for error due to
  jitter and wander.
- We can modify the phase offset of the clock via ClockAdjust. We expect the rate of
  CLOCK_REALTIME to speed up or slow down to our inputs, with some room for error due
  to jitter and wander.

To do so, the implementation does these setup steps:

1. Reset the kernel NTP parameters via `adjtimex`. `CLOCK_REALTIME` should then tick at
   the same rate as `CLOCK_MONOTONIC_RAW`, but with a large phase offset.
2. Calculate the offset between `CLOCK_REALTIME` and `CLOCK_MONOTONIC_RAW`. This will be
   used as a baseline for determining how our `ClockAdjust` component is steering the
   clock.

Then, each test does:

1. Perform an adjustment of the clock via `ClockAdjust`, and continually calculate the
   offset of `CLOCK_REALTIME` and `CLOCK_MONOTONIC_RAW`, ensuring that this offset is
   steered in the direction intended by the clock adjustment. We should be able to
   estimate the offset of these two clocks at some given time based on our parameters.

This is diagrammed below - we are trying to estimate the offset of `Clock if not
adjusted` and the `Combined Correction`, after we call into `ClockAdjust`.

| Description | Image |
|---|---|
|A plot where skew and phase correction parameters are negative, causing our offset to be negative.|![Clock Adjustments Plot 1](assets/sample_plot1.png)|
|A plot where the skew parameter is positive and phase correction is negative. Harder to understand with opposite signs.|![Clock Adjustments Plot 2](assets/sample_plot2.png)|

### Prerequisites

The program must be run as a user with sufficient permissions to adjust the clock
(generally `root`).

Currently only Linux is supported.

### Running

You can run the command like below, and the output should look similar:

```
$ ./target/release/test-daemon-component adjust-clock
2025-10-24T17:39:50.676899Z  INFO adjust_clock_test: Resetting clock parameters..
2025-10-24T17:39:51.677761Z  INFO adjust_clock_test: Running test with phase correction +0.000000000s and skew +0.000000000 and allowed diff of expected vs measured 0.000010000s
2025-10-24T17:39:51.677820Z  INFO adjust_clock_test: Test start time is 2025-10-24T17:39:51.677810217Z and initial `CLOCK_REALTIME` <---> `CLOCK_MONOTONIC_RAW` offset is 1760213155.9888163s
2025-10-24T17:40:01.428996Z  INFO adjust_clock_test: Test passed!
2025-10-24T17:40:01.429123Z  INFO adjust_clock_test: | Event Timestamp | Expected Change In Offset | Measured Change In Offset | Measurement RTT | Expected - Measured |
| ----------------| --------------------------| --------------------------| ----------------| --------------------|
| 2025-10-24T17:39:51.678936928Z | +0.000000000 | +0.000000232 | +0.000000271 | -0.000000232 |
| 2025-10-24T17:39:51.929307255Z | +0.000000000 | +0.000000231 | +0.000000289 | -0.000000231 |
| 2025-10-24T17:39:52.178717116Z | +0.000000000 | +0.000000236 | +0.000000287 | -0.000000236 |
| 2025-10-24T17:39:52.429095764Z | +0.000000000 | +0.000000243 | +0.000000315 | -0.000000243 |
| 2025-10-24T17:39:52.679471608Z | +0.000000000 | +0.000000267 | +0.000000371 | -0.000000267 |
| 2025-10-24T17:39:52.928861091Z | +0.000000000 | +0.000000269 | +0.000000365 | -0.000000269 |
| 2025-10-24T17:39:53.179252162Z | +0.000000000 | +0.000000270 | +0.000000377 | -0.000000270 |
[..more output..]
```
