//! CLI error types and exit codes.

/// Exit codes for CLI operations
pub mod exit_codes {
    /// General error - configuration, validation, or other non-connection errors
    pub const GENERAL_ERROR: i32 = 1;
    /// Connection failure - connection test failed or connection could not be
    /// established
    pub const CONNECTION_FAILURE: i32 = 2;
    /// With `--detailed-exit-codes`: the connection or group asked for does not
    /// exist
    pub const NOT_FOUND: i32 = 3;
    /// With `--detailed-exit-codes`: RustConn refused to start the command
    /// (no `--yes`, a host name that reads as an option)
    pub const REFUSED: i32 = 4;
    /// With `--detailed-exit-codes`: the command ran and failed (non-zero
    /// status, timeout), as opposed to not being reached
    pub const COMMAND_FAILED: i32 = 5;
}

/// CLI error type
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// Configuration error
    #[error("Configuration error: {0}")]
    Config(String),

    /// Connection not found
    #[error("Connection not found: {0}")]
    ConnectionNotFound(String),

    /// Export error
    #[error("Export error: {0}")]
    Export(String),

    /// Import error
    #[error("Import error: {0}")]
    Import(String),

    /// Connection test failed
    #[error("Connection test failed: {0}")]
    TestFailed(String),

    /// `test --group` has nothing to probe: the group does not exist or has
    /// no connections of its own
    #[error("Nothing to test: {0}")]
    NothingToTest(String),

    /// Wake-on-LAN error
    #[error("Wake-on-LAN error: {0}")]
    Wol(String),

    /// Snippet error
    #[error("Snippet error: {0}")]
    Snippet(String),

    /// Group error
    #[error("Group error: {0}")]
    Group(String),

    /// Template error
    #[error("Template error: {0}")]
    Template(String),

    /// Cluster error
    #[error("Cluster error: {0}")]
    Cluster(String),

    /// Variable error
    #[error("Variable error: {0}")]
    Variable(String),

    /// Secret backend error
    #[error("Secret error: {0}")]
    Secret(String),

    /// Smart folder error
    #[error("Smart folder error: {0}")]
    SmartFolder(String),

    /// Dynamic folder error
    #[error("Dynamic folder error: {0}")]
    DynamicFolder(String),

    /// Recording error
    #[error("Recording error: {0}")]
    Recording(String),

    /// Protocol error
    #[error("Protocol error: {0}")]
    Protocol(String),

    /// Connection error
    #[error("Connection error: {0}")]
    Connection(String),

    /// Zero Trust provider validation error (missing or malformed required field)
    #[error("Zero Trust validation error: {0}")]
    ZeroTrust(String),

    /// Privileged TFTP bind helper error
    #[error("TFTP bind helper error: {0}")]
    TftpBind(String),

    /// App Lock is on and was not opened. Exit code 1, 4 with
    /// `--detailed-exit-codes`.
    #[error("RustConn is locked: {0}")]
    Locked(String),

    /// RustConn refused to start something. `legacy_code` is the exit code the
    /// same refusal always had (1 or 2); it is kept unless
    /// `--detailed-exit-codes` is given.
    #[error("{message}")]
    Refused {
        /// What was refused, with the prefix the error always had
        message: String,
        /// The exit code without `--detailed-exit-codes`
        legacy_code: i32,
    },

    /// A command ran on every host it reached and failed there (a non-zero
    /// status, a timeout). Exit code 2 as before, 5 with `--detailed-exit-codes`.
    #[error("Connection error: {0}")]
    CommandFailed(String),

    /// IO error
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

impl From<rustconn_core::error::RustConnError> for CliError {
    fn from(err: rustconn_core::error::RustConnError) -> Self {
        use rustconn_core::error::RustConnError;
        match err {
            RustConnError::Config(e) => Self::Config(e.to_string()),
            RustConnError::Protocol(e) => Self::Protocol(e.to_string()),
            RustConnError::Secret(e) => Self::Secret(e.to_string()),
            RustConnError::Import(e) => Self::Import(e.to_string()),
            RustConnError::Session(e) => Self::Connection(e.to_string()),
            RustConnError::Io(e) => Self::Io(e),
        }
    }
}

