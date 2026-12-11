//! Refresh tokens: long-lived, opaque, stored only as a SHA-256 hash.
//!
//! Every refresh rotates the token (the old one is revoked and points at its
//! replacement). Presenting a token that was already rotated means it leaked:
//! the whole family is revoked and the caller must sign in again. Logging out
//! revokes the presented token's family. Access tokens stay stateless JWTs and
//! are short-lived, so revocation takes effect within one access lifetime.

use chrono::{DateTime, TimeDelta, Utc};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use uuid::Uuid;

use crate::error::AppError;

/// A new refresh token for the client and when it expires.
pub struct Issued {
    pub token: String,
    pub expires_at: DateTime<Utc>,
}

/// Who a rotated token belonged to, plus its replacement.
pub struct Rotated {
    pub user_id: Uuid,
    pub player_id: Uuid,
    pub issued: Issued,
}

/// id, family, user, player, expiry, revocation.
type TokenRow = (Uuid, Uuid, Uuid, Uuid, DateTime<Utc>, Option<DateTime<Utc>>);

#[must_use]
pub fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// 256 random bits (two v4 UUIDs), hex encoded.
fn mint() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Start a new token family for a fresh sign-in.
pub async fn issue(
    pool: &PgPool,
    user_id: Uuid,
    player_id: Uuid,
    ttl: std::time::Duration,
) -> Result<Issued, AppError> {
    insert(pool, Uuid::now_v7(), user_id, player_id, ttl)
        .await
        .map(|(_, issued)| issued)
}

async fn insert(
    pool: &PgPool,
    family_id: Uuid,
    user_id: Uuid,
    player_id: Uuid,
    ttl: std::time::Duration,
) -> Result<(Uuid, Issued), AppError> {
    let token = mint();
    let id = Uuid::now_v7();
    let expires_at = Utc::now()
        + TimeDelta::from_std(ttl)
            .map_err(|_| AppError::internal(anyhow::anyhow!("refresh TTL too large")))?;
    sqlx::query(
        "INSERT INTO refresh_tokens (id, family_id, user_id, player_id, token_hash, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(id)
    .bind(family_id)
    .bind(user_id)
    .bind(player_id)
    .bind(hash(&token))
    .bind(expires_at)
    .execute(pool)
    .await
    .map_err(AppError::internal)?;
    Ok((id, Issued { token, expires_at }))
}

/// Exchange a refresh token for a new one. Reuse of a rotated token revokes the family.
pub async fn rotate(
    pool: &PgPool,
    token: &str,
    ttl: std::time::Duration,
) -> Result<Rotated, AppError> {
    let mut transaction = pool.begin().await.map_err(AppError::internal)?;
    let row: Option<TokenRow> = sqlx::query_as(
        "SELECT id, family_id, user_id, player_id, expires_at, revoked_at \
             FROM refresh_tokens WHERE token_hash = $1 FOR UPDATE",
    )
    .bind(hash(token))
    .fetch_optional(&mut *transaction)
    .await
    .map_err(AppError::internal)?;
    let Some((id, family_id, user_id, player_id, expires_at, revoked_at)) = row else {
        return Err(AppError::Unauthorized);
    };
    if revoked_at.is_some() {
        sqlx::query(
            "UPDATE refresh_tokens SET revoked_at = COALESCE(revoked_at, now()) \
             WHERE family_id = $1",
        )
        .bind(family_id)
        .execute(&mut *transaction)
        .await
        .map_err(AppError::internal)?;
        transaction.commit().await.map_err(AppError::internal)?;
        tracing::warn!(%user_id, "refresh token reused; session family revoked");
        return Err(AppError::Unauthorized);
    }
    if expires_at <= Utc::now() {
        return Err(AppError::Unauthorized);
    }
    transaction.commit().await.map_err(AppError::internal)?;

    let (new_id, issued) = insert(pool, family_id, user_id, player_id, ttl).await?;
    let updated = sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = now(), replaced_by = $2 \
         WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id)
    .bind(new_id)
    .execute(pool)
    .await
    .map_err(AppError::internal)?;
    if updated.rows_affected() != 1 {
        // Two refreshes raced with the same token: treat it as reuse.
        sqlx::query("UPDATE refresh_tokens SET revoked_at = now() WHERE family_id = $1")
            .bind(family_id)
            .execute(pool)
            .await
            .map_err(AppError::internal)?;
        return Err(AppError::Unauthorized);
    }
    Ok(Rotated {
        user_id,
        player_id,
        issued,
    })
}

/// Revoke the family of `token` (sign out everywhere this session spread to).
pub async fn revoke(pool: &PgPool, token: &str) -> Result<(), AppError> {
    sqlx::query(
        "UPDATE refresh_tokens SET revoked_at = COALESCE(revoked_at, now()) \
         WHERE family_id = (SELECT family_id FROM refresh_tokens WHERE token_hash = $1)",
    )
    .bind(hash(token))
    .execute(pool)
    .await
    .map_err(AppError::internal)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_random_and_hashed() {
        let a = mint();
        let b = mint();
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert_eq!(hash(&a).len(), 32);
        assert_eq!(hash(&a), hash(&a));
        assert_ne!(hash(&a), hash(&b));
    }
}
