import { Link } from 'react-router-dom';
import DocsLayout from '../../components/DocsLayout';
import AnchorHeading from '../../components/AnchorHeading';
import DocTable from '../../components/DocTable';
import TerminalWindow from '../../components/TerminalWindow';

const statusExample = `Clock status                  SYNCHRONIZED
Current time                  2026-09-29T17:42:03.094821000Z
  Clock error bound (+/-)     67.60 us
  Clock error bound growth    15040 ppb
  Counter value               3855752014882

Last clock sync               2026-09-29T17:42:00.694821000Z  (2s ago)
  Clock error bound (+/-)     31.50 us
  Counter value               3847592014882
  Counter period              0.29411765 ns
  Counter period error (+/-)  40 ppb
  Counter frequency           3.4000000 GHz
  Valid until                 2026-09-29T17:58:40.694821000Z  (16m 38s left)

Disruption support            On`;

const sourcesExample = `SOURCE               TYPE  STATUS        SELECTED    LATENCY  SOURCE_CLOCK_ERROR_BOUND  POLL  RESPONSES/REQUESTS
/dev/ptp0            phc   SYNCHRONIZED  1h 12m ago   2.5 us                     21 us  0.5s  18240/18240
169.254.169.123:123  ntp   SYNCHRONIZED  selected     141 us                   30.1 us    2s  4558/4562
192.0.2.1:123        ntp   UNKNOWN       never             —                         —   16s  0/64

[ Snapshot from 2026-07-16T14:34:00Z (21s ago) ]`;

