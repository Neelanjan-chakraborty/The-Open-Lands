//! Wire types for chat, alliances and leaderboards.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tol_model::PlayerId;
use uuid::Uuid;

use crate::economy::ResourceAmountsDto;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatChannelDto {
    Global,
    Kingdom,
    Direct { player_id: PlayerId },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PostMessageRequest {
    pub channel: ChatChannelDto,
    pub body: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessageDto {
    pub id: i64,
    pub channel: String,
    pub kind: String,
    pub sender_player_id: Uuid,
    pub recipient_player_id: Option<Uuid>,
    pub body: String,
    /// For alliance proposals and responses: the proposal or alliance id.
    pub ref_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    /// The sender's display name (filled when listing messages).
    #[serde(default)]
    pub sender_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MessagesResponse {
    pub messages: Vec<ChatMessageDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportRequest {
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProposeAllianceRequest {
    pub target_player_id: PlayerId,
    /// What *each* side locks in escrow.
    pub tribute: ResourceAmountsDto,
    pub term_hours: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllianceProposalDto {
    pub id: Uuid,
    pub proposer_player_id: Uuid,
    pub target_player_id: Uuid,
    pub tribute: ResourceAmountsDto,
    pub term_hours: i32,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AllianceDto {
    pub id: Uuid,
    pub a_player_id: Uuid,
    pub b_player_id: Uuid,
    pub a_kingdom_id: Option<Uuid>,
    pub b_kingdom_id: Option<Uuid>,
    pub tribute: ResourceAmountsDto,
    pub formed_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub status: String,
    pub dissolve_requested_by: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlliancesResponse {
    pub alliances: Vec<AllianceDto>,
    pub proposals: Vec<AllianceProposalDto>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DissolveResponse {
    pub dissolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaderboardEntryDto {
    pub rank: i64,
    pub player_id: Uuid,
    pub name: String,
    pub score: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaderboardResponse {
    pub board: String,
    pub entries: Vec<LeaderboardEntryDto>,
    pub me: Option<LeaderboardEntryDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_channels_use_tagged_json() {
        let channel: ChatChannelDto = serde_json::from_str(r#"{"type":"kingdom"}"#).unwrap();
        assert_eq!(channel, ChatChannelDto::Kingdom);
        assert!(serde_json::from_str::<ChatChannelDto>(r#"{"type":"secret"}"#).is_err());
    }
}

/// One direct-message conversation, as the reader sees it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DmThreadDto {
    pub player_id: Uuid,
    pub name: String,
    pub avatar: i16,
    /// `pending`, `accepted` or `blocked`.
    pub status: String,
    /// I started the conversation (a pending one waits for them to answer).
    pub started_by_me: bool,
    pub blocked_by_me: bool,
    pub last_body: Option<String>,
    pub last_at: Option<DateTime<Utc>>,
    /// Messages from them that I have not read.
    pub unread: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DmThreadsResponse {
    pub threads: Vec<DmThreadDto>,
}
