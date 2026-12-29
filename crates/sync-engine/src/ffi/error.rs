//! What can go wrong, as the apps see it.

use std::fmt;

use crate::network;

/// Peer sync error; the kinds let apps ask to pair again or re-enter the code.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Error)]
pub enum PeerSyncError {
    Io {
        detail: String,
    },
    Json {
        detail: String,
    },
    Integrity {
        detail: String,
    },
    InvalidInput {
        detail: String,
    },
    Authentication {
        detail: String,
    },
    Pairing {
        detail: String,
    },
    Protocol {
        detail: String,
    },
    Tls {
        detail: String,
    },
    Cancelled {
        detail: String,
    },
    LeaseHeld {
        detail: String,
    },
    /// It does not answer, or the connection was lost.
    Unreachable {
        detail: String,
    },
    NoSpace {
        detail: String,
    },
}

impl fmt::Display for PeerSyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PeerSyncError::Io { detail: message } => write!(f, "io error: {message}"),
            PeerSyncError::Json { detail: message } => write!(f, "json error: {message}"),
            PeerSyncError::Integrity { detail: message } => {
                write!(f, "integrity error: {message}")
            }
            PeerSyncError::InvalidInput { detail: message } => {
                write!(f, "invalid input: {message}")
            }
            PeerSyncError::Authentication { detail: message } => {
                write!(f, "authentication error: {message}")
            }
            PeerSyncError::Pairing { detail: message } => write!(f, "pairing error: {message}"),
            PeerSyncError::Protocol { detail: message } => {
                write!(f, "peer protocol error: {message}")
            }
            PeerSyncError::Tls { detail: message } => {
                write!(f, "TLS unsupported: {message}")
            }
            PeerSyncError::Cancelled { detail: message } => write!(f, "cancelled: {message}"),
            PeerSyncError::LeaseHeld { detail: message } => write!(f, "lease held: {message}"),
            PeerSyncError::Unreachable { detail: message }
            | PeerSyncError::NoSpace { detail: message } => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for PeerSyncError {}

impl From<network::PeerError> for PeerSyncError {
    fn from(error: network::PeerError) -> Self {
        use std::io::ErrorKind;
        match error {
            network::PeerError::Io(err) if err.kind() == ErrorKind::StorageFull => {
                PeerSyncError::NoSpace {
                    detail: err.to_string(),
                }
            }
            network::PeerError::Io(err)
                if matches!(
                    err.kind(),
                    ErrorKind::ConnectionRefused
                        | ErrorKind::ConnectionReset
                        | ErrorKind::HostUnreachable
                        | ErrorKind::NetworkUnreachable
                        | ErrorKind::NetworkDown
                        | ErrorKind::TimedOut
                ) =>
            {
                PeerSyncError::Unreachable {
                    detail: format!(
                        "the other device does not answer; open SyncFlow on it and check that \
                         both are on the same network ({err})"
                    ),
                }
            }
            network::PeerError::Protocol(message)
                if message.starts_with("connection closed by peer") =>
            {
                PeerSyncError::Unreachable {
                    detail: format!(
                        "the connection was lost; sync again to continue where it stopped ({message})"
                    ),
                }
            }
            network::PeerError::Io(err) => PeerSyncError::Io {
                detail: err.to_string(),
            },
            network::PeerError::Json(err) => PeerSyncError::Json {
                detail: err.to_string(),
            },
            network::PeerError::Integrity(message) => PeerSyncError::Integrity { detail: message },
            network::PeerError::InvalidInput(message) => {
                PeerSyncError::InvalidInput { detail: message }
            }
            network::PeerError::Authentication(message) => {
                PeerSyncError::Authentication { detail: message }
            }
            network::PeerError::Pairing(message) => PeerSyncError::Pairing { detail: message },
            network::PeerError::Protocol(message) => PeerSyncError::Protocol { detail: message },
            network::PeerError::Tls(message) => PeerSyncError::Tls { detail: message },
            network::PeerError::Cancelled(message) => PeerSyncError::Cancelled { detail: message },
            network::PeerError::LeaseHeld(message) => PeerSyncError::LeaseHeld { detail: message },
        }
    }
}
