use clock_bound::{Client, ClockStatus, SHM_DEFAULT_PATH, VMCLOCK_DEFAULT_PATH};
use std::process;
use std::thread;
use std::time::Duration;

fn main() {
    let mut clockbound = match Client::new_with_paths(SHM_DEFAULT_PATH, VMCLOCK_DEFAULT_PATH) {
        Ok(c) => c,
        Err(e) => {
            print_error("Client::new_with_paths() failed", &e);
            process::exit(1);
        }
    };

    // Run forever.
    // Type Ctrl-C to send a SIGINT and quit the program.
    loop {
        let now_result = match clockbound.now() {
            Ok(result) => result,
            Err(e) => {
                print_error("Client::now() failed", &e);
                process::exit(1);
            }
        };

        println!(
            "When clockbound_now was called true time was somewhere within {}.{:0>9} and {}.{:0>9} seconds since Jan 1 1970. The clock status is {}.",
            now_result.earliest().tv_sec(),
            now_result.earliest().tv_nsec(),
            now_result.latest().tv_sec(),
            now_result.latest().tv_nsec(),
            format_clock_status(&now_result.clock_status())
        );

        thread::sleep(Duration::from_secs(1));
    }
}

fn print_error(detail: &str, error: &dyn std::error::Error) {
    eprintln!("{detail} {error}");
}

fn format_clock_status(clock_status: &ClockStatus) -> &str {
    match clock_status {
        ClockStatus::Unknown => "Unknown",
        ClockStatus::Synchronized => "Synchronized",
        ClockStatus::FreeRunning => "FreeRunning",
        ClockStatus::Disrupted => "Disrupted",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clock_bound::OpenErrorKind;

    #[test]
    fn test_print_error() {
        let details = "Some details about the error";
        let clock_bound_error = Client::new_with_paths("/does/not/exist", "/does/not/exist")
            .err()
            .expect("opening a missing segment should fail");
        assert_eq!(
            clock_bound_error.kind(),
            OpenErrorKind::SegmentNotInitialized
        );

        // Verify it runs and does not panic; reaching the end of the test is the assertion.
        print_error(details, &clock_bound_error);
    }

    #[test]
    fn test_format_clock_status() {
        let formatted_str = format_clock_status(&ClockStatus::Unknown);
        assert_eq!(formatted_str, "Unknown");

        let formatted_str = format_clock_status(&ClockStatus::Synchronized);
        assert_eq!(formatted_str, "Synchronized");

        let formatted_str = format_clock_status(&ClockStatus::FreeRunning);
        assert_eq!(formatted_str, "FreeRunning");

        let formatted_str = format_clock_status(&ClockStatus::Disrupted);
        assert_eq!(formatted_str, "Disrupted");
    }
}
