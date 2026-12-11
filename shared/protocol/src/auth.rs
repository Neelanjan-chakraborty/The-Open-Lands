use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::{error::FieldError, player::PlayerProfile};

pub const MIN_USERNAME_LEN: usize = 3;
pub const MAX_USERNAME_LEN: usize = 24;
pub const MIN_PASSWORD_LEN: usize = 10;
pub const MAX_PASSWORD_LEN: usize = 128;
pub const MIN_CIVILIZATION_LEN: usize = 2;
pub const MAX_CIVILIZATION_LEN: usize = 32;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub password: String,
    /// Optional civilization name. The server applies a default when absent.
    pub civilization: Option<String>,
}

impl RegisterRequest {
    /// Validate all user-controlled fields. Returns every field error at once so
    /// the client can render a complete form state.
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();

        let username = self.username.trim();
        if username.len() < MIN_USERNAME_LEN || username.len() > MAX_USERNAME_LEN {
            errors.push(FieldError::new(
                "username",
                format!(
                    "username must be between {MIN_USERNAME_LEN} and {MAX_USERNAME_LEN} characters"
                ),
            ));
        } else if !username.chars().all(|character| {
            character.is_ascii_alphanumeric() || character == '_' || character == '-'
        }) {
            errors.push(FieldError::new(
                "username",
                "username may only contain letters, numbers, '_' and '-'",
            ));
        } else if !username.starts_with(|character: char| character.is_ascii_alphabetic()) {
            errors.push(FieldError::new(
                "username",
                "username must start with a letter",
            ));
        }

        if self.password.len() < MIN_PASSWORD_LEN || self.password.len() > MAX_PASSWORD_LEN {
            errors.push(FieldError::new(
                "password",
                format!(
                    "password must be between {MIN_PASSWORD_LEN} and {MAX_PASSWORD_LEN} characters"
                ),
            ));
        }

        if let Some(civilization) = &self.civilization {
            let civilization = civilization.trim();
            if civilization.len() < MIN_CIVILIZATION_LEN
                || civilization.len() > MAX_CIVILIZATION_LEN
            {
                errors.push(FieldError::new(
                    "civilization",
                    format!(
                        "civilization must be between {MIN_CIVILIZATION_LEN} and {MAX_CIVILIZATION_LEN} characters"
                    ),
                ));
            } else if !civilization
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || " -'".contains(character))
            {
                errors.push(FieldError::new(
                    "civilization",
                    "civilization contains unsupported characters",
                ));
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    #[must_use]
    pub fn normalized_username(&self) -> String {
        self.username.trim().to_string()
    }

    #[must_use]
    pub fn normalized_civilization(&self) -> String {
        self.civilization
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("Frontier")
            .to_string()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

impl LoginRequest {
    pub fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut errors = Vec::new();
        if self.username.trim().is_empty() {
            errors.push(FieldError::new("username", "username is required"));
        }
        if self.password.is_empty() {
            errors.push(FieldError::new("password", "password is required"));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthResponse {
    /// Short-lived access token (Bearer).
    pub token: String,
    pub expires_at: DateTime<Utc>,
    pub player: PlayerProfile,
    /// Long-lived, single-use: exchange it at `POST /auth/refresh` for a new pair.
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub refresh_expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RefreshRequest {
    pub refresh_token: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request() -> RegisterRequest {
        RegisterRequest {
            username: "founder_01".to_string(),
            password: "correct horse battery staple".to_string(),
            civilization: Some("Highland Vale".to_string()),
        }
    }

    #[test]
    fn valid_registration_passes() {
        assert!(request().validate().is_ok());
    }

    #[test]
    fn short_password_is_rejected() {
        let mut request = request();
        request.password = "short".to_string();
        let errors = request.validate().unwrap_err();
        assert_eq!(errors[0].field, "password");
    }

    #[test]
    fn invalid_username_characters_are_rejected() {
        let mut request = request();
        request.username = "bad name!".to_string();
        assert!(request.validate().is_err());
    }

    #[test]
    fn default_civilization_is_applied() {
        let mut request = request();
        request.civilization = Some("   ".to_string());
        assert_eq!(request.normalized_civilization(), "Frontier");
    }
}
