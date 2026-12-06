use serde::{Deserialize, Serialize};

macro_rules! text_enum {
    ($name:ident { $($variant:ident => $text:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            #[must_use]
            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

text_enum!(TileClass {
    Frontier => "frontier",
    Homeland => "homeland",
});

text_enum!(ProvinceStatus {
    Unclaimed => "unclaimed",
    Explored => "explored",
    Claimed => "claimed",
    Settled => "settled",
    Contested => "contested",
    UnderSiege => "under_siege",
    Occupied => "occupied",
    Captured => "captured",
    Abandoned => "abandoned",
    Liberated => "liberated",
});

text_enum!(SiegeKind {
    Province => "province",
    Homeland => "homeland",
});

text_enum!(SiegeStatus {
    Siege => "siege",
    Occupied => "occupied",
    Captured => "captured",
    Relieved => "relieved",
    Liberated => "liberated",
    Lifted => "lifted",
});

text_enum!(KingdomRole {
    Ruler => "ruler",
    Governor => "governor",
    Member => "member",
});

text_enum!(TreatyKind {
    WhitePeace => "white_peace",
    Cession => "cession",
    Vassalage => "vassalage",
});

/// A province is identified by its centre tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProvinceCoord {
    pub q: i32,
    pub r: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreatySide {
    Proposer,
    Target,
}

/// Treaty terms as sent by clients and stored with the treaty.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TreatyTerms {
    WhitePeace,
    Cession {
        /// Which side hands the provinces over.
        from: TreatySide,
        /// Province centres, as `(q, r)`.
        provinces: Vec<(i32, i32)>,
    },
    Vassalage {
        /// Which side becomes the vassal.
        vassal: TreatySide,
        tribute_percent: i32,
    },
}