impl CliError {
    /// Returns the appropriate exit code for this error type.
    ///
    /// Exit codes:
    /// - 0: Success (not an error)
    /// - 1: General error (configuration, validation, export, import, IO)
    /// - 2: Connection failure (test failed, connection not found, nothing to
    ///   test in a group)
    #[must_use]
    pub(crate) const fn exit_code(&self) -> i32 {
        match self {
            // Connection-related failures use exit code 2
            Self::TestFailed(_)
            | Self::ConnectionNotFound(_)
            | Self::NothingToTest(_)
            | Self::Connection(_)
            | Self::CommandFailed(_) => exit_codes::CONNECTION_FAILURE,
            Self::Refused { legacy_code, .. } => *legacy_code,
            // All other errors use exit code 1
            Self::Config(_)
            | Self::Export(_)
            | Self::Import(_)
            | Self::Io(_)
            | Self::Wol(_)
            | Self::Snippet(_)
            | Self::Group(_)
            | Self::Template(_)
            | Self::Cluster(_)
            | Self::Variable(_)
            | Self::Secret(_)
            | Self::SmartFolder(_)
            | Self::DynamicFolder(_)
            | Self::Recording(_)
            | Self::Protocol(_)
            | Self::ZeroTrust(_)
            | Self::TftpBind(_)
            | Self::Locked(_) => exit_codes::GENERAL_ERROR,
        }
    }

    /// The exit code with `--detailed-exit-codes`: 3 for a connection that does
    /// not exist, 4 for a refusal, 5 for a command that ran and failed, and
    /// [`CliError::exit_code`] for everything else.
    #[must_use]
    pub(crate) const fn detailed_exit_code(&self) -> i32 {
        match self {
            Self::ConnectionNotFound(_) => exit_codes::NOT_FOUND,
            Self::Refused { .. } | Self::Locked(_) => exit_codes::REFUSED,
            Self::CommandFailed(_) => exit_codes::COMMAND_FAILED,
            other => other.exit_code(),
        }
    }

    /// A refusal that used to be a [`CliError::Config`] (exit code 1).
    #[must_use]
    pub(crate) fn refused_config(message: &str) -> Self {
        Self::Refused {
            message: format!("Configuration error: {message}"),
            legacy_code: exit_codes::GENERAL_ERROR,
        }
    }

    /// A refusal that used to be a [`CliError::Connection`] (exit code 2).
    #[must_use]
    pub(crate) fn refused_connection(message: &str) -> Self {
        Self::Refused {
            message: format!("Connection error: {message}"),
            legacy_code: exit_codes::CONNECTION_FAILURE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_exit_codes_are_the_ones_before_detailed_codes() {
        assert_eq!(CliError::ConnectionNotFound("x".into()).exit_code(), 2);
        assert_eq!(CliError::refused_config("x").exit_code(), 1);
        assert_eq!(CliError::refused_connection("x").exit_code(), 2);
        assert_eq!(CliError::CommandFailed("x".into()).exit_code(), 2);
        assert_eq!(CliError::Config("x".into()).exit_code(), 1);
    }

    #[test]
    fn detailed_exit_codes_tell_not_found_refused_and_failed_apart() {
        assert_eq!(
            CliError::ConnectionNotFound("x".into()).detailed_exit_code(),
            3
        );
        assert_eq!(CliError::refused_config("x").detailed_exit_code(), 4);
        assert_eq!(CliError::refused_connection("x").detailed_exit_code(), 4);
        assert_eq!(CliError::Locked("x".into()).detailed_exit_code(), 4);
        assert_eq!(CliError::CommandFailed("x".into()).detailed_exit_code(), 5);
        // Everything else keeps its code.
        assert_eq!(CliError::Config("x".into()).detailed_exit_code(), 1);
        assert_eq!(CliError::Connection("x".into()).detailed_exit_code(), 2);
        assert_eq!(CliError::TestFailed("x".into()).detailed_exit_code(), 2);
    }

    #[test]
    fn a_refusal_reads_as_the_error_it_replaced() {
        assert_eq!(
            CliError::refused_config("Refusing; pass --yes").to_string(),
            "Configuration error: Refusing; pass --yes"
        );
    }
}
