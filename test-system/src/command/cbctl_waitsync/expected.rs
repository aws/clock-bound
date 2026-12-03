//! Expected outputs for cbctl waitsync integ tests, including exit codes and stderr (on failure checks).
use std::borrow::Cow;
use std::process::Output;

use anyhow::{Result, ensure};

const EXIT_CODE_SYNCHRONIZED: i32 = 0;
const EXIT_CODE_TIMEOUT: i32 = 1;
const EXIT_CODE_FATAL: i32 = 2;

/// Captured output of one `cbctl waitsync` run.
pub struct CbctlWaitsyncOutput(Output);

impl From<Output> for CbctlWaitsyncOutput {
    fn from(output: Output) -> Self {
        Self(output)
    }
}

impl CbctlWaitsyncOutput {
    pub fn is_synchronized(&self) -> bool {
        self.0.status.code() == Some(EXIT_CODE_SYNCHRONIZED)
    }

    pub fn is_timeout(&self) -> bool {
        self.0.status.code() == Some(EXIT_CODE_TIMEOUT)
    }

    pub fn is_fatal(&self) -> bool {
        self.0.status.code() == Some(EXIT_CODE_FATAL)
    }

    /// Returns stderr as text, replacing invalid UTF-8.
    fn stderr(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.0.stderr)
    }

    /// Whether stderr has clap's rejection of `value` for `--timeout-seconds`.
    pub fn has_invalid_timeout_message(&self, value: &str) -> bool {
        self.stderr()
            .contains(&format!("invalid value '{value}' for '--timeout-seconds"))
    }

    /// Whether stderr has cbctl's timeout message for `timeout_secs`.
    ///
    /// Matches `waitsync.rs`: "cbctl waitsync: not ready after {N} seconds, timing out".
    pub fn has_timeout_message(&self, timeout_secs: u64) -> bool {
        self.stderr().contains(&format!(
            "cbctl waitsync: not ready after {timeout_secs} seconds, timing out"
        ))
    }

    /// Describes the exit status and output of a `cbctl waitsync` run.
    pub fn describe(&self) -> String {
        format!(
            "'cbctl waitsync' exited with {}, stdout {:?} and stderr {:?}",
            self.0.status,
            String::from_utf8_lossy(&self.0.stdout),
            String::from_utf8_lossy(&self.0.stderr)
        )
    }

    /// Fails with a message describing `waitsync_args`, the `expectation` and the actual `output` if `ok` is false.
    pub fn check(&self, ok: bool, waitsync_args: &[&str], expectation: &str) -> Result<()> {
        ensure!(
            ok,
            "`cbctl waitsync {}` {expectation}, but {}",
            waitsync_args.join(" "),
            self.describe()
        );
        Ok(())
    }
}
