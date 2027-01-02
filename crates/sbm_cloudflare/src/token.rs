use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::de::DeserializeOwned;

pub(crate) fn decode_part<T: DeserializeOwned>(part: &str) -> Option<T> {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).ok()?).ok()
}

/// When an Access token expires, in seconds since the Unix epoch.
///
/// Read from the token without checking its signature: good for deciding
/// whether to ask for a login, not for trusting the token.
pub fn expires_at(token: &str) -> Option<u64> {
    #[derive(serde::Deserialize)]
    struct Claims {
        exp: u64,
    }
    decode_part::<Claims>(token.split('.').nth(1)?).map(|c| c.exp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_expiry_is_read_from_the_claims() {
        // {"alg":"RS256"} . {"exp":1893456000}
        assert_eq!(expires_at("eyJhbGciOiJSUzI1NiJ9.eyJleHAiOjE4OTM0NTYwMDB9.sig"), Some(1_893_456_000));
        assert_eq!(expires_at("not-a-jwt"), None);
    }
}
