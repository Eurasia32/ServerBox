//! Panel tokens (JWT, HS256 only) and passwords.
//!
//! The token is signed and checked here with `aws-lc-rs`'s HMAC, the one crypto
//! implementation the agent ships: a JWT library would bring RSA and elliptic
//! curves for algorithms a token of this agent never uses.

use aws_lc_rs::hmac;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use chrono::{Duration, Utc};
use crate::utils::error::{MonitorError, Result};

// Cost 12, matching bcrypt::DEFAULT_COST. The plaintext is irrelevant: this
// is only used to spend the same verification work when an account is absent.
const DUMMY_PASSWORD_HASH: &str =
    "$2b$12$LQv3c1yqBWVHxkd0LHAkCOYz6TtxDr5E6a6E9E/sy0tESrQ6D7x8e";

/// What every panel token names: the agent has one account, so the subject
/// says only that the token is one of this agent's.
pub const SUBJECT: &str = "owner";

/// How far past `exp` a token still counts, for clocks a little apart.
const LEEWAY_SECS: i64 = 60;

#[derive(Debug, Serialize, Deserialize)]
pub struct Claims {
    pub sub: String,  // always [`SUBJECT`]
    pub exp: usize,   // expiration time
    pub iat: usize,   // issued at
    /// [iat](Self::iat) to the millisecond. Absent in legacy tokens from older
    /// agents that recorded only whole seconds.
    #[serde(default)]
    pub iat_ms: Option<i64>,
    /// Owner's `password_changed_ms` epoch when this token was minted, used for
    /// exact revocation even if a password change happens in the same ms.
    #[serde(default)]
    pub pwd_since: Option<i64>,
    /// When the password was last given for it, in Unix seconds: what a renewed
    /// token keeps of the one before it. Absent from a token an older agent
    /// signed, which `iat` stands in for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auth_at: Option<usize>,
}

impl Claims {
    /// Whether this token predates the account's current password epoch [since]
    /// (in milliseconds). Tokens carrying `pwd_since` match the epoch directly;
    /// older tokens fall back to millisecond/second `iat` comparison.
    pub fn is_older_than(&self, since: i64) -> bool {
        if let Some(pwd_since) = self.pwd_since {
            return pwd_since != since;
        }
        self.iat_ms
            .unwrap_or_else(|| (self.iat as i64).saturating_mul(1000).saturating_add(999))
            < since
    }
}

#[derive(Deserialize)]
struct Header {
    alg: String,
}

fn key(secret: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes())
}

/// [claims] as an HS256 token signed with [secret].
pub fn sign_token(claims: &Claims, secret: &str) -> Result<String> {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"HS256","typ":"JWT"}"#);
    let payload = serde_json::to_vec(claims).map_err(|e| MonitorError::Auth(e.to_string()))?;
    let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(payload));
    let tag = hmac::sign(&key(secret), signed.as_bytes());
    Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref())))
}

/// How long a token is good for.
const TOKEN_LIFETIME: Duration = Duration::hours(1);
/// How long one may be renewed after its password was given: a day's work.
const SESSION_LIFETIME: Duration = Duration::hours(12);

pub fn generate_token(secret: &str) -> Result<String> {
    issue_token(secret, None, None)
}

/// Signs a panel token bound to the owner's current `password_changed_ms` epoch.
pub fn generate_token_for_owner(secret: &str, pwd_since: i64) -> Result<String> {
    issue_token(secret, Some(pwd_since), None)
}

/// A new token for the session [claims] are of, which were found good for the
/// password set at [pwd_since]. It ends with the session, [`SESSION_LIFETIME`] after the password was
/// given, however often it is renewed.
pub fn renew_token(claims: &Claims, pwd_since: i64, secret: &str) -> Result<String> {
    let now = Utc::now();
    let auth_at = claims.auth_at.unwrap_or(claims.iat);
    let now_secs = now.timestamp().max(0) as usize;
    let deadline = auth_at.saturating_add(SESSION_LIFETIME.num_seconds() as usize);
    if now_secs >= deadline {
        return Err(MonitorError::Auth("session expired".to_string()));
    }
    issue_token_at(now, secret, Some(pwd_since), Some(auth_at))
}

fn issue_token(secret: &str, pwd_since: Option<i64>, auth_at: Option<usize>) -> Result<String> {
    issue_token_at(Utc::now(), secret, pwd_since, auth_at)
}

