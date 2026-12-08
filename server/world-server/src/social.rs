//! Chat, alliances between sides, and leaderboards.
//!
//! Alliances are agreed through chat and backed by an *equal* tribute that
//! both leaders lock in escrow. The rules are built so the escrow cannot be
//! used as a loophole: it is capped, it is refunded in full on a clean end,
//! breaking a pact destroys part of the breaker's tribute (so moving wealth
//! between alt accounts always loses value), and a breaker is barred from
//! new pacts and from attacking the betrayed side for a while.

use chrono::{DateTime, TimeDelta, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_config::ResourceCost;
use tol_model::{PlayerId, ResourceKind};
use uuid::Uuid;

use crate::{SocialError, WorldService, chronicle::Entry};

macro_rules! ranked {
    ($scores:literal, $tail:literal) => {
        concat!(
            "WITH scores AS (", $scores, "), ranked AS (",
            "SELECT RANK() OVER (ORDER BY s.score DESC) AS rank, s.player_id, p.display_name AS name, s.score ",
            "FROM scores s JOIN players p ON p.id = s.player_id) ",
            "SELECT rank, player_id, name, score FROM ranked WHERE score > 0 ", $tail
        )
    };
}

macro_rules! territory_board {
    ($tail:literal) => {
        ranked!(
            "SELECT owner_player_id AS player_id, count(*)::bigint AS score FROM world_tiles \
             WHERE world_id = $1 AND owner_player_id IS NOT NULL AND $2 = $2 AND $3 = $3 \
             GROUP BY owner_player_id",
            $tail
        )
    };
}

macro_rules! economy_board {
    ($tail:literal) => {
        ranked!(
            "SELECT s.player_id, (s.level * 500 + COALESCE(SUM(b.level), 0) * 100)::bigint AS score \
             FROM settlements s LEFT JOIN buildings b ON b.player_id = s.player_id \
             WHERE s.world_id = $1 AND $2 = $2 AND $3 = $3 GROUP BY s.player_id, s.level",
            $tail
        )
    };
}

macro_rules! combat_board {
    ($tail:literal) => {
        ranked!(
            "SELECT player_id, (count(*) * $2)::bigint AS score FROM ( \
               SELECT CASE WHEN attacker_wins THEN attacker_player_id ELSE defender_player_id END AS player_id, \
                      CASE WHEN attacker_wins THEN defender_player_id ELSE attacker_player_id END AS opponent, \
                      row_number() OVER (PARTITION BY \
                        CASE WHEN attacker_wins THEN attacker_player_id ELSE defender_player_id END, \
                        CASE WHEN attacker_wins THEN defender_player_id ELSE attacker_player_id END, \
                        date_trunc('day', occurred_at) ORDER BY occurred_at, id) AS nth \
               FROM battles WHERE world_id = $1 AND occurred_at > $3 \
                 AND defender_player_id IS NOT NULL AND attacker_player_id <> defender_player_id \
             ) wins WHERE nth <= $5 AND player_id IS NOT NULL GROUP BY player_id",
            $tail
        )
    };
}

// ------------------------------------------------------------------ chat

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTarget {
    Global,
    Kingdom,
    Direct(Uuid),
}

#[derive(Debug, Clone, FromRow)]
pub struct ChatRow {
    pub id: i64,
    pub channel: String,
    pub kind: String,
    pub sender_player_id: Uuid,
    pub recipient_player_id: Option<Uuid>,
    pub body: String,
    pub ref_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    #[sqlx(default)]
    pub sender_name: Option<String>,
}

const CHAT_COLUMNS: &str =
    "id, channel, kind, sender_player_id, recipient_player_id, body, ref_id, created_at";
const _: &str = CHAT_COLUMNS;

fn dm_channel(a: Uuid, b: Uuid) -> String {
    let (low, high) = if a < b { (a, b) } else { (b, a) };
    format!("dm:{low}:{high}")
}

impl WorldService {
    async fn channel_for(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        who: Uuid,
        target: &ChatTarget,
    ) -> Result<(String, Option<Uuid>, Option<Uuid>), SocialError> {
        match target {
            ChatTarget::Global => Ok(("global".to_string(), None, None)),
            ChatTarget::Kingdom => {
                let kingdom = Self::kingdom_of(tx, who)
                    .await?
                    .ok_or(SocialError::ChatForbidden)?;
                Ok((format!("kingdom:{kingdom}"), None, Some(kingdom)))
            }
            ChatTarget::Direct(other) => {
                if *other == who {
                    return Err(SocialError::SelfTarget);
                }
                let exists: Option<(Uuid,)> =
                    sqlx::query_as("SELECT id FROM players WHERE id = $1 AND world_id = $2")
                        .bind(other)
                        .bind(self.record().id)
                        .fetch_optional(&mut **tx)
                        .await?;
                if exists.is_none() {
                    return Err(SocialError::PlayerNotFound);
                }
                Ok((dm_channel(who, *other), Some(*other), None))
            }
        }
    }

    pub async fn post_message(
        &self,
        sender: PlayerId,
        target: ChatTarget,
        body: &str,
    ) -> Result<ChatRow, SocialError> {
        let config = &self.economy().social;
        let now = self.now();
        let sender = sender.as_uuid();
        let body = body.trim();
        let lowered = body.to_lowercase();
        if body.is_empty()
            || body.chars().count() > config.chat_max_len
            || body.chars().any(char::is_control)
            || config
                .chat_banned_words
                .iter()
                .any(|word| !word.is_empty() && lowered.contains(&word.to_lowercase()))
        {
            return Err(SocialError::ChatBodyInvalid);
        }

        let mut tx = self.pool().begin().await?;
        // Serialize a sender's messages so the rate limit cannot be raced.
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(format!("chat:{sender}"))
            .execute(&mut *tx)
            .await?;
        let muted: Option<(DateTime<Utc>,)> =
            sqlx::query_as("SELECT until FROM chat_mutes WHERE player_id = $1")
                .bind(sender)
                .fetch_optional(&mut *tx)
                .await?;
        if muted.is_some_and(|(until,)| until > now) {
            return Err(SocialError::ChatMuted);
        }
        let (recent,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM chat_messages WHERE sender_player_id = $1 AND created_at > $2",
        )
        .bind(sender)
        .bind(now - TimeDelta::seconds(config.chat_rate_window_seconds))
        .fetch_one(&mut *tx)
        .await?;
        if recent >= config.chat_rate_messages {
            return Err(SocialError::ChatRateLimited);
        }
        let (channel, recipient, kingdom) = self.channel_for(&mut tx, sender, &target).await?;
        if let ChatTarget::Direct(other) = &target {
            self.dm_gate(&mut tx, sender, *other, &channel, now).await?;
        }
        let row = self
            .insert_chat(
                &mut tx, &channel, "text", sender, recipient, kingdom, body, None, now,
            )
            .await?;
        tx.commit().await?;
        Ok(row)
    }

    #[allow(clippy::too_many_arguments)]
    async fn insert_chat(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        channel: &str,
        kind: &str,
        sender: Uuid,
        recipient: Option<Uuid>,
        kingdom: Option<Uuid>,
        body: &str,
        reference: Option<Uuid>,
        at: DateTime<Utc>,
    ) -> Result<ChatRow, sqlx::Error> {
        sqlx::query_as::<_, ChatRow>(
            "INSERT INTO chat_messages (world_id, channel, kind, sender_player_id, \
             recipient_player_id, kingdom_id, body, ref_id, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) \
             RETURNING id, channel, kind, sender_player_id, recipient_player_id, body, ref_id, created_at",
        )
        .bind(self.record().id)
        .bind(channel)
        .bind(kind)
        .bind(sender)
        .bind(recipient)
        .bind(kingdom)
        .bind(body)
        .bind(reference)
        .bind(at)
        .fetch_one(&mut **tx)
        .await
    }

    /// Messages of one channel, oldest first. Only a channel's participants can read it.
    pub async fn messages(
        &self,
        viewer: PlayerId,
        target: ChatTarget,
        after: Option<i64>,
        limit: i64,
    ) -> Result<Vec<ChatRow>, SocialError> {
        let mut tx = self.pool().begin().await?;
        let (channel, ..) = self.channel_for(&mut tx, viewer.as_uuid(), &target).await?;
        let mut rows = sqlx::query_as::<_, ChatRow>(
            "SELECT m.id, m.channel, m.kind, m.sender_player_id, m.recipient_player_id, m.body, m.ref_id, \
                    m.created_at, p.display_name AS sender_name \
             FROM chat_messages m LEFT JOIN players p ON p.id = m.sender_player_id \
             WHERE m.world_id = $1 AND m.channel = $2 AND ($3::bigint IS NULL OR m.id > $3) \
             ORDER BY m.id DESC LIMIT $4",
        )
        .bind(self.record().id)
        .bind(&channel)
        .bind(after)
        .bind(limit.clamp(1, 100))
        .fetch_all(&mut *tx)
        .await?;
        rows.reverse();
        if let (ChatTarget::Direct(other), Some(last)) = (&target, rows.last()) {
            self.mark_dm_read(viewer.as_uuid(), *other, last.id).await?;
        }
        Ok(rows)
    }

    /// Moderation hook: silence a player. Used by auto-moderation and by tools.
    pub async fn mute_player(
        &self,
        player: Uuid,
        minutes: i64,
        reason: &str,
    ) -> Result<(), sqlx::Error> {
        let now = self.now();
        sqlx::query(
            "INSERT INTO chat_mutes (player_id, until, reason, created_at) VALUES ($1, $2, $3, $4) \
             ON CONFLICT (player_id) DO UPDATE SET until = GREATEST(chat_mutes.until, EXCLUDED.until), \
             reason = EXCLUDED.reason",
        )
        .bind(player)
        .bind(now + TimeDelta::minutes(minutes))
        .bind(reason)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    pub async fn report_message(
        &self,
        reporter: PlayerId,
        message_id: i64,
        reason: &str,
    ) -> Result<(), SocialError> {
        let config = &self.economy().social;
        let now = self.now();
        let reporter = reporter.as_uuid();
        let mut tx = self.pool().begin().await?;
        let message: Option<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT sender_player_id, channel, recipient_player_id FROM chat_messages \
             WHERE id = $1 AND world_id = $2",
        )
        .bind(message_id)
        .bind(self.record().id)
        .fetch_optional(&mut *tx)
        .await?;
        let (sender, channel, recipient) = message.ok_or(SocialError::MessageNotFound)?;
        let kingdom = Self::kingdom_of(&mut tx, reporter).await?;
        let visible = channel == "global"
            || kingdom.is_some_and(|k| channel == format!("kingdom:{k}"))
            || (channel.starts_with("dm:") && (recipient == Some(reporter) || sender == reporter));
        if !visible || sender == reporter {
            return Err(SocialError::MessageNotFound);
        }
        let inserted = sqlx::query(
            "INSERT INTO chat_reports (message_id, reporter_player_id, reason, created_at) \
             VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
        )
        .bind(message_id)
        .bind(reporter)
        .bind(reason.chars().take(200).collect::<String>())
        .bind(now)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if inserted == 0 {
            return Err(SocialError::AlreadyReported);
        }
        let (reporters,): (i64,) = sqlx::query_as(
            "SELECT count(DISTINCT r.reporter_player_id) FROM chat_reports r \
             JOIN chat_messages m ON m.id = r.message_id \
             WHERE m.sender_player_id = $1 AND r.created_at > $2",
        )
        .bind(sender)
        .bind(now - TimeDelta::hours(1))
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        if reporters >= config.report_mute_threshold {
            self.mute_player(
                sender,
                config.mute_minutes,
                "auto: reported by several players",
            )
            .await?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ alliances

    pub(crate) async fn allied(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        a: Uuid,
        b: Uuid,
        at: DateTime<Utc>,
    ) -> Result<bool, sqlx::Error> {
        let (allied,): (bool,) = sqlx::query_as("SELECT allied_players($1, $2, $3)")
            .bind(a)
            .bind(b)
            .bind(at)
            .fetch_one(&mut **tx)
            .await?;
        Ok(allied)
    }

    async fn lock_resources(
        tx: &mut Transaction<'static, Postgres>,
        players: &[Uuid],
    ) -> Result<(), sqlx::Error> {
        let mut sorted = players.to_vec();
        sorted.sort();
        sorted.dedup();
        sqlx::query(
            "SELECT 1 FROM player_resources WHERE player_id = ANY($1) \
             ORDER BY player_id, resource FOR UPDATE",
        )
        .bind(&sorted)
        .fetch_all(&mut **tx)
        .await?;
        Ok(())
    }

    /// Take `cost` from `player` if they can afford all of it; `false` otherwise.
    async fn debit(
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        cost: &ResourceCost,
    ) -> Result<bool, sqlx::Error> {
        let rows: Vec<(i16, i64)> =
            sqlx::query_as("SELECT resource, amount FROM player_resources WHERE player_id = $1")
                .bind(player)
                .fetch_all(&mut **tx)
                .await?;
        for kind in ResourceKind::ALL {
            let have = rows
                .iter()
                .find(|(resource, _)| *resource == kind.code())
                .map_or(0, |(_, amount)| *amount);
            if have < cost.get(kind) {
                return Ok(false);
            }
        }
        for kind in ResourceKind::ALL {
            let amount = cost.get(kind);
            if amount > 0 {
                sqlx::query(
                    "UPDATE player_resources SET amount = amount - $3 \
                     WHERE player_id = $1 AND resource = $2",
                )
                .bind(player)
                .bind(kind.code())
                .bind(amount)
                .execute(&mut **tx)
                .await?;
            }
        }
        Ok(true)
    }

    fn tribute_ok(&self, tribute: &ResourceCost) -> bool {
        let cap = self.economy().social.alliance_max_tribute_per_resource;
        let values = ResourceKind::ALL.map(|kind| tribute.get(kind));
        values.iter().all(|value| (0..=cap).contains(value)) && values.iter().sum::<i64>() > 0
    }

    pub async fn propose_alliance(
        &self,
        proposer: PlayerId,
        target: PlayerId,
        tribute: ResourceCost,
        term_hours: i64,
    ) -> Result<AllianceProposalRow, SocialError> {
        self.settle_alliances().await.ok();
        let config = &self.economy().social;
        let now = self.now();
        let (proposer, target) = (proposer.as_uuid(), target.as_uuid());
        if proposer == target {
            return Err(SocialError::SelfTarget);
        }
        if !(config.alliance_min_term_hours..=config.alliance_max_term_hours).contains(&term_hours)
        {
            return Err(SocialError::TermInvalid);
        }
        if !self.tribute_ok(&tribute) {
            return Err(SocialError::TributeInvalid);
        }
        let mut tx = self.pool().begin().await?;
        let (proposer_kingdom, proposer_leads) = Self::leader_of(&mut tx, proposer).await?;
        let (target_kingdom, target_leads) = Self::leader_of(&mut tx, target).await?;
        if !proposer_leads {
            return Err(SocialError::NotLeader);
        }
        if !target_leads {
            return Err(SocialError::TargetNotLeader);
        }
        if proposer_kingdom.is_some() && proposer_kingdom == target_kingdom {
            return Err(SocialError::SelfTarget);
        }
        for player in [proposer, target] {
            let home: Option<(Uuid,)> =
                sqlx::query_as("SELECT id FROM settlements WHERE player_id = $1")
                    .bind(player)
                    .fetch_optional(&mut *tx)
                    .await?;
            if home.is_none() {
                return Err(if player == proposer {
                    SocialError::NoSettlement
                } else {
                    SocialError::PlayerNotFound
                });
            }
        }
        Self::lock_resources(&mut tx, &[proposer, target]).await?;
        self.pact_rules(&mut tx, proposer, target, now).await?;

        if !Self::debit(&mut tx, proposer, &tribute).await? {
            return Err(SocialError::InsufficientResources);
        }
        let id = Uuid::now_v7();
        let inserted = sqlx::query(
            "INSERT INTO alliance_proposals (id, world_id, proposer_player_id, target_player_id, \
             proposer_kingdom_id, target_kingdom_id, tribute, term_hours, created_at, expires_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        )
        .bind(id)
        .bind(self.record().id)
        .bind(proposer)
        .bind(target)
        .bind(proposer_kingdom)
        .bind(target_kingdom)
        .bind(json!(tribute))
        .bind(i32::try_from(term_hours).unwrap_or(24))
        .bind(now)
        .bind(now + TimeDelta::hours(config.alliance_proposal_hours))
        .execute(&mut *tx)
        .await;
        if let Err(error) = inserted {
            return Err(
                if error
                    .as_database_error()
                    .and_then(|database| database.code())
                    .is_some_and(|code| code == "23505")
                {
                    SocialError::AlreadyAllied
                } else {
                    error.into()
                },
            );
        }
        let body = format!(
            "Alliance proposed for {term_hours} hours; each side pledges {} food, {} wood, {} stone, {} gold.",
            tribute.food, tribute.wood, tribute.stone, tribute.gold
        );
        self.insert_chat(
            &mut tx,
            &dm_channel(proposer, target),
            "alliance_proposal",
            proposer,
            Some(target),
            None,
            &body,
            Some(id),
            now,
        )
        .await?;
        let row = self.proposal_in(&mut tx, id).await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Rules shared by proposing and accepting a pact.
    async fn pact_rules(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        a: Uuid,
        b: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), SocialError> {
        let config = &self.economy().social;
        for player in [a, b] {
            let (until,): (Option<DateTime<Utc>>,) =
                sqlx::query_as("SELECT oathbreaker_until FROM players WHERE id = $1")
                    .bind(player)
                    .fetch_one(&mut **tx)
                    .await?;
            if until.is_some_and(|until| until > now) {
                return Err(SocialError::Oathbreaker);
            }
            let (count,): (i64,) = sqlx::query_as(
                "SELECT (SELECT count(*) FROM alliances WHERE world_id = $1 AND status = 'active' \
                    AND (war_side_has(a_player_id, a_kingdom_id, $2) OR war_side_has(b_player_id, b_kingdom_id, $2))) \
                  + (SELECT count(*) FROM alliance_proposals WHERE world_id = $1 AND status = 'pending' \
                    AND proposer_player_id = $2)",
            )
            .bind(self.record().id)
            .bind(player)
            .fetch_one(&mut **tx)
            .await?;
            if count >= config.alliance_max_per_side {
                return Err(SocialError::TooManyAlliances);
            }
        }
        let (at_war,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM wars WHERE world_id = $1 AND truce_until > $4 AND ( \
               (war_side_has(declarer_player_id, declarer_kingdom_id, $2) \
                AND war_side_has(target_player_id, target_kingdom_id, $3)) \
            OR (war_side_has(declarer_player_id, declarer_kingdom_id, $3) \
                AND war_side_has(target_player_id, target_kingdom_id, $2))))",
        )
        .bind(self.record().id)
        .bind(a)
        .bind(b)
        .bind(now)
        .fetch_one(&mut **tx)
        .await?;
        if at_war {
            return Err(SocialError::WarBetween);
        }
        if self.allied(tx, a, b, now).await? {
            return Err(SocialError::AlreadyAllied);
        }
        Ok(())
    }

    async fn proposal_in(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        id: Uuid,
    ) -> Result<AllianceProposalRow, SocialError> {
        sqlx::query_as::<_, AllianceProposalRow>(
            "SELECT id, proposer_player_id, target_player_id, proposer_kingdom_id, target_kingdom_id, \
             tribute, term_hours, status, created_at, expires_at, resolved_at \
             FROM alliance_proposals WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SocialError::ProposalNotFound)
    }

    pub async fn accept_alliance(
        &self,
        player: PlayerId,
        proposal_id: Uuid,
    ) -> Result<AllianceRow, SocialError> {
        self.settle_alliances().await.ok();
        let now = self.now();
        let player = player.as_uuid();
        let mut tx = self.pool().begin().await?;
        let proposal = sqlx::query_as::<_, AllianceProposalRow>(
            "SELECT id, proposer_player_id, target_player_id, proposer_kingdom_id, target_kingdom_id, \
             tribute, term_hours, status, created_at, expires_at, resolved_at \
             FROM alliance_proposals WHERE id = $1 FOR UPDATE",
        )
        .bind(proposal_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(SocialError::ProposalNotFound)?;
        if proposal.status != "pending" || proposal.expires_at <= now {
            return Err(SocialError::ProposalNotPending);
        }
        if proposal.target_player_id != player {
            return Err(SocialError::NotProposalTarget);
        }
        let tribute: ResourceCost = serde_json::from_value(proposal.tribute.clone())
            .map_err(|_| SocialError::Corrupt("unreadable tribute"))?;
        Self::lock_resources(&mut tx, &[proposal.proposer_player_id, player]).await?;
        // Re-validate: the world may have changed since the offer was made.
        let (_, leads) = Self::leader_of(&mut tx, player).await?;
        if !leads {
            return Err(SocialError::NotLeader);
        }
        let pending_others =
            sqlx::query("UPDATE alliance_proposals SET status = 'pending' WHERE id = $1")
                .bind(proposal_id)
                .execute(&mut *tx)
                .await?;
        let _ = pending_others;
        let mut check_tx_players = [proposal.proposer_player_id, player];
        check_tx_players.sort();
        self.pact_rules_for_accept(&mut tx, proposal.proposer_player_id, player, now)
            .await?;
        if !Self::debit(&mut tx, player, &tribute).await? {
            return Err(SocialError::InsufficientResources);
        }

        let alliance_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO alliances (id, world_id, a_player_id, b_player_id, a_kingdom_id, \
             b_kingdom_id, tribute, formed_at, ends_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(alliance_id)
        .bind(self.record().id)
        .bind(proposal.proposer_player_id)
        .bind(player)
        .bind(proposal.proposer_kingdom_id)
        .bind(proposal.target_kingdom_id)
        .bind(&proposal.tribute)
        .bind(now)
        .bind(now + TimeDelta::hours(i64::from(proposal.term_hours)))
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE alliance_proposals SET status = 'accepted', resolved_at = $2 WHERE id = $1",
        )
        .bind(proposal_id)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        self.insert_chat(
            &mut tx,
            &dm_channel(proposal.proposer_player_id, player),
            "alliance_response",
            player,
            Some(proposal.proposer_player_id),
            None,
            "Accepted. The alliance is sealed.",
            Some(alliance_id),
            now,
        )
        .await?;
        self.chronicle(
            &mut tx,
            Entry {
                kind: "alliance_formed",
                key: format!("alliance:{alliance_id}:formed"),
                actor: Some(proposal.proposer_player_id),
                actor_kingdom: proposal.proposer_kingdom_id,
                to: Some(player),
                to_kingdom: proposal.target_kingdom_id,
                payload: json!({ "alliance_id": alliance_id }),
                ..Entry::default()
            },
        )
        .await?;
        let row = self.alliance_in(&mut tx, alliance_id).await?;
        tx.commit().await?;
        Ok(row)
    }

    /// Accept-time check: like proposing, but the proposer's own pending offer
    /// does not count against the limit.
    async fn pact_rules_for_accept(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        proposer: Uuid,
        target: Uuid,
        now: DateTime<Utc>,
    ) -> Result<(), SocialError> {
        let config = &self.economy().social;
        for player in [proposer, target] {
            let (until,): (Option<DateTime<Utc>>,) =
                sqlx::query_as("SELECT oathbreaker_until FROM players WHERE id = $1")
                    .bind(player)
                    .fetch_one(&mut **tx)
                    .await?;
            if until.is_some_and(|until| until > now) {
                return Err(SocialError::Oathbreaker);
            }
            let (count,): (i64,) = sqlx::query_as(
                "SELECT count(*) FROM alliances WHERE world_id = $1 AND status = 'active' \
                 AND (war_side_has(a_player_id, a_kingdom_id, $2) OR war_side_has(b_player_id, b_kingdom_id, $2))",
            )
            .bind(self.record().id)
            .bind(player)
            .fetch_one(&mut **tx)
            .await?;
            if count >= config.alliance_max_per_side {
                return Err(SocialError::TooManyAlliances);
            }
        }
        let (at_war,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM wars WHERE world_id = $1 AND truce_until > $4 AND ( \
               (war_side_has(declarer_player_id, declarer_kingdom_id, $2) \
                AND war_side_has(target_player_id, target_kingdom_id, $3)) \
            OR (war_side_has(declarer_player_id, declarer_kingdom_id, $3) \
                AND war_side_has(target_player_id, target_kingdom_id, $2))))",
        )
        .bind(self.record().id)
        .bind(proposer)
        .bind(target)
        .bind(now)
        .fetch_one(&mut **tx)
        .await?;
        if at_war {
            return Err(SocialError::WarBetween);
        }
        if self.allied(tx, proposer, target, now).await? {
            return Err(SocialError::AlreadyAllied);
        }
        Ok(())
    }

    /// Decline (target) or cancel (proposer): the escrow comes back in full.
    pub async fn answer_proposal(
        &self,
        player: PlayerId,
        proposal_id: Uuid,
    ) -> Result<(), SocialError> {
        let now = self.now();
        let player = player.as_uuid();
        let mut tx = self.pool().begin().await?;
        let proposal = sqlx::query_as::<_, AllianceProposalRow>(
            "SELECT id, proposer_player_id, target_player_id, proposer_kingdom_id, target_kingdom_id, \
             tribute, term_hours, status, created_at, expires_at, resolved_at \
             FROM alliance_proposals WHERE id = $1 FOR UPDATE",
        )
        .bind(proposal_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(SocialError::ProposalNotFound)?;
        if player != proposal.proposer_player_id && player != proposal.target_player_id {
            return Err(SocialError::ProposalNotFound);
        }
        if proposal.status != "pending" {
            return Err(SocialError::ProposalNotPending);
        }
        let status = if player == proposal.proposer_player_id {
            "cancelled"
        } else {
            "declined"
        };
        self.refund_proposal(&mut tx, &proposal, status, now)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    async fn refund_proposal(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        proposal: &AllianceProposalRow,
        status: &str,
        now: DateTime<Utc>,
    ) -> Result<(), SocialError> {
        let tribute: ResourceCost = serde_json::from_value(proposal.tribute.clone())
            .map_err(|_| SocialError::Corrupt("unreadable tribute"))?;
        Self::lock_resources(tx, &[proposal.proposer_player_id]).await?;
        self.refund(
            tx,
            proposal.proposer_player_id,
            &tribute,
            "alliance offer returned",
        )
        .await?;
        sqlx::query("UPDATE alliance_proposals SET status = $2, resolved_at = $3 WHERE id = $1 AND status = 'pending'")
            .bind(proposal.id)
            .bind(status)
            .bind(now)
            .execute(&mut **tx)
            .await?;
        Ok(())
    }

    /// Expire stale offers and finished alliances, returning escrow to its owners.
    pub async fn settle_alliances(&self) -> Result<usize, SocialError> {
        let now = self.now();
        let mut settled = 0;
        let stale: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM alliance_proposals WHERE world_id = $1 AND status = 'pending' AND expires_at <= $2",
        )
        .bind(self.record().id)
        .bind(now)
        .fetch_all(self.pool())
        .await?;
        for (id,) in stale {
            let mut tx = self.pool().begin().await?;
            let proposal = sqlx::query_as::<_, AllianceProposalRow>(
                "SELECT id, proposer_player_id, target_player_id, proposer_kingdom_id, target_kingdom_id, \
                 tribute, term_hours, status, created_at, expires_at, resolved_at \
                 FROM alliance_proposals WHERE id = $1 AND status = 'pending' FOR UPDATE",
            )
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(proposal) = proposal {
                self.refund_proposal(&mut tx, &proposal, "expired", now)
                    .await?;
                settled += 1;
            }
            tx.commit().await?;
        }
        let ended: Vec<(Uuid,)> = sqlx::query_as(
            "SELECT id FROM alliances WHERE world_id = $1 AND status = 'active' AND ends_at <= $2",
        )
        .bind(self.record().id)
        .bind(now)
        .fetch_all(self.pool())
        .await?;
        for (id,) in ended {
            let mut tx = self.pool().begin().await?;
            let alliance = sqlx::query_as::<_, AllianceRow>(ALLIANCE_SELECT_LOCKED)
                .bind(id)
                .fetch_optional(&mut *tx)
                .await?;
            if let Some(alliance) = alliance
                && alliance.status == "active"
            {
                self.end_alliance(&mut tx, &alliance, "expired", None, now)
                    .await?;
                settled += 1;
            }
            tx.commit().await?;
        }
        Ok(settled)
    }

    /// Close an alliance. A clean end refunds both tributes; a break destroys
    /// part of the breaker's tribute and gives the rest to the other side.
    async fn end_alliance(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        alliance: &AllianceRow,
        status: &str,
        breaker: Option<Uuid>,
        now: DateTime<Utc>,
    ) -> Result<(), SocialError> {
        let config = &self.economy().social;
        let tribute: ResourceCost = serde_json::from_value(alliance.tribute.clone())
            .map_err(|_| SocialError::Corrupt("unreadable tribute"))?;
        Self::lock_resources(tx, &[alliance.a_player_id, alliance.b_player_id]).await?;
        match breaker {
            None => {
                self.refund(
                    tx,
                    alliance.a_player_id,
                    &tribute,
                    "alliance escrow returned",
                )
                .await?;
                self.refund(
                    tx,
                    alliance.b_player_id,
                    &tribute,
                    "alliance escrow returned",
                )
                .await?;
            }
            Some(breaker) => {
                let other = if breaker == alliance.a_player_id {
                    alliance.b_player_id
                } else {
                    alliance.a_player_id
                };
                let keep = 100 - config.alliance_break_burn_percent;
                self.refund(tx, other, &tribute, "alliance escrow returned")
                    .await?;
                self.refund(
                    tx,
                    other,
                    &tribute.scaled(keep, 100),
                    "share of a broken pact",
                )
                .await?;
                sqlx::query("UPDATE players SET oathbreaker_until = $2 WHERE id = $1")
                    .bind(breaker)
                    .bind(now + TimeDelta::days(config.oathbreaker_days))
                    .execute(&mut **tx)
                    .await?;
            }
        }
        sqlx::query("DELETE FROM vision_shares WHERE alliance_id = $1")
            .bind(alliance.id)
            .execute(&mut **tx)
            .await?;
        sqlx::query("DELETE FROM defence_grants WHERE alliance_id = $1")
            .bind(alliance.id)
            .execute(&mut **tx)
            .await?;
        self.recall_allied_armies(
            tx,
            [
                (alliance.a_player_id, alliance.a_kingdom_id),
                (alliance.b_player_id, alliance.b_kingdom_id),
            ],
        )
        .await?;
        sqlx::query(
            "UPDATE alliances SET status = $2, ended_at = $3, broken_by = $4 \
             WHERE id = $1 AND status = 'active'",
        )
        .bind(alliance.id)
        .bind(status)
        .bind(now)
        .bind(breaker)
        .execute(&mut **tx)
        .await?;
        self.chronicle(
            tx,
            Entry {
                kind: if breaker.is_some() {
                    "alliance_broken"
                } else {
                    "alliance_ended"
                },
                key: format!("alliance:{}:{status}", alliance.id),
                actor: Some(breaker.unwrap_or(alliance.a_player_id)),
                to: Some(if breaker == Some(alliance.a_player_id) {
                    alliance.b_player_id
                } else if breaker.is_some() {
                    alliance.a_player_id
                } else {
                    alliance.b_player_id
                }),
                payload: json!({ "alliance_id": alliance.id }),
                at: Some(now),
                ..Entry::default()
            },
        )
        .await?;
        Ok(())
    }

    async fn alliance_in(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        id: Uuid,
    ) -> Result<AllianceRow, SocialError> {
        sqlx::query_as::<_, AllianceRow>(
            "SELECT id, a_player_id, b_player_id, a_kingdom_id, b_kingdom_id, tribute, formed_at, \
             ends_at, status, ended_at, broken_by, dissolve_requested_by FROM alliances WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(SocialError::AllianceNotFound)
    }

    /// Leave a pact on purpose: costs part of your tribute and your standing.
    pub async fn break_alliance(&self, player: PlayerId, id: Uuid) -> Result<(), SocialError> {
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let alliance = sqlx::query_as::<_, AllianceRow>(ALLIANCE_SELECT_LOCKED)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(SocialError::AllianceNotFound)?;
        let player = player.as_uuid();
        if player != alliance.a_player_id && player != alliance.b_player_id {
            return Err(SocialError::NotAllianceParty);
        }
        if alliance.status != "active" || alliance.ends_at <= now {
            return Err(SocialError::AllianceNotFound);
        }
        self.end_alliance(&mut tx, &alliance, "broken", Some(player), now)
            .await?;
        tx.commit().await?;
        Ok(())
    }

    /// End a pact by mutual agreement: the first call asks, the other confirms.
    /// Returns `true` once the alliance is dissolved.
    pub async fn dissolve_alliance(&self, player: PlayerId, id: Uuid) -> Result<bool, SocialError> {
        let now = self.now();
        let mut tx = self.pool().begin().await?;
        let alliance = sqlx::query_as::<_, AllianceRow>(ALLIANCE_SELECT_LOCKED)
            .bind(id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(SocialError::AllianceNotFound)?;
        let player = player.as_uuid();
        if player != alliance.a_player_id && player != alliance.b_player_id {
            return Err(SocialError::NotAllianceParty);
        }
        if alliance.status != "active" {
            return Err(SocialError::AllianceNotFound);
        }
        let done = match alliance.dissolve_requested_by {
            Some(other) if other != player => {
                self.end_alliance(&mut tx, &alliance, "dissolved", None, now)
                    .await?;
                true
            }
            _ => {
                sqlx::query("UPDATE alliances SET dissolve_requested_by = $2 WHERE id = $1")
                    .bind(id)
                    .bind(player)
                    .execute(&mut *tx)
                    .await?;
                false
            }
        };
        tx.commit().await?;
        Ok(done)
    }

    pub async fn alliances_of(&self, player: PlayerId) -> Result<Vec<AllianceRow>, SocialError> {
        self.settle_alliances().await.ok();
        Ok(sqlx::query_as::<_, AllianceRow>(
            "SELECT id, a_player_id, b_player_id, a_kingdom_id, b_kingdom_id, tribute, formed_at, \
             ends_at, status, ended_at, broken_by, dissolve_requested_by FROM alliances \
             WHERE world_id = $1 AND (war_side_has(a_player_id, a_kingdom_id, $2) \
                OR war_side_has(b_player_id, b_kingdom_id, $2)) ORDER BY formed_at DESC LIMIT 20",
        )
        .bind(self.record().id)
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?)
    }

    pub async fn proposals_of(
        &self,
        player: PlayerId,
    ) -> Result<Vec<AllianceProposalRow>, SocialError> {
        self.settle_alliances().await.ok();
        Ok(sqlx::query_as::<_, AllianceProposalRow>(
            "SELECT id, proposer_player_id, target_player_id, proposer_kingdom_id, target_kingdom_id, \
             tribute, term_hours, status, created_at, expires_at, resolved_at FROM alliance_proposals \
             WHERE world_id = $1 AND (proposer_player_id = $2 OR target_player_id = $2) \
             ORDER BY created_at DESC LIMIT 20",
        )
        .bind(self.record().id)
        .bind(player.as_uuid())
        .fetch_all(self.pool())
        .await?)
    }

    // ----------------------------------------------------------- leaderboards

    /// Top scores plus the viewer's own rank. Scores are computed on demand
    /// from authoritative tables; scoring wins against the same opponent are
    /// capped per day so farming a friend (or an alt) earns nothing extra.
    pub async fn leaderboard(
        &self,
        board: Board,
        viewer: PlayerId,
        limit: i64,
    ) -> Result<(Vec<LeaderboardEntry>, Option<LeaderboardEntry>), SocialError> {
        let world = self.record().id;
        let config = &self.economy().social;
        let since = self.now() - TimeDelta::days(config.leaderboard_window_days);
        let (top, mine) = match board {
            Board::Territory => (
                sqlx::query_as::<_, LeaderboardEntry>(territory_board!(
                    "ORDER BY rank, player_id LIMIT $4"
                ))
                .bind(world)
                .bind(0_i64)
                .bind(since)
                .bind(limit.clamp(1, 100))
                .fetch_all(self.pool())
                .await?,
                sqlx::query_as::<_, LeaderboardEntry>(territory_board!("AND player_id = $4"))
                    .bind(world)
                    .bind(0_i64)
                    .bind(since)
                    .bind(viewer.as_uuid())
                    .fetch_optional(self.pool())
                    .await?,
            ),
            Board::Economy => (
                sqlx::query_as::<_, LeaderboardEntry>(economy_board!(
                    "ORDER BY rank, player_id LIMIT $4"
                ))
                .bind(world)
                .bind(0_i64)
                .bind(since)
                .bind(limit.clamp(1, 100))
                .fetch_all(self.pool())
                .await?,
                sqlx::query_as::<_, LeaderboardEntry>(economy_board!("AND player_id = $4"))
                    .bind(world)
                    .bind(0_i64)
                    .bind(since)
                    .bind(viewer.as_uuid())
                    .fetch_optional(self.pool())
                    .await?,
            ),
            Board::Combat => (
                sqlx::query_as::<_, LeaderboardEntry>(combat_board!(
                    "ORDER BY rank, player_id LIMIT $4"
                ))
                .bind(world)
                .bind(config.combat_points_per_win)
                .bind(since)
                .bind(limit.clamp(1, 100))
                .bind(config.combat_daily_pair_cap)
                .fetch_all(self.pool())
                .await?,
                sqlx::query_as::<_, LeaderboardEntry>(combat_board!("AND player_id = $4"))
                    .bind(world)
                    .bind(config.combat_points_per_win)
                    .bind(since)
                    .bind(viewer.as_uuid())
                    .bind(config.combat_daily_pair_cap)
                    .fetch_optional(self.pool())
                    .await?,
            ),
        };
        Ok((top, mine))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Board {
    Territory,
    Economy,
    Combat,
}

#[derive(Debug, Clone, FromRow)]
pub struct LeaderboardEntry {
    pub rank: i64,
    pub player_id: Uuid,
    pub name: String,
    pub score: i64,
}

pub(crate) const ALLIANCE_SELECT_LOCKED: &str = "SELECT id, a_player_id, b_player_id, a_kingdom_id, \
    b_kingdom_id, tribute, formed_at, ends_at, status, ended_at, broken_by, dissolve_requested_by \
    FROM alliances WHERE id = $1 FOR UPDATE";

#[derive(Debug, Clone, FromRow)]
pub struct AllianceProposalRow {
    pub id: Uuid,
    pub proposer_player_id: Uuid,
    pub target_player_id: Uuid,
    pub proposer_kingdom_id: Option<Uuid>,
    pub target_kingdom_id: Option<Uuid>,
    pub tribute: serde_json::Value,
    pub term_hours: i32,
    pub status: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, FromRow)]
pub struct AllianceRow {
    pub id: Uuid,
    pub a_player_id: Uuid,
    pub b_player_id: Uuid,
    pub a_kingdom_id: Option<Uuid>,
    pub b_kingdom_id: Option<Uuid>,
    pub tribute: serde_json::Value,
    pub formed_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub status: String,
    pub ended_at: Option<DateTime<Utc>>,
    pub broken_by: Option<Uuid>,
    pub dissolve_requested_by: Option<Uuid>,
}

// ------------------------------------------------------------------ direct messages

/// A conversation as the reader sees it.
#[derive(Debug, Clone)]
pub struct DmThreadRow {
    pub other: Uuid,
    pub other_name: String,
    pub avatar: i16,
    pub status: tol_core::dm::Status,
    /// I started it.
    pub started_by_me: bool,
    pub blocked_by_me: bool,
    pub last_body: Option<String>,
    pub last_at: Option<DateTime<Utc>>,
    /// Messages from the other side I have not read.
    pub unread: i64,
}

impl WorldService {
    /// Apply the direct-message rules for `sender` writing to `other`, creating or opening the conversation.
    async fn dm_gate(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        sender: Uuid,
        other: Uuid,
        channel: &str,
        now: DateTime<Utc>,
    ) -> Result<(), SocialError> {
        use tol_core::dm::{Refusal, Status, Thread, Verdict, gate};
        let (low, high) = if sender < other {
            (sender, other)
        } else {
            (other, sender)
        };
        let row: Option<(Uuid, String, Option<Uuid>)> = sqlx::query_as(
            "SELECT requested_by, status, blocked_by FROM dm_threads \
             WHERE player_low = $1 AND player_high = $2 FOR UPDATE",
        )
        .bind(low)
        .bind(high)
        .fetch_optional(&mut **tx)
        .await?;
        let thread = match row {
            None => None,
            Some((requested_by, status, blocked_by)) => {
                let (starter_messages,): (i64,) = sqlx::query_as(
                    "SELECT count(*) FROM chat_messages WHERE channel = $1 AND sender_player_id = $2",
                )
                .bind(channel)
                .bind(requested_by)
                .fetch_one(&mut **tx)
                .await?;
                Some(Thread {
                    status: Status::parse(&status).ok_or(SocialError::Corrupt("dm status"))?,
                    started_by_sender: requested_by == sender,
                    blocked_by_sender: blocked_by == Some(sender),
                    starter_messages,
                })
            }
        };
        match gate(thread) {
            Ok(Verdict::Start) => {
                sqlx::query(
                    "INSERT INTO dm_threads (world_id, player_low, player_high, requested_by, status, \
                                             created_at, updated_at) \
                     VALUES ($1, $2, $3, $4, 'pending', $5, $5)",
                )
                .bind(self.record().id)
                .bind(low)
                .bind(high)
                .bind(sender)
                .bind(now)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }
            Ok(Verdict::Allow) => Ok(()),
            Ok(Verdict::Accept) => {
                sqlx::query(
                    "UPDATE dm_threads SET status = 'accepted', updated_at = $3 \
                     WHERE player_low = $1 AND player_high = $2",
                )
                .bind(low)
                .bind(high)
                .bind(now)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }
            Err(Refusal::AwaitingAccept) => Err(SocialError::DmAwaitingAccept),
            Err(Refusal::Blocked) => Err(SocialError::DmBlocked),
            Err(Refusal::YouBlocked) => Err(SocialError::DmYouBlocked),
        }
    }

    /// My conversations, newest activity first, with the last message and what I have not read.
    pub async fn dm_threads(&self, player: PlayerId) -> Result<Vec<DmThreadRow>, SocialError> {
        let me = player.as_uuid();
        type Row = (
            Uuid,
            String,
            i16,
            String,
            Uuid,
            Option<Uuid>,
            Option<String>,
            Option<DateTime<Utc>>,
            i64,
        );
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT o.id, o.display_name, o.avatar, t.status, t.requested_by, t.blocked_by, \
                    last.body, last.created_at, \
                    (SELECT count(*) FROM chat_messages m \
                      WHERE m.channel = 'dm:' || t.player_low::text || ':' || t.player_high::text \
                        AND m.sender_player_id <> $1 \
                        AND m.id > CASE WHEN t.player_low = $1 THEN t.low_read ELSE t.high_read END) \
             FROM dm_threads t \
             JOIN players o ON o.id = CASE WHEN t.player_low = $1 THEN t.player_high ELSE t.player_low END \
             LEFT JOIN LATERAL ( \
                 SELECT body, created_at FROM chat_messages m \
                  WHERE m.channel = 'dm:' || t.player_low::text || ':' || t.player_high::text \
                  ORDER BY m.id DESC LIMIT 1) last ON TRUE \
             WHERE t.world_id = $2 AND (t.player_low = $1 OR t.player_high = $1) \
             ORDER BY COALESCE(last.created_at, t.created_at) DESC LIMIT 100",
        )
        .bind(me)
        .bind(self.record().id)
        .fetch_all(self.pool())
        .await?;
        rows.into_iter()
            .map(
                |(
                    other,
                    other_name,
                    avatar,
                    status,
                    requested_by,
                    blocked_by,
                    last_body,
                    last_at,
                    unread,
                )| {
                    Ok(DmThreadRow {
                        other,
                        other_name,
                        avatar,
                        status: tol_core::dm::Status::parse(&status)
                            .ok_or(SocialError::Corrupt("dm status"))?,
                        started_by_me: requested_by == me,
                        blocked_by_me: blocked_by == Some(me),
                        last_body,
                        last_at,
                        unread,
                    })
                },
            )
            .collect()
    }

    /// Accept a message request from `other` (a reply does the same).
    pub async fn accept_dm(&self, player: PlayerId, other: Uuid) -> Result<(), SocialError> {
        let me = player.as_uuid();
        let (low, high) = if me < other { (me, other) } else { (other, me) };
        let changed = sqlx::query(
            "UPDATE dm_threads SET status = 'accepted', updated_at = $4 \
             WHERE player_low = $1 AND player_high = $2 AND status = 'pending' AND requested_by <> $3",
        )
        .bind(low)
        .bind(high)
        .bind(me)
        .bind(self.now())
        .execute(self.pool())
        .await?
        .rows_affected();
        if changed == 0 {
            return Err(SocialError::DmNoRequest);
        }
        Ok(())
    }

    /// Block the conversation with `other` (nothing is delivered either way until it is unblocked).
    pub async fn block_dm(&self, player: PlayerId, other: Uuid) -> Result<(), SocialError> {
        let me = player.as_uuid();
        if me == other {
            return Err(SocialError::SelfTarget);
        }
        let (low, high) = if me < other { (me, other) } else { (other, me) };
        let exists: Option<(Uuid,)> =
            sqlx::query_as("SELECT id FROM players WHERE id = $1 AND world_id = $2")
                .bind(other)
                .bind(self.record().id)
                .fetch_optional(self.pool())
                .await?;
        if exists.is_none() {
            return Err(SocialError::PlayerNotFound);
        }
        let now = self.now();
        sqlx::query(
            "INSERT INTO dm_threads (world_id, player_low, player_high, requested_by, status, blocked_by, \
                                     created_at, updated_at) \
             VALUES ($1, $2, $3, $4, 'blocked', $4, $5, $5) \
             ON CONFLICT (player_low, player_high) DO UPDATE \
                SET status = 'blocked', blocked_by = $4, updated_at = $5",
        )
        .bind(self.record().id)
        .bind(low)
        .bind(high)
        .bind(me)
        .bind(now)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Lift my block: the conversation becomes an open one again if it was accepted before, else a fresh start.
    pub async fn unblock_dm(&self, player: PlayerId, other: Uuid) -> Result<(), SocialError> {
        let me = player.as_uuid();
        let (low, high) = if me < other { (me, other) } else { (other, me) };
        sqlx::query(
            "DELETE FROM dm_threads WHERE player_low = $1 AND player_high = $2 \
             AND status = 'blocked' AND blocked_by = $3",
        )
        .bind(low)
        .bind(high)
        .bind(me)
        .execute(self.pool())
        .await?;
        Ok(())
    }

    /// Note that `reader` has seen messages up to `last_id` in the conversation with `other`.
    async fn mark_dm_read(
        &self,
        reader: Uuid,
        other: Uuid,
        last_id: i64,
    ) -> Result<(), sqlx::Error> {
        let (low, high) = if reader < other {
            (reader, other)
        } else {
            (other, reader)
        };
        sqlx::query(
            "UPDATE dm_threads SET \
               low_read = CASE WHEN player_low = $3 THEN GREATEST(low_read, $4) ELSE low_read END, \
               high_read = CASE WHEN player_high = $3 THEN GREATEST(high_read, $4) ELSE high_read END \
             WHERE player_low = $1 AND player_high = $2",
        )
        .bind(low)
        .bind(high)
        .bind(reader)
        .bind(last_id)
        .execute(self.pool())
        .await?;
        Ok(())
    }
}
