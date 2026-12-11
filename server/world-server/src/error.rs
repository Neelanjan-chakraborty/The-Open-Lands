use thiserror::Error;

#[derive(Debug, Error)]
pub enum WorldError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("invalid world configuration: {0}")]
    Config(#[from] tol_config::ConfigError),
    #[error("world chunk ({x}, {y}) is outside the world bounds")]
    ChunkOutOfBounds { x: i32, y: i32 },
    #[error("tile ({q}, {r}) is outside the world bounds")]
    TileOutOfBounds { q: i32, r: i32 },
    #[error("invalid terrain code {0}")]
    InvalidTerrain(i16),
    #[error("invalid resource code {0}")]
    InvalidResource(i16),
    #[error("invalid richness {0}")]
    InvalidRichness(i16),
}

/// Gameplay rejections from settlement founding and territory claiming.
#[derive(Debug, Error)]
pub enum TerritoryError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    World(#[from] WorldError),
    #[error("you already have a settlement")]
    AlreadySettled,
    #[error("settlement not found")]
    SettlementNotFound,
    #[error("no valid settlement location is available")]
    InvalidLocation,
    #[error("settlements cannot be founded on water")]
    Water,
    #[error("that tile is already occupied")]
    Occupied,
    #[error("too close to another settlement")]
    TooClose,
    #[error("starting territory overlaps another player's territory")]
    TerritoryOverlap,
    #[error("that territory is protected")]
    Protected,
    #[error("that tile is already owned")]
    AlreadyOwned,
    #[error("the tile is not connected to your supply network")]
    NoSupplyConnection,
    #[error("the tile is too far from your supply network")]
    TooFarFromSupply,
    #[error("not enough gold")]
    InsufficientGold,
    #[error("that province is occupied by an enemy")]
    UnderOccupation,
    #[error("your kingdom's policy restricts expansion to governors")]
    PolicyForbids,
    #[error("a hive needs at least {0} free tiles in reach")]
    HiveTooSmall(usize),
}

