use serde::{Deserialize, Serialize};

/// The four resource classes available in the first playable economy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceKind {
    Food,
    Wood,
    Stone,
    Gold,
}

impl ResourceKind {
    pub const ALL: [Self; 4] = [Self::Food, Self::Wood, Self::Stone, Self::Gold];

    #[must_use]
    pub const fn code(self) -> i16 {
        match self {
            Self::Food => 0,
            Self::Wood => 1,
            Self::Stone => 2,
            Self::Gold => 3,
        }
    }

    #[must_use]
    pub const fn from_code(code: i16) -> Option<Self> {
        match code {
            0 => Some(Self::Food),
            1 => Some(Self::Wood),
            2 => Some(Self::Stone),
            3 => Some(Self::Gold),
            _ => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Food => "food",
            Self::Wood => "wood",
            Self::Stone => "stone",
            Self::Gold => "gold",
        }
    }

    #[must_use]
    pub const fn index(self) -> usize {
        self.code() as usize
    }
}

/// A single server-authoritative resource pool.
///
/// Amounts are integer units. Production rates are expressed per hour and are
/// applied lazily from a server timestamp; the client never supplies the clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ResourceStock {
    pub amount: i64,
    pub capacity: i64,
    pub production_per_hour: i64,
}

impl ResourceStock {
    #[must_use]
    pub const fn new(amount: i64, capacity: i64, production_per_hour: i64) -> Self {
        Self {
            amount,
            capacity,
            production_per_hour,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ResourceInventory {
    pub food: ResourceStock,
    pub wood: ResourceStock,
    pub stone: ResourceStock,
    pub gold: ResourceStock,
}

impl ResourceInventory {
    #[must_use]
    pub const fn get(&self, kind: ResourceKind) -> &ResourceStock {
        match kind {
            ResourceKind::Food => &self.food,
            ResourceKind::Wood => &self.wood,
            ResourceKind::Stone => &self.stone,
            ResourceKind::Gold => &self.gold,
        }
    }

    pub fn get_mut(&mut self, kind: ResourceKind) -> &mut ResourceStock {
        match kind {
            ResourceKind::Food => &mut self.food,
            ResourceKind::Wood => &mut self.wood,
            ResourceKind::Stone => &mut self.stone,
            ResourceKind::Gold => &mut self.gold,
        }
    }
}
