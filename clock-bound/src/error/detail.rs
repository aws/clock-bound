//! [`Detail`]: the free-form explanation behind an error, reported as its source.

use errno::Errno;

/// The explanation of a failure, kept out of the `Display` output of the error it belongs to so
/// that message stays short. Reach it through [`source`](std::error::Error::source).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct Detail {
    message: String,
    /// The errno of the failed system call, when the failure is one.
    #[source]
    errno: Option<Errno>,
}

impl Detail {
    pub fn new(message: String) -> Self {
        Detail {
            message,
            errno: None,
        }
    }

    pub fn with_errno(message: String, errno: Errno) -> Self {
        Detail {
            message,
            errno: Some(errno),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.message
    }
}
