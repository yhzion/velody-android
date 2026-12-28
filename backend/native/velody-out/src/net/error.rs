use std::fmt;

#[derive(Clone, Default, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl From<String> for SecretString {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<&str> for SecretString {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

#[derive(thiserror::Error)]
pub enum OutError {
    #[error("HTTP {status}")]
    HttpStatus { status: u16, body: String, retry_after: Option<f64> },
    #[error("{0}")]
    Refused(String),
    #[error("{status} {body}")]
    ModelRefused { status: u16, body: String, retry_after: Option<f64> },
    #[error("{0}")]
    Declined(String),
    #[error("{0}")]
    CutShort(String),
    #[error("{text}")]
    HaruError { code: String, text: String },
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    Timeout(String),
    #[error("{0}")]
    TooLarge(String),
    #[error("{0}")]
    Incomplete(String),
    #[error("{0}")]
    Tls(String),
    #[error("{0}")]
    Decode(String),
    #[error("{0}")]
    Network(String),
}

/// The text of [`OutError::Incomplete`] when the line was closed inside a body: urllib's `IncompleteRead`.
pub(super) const BODY_CUT: &str = "the answer ended early";

impl OutError {
    /// Whether the line was closed inside a body, which Python's readers tell apart from a line that was never answered.
    pub fn body_cut(&self) -> bool {
        matches!(self, Self::Incomplete(why) if why == BODY_CUT)
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::HttpStatus { .. } => "HttpStatus",
            Self::Refused(_) | Self::ModelRefused { .. } => "Refused",
            Self::Declined(_) => "Declined",
            Self::CutShort(_) => "CutShort",
            Self::HaruError { .. } => "HaruError",
            Self::Forbidden(_) => "Forbidden",
            Self::Timeout(_) => "Timeout",
            Self::TooLarge(_) => "TooLarge",
            Self::Incomplete(_) => "Incomplete",
            Self::Tls(_) => "Tls",
            Self::Decode(_) => "Decode",
            Self::Network(_) => "Network",
        }
    }
}

impl fmt::Debug for OutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.kind())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formatting_does_not_expose_credentials() {
        let secret = SecretString::new("example-token");
        assert_eq!(format!("{secret} {secret:?}"), "[redacted] [redacted]");
    }
}
