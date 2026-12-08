//! Google Play Games sign-in: turn the server auth code the device obtained into the player's stable Google id.
//!
//! * `Off` (the default): the feature is hidden and every call is refused.
//! * `Dev`: a code of the form `dev:<subject>` is accepted as that subject (tests and the desktop client).
//! * `Live`: the code is exchanged at Google (`GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET`), then the Play Games
//!   API names the player. Needs a Google Cloud / Play Console project set up for the app; not exercised by tests.

use std::time::Duration;

use serde::Deserialize;

use crate::error::AppError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoogleMode {
    Off,
    Dev,
    Live {
        client_id: String,
        client_secret: String,
    },
}

impl GoogleMode {
    pub fn from_env() -> anyhow::Result<Self> {
        let var = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        match var("GOOGLE_AUTH_MODE").as_deref() {
            None | Some("off") => Ok(Self::Off),
            Some("dev") => Ok(Self::Dev),
            Some("live") => match (var("GOOGLE_CLIENT_ID"), var("GOOGLE_CLIENT_SECRET")) {
                (Some(client_id), Some(client_secret)) => Ok(Self::Live {
                    client_id,
                    client_secret,
                }),
                _ => anyhow::bail!(
                    "GOOGLE_AUTH_MODE=live needs GOOGLE_CLIENT_ID and GOOGLE_CLIENT_SECRET"
                ),
            },
            Some(other) => anyhow::bail!("GOOGLE_AUTH_MODE must be off, dev or live, not {other}"),
        }
    }

    #[must_use]
    pub fn enabled(&self) -> bool {
        *self != Self::Off
    }

    /// The web client id a device uses to request the server auth code.
    #[must_use]
    pub fn client_id(&self) -> Option<String> {
        match self {
            Self::Off => None,
            Self::Dev => Some("dev".to_owned()),
            Self::Live { client_id, .. } => Some(client_id.clone()),
        }
    }

    /// The Google id for a sign-in code.
    pub async fn subject(&self, code: &str) -> Result<String, AppError> {
        match self {
            Self::Off => Err(AppError::Forbidden),
            Self::Dev => code
                .strip_prefix("dev:")
                .filter(|s| !s.is_empty() && s.len() <= 64)
                .map(ToOwned::to_owned)
                .ok_or_else(|| AppError::Conflict("that sign-in code is not valid".to_owned())),
            Self::Live {
                client_id,
                client_secret,
            } => {
                let (id, secret, code) =
                    (client_id.clone(), client_secret.clone(), code.to_owned());
                tokio::task::spawn_blocking(move || exchange(&id, &secret, &code))
                    .await
                    .map_err(AppError::internal)?
            }
        }
    }
}

#[derive(Deserialize)]
struct Token {
    access_token: String,
}

#[derive(Deserialize)]
struct GamesPlayer {
    #[serde(rename = "playerId")]
    player_id: String,
}

fn exchange(client_id: &str, client_secret: &str, code: &str) -> Result<String, AppError> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .build()
        .into();
    let invalid = |_| AppError::Conflict("that sign-in code is not valid".to_owned());
    let token: Token = agent
        .post("https://oauth2.googleapis.com/token")
        .send_form([
            ("code", code),
            ("client_id", client_id),
            ("client_secret", client_secret),
            ("grant_type", "authorization_code"),
        ])
        .map_err(invalid)?
        .body_mut()
        .read_json()
        .map_err(AppError::internal)?;
    let player: GamesPlayer = agent
        .get("https://games.googleapis.com/games/v1/players/me")
        .header("Authorization", &format!("Bearer {}", token.access_token))
        .call()
        .map_err(AppError::internal)?
        .body_mut()
        .read_json()
        .map_err(AppError::internal)?;
    Ok(player.player_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dev_mode_accepts_only_dev_codes() {
        let dev = GoogleMode::Dev;
        assert_eq!(dev.subject("dev:abc").await.unwrap(), "abc");
        assert!(dev.subject("abc").await.is_err());
        assert!(dev.subject("dev:").await.is_err());
        assert!(GoogleMode::Off.subject("dev:abc").await.is_err());
        assert!(!GoogleMode::Off.enabled());
    }
}
