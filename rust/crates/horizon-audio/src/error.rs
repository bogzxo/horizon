use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioError {
    InvalidFormat(String),
    Unsupported(String),
    Decode(String),
    Device(String),
}

impl fmt::Display for AudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidFormat(msg)
            | Self::Unsupported(msg)
            | Self::Decode(msg)
            | Self::Device(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for AudioError {}
