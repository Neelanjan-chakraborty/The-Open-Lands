//! Shared, serializable game configuration.
//!
//! Balance values live here so the client and server can agree on costs,
//! durations, and starting state without duplicating magic numbers. The server
//! remains authoritative even when the client uses the same configuration.

use serde::{Deserialize, Serialize};
use thiserror::Error;
use tol_model::{ResourceInventory, ResourceStock};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorldConfig {
    /// Deterministic world seed. The same seed always produces the same terrain.
    pub seed: i64,
    /// Map width in odd-r offset columns.
    pub width: i32,
    /// Map height in odd-r offset rows.
    pub height: i32,
    /// Number of axial tiles per chunk edge.
    pub chunk_size: i32,
}

impl Default for WorldConfig {
    fn default() -> Self {
        Self {
            seed: 42,
            width: 256,
            height: 256,
            chunk_size: 16,
        }
    }
}

impl WorldConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.width < 16 || self.width > 4096 {
            return Err(ConfigError::InvalidWorld(
                "width must be between 16 and 4096".to_string(),
            ));
        }
        if self.height < 16 || self.height > 4096 {
            return Err(ConfigError::InvalidWorld(
                "height must be between 16 and 4096".to_string(),
            ));
        }
        if self.chunk_size < 4 || self.chunk_size > 64 {
            return Err(ConfigError::InvalidWorld(
                "chunk_size must be between 4 and 64".to_string(),
            ));
        }
        Ok(())
    }

    #[must_use]
    pub fn chunks_x(&self) -> i32 {
        (self.width + self.chunk_size - 1) / self.chunk_size
    }

    #[must_use]
    pub fn chunks_y(&self) -> i32 {
        (self.height + self.chunk_size - 1) / self.chunk_size
    }

    /// Inclusive chunk-column range covering the odd-r offset world.
    ///
    /// The origin offset cell maps to axial `(0, 0)`, so western rows extend
    /// into negative `q` and therefore negative chunk indices.
    #[must_use]
    pub fn chunk_x_bounds(&self) -> (i32, i32) {
        let min_q = -((self.height - 1) / 2);
        let max_q = self.width - 1;
        (
            min_q.div_euclid(self.chunk_size),
            max_q.div_euclid(self.chunk_size),
        )
    }

    /// Inclusive chunk-row range covering the odd-r offset world.
    #[must_use]
    pub fn chunk_y_bounds(&self) -> (i32, i32) {
        (0, (self.height - 1).div_euclid(self.chunk_size))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProtectionConfig {
    pub beginner_hours: i64,
    pub max_hours: i64,
}

impl Default for ProtectionConfig {
    fn default() -> Self {
        Self {
            beginner_hours: 72,
            max_hours: 7 * 24,
        }
    }
}

impl ProtectionConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.beginner_hours <= 0 {
            return Err(ConfigError::InvalidProtection(
                "beginner_hours must be positive".to_string(),
            ));
        }
        if self.max_hours < self.beginner_hours {
            return Err(ConfigError::InvalidProtection(
                "max_hours must be >= beginner_hours".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EconomyConfig {
    pub starting_resources: ResourceInventory,
    pub base_storage_capacity: i64,
    pub starting_workers: u32,
}

impl Default for EconomyConfig {
    fn default() -> Self {
        Self {
            starting_resources: ResourceInventory {
                food: ResourceStock::new(250, 1_000, 0),
                wood: ResourceStock::new(250, 1_000, 0),
                stone: ResourceStock::new(120, 1_000, 0),
                gold: ResourceStock::new(250, 1_000, 0),
            },
            base_storage_capacity: 1_000,
            starting_workers: 1,
        }
    }
}

impl EconomyConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.base_storage_capacity <= 0 {
            return Err(ConfigError::InvalidEconomy(
                "base_storage_capacity must be positive".to_string(),
            ));
        }
        for kind in tol_model::ResourceKind::ALL {
            let stock = self.starting_resources.get(kind);
            if stock.amount < 0 || stock.capacity <= 0 {
                return Err(ConfigError::InvalidEconomy(format!(
                    "starting {} stock is invalid",
                    kind.name()
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GameConfig {
    pub world: WorldConfig,
    pub protection: ProtectionConfig,
    pub economy: EconomyConfig,
}

impl GameConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        self.world.validate()?;
        self.protection.validate()?;
        self.economy.validate()?;
        Ok(())
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("invalid world configuration: {0}")]
    InvalidWorld(String),
    #[error("invalid protection configuration: {0}")]
    InvalidProtection(String),
    #[error("invalid economy configuration: {0}")]
    InvalidEconomy(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_is_valid() {
        GameConfig::default().validate().unwrap();
    }

    #[test]
    fn rejects_inverted_protection_window() {
        let config = ProtectionConfig {
            beginner_hours: 100,
            max_hours: 10,
        };
        assert!(config.validate().is_err());
    }

    #[test]
    fn rejects_tiny_chunks() {
        let world = WorldConfig {
            chunk_size: 1,
            ..WorldConfig::default()
        };
        assert!(world.validate().is_err());
    }

    #[test]
    fn chunk_counts_round_up() {
        let world = WorldConfig {
            width: 250,
            height: 100,
            chunk_size: 16,
            ..WorldConfig::default()
        };
        assert_eq!(world.chunks_x(), 16);
        assert_eq!(world.chunks_y(), 7);
        assert_eq!(world.chunk_x_bounds(), (-4, 15));
        assert_eq!(world.chunk_y_bounds(), (0, 6));
    }
}
