//! The error type of the crate.

use std::fmt;
use std::io;

/// Every failure of this crate. Each variant has a stable machine-readable [`SamplerError::code`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SamplerError {
    /// A configuration value is out of range.
    InvalidConfig(String),
    /// An input line could not be parsed.
    InvalidInput(String),
    /// An input is larger than a size limit.
    InputTooLarge {
        /// The limit that was exceeded, in bytes.
        limit: usize,
    },
    /// Reading or writing failed.
    Io(io::ErrorKind),
}

impl SamplerError {
    /// Stable machine-readable code of the error.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidConfig(_) => "invalid_config",
            Self::InvalidInput(_) => "invalid_input",
            Self::InputTooLarge { .. } => "input_too_large",
            Self::Io(_) => "io",
        }
    }

    pub(crate) fn config(message: &str) -> Self {
        Self::InvalidConfig(clip(message))
    }

    pub(crate) fn input(message: &str) -> Self {
        Self::InvalidInput(clip(message))
    }

    pub(crate) fn at_line(self, line: u64) -> Self {
        match self {
            Self::InvalidInput(message) => Self::input(&format!("line {line}: {message}")),
            other => other,
        }
    }
}

fn clip(message: &str) -> String {
    message.chars().take(200).collect()
}

impl fmt::Display for SamplerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) | Self::InvalidInput(message) => {
                write!(f, "[{}] {message}", self.code())
            }
            Self::InputTooLarge { limit } => {
                write!(f, "[{}] input exceeds {limit} bytes", self.code())
            }
            Self::Io(kind) => write!(f, "[{}] {kind}", self.code()),
        }
    }
}

impl std::error::Error for SamplerError {}

impl From<io::Error> for SamplerError {
    fn from(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
}
