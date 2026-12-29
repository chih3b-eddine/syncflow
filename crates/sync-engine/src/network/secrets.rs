//! Randomness, pairing codes and token hashing.

use super::*;

/// Random bytes from the operating system.
/// Tokens and codes must come from here, not from `util::generate_uuid_v4`.
pub(super) fn secure_random_bytes(count: usize) -> PeerResult<Vec<u8>> {
    #[cfg(unix)]
    {
        let mut file = File::open("/dev/urandom")?;
        let mut bytes = vec![0u8; count];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }
    #[cfg(not(unix))]
    {
        let _ = count;
        Err(PeerError::InvalidInput(
            "secure randomness is not available on this platform in the \
             std-only engine; pairing/token generation needs the platform \
             key store or a getrandom-backed adapter"
                .to_string(),
        ))
    }
}

pub(super) fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A short human-typable pairing code, e.g. `483-920`. Rejection sampling avoids modulo bias.
pub fn generate_pairing_code() -> PeerResult<String> {
    let threshold = (u32::MAX / 1_000_000) * 1_000_000;
    loop {
        let bytes = secure_random_bytes(4)?;
        let value = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if value < threshold {
            let digits = format!("{:06}", value % 1_000_000);
            return Ok(format!("{}-{}", &digits[..3], &digits[3..]));
        }
    }
}

/// Constant-time equality for secrets of (public) fixed length. Length
/// itself is not secret here, matching `hmac.compare_digest` semantics.
pub(super) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Salted hash of a token; the token itself is never stored.
pub(super) fn hash_token(salt: &str, token: &str) -> String {
    let material = format!("{salt}:{token}");
    hex_encode(&blake3::derive_key(
        "syncflow 2026 pairing token v1",
        material.as_bytes(),
    ))
}
