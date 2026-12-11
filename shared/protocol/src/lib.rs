//! Versioned wire protocol shared by the Axum API and the Bevy client.
//!
//! Database rows are never serialized directly. Routes map domain rows into
//! these DTOs so internal schema changes do not leak to clients.

pub mod auth;
pub mod completion;
pub mod economy;
pub mod error;
pub mod harvest;
pub mod military;
pub mod player;
pub mod presence;
pub mod profile;
pub mod social;
pub mod territory;
pub mod world;
pub mod world_state;

pub use auth::{AuthResponse, LoginRequest, RefreshRequest, RegisterRequest};
pub use completion::{
    AdjustTributeRequest, CombatHistoryEntryDto, CombatHistoryResponse, CombatRankingResponse,
    CombatStatsResponse, DefenceGrantRequest, DefenceRequestBody, IntelDto, KingdomCombatResponse,
    LiveClientMessage, LiveServerMessage, MirrorLinkResponse, PlayerTagDto, PoliciesResponse,
    PolicyDto, PolicyLogEntryDto, PolicyLogResponse, RankDto, SetPolicyRequest, SetVisionRequest,
    TributeEntryDto, TributeResponse, VisibleArmyDto, VisibleBuildingDto, VisibleSettlementDto,
    VisibleTileDto, VisionLevelDto, VisionResponse, WarReportEntryDto, WarReportResponse,
};
pub use economy::{
    BuildRequest, BuildingDto, BuildingsResponse, CancelConstructionResponse, CollectResponse,
    ConstructionQueueResponse, ConstructionResponse, DemolishResponse, EconomySnapshotResponse,
    PopulationDto, QueueItemDto, RelocateRequest, ResourceAmountsDto,
};
pub use error::{ApiError, ApiErrorBody, FieldError};
pub use military::{
    ArmiesResponse, ArmyDto, BattleDto, BattleRole, BattlesResponse, CoordDto, DisbandResponse,
    MergeArmyRequest, MoveArmyRequest, MoveArmyResponse, TrainRequest, TrainingBatchDto,
    TrainingResponse,
};
pub use player::PlayerProfile;
pub use social::{
    AllianceDto, AllianceProposalDto, AlliancesResponse, ChatChannelDto, ChatMessageDto,
    DissolveResponse, LeaderboardEntryDto, LeaderboardResponse, MessagesResponse,
    PostMessageRequest, ProposeAllianceRequest, ReportRequest,
};
pub use territory::{
    ClaimTileRequest, ClaimTileResponse, FoundSettlementRequest, FoundSettlementResponse,
    ResourceInventoryResponse, ResourceStockDto, SettlementDto, TerritoryResponse,
};
pub use world::{ChunkBatchResponse, ChunkResponse, TileDto, WorldInfoResponse};
pub use world_state::{
    AbandonRequest, AppointGovernorRequest, ChronicleEntryDto, ChronicleResponse,
    CreateKingdomRequest, DeclareWarRequest, HomelandDto, InviteRequest, KingdomDto, MemberDto,
    OverlordDto, OwnerCountDto, ProposeTreatyRequest, ProvinceDto, ProvincesResponse, SiegeDto,
    SiegesResponse, StartSiegeRequest, TreatiesResponse, TreatyDto, WarDto, WarsResponse,
};