fn issue_token_at(
    now: chrono::DateTime<Utc>,
    secret: &str,
    pwd_since: Option<i64>,
    auth_at: Option<usize>,
) -> Result<String> {
    let iat = now.timestamp().max(0) as usize;
    let auth_at = auth_at.unwrap_or(iat);
    let claims = Claims {
        sub: SUBJECT.to_string(),
        exp: iat
            .saturating_add(TOKEN_LIFETIME.num_seconds() as usize)
            .min(auth_at.saturating_add(SESSION_LIFETIME.num_seconds() as usize)),
        iat,
        iat_ms: Some(now.timestamp_millis()),
        pwd_since,
        auth_at: Some(auth_at),
    };
    sign_token(&claims, secret)
}

/// The claims of a token this agent signed with [secret] and not expired.
/// Only HS256: a header naming anything else (`none` included) is refused
/// before the signature is looked at.
pub fn verify_token(token: &str, secret: &str) -> Result<Claims> {
    let bad = |why: &str| MonitorError::Auth(why.to_string());
    let mut parts = token.split('.');
    let (Some(header), Some(payload), Some(signature), None) = (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("malformed token"));
    };
    let decode = |part: &str| URL_SAFE_NO_PAD.decode(part).map_err(|_| bad("malformed token"));
    let header: Header = serde_json::from_slice(&decode(header)?).map_err(|_| bad("malformed token"))?;
    if header.alg != "HS256" {
        return Err(bad("unsupported algorithm"));
    }
    let signed = &token[..token.len() - signature.len() - 1];
    hmac::verify(&key(secret), signed.as_bytes(), &decode(signature)?).map_err(|_| bad("invalid signature"))?;
    let claims: Claims = serde_json::from_slice(&decode(payload)?).map_err(|_| bad("malformed token"))?;
    if (claims.exp as i64) + LEEWAY_SECS < Utc::now().timestamp() {
        return Err(bad("expired token"));
    }
    Ok(claims)
}

pub fn verify_password(password: &str, hash: &str) -> Result<bool> {
    bcrypt::verify(password, hash)
        .map_err(|e| MonitorError::Auth(e.to_string()))
}

/// Verifies a login password without revealing whether the account exists by
/// always calling [`verify_password`]. An absent account is checked against
/// [`DUMMY_PASSWORD_HASH`] and still always returns false.
pub fn verify_login_password(password: &str, hash: Option<&str>) -> Result<bool> {
    let matched = verify_password(password, hash.unwrap_or(DUMMY_PASSWORD_HASH)).unwrap_or_default();
    Ok(hash.is_some() && matched)
}

