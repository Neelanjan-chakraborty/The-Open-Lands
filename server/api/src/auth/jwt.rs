use anyhow::{Context, Result};
use chrono::{DateTime, TimeDelta, Utc};
use jsonwebtoken::{
    DecodingKey, EncodingKey, Header, Validation, decode, encode,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Claims {
    /// User identifier (`sub`).
    pub sub: Uuid,
    /// Active player identifier in the default world.
    pub pid: Uuid,
    pub iat: i64,
    pub exp: i64,
    pub jti: Uuid,
}

pub fn issue(
    secret: &str,
    user_id: Uuid,
    player_id: Uuid,
    ttl: std::time::Duration,
) -> Result<(String, DateTime<Utc>)> {
    let now = Utc::now();
    let ttl_seconds = i64::try_from(ttl.as_secs()).context("token TTL is too large")?;
    let expires_at = now + TimeDelta::seconds(ttl_seconds);
    let claims = Claims {
        sub: user_id,
        pid: player_id,
        iat: now.timestamp(),
        exp: expires_at.timestamp(),
        jti: Uuid::now_v7(),
    };

    let key = EncodingKey::from_secret(secret.as_bytes())
        .context("invalid JWT signing secret")?;
    let token = encode(&Header::default(), &claims, &key)
        .context("failed to issue access token")?;

    Ok((token, expires_at))
}

pub fn decode_claims(secret: &str, token: &str) -> Result<Claims, AppError> {
    let mut validation = Validation::default();
    validation.leeway = 30;
    let key = DecodingKey::from_secret(secret.as_bytes())
        .map_err(|_| AppError::Unauthorized)?;
    decode::<Claims>(token, &key, &validation)
        .map(|data| data.claims)
        .map_err(|_| AppError::Unauthorized)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_token_roundtrips() {
        let user_id = Uuid::now_v7();
        let player_id = Uuid::now_v7();
        let (token, _) = issue(
            "a-secret-that-is-long-enough-for-tests",
            user_id,
            player_id,
            std::time::Duration::from_secs(60),
        )
        .unwrap();

        let claims =
            decode_claims("a-secret-that-is-long-enough-for-tests", &token).unwrap();
        assert_eq!(claims.sub, user_id);
        assert_eq!(claims.pid, player_id);
    }

    #[test]
    fn wrong_secret_is_rejected() {
        let (token, _) = issue(
            "a-secret-that-is-long-enough-for-tests",
            Uuid::now_v7(),
            Uuid::now_v7(),
            std::time::Duration::from_secs(60),
        )
        .unwrap();
        assert!(decode_claims("another-secret-that-is-long-enough", &token).is_err());
    }
}