export default function DocsCbctl() {
  return (
    <DocsLayout
      title="cbctl"
      description="The ClockBound control utility: inspect the clock status, wait for synchronization, and view time sources."
    >
      <AnchorHeading level={2} id="overview">Overview</AnchorHeading>
      <p>
        <code>cbctl</code> is the ClockBound control command-line utility. It
        is built with the daemon and installed as <code>/usr/bin/cbctl</code>.
      </p>

      <AnchorHeading level={2} id="status">cbctl status</AnchorHeading>
      <p>
        <code>cbctl status</code> shows ClockBound&apos;s clock and
        synchronization information. This includes the current clock status,
        current time and clock error bound, as well as details about the last
        clock synchronization event.
      </p>
      <TerminalWindow title="bash" code={`cbctl status`} />

      <AnchorHeading level={3} id="status-example">Example output</AnchorHeading>
      <TerminalWindow title="output" code={statusExample} />
      <p>
        True time is within <strong>Current time</strong> ±{' '}
        <strong>Clock error bound</strong>. The bound grows at{' '}
        <strong>Clock error bound growth</strong>, in parts per billion (ppb),
        until the next clock sync: 1 ppb is 1 ns of bound per second.{' '}
        <strong>Counter value</strong> is the hardware counter reading the time
        was computed from: the TSC on x86_64, the architectural counter on
        aarch64.
      </p>
      <p>
        <strong>Last clock sync</strong> is the sync the current time comes
        from, with its own clock error bound and counter value.{' '}
        <strong>Counter period</strong> is the measured duration of one counter
        tick, and its error applies to <strong>Counter frequency</strong> too.{' '}
        <strong>Valid until</strong> is when the sync stops being valid.
      </p>

      <AnchorHeading level={3} id="status-clock-status">Clock status</AnchorHeading>
      <ul>
        <li>
          <code>SYNCHRONIZED</code>: the last clock sync was less than 60 seconds
          ago.
        </li>
        <li>
          <code>FREE_RUNNING</code>: the last clock sync is more than 60 seconds
          old but still valid.
        </li>
        <li>
          <code>DISRUPTED</code>: the daemon detected a clock disruption and has
          not synced since.
        </li>
        <li>
          <code>UNKNOWN</code>: the daemon published <code>UNKNOWN</code>, or the
          last clock sync is past Valid until.
        </li>
      </ul>
      <p>
        Under <code>DISRUPTED</code> and <code>UNKNOWN</code> the current time
        cannot be trusted, and therefore you will see <code>-</code> printed
        for <strong>Current time</strong>, its <strong>Clock error bound</strong>, and{' '}
        <strong>Clock error bound growth</strong>.
      </p>
      <p>
        Under <code>DISRUPTED</code>, the <strong>Last clock sync</strong> and{' '}
        <strong>Valid until</strong> also drop their time since and time left values.
      </p>
      <p>
        See <Link to="/docs/concepts#clock-status">Concepts</Link> for what each
        clock status means for applications.
      </p>

      <AnchorHeading level={3} id="status-disruption-support">Disruption support</AnchorHeading>
      <ul>
        <li>
          <code>On</code>: The daemon enabled clock disruption detection through
          the VMClock device.
        </li>
        <li>
          <code>Off</code>: The daemon did not enable clock disruption
          detection.
        </li>
      </ul>
      <p>
        An <code>Off</code> value is expected on EC2 bare metal instances, which
        have no VMClock device, and outside of EC2, where the daemon does not
        enable it. On a virtualized EC2 instance, <code>Off</code> means the
        daemon did not detect that it&apos;s running on EC2.
      </p>

      <AnchorHeading level={3} id="status-exit-codes">Exit codes</AnchorHeading>
      <ul>
        <li>
          <code>0</code>: the daemon&apos;s shared memory segment was read,
          whatever the clock status.
        </li>
        <li>
          <code>1</code>: there is nothing to show. The message says what was
          found: no segment, usually because no daemon has run since boot; no
          clock parameters yet, usually because the daemon has not synced; or
          another error, with its cause.
        </li>
      </ul>

      <AnchorHeading level={2} id="waitsync">cbctl waitsync</AnchorHeading>
      <TerminalWindow
        title="bash"
        code={`cbctl waitsync [--system-clock] [--timeout-seconds SECONDS] [--verbose]`}
      />
      <p>
        Waits for the ClockBound daemon to synchronize the clock. By default it
        waits indefinitely. This is useful in startup scripts and health checks.
      </p>
      <p>Options:</p>
      <ul>
        <li>
          <code>--system-clock</code>: also wait for the system clock
          (<code>CLOCK_REALTIME</code>) to be within the tolerance window. The
          tolerance window is the ClockBound time window, widened equally on
          both sides if needed so that it is at least 2 milliseconds wide in
          total.
        </li>
        <li>
          <code>-t</code>, <code>--timeout-seconds SECONDS</code>: the maximum
          time to wait, in seconds. The default, 0, waits indefinitely.
        </li>
        <li>
          <code>-v</code>, <code>--verbose</code>: print the status of each
          polling attempt while waiting. The command polls once per second.
        </li>
      </ul>
      <p>Exit codes:</p>
      <ul>
        <li>
          <code>0</code>: the clock is ready.
        </li>
        <li>
          <code>1</code>: the clock did not become ready within the timeout.
        </li>
        <li>
          <code>2</code>: waiting can never succeed, for example on a
          virtualized EC2 instance where the VMClock device is expected but
          missing.
        </li>
      </ul>

      <AnchorHeading level={2} id="sources">cbctl sources</AnchorHeading>
      <p>
        <code>cbctl sources</code> displays the state of all time
        synchronization sources that are configured within the ClockBound
        daemon.
      </p>
      <TerminalWindow title="bash" code={`cbctl sources [--log-dir DIR]`} />
      <p>
        It reads the daemon&apos;s <code>sources.log</code>, so the sources log
        stream must be enabled in the daemon configuration. See{' '}
        <Link to="/docs/daemon/logging/sources">Sources Log</Link>.
      </p>
      <p>Options:</p>
      <ul>
        <li>
          <code>--log-dir DIR</code>: the directory containing the daemon&apos;s{' '}
          <code>sources.log</code> file. Defaults to{' '}
          <code>/var/log/clockbound</code>.
        </li>
      </ul>

      <AnchorHeading level={3} id="sources-example">Example output</AnchorHeading>
      <TerminalWindow title="output" code={sourcesExample} />
      <p>
        Each row is one source from the latest snapshot in{' '}
        <code>sources.log</code>, which the daemon writes every 60 seconds.
      </p>

      <AnchorHeading level={3} id="sources-columns">Columns</AnchorHeading>
      <DocTable
        headers={['Column', 'Sources log field', 'Description']}
        rows={[
          [
            <strong>SOURCE</strong>,
            <code>identifier</code>,
            'Network address of the NTP server (ip:port) or filepath of the PHC device',
          ],
          [
            <strong>TYPE</strong>,
            <code>type</code>,
            <>
              Source type: <code>ntp</code>, or <code>phc</code>
            </>,
          ],
          [
            <strong>STATUS</strong>,
            <code>health.status</code>,
            <>
              The inferred status of the upstream source clock:{' '}
              <code>SYNCHRONIZED</code>, <code>FREE_RUNNING</code>, or{' '}
              <code>UNKNOWN</code>. See{' '}
              <Link to="/docs/daemon/logging/sources#status">Status</Link>.
            </>,
          ],
          [
            <strong>SELECTED</strong>,
            <>
              <code>health.selected_at</code>,{' '}
              <code>health.deselected_at</code>
            </>,
            <>
              <code>selected</code> if the source is currently selected;{' '}
              <code>&lt;age&gt; ago</code> if it was selected before, where the
              age is the time since it was last deselected; <code>never</code>{' '}
              if it has never been selected.
            </>,
          ],
          [
            <strong>LATENCY</strong>,
            <code>stats.latency_ns.median</code>,
            'Median sample read latency over the stats window',
          ],
          [
            <strong>SOURCE_CLOCK_ERROR_BOUND</strong>,
            <code>stats.source_clock_error_bound_ns.median</code>,
            'Median source clock error bound over the stats window',
          ],
          [
            <strong>POLL</strong>,
            <code>poll_interval_sec</code>,
            'How often this source is polled, in seconds',
          ],
          [
            <strong>RESPONSES/REQUESTS</strong>,
            <>
              <code>stats.responses</code>, <code>stats.requests</code>
            </>,
            'Responses received and requests sent since the daemon started',
          ],
        ]}
      />

      <AnchorHeading level={3} id="sources-snapshot-age">Snapshot age</AnchorHeading>
      <p>
        The footer shows when the snapshot was taken and how long ago. If the
        snapshot is more than 120 seconds old (two snapshot periods), a warning
        follows:
      </p>
      <TerminalWindow
        title="output"
        code={`[ Snapshot from 2026-07-16T14:34:00Z (25m ago) ]
[ WARNING: snapshot is 25m old - clockbound daemon appears to have stopped logging ]`}
      />

      <AnchorHeading level={3} id="sources-exit-codes">Exit codes</AnchorHeading>
      <ul>
        <li>
          <code>0</code>: the latest snapshot was read and displayed, even if it
          is stale.
        </li>
        <li>
          <code>1</code>: <code>sources.log</code> was not found or could not be
          read, contains no snapshot, or its latest snapshot could not be
          parsed.
        </li>
      </ul>
    </DocsLayout>
  );
}
