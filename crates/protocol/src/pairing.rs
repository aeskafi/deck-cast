use crate::messages::ProtocolError;
use rand::Rng;
use sha2::{Digest, Sha256};

/// Generate a random 6-digit numeric pairing PIN (e.g. "048291").
pub fn generate_pin() -> String {
    let mut rng = rand::thread_rng();
    let num: u32 = rng.gen_range(0..1_000_000);
    format!("{num:06}")
}

/// Generate a random 128-bit challenge nonce encoded as hex.
pub fn generate_nonce_hex() -> String {
    let mut rng = rand::thread_rng();
    let mut bytes = [0u8; 16];
    rng.fill(&mut bytes);
    hex::encode(bytes)
}

/// Compute SHA-256("deckcast-pin-v1:" || nonce_hex || ":" || pin).
pub fn compute_pin_proof(pin: &str, nonce_hex: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"deckcast-pin-v1:");
    hasher.update(nonce_hex.as_bytes());
    hasher.update(b":");
    hasher.update(pin.trim().as_bytes());
    hex::encode(hasher.finalize())
}

pub fn verify_pin_proof(expected_pin: &str, nonce_hex: &str, candidate_hex: &str) -> bool {
    let expected = compute_pin_proof(expected_pin, nonce_hex);
    constant_time_eq(expected.as_bytes(), candidate_hex.as_bytes())
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionUri {
    pub host: String,
    pub port: u16,
    pub pin: Option<String>,
    pub name: Option<String>,
}

impl ConnectionUri {
    pub fn to_uri_string(&self) -> String {
        let mut s = format!("deckcast://connect?host={}&port={}", self.host, self.port);
        if let Some(pin) = &self.pin {
            if !pin.is_empty() {
                s.push_str("&pin=");
                s.push_str(pin);
            }
        }
        if let Some(name) = &self.name {
            if !name.is_empty() {
                let sanitized = name.replace('&', "_").replace('=', "_").replace(' ', "%20");
                s.push_str("&name=");
                s.push_str(&sanitized);
            }
        }
        s
    }

    pub fn parse(input: &str) -> Result<Self, ProtocolError> {
        let trimmed = input.trim();
        let query = trimmed
            .strip_prefix("deckcast://connect?")
            .ok_or_else(|| ProtocolError::InvalidUri("must start with deckcast://connect?".into()))?;

        let mut host = None;
        let mut port = None;
        let mut pin = None;
        let mut name = None;

        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                match k {
                    "host" => host = Some(v.to_string()),
                    "port" => {
                        port = Some(
                            v.parse::<u16>()
                                .map_err(|_| ProtocolError::InvalidUri("invalid port".into()))?,
                        )
                    }
                    "pin" => pin = Some(v.to_string()),
                    "name" => name = Some(v.replace("%20", " ")),
                    _ => {}
                }
            }
        }

        let host = host.ok_or_else(|| ProtocolError::InvalidUri("missing host".into()))?;
        let port = port.unwrap_or(crate::DEFAULT_CONTROL_PORT);
        Ok(Self {
            host,
            port,
            pin,
            name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_proof_accepts_valid_and_rejects_wrong() {
        let pin = generate_pin();
        assert_eq!(pin.len(), 6);
        assert!(pin.chars().all(|c| c.is_ascii_digit()));
        let nonce = generate_nonce_hex();
        let proof = compute_pin_proof(&pin, &nonce);
        assert!(verify_pin_proof(&pin, &nonce, &proof));
        assert!(!verify_pin_proof("000000", &nonce, &proof));
    }

    #[test]
    fn connection_uri_roundtrip() {
        let uri = ConnectionUri {
            host: "192.168.100.1".into(),
            port: 53317,
            pin: Some("123456".into()),
            name: Some("Steam Deck".into()),
        };
        let encoded = uri.to_uri_string();
        let parsed = ConnectionUri::parse(&encoded).unwrap();
        assert_eq!(parsed, uri);
    }
}