pub fn hash_password(password: &str) -> Result<String> {
    bcrypt::hash(password, bcrypt::DEFAULT_COST)
        .map_err(|e| MonitorError::Auth(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "test-secret-that-is-long-enough-32ch";

    fn token_with(header: &str, claims: &Claims, secret: &str) -> String {
        let signed = format!(
            "{}.{}",
            URL_SAFE_NO_PAD.encode(header),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).unwrap())
        );
        let tag = hmac::sign(&key(secret), signed.as_bytes());
        format!("{signed}.{}", URL_SAFE_NO_PAD.encode(tag.as_ref()))
    }

    fn claims(exp_in: i64) -> Claims {
        let now = Utc::now().timestamp();
        Claims {
            sub: SUBJECT.into(),
            exp: (now + exp_in) as usize,
            iat: now as usize,
            iat_ms: None,
            pwd_since: None,
            auth_at: None,
        }
    }

    #[test]
    fn a_token_ends_with_a_password_changed_in_the_same_second() {
        let issued = |iat_ms, pwd_since| Claims {
            sub: SUBJECT.into(),
            exp: 0,
            iat: 5,
            iat_ms,
            pwd_since,
            auth_at: None,
        };
        assert!(issued(Some(5200), None).is_older_than(5500));
        assert!(!issued(Some(5500), None).is_older_than(5500));
        assert!(!issued(None, None).is_older_than(5500));
        assert!(issued(None, None).is_older_than(6000));
        // Bound to password epoch: even a same-ms increment revokes the token.
        assert!(!issued(Some(5500), Some(5500)).is_older_than(5500));
        assert!(issued(Some(5500), Some(5500)).is_older_than(5501));
    }

    #[test]
    fn a_token_round_trips() {
        let token = generate_token(SECRET).unwrap();
        let read = verify_token(&token, SECRET).unwrap();
        assert_eq!(read.sub, SUBJECT);
        assert!(read.exp > read.iat);
    }

    #[test]
    fn a_renewed_token_ends_with_the_session_it_is_of() {
        let hour = TOKEN_LIFETIME.num_seconds() as usize;
        let day = SESSION_LIFETIME.num_seconds() as usize;
        let first = verify_token(&generate_token_for_owner(SECRET, 7).unwrap(), SECRET).unwrap();
        let next = verify_token(&renew_token(&first, 7, SECRET).unwrap(), SECRET).unwrap();
        assert_eq!((next.auth_at, next.pwd_since), (first.auth_at, Some(7)));
        assert_eq!(next.exp, next.iat + hour);

        // Half an hour before its end, however new the token shown is.
        let now = Utc::now().timestamp() as usize;
        let late = Claims { auth_at: Some(now + hour / 2 - day), ..claims(600) };
        let last = verify_token(&renew_token(&late, 7, SECRET).unwrap(), SECRET).unwrap();
        assert_eq!(last.exp, now + hour / 2);
        // One signed before sessions had a start is as old as it is itself.
        let old = Claims { iat: now - 100, ..claims(600) };
        assert_eq!(verify_token(&renew_token(&old, 7, SECRET).unwrap(), SECRET).unwrap().auth_at, Some(now - 100));

        // Past SESSION_LIFETIME (including within verify_token's 60s leeway):
        // never mint an already-expired token.
        let past_session = Claims { auth_at: Some(now - day - 10), ..claims(-10) };
        assert!(renew_token(&past_session, 7, SECRET).is_err());
    }

    /// The wire format other JWT readers accept: `HS256` in the header, the
    /// signature over `header.payload`, unpadded base64url throughout.
    #[test]
    fn a_token_is_a_standard_hs256_jwt() {
        let token = generate_token(SECRET).unwrap();
        let header = URL_SAFE_NO_PAD.decode(token.split('.').next().unwrap()).unwrap();
        assert_eq!(header, br#"{"alg":"HS256","typ":"JWT"}"#);
        // Signed the way any HS256 signer does.
        let claims: Claims =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap();
        assert_eq!(token_with(r#"{"alg":"HS256","typ":"JWT"}"#, &claims, SECRET), token);
    }

    #[test]
    fn a_token_not_ours_is_refused() {
        let token = generate_token(SECRET).unwrap();
        assert!(verify_token(&token, "another-secret-that-is-long-enough").is_err());
        // Payload swapped under the old signature.
        let (signed, signature) = token.rsplit_once('.').unwrap();
        let (header, _) = signed.split_once('.').unwrap();
        let forged = format!(
            "{header}.{}.{signature}",
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims(86_400)).unwrap())
        );
        assert!(verify_token(&forged, SECRET).is_err());
        for broken in ["", "a.b", "a.b.c.d", &format!("{token}x"), &token.replace('.', "")] {
            assert!(verify_token(broken, SECRET).is_err(), "{broken}");
        }
    }

    #[test]
    fn only_hs256_is_read() {
        let unsigned = format!(
            "{}.{}.",
            URL_SAFE_NO_PAD.encode(r#"{"alg":"none","typ":"JWT"}"#),
            URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims(3600)).unwrap())
        );
        assert!(verify_token(&unsigned, SECRET).is_err());
        let other = token_with(r#"{"alg":"HS512","typ":"JWT"}"#, &claims(3600), SECRET);
        assert!(verify_token(&other, SECRET).is_err());
    }

    #[test]
    fn an_expired_token_is_refused_past_the_leeway() {
        assert!(verify_token(&sign_token(&claims(-LEEWAY_SECS + 5), SECRET).unwrap(), SECRET).is_ok());
        assert!(verify_token(&sign_token(&claims(-LEEWAY_SECS - 5), SECRET).unwrap(), SECRET).is_err());
    }

    #[test]
    fn a_missing_account_still_uses_a_valid_bcrypt_hash() {
        assert!(!verify_login_password("not-an-account", None).unwrap());
    }

    #[test]
    fn an_existing_account_keeps_normal_password_matching() {
        let hash = bcrypt::hash("correct", 4).unwrap();
        assert!(verify_login_password("correct", Some(&hash)).unwrap());
        assert!(!verify_login_password("wrong", Some(&hash)).unwrap());
    }
}
