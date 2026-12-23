//! Error type for the whole engine.
//!
//! The Python reference raises `OSError`, `ValueError`/`NotADirectoryError`
//! and a dedicated `IntegrityError`. Those map to [`Error::Io`],
//! [`Error::InvalidInput`] and [`Error::Integrity`] here; JSON problems in
//! portable metadata (manifests, checkpoints, sidecars, `library.json`)
//! map to [`Error::Json`].

use std::fmt;

/// Convenience result alias used by every fallible engine function.
pub type Result<T> = std::result::Result<T, Error>;

/// Everything that can go wrong in the engine.
#[derive(Debug)]
pub enum Error {
    /// Filesystem failure (open/read/write/rename/...).
    Io(std::io::Error),
    /// Portable metadata could not be parsed or serialized as JSON.
    Json(serde_json::Error),
    /// Transferred or copied content did not match its expected hash.
    /// The destination is left untouched when this is raised (plan §9).
    Integrity(String),
    /// Caller supplied something invalid: unknown mode, nested roots,
    /// a path escaping its endpoint root, a non-directory scan root, ...
    InvalidInput(String),
    /// The caller cancelled the run via a
    /// [`crate::control::CancellationToken`]. Raised inside transfers to
    /// unwind to the sync loop, which records the run as cancelled and
    /// returns it as a (non-successful) result rather than an error; the
    /// partial staging file is left resumable and the destination file
    /// is untouched.
    Cancelled(String),
    /// Another sync holds the destination lease (see [`crate::lease`]),
    /// or this run's lease was taken over after expiry mid-run. The run
    /// must not write to the destination in either case.
    LeaseHeld(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(err) => write!(f, "io error: {err}"),
            Error::Json(err) => write!(f, "json error: {err}"),
            Error::Integrity(message) => write!(f, "integrity error: {message}"),
            Error::InvalidInput(message) => write!(f, "invalid input: {message}"),
            Error::Cancelled(message) => write!(f, "cancelled: {message}"),
            Error::LeaseHeld(message) => write!(f, "destination lease held: {message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(err) => Some(err),
            Error::Json(err) => Some(err),
            Error::Integrity(_)
            | Error::InvalidInput(_)
            | Error::Cancelled(_)
            | Error::LeaseHeld(_) => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Error::Io(err)
    }
}

impl From<serde_json::Error> for Error {
    fn from(err: serde_json::Error) -> Self {
        Error::Json(err)
    }
}
