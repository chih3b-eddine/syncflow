//! Proves that both devices know the pairing code, without sending it.
//!
//! SPAKE2 turns the short code into a strong shared key. Someone in between
//! learns nothing they could test codes against later. The key also covers the
//! server's certificate, so a swapped certificate makes the proofs disagree.

use spake2::{Ed25519Group, Identity, Password, Spake2};

use crate::network::{PeerError, PeerResult};

type Exchange = Spake2<Ed25519Group>;

const CLIENT: &[u8] = b"syncflow pairing client";

pub(crate) struct Started {
    exchange: Exchange,
    /// To send to the other device.
    pub share: Vec<u8>,
}

/// Each side's proof that it reached the same key.
pub(crate) struct Proofs {
    pub client: String,
    pub server: String,
}

fn digits(code: &str) -> Password {
    let digits: String = code.chars().filter(char::is_ascii_digit).collect();
    Password::new(digits.as_bytes())
}

fn server_identity(fingerprint: Option<&str>) -> Identity {
    Identity::new(format!("syncflow pairing server {}", fingerprint.unwrap_or("plain")).as_bytes())
}

/// The side that types or scans the code. `fingerprint` is of the certificate it was shown.
pub(crate) fn start_client(code: &str, fingerprint: Option<&str>) -> Started {
    let (exchange, share) = Exchange::start_a(
        &digits(code),
        &Identity::new(CLIENT),
        &server_identity(fingerprint),
    );
    Started { exchange, share }
}

/// The side that shows the code. `fingerprint` is of its own certificate.
pub(crate) fn start_server(code: &str, fingerprint: Option<&str>) -> Started {
    let (exchange, share) = Exchange::start_b(
        &digits(code),
        &Identity::new(CLIENT),
        &server_identity(fingerprint),
    );
    Started { exchange, share }
}

impl Started {
    pub(crate) fn finish(self, other_share: &[u8]) -> PeerResult<Proofs> {
        let key = self
            .exchange
            .finish(other_share)
            .map_err(|_| PeerError::Pairing("the pairing exchange was damaged".to_string()))?;
        let proof = |context: &str| blake3::derive_key(context, &key);
        Ok(Proofs {
            client: hex(&proof("syncflow 2026 pairing proof client v1")),
            server: hex(&proof("syncflow 2026 pairing proof server v1")),
        })
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub(crate) fn unhex(text: &str) -> PeerResult<Vec<u8>> {
    let bad = || PeerError::Protocol("invalid pairing message".to_string());
    if !text.is_ascii() || text.len() % 2 != 0 {
        return Err(bad());
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).map_err(|_| bad()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agree(client: (&str, Option<&str>), server: (&str, Option<&str>)) -> bool {
        let a = start_client(client.0, client.1);
        let b = start_server(server.0, server.1);
        let (to_a, to_b) = (b.share.clone(), a.share.clone());
        let (a, b) = (a.finish(&to_a).unwrap(), b.finish(&to_b).unwrap());
        assert_eq!(a.client == b.client, a.server == b.server);
        a.client == b.client
    }

    #[test]
    fn only_the_same_code_and_certificate_agree() {
        assert!(agree(("123-456", Some("aa")), ("123456", Some("aa"))));
        assert!(!agree(("123-457", Some("aa")), ("123456", Some("aa"))));
        // Someone in between shows another certificate.
        assert!(!agree(("123-456", Some("bb")), ("123456", Some("aa"))));
        assert!(!agree(("123-456", None), ("123456", Some("aa"))));
    }

    #[test]
    fn hex_round_trips_and_rejects_junk() {
        assert_eq!(unhex(&hex(&[0, 171, 255])).unwrap(), [0, 171, 255]);
        assert!(unhex("abc").is_err() && unhex("zz").is_err() && unhex("é").is_err());
    }
}