/// Gameplay rejections from the economy and construction commands.
#[derive(Debug, Error)]
pub enum EconomyError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("settlement not found")]
    SettlementNotFound,
    #[error("invalid location")]
    InvalidLocation,
    #[error("you do not own that tile")]
    TileNotOwned,
    #[error("buildings cannot be placed on water")]
    Water,
    #[error("that tile is occupied")]
    TileOccupied,
    #[error("trees, rock or bog are in the way")]
    Obstructed,
    #[error("buildings need an empty tile between them")]
    TooClose,
    #[error("that cannot be harvested")]
    NotHarvestable,
    #[error("it has not grown back yet")]
    Depleted,
    #[error("your storage for that resource is full")]
    StorageFull,
    #[error("building not found")]
    BuildingNotFound,
    #[error("your homeland is permanent and cannot be relocated")]
    HomelandFixed,
    #[error("relocation is only available once, during refuge")]
    RelocationUnavailable,
    #[error("outposts can only be built on frontier land, never a homeland")]
    OutpostNeedsFrontier,
    #[error("outposts need resource-bearing land")]
    OutpostNoResource,
    #[error("outposts must be built further from your capital")]
    OutpostTooClose,
    #[error("you have reached your outpost limit")]
    OutpostLimit,
    #[error("that building has construction in progress")]
    BuildingBusy,
    #[error("that upgrade is already queued")]
    AlreadyQueued,
    #[error("that building is not damaged")]
    NotDamaged,
    #[error("construction item not found")]
    QueueItemNotFound,
    #[error("construction item can no longer be cancelled")]
    QueueItemNotCancellable,
    #[error(transparent)]
    Rejected(#[from] tol_core::economy::EconomyRejection),
    #[error("corrupt economy state: {0}")]
    Corrupt(&'static str),
}

/// Gameplay rejections from recruitment, movement, and battle queries.
#[derive(Debug, Error)]
pub enum MilitaryError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Economy(#[from] EconomyError),
    #[error(transparent)]
    Conquest(#[from] ConquestError),
    #[error("you are not at war with the owner of that land")]
    NoWar,
    #[error("army not found")]
    ArmyNotFound,
    #[error("army is already moving")]
    ArmyNotIdle,
    #[error("army is not ready for new orders yet")]
    ArmyNotReady,
    #[error("army must be at your settlement")]
    ArmyNotAtSettlement,
    #[error("troop counts must be positive and within the order limit")]
    InvalidTroops,
    #[error("not enough army supply capacity")]
    SupplyExceeded,
    #[error("troops are trained in buildings: build a barracks, archery range or stable first")]
    NeedsTrainingBuilding,
    #[error("the training queue is full")]
    TrainingQueueFull,
    #[error("training batch not found")]
    TrainingBatchNotFound,
    #[error("armies must both be yours, idle and on the same tile to merge")]
    CannotMerge,
    #[error("destination is outside the world")]
    InvalidDestination,
    #[error("destination is impassable")]
    Impassable,
    #[error("no route to the destination within range")]
    Unreachable,
    #[error("army is already there")]
    SameTile,
    #[error("that territory is protected")]
    Protected,
    #[error("battle not found")]
    BattleNotFound,
    #[error("you are not in a live battle")]
    NoLiveBattle,
    #[error("you are sending orders too quickly")]
    OrderRateLimited,
    #[error("that order is not allowed: {0}")]
    OrderRejected(String),
    #[error("corrupt military state: {0}")]
    Corrupt(&'static str),
}

/// Rejections from provinces, sieges, abandonment, and homeland rules.
#[derive(Debug, Error)]
pub enum ConquestError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Economy(#[from] EconomyError),
    #[error("you have no settlement")]
    NoSettlement,
    #[error("that is not a province centre inside the world")]
    InvalidProvince,
    #[error("there is nothing to besiege in that province")]
    NothingToSiege,
    #[error("several rivals hold land there; name a target")]
    AmbiguousTarget,
    #[error("you cannot besiege your own kingdom")]
    SameKingdom,
    #[error("you are not at war with that player")]
    NoWar,
    #[error("scout the province first (intel is stale or missing)")]
    NoIntel,
    #[error("you need an idle army in the province")]
    NoArmyPresent,
    #[error("that land is protected")]
    TargetProtected,
    #[error("that homeland is recovering from an occupation")]
    HomelandShielded,
    #[error("you occupied that homeland too recently")]
    HomelandCooldown,
    #[error("that land is already under siege")]
    AlreadyUnderSiege,
    #[error("you do not own that tile")]
    TileNotOwned,
    #[error("homeland tiles cannot be abandoned or transferred")]
    HomelandTile,
    #[error("the tile has buildings or construction; clear them first")]
    TileInUse,
    #[error("the settlement tile cannot be abandoned")]
    SettlementTile,
    #[error("tile is outside the world")]
    OutOfBounds,
    #[error("province not found")]
    ProvinceNotFound,
    #[error("siege not found")]
    SiegeNotFound,
    #[error("corrupt territory state: {0}")]
    Corrupt(&'static str),
}

/// Rejections from kingdoms, wars, and treaties.
#[derive(Debug, Error)]
pub enum KingdomError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("you have no settlement")]
    NoSettlement,
    #[error("you already belong to a kingdom")]
    AlreadyInKingdom,
    #[error("you do not belong to a kingdom")]
    NotInKingdom,
    #[error("only the ruler can do that")]
    NotRuler,
    #[error("kingdom names are 3-32 letters, digits, spaces, - or '")]
    NameInvalid,
    #[error("that kingdom name is taken")]
    NameTaken,
    #[error("your account is too new for that role")]
    AccountTooNew,
    #[error("the kingdom is full")]
    KingdomFull,
    #[error("you have no invitation to that kingdom")]
    NoInvite,
    #[error("player not found")]
    PlayerNotFound,
    #[error("that player already belongs to a kingdom")]
    PlayerUnavailable,
    #[error("you cannot target yourself or your own kingdom")]
    SelfTarget,
    #[error("kingdom not found")]
    KingdomNotFound,
    #[error("a truce protects that rival for now")]
    TruceActive,
    #[error("you are already fighting the maximum number of wars")]
    TooManyWars,
    #[error("that rival is too far away to fight")]
    TooFar,
    #[error("that war would be unfair: your armies are far stronger")]
    Unfair,
    #[error("that rival is under beginner protection")]
    TargetProtected,
    #[error("vassals and overlords cannot fight each other")]
    Vassalage,
    #[error("allies cannot declare war on each other")]
    Allied,
    #[error("you broke a pact with them too recently")]
    Backstab,
    #[error("war not found")]
    WarNotFound,
    #[error("that war is no longer active")]
    WarNotActive,
    #[error("treaty not found")]
    TreatyNotFound,
    #[error("that treaty is no longer pending")]
    TreatyNotPending,
    #[error("only the other side can answer a treaty")]
    NotTreatyTarget,
    #[error("invalid treaty: {0}")]
    InvalidTreaty(&'static str),
    #[error("that side ceded land too recently")]
    CessionCooldown,
    #[error("province not found")]
    ProvinceNotFound,
    #[error("the kingdom has collapsed")]
    Collapsed,
    #[error("your kingdom's policy does not allow that")]
    PolicyForbids,
    #[error("policy rejected: {0}")]
    PolicyInvalid(&'static str),
    #[error("corrupt political state: {0}")]
    Corrupt(&'static str),
}

/// Rejections from chat, alliances, and leaderboards.
#[derive(Debug, Error)]
pub enum SocialError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("you have no settlement")]
    NoSettlement,
    #[error("player not found")]
    PlayerNotFound,
    #[error("you cannot target yourself or your own kingdom")]
    SelfTarget,
    #[error("only a kingdom's ruler (or a lone player) can do that")]
    NotLeader,
    #[error("the other side is not led by that player; address their ruler")]
    TargetNotLeader,
    #[error("an oathbreaker cannot make pacts for now")]
    Oathbreaker,
    #[error("alliance terms are outside the allowed range")]
    TermInvalid,
    #[error("the tribute must be positive, equal for both sides, and within the cap")]
    TributeInvalid,
    #[error("that side already has the maximum number of alliances")]
    TooManyAlliances,
    #[error("an alliance cannot be formed while at war or under truce")]
    WarBetween,
    #[error("you already have a pact with that side")]
    AlreadyAllied,
    #[error("proposal not found")]
    ProposalNotFound,
    #[error("that proposal is no longer pending")]
    ProposalNotPending,
    #[error("only the invited leader can answer")]
    NotProposalTarget,
    #[error("not enough resources for the tribute")]
    InsufficientResources,
    #[error("alliance not found")]
    AllianceNotFound,
    #[error("you are not a party to that alliance")]
    NotAllianceParty,
    #[error("messages are 1 to the configured limit of plain characters")]
    ChatBodyInvalid,
    #[error("you are sending messages too quickly")]
    ChatRateLimited,
    #[error("you are muted")]
    ChatMuted,
    #[error("you cannot use that channel")]
    ChatForbidden,
    #[error("message not found")]
    MessageNotFound,
    #[error("wait for them to answer your first message")]
    DmAwaitingAccept,
    #[error("that conversation is blocked")]
    DmBlocked,
    #[error("you blocked that conversation; unblock it first")]
    DmYouBlocked,
    #[error("there is no message request from that player")]
    DmNoRequest,
    #[error("you already reported that message")]
    AlreadyReported,
    #[error("corrupt social state: {0}")]
    Corrupt(&'static str),
}

/// Rejections from vision sharing and joint defence.
#[derive(Debug, Error)]
pub enum AllyError {
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("alliance not found or no longer active")]
    AllianceNotFound,
    #[error("you are not a party to that alliance")]
    NotAllianceParty,
    #[error("you do not own that tile")]
    TileNotOwned,
    #[error("you have no settlement")]
    NoSettlement,
    #[error("view radius must be between 1 and 12")]
    BadRadius,
}
