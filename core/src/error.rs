use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

/// Every error has a stable `code` the UI can translate and act on.
#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Transient connectivity problem; retried automatically.
    Network(String),
    /// Telegram asked us to wait this many seconds.
    Flood(u64),
    /// The session was revoked or expired; the user must sign in again.
    SignedOut,
    /// The drive is encrypted and has not been unlocked.
    Locked,
    NotFound(String),
    DiskFull,
    /// Data failed authentication or a hash check.
    Corrupt(String),
    /// Bad input or an operation that is not allowed.
    Invalid(String),
    /// A named Telegram or login error such as `PHONE_CODE_EXPIRED`.
    Remote(String),
    Other(String),
}

impl Error {
    pub fn code(&self) -> &str {
        match self {
            Error::Network(_) => "network",
            Error::Flood(_) => "flood_wait",
            Error::SignedOut => "signed_out",
            Error::Locked => "locked",
            Error::NotFound(_) => "not_found",
            Error::DiskFull => "disk_full",
            Error::Corrupt(_) => "corrupt",
            Error::Invalid(_) => "invalid",
            Error::Remote(c) => c,
            Error::Other(_) => "internal",
        }
    }

    /// Whether retrying the same operation later can succeed without user action.
    pub fn is_transient(&self) -> bool {
        matches!(self, Error::Network(_) | Error::Flood(_))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Network(m) => write!(f, "Network problem: {m}"),
            Error::Flood(s) => write!(f, "Telegram asked us to wait {s} seconds"),
            Error::SignedOut => write!(f, "You have been signed out. Please sign in again."),
            Error::Locked => write!(f, "This drive is locked"),
            Error::NotFound(m) => write!(f, "Not found: {m}"),
            Error::DiskFull => write!(f, "There is not enough free space on this device"),
            Error::Corrupt(m) => write!(f, "Data check failed: {m}"),
            Error::Invalid(m) | Error::Other(m) => write!(f, "{m}"),
            Error::Remote(c) => write!(f, "{c}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => Error::DiskFull,
            std::io::ErrorKind::NotFound => Error::NotFound(e.to_string()),
            _ => Error::Other(e.to_string()),
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match &e {
            rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::DiskFull => {
                Error::DiskFull
            }
            _ => Error::Other(format!("database: {e}")),
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::Invalid(format!("bad data: {e}"))
    }
}
