//! Wrapper around the `systemctl` command line tool.
//!
//! Hides how systemd is driven so that callers deal in units and states, and so that tests can
//! replace it with a mock.

// The real implementation is unused in test builds, where the mock replaces it.
#![cfg_attr(test, expect(dead_code))]

use std::process::{Command, Output};

use anyhow::{Context, Result, bail};

const SYSTEMCTL: &str = "systemctl";

/// State of a systemd unit, the value of its `ActiveState` property.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitState {
    Active,
    Inactive,
    Failed,
    /// Any other state, such as `activating` or `deactivating`.
    Other(String),
}

impl UnitState {
    /// Parses the `ActiveState=<state>` line of `systemctl show --property=ActiveState`.
    fn parse_show(output: &str) -> Result<Self> {
        output
            .lines()
            .find_map(|line| line.strip_prefix("ActiveState="))
            .map(Self::parse)
            .with_context(|| format!("no ActiveState line in {output:?}"))
    }

    fn parse(output: &str) -> Self {
        match output.trim() {
            "active" => Self::Active,
            "inactive" => Self::Inactive,
            "failed" => Self::Failed,
            other => Self::Other(other.to_owned()),
        }
    }

    /// True when the unit is not running and not on its way to running.
    pub fn is_stopped(&self) -> bool {
        matches!(self, Self::Inactive | Self::Failed)
    }
}

/// Controls systemd units by running `systemctl`. Requires the privilege `systemctl` requires.
#[derive(Debug, Default)]
pub struct Systemctl;

// Methods take `&self` although nothing is stored, so the mock has the same shape.
#[expect(clippy::unused_self)]
#[cfg_attr(test, mockall::automock)]
impl Systemctl {
    /// Runs `systemctl start <unit>`.
    ///
    /// # Errors
    ///
    /// Returns an error if `systemctl` cannot be run or exits non-zero.
    pub fn start(&self, unit: &str) -> Result<()> {
        self.run("start", unit).map(|_| ())
    }

    /// Runs `systemctl stop <unit>`.
    ///
    /// # Errors
    ///
    /// Returns an error if `systemctl` cannot be run or exits non-zero.
    pub fn stop(&self, unit: &str) -> Result<()> {
        self.run("stop", unit).map(|_| ())
    }

    /// Runs `systemctl show <unit> --property=ActiveState` and parses the state it prints.
    ///
    /// `is-active` is not used. On older systemd it prints `unknown` for a unit that was stopped
    /// and unloaded from memory, while `show` loads the unit and reports `inactive`.
    ///
    /// # Errors
    ///
    /// Returns an error if `systemctl` cannot be run, exits non-zero, or does not print an
    /// `ActiveState` line.
    pub fn active_state(&self, unit: &str) -> Result<UnitState> {
        let output = Command::new(SYSTEMCTL)
            .args(["show", unit, "--property=ActiveState"])
            .output()
            .with_context(|| format!("failed to run {SYSTEMCTL} show {unit}"))?;
        if !output.status.success() {
            bail!(
                "{SYSTEMCTL} show {unit} exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        UnitState::parse_show(&String::from_utf8_lossy(&output.stdout))
            .with_context(|| format!("unexpected output from {SYSTEMCTL} show {unit}"))
    }
}

#[expect(clippy::unused_self)]
impl Systemctl {
    fn run(&self, verb: &str, unit: &str) -> Result<Output> {
        let output = Command::new(SYSTEMCTL)
            .args([verb, unit])
            .output()
            .with_context(|| format!("failed to run {SYSTEMCTL} {verb} {unit}"))?;
        if !output.status.success() {
            bail!(
                "{SYSTEMCTL} {verb} {unit} exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        Ok(output)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_maps_known_states_and_trims_whitespace() {
        assert_eq!(UnitState::parse("active\n"), UnitState::Active);
        assert_eq!(UnitState::parse("inactive\n"), UnitState::Inactive);
        assert_eq!(UnitState::parse("failed\n"), UnitState::Failed);
        assert_eq!(
            UnitState::parse("deactivating\n"),
            UnitState::Other("deactivating".to_owned())
        );
        assert_eq!(UnitState::parse(""), UnitState::Other(String::new()));
    }

    #[test]
    fn parse_show_reads_the_active_state_line() {
        assert_eq!(
            UnitState::parse_show("ActiveState=inactive\n").unwrap(),
            UnitState::Inactive
        );
        assert_eq!(
            UnitState::parse_show("Id=chronyd.service\nActiveState=active\n").unwrap(),
            UnitState::Active
        );
        assert!(UnitState::parse_show("").is_err());
        assert!(UnitState::parse_show("SubState=dead\n").is_err());
    }

    #[test]
    fn only_inactive_and_failed_are_stopped() {
        assert!(UnitState::Inactive.is_stopped());
        assert!(UnitState::Failed.is_stopped());
        assert!(!UnitState::Active.is_stopped());
        assert!(!UnitState::Other("activating".to_owned()).is_stopped());
    }
}
