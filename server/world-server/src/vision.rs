//! Server-authoritative vision, shared vision between allies, and joint
//! defence permissions.
//!
//! The server decides what each player may know and sends nothing else:
//! * **Own sight** comes from the settlement, armies, and owned tiles.
//! * **Allied vision** is opt-in per ally and ends with the alliance.
//!   `map` shares territory and allied army positions only; `full` also shares
//!   enemy units that the ally can currently see. A `map` share never reveals
//!   enemy units.
//! * **Intel** is a remembered scouting snapshot with an age.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{FromRow, Postgres, Transaction};
use tol_model::{AxialCoord, PlayerId, Troops};
use uuid::Uuid;

use crate::{AllyError, WorldService, chronicle::Entry};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisionLevel {
    Map,
    Full,
}

impl VisionLevel {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Full => "full",
        }
    }
}

#[derive(Debug, Clone)]
pub struct VisibleTile {
    pub q: i32,
    pub r: i32,
    pub owner: Option<Uuid>,
    pub tile_class: String,
    /// `own` or `allied`: where the sight came from.
    pub via: &'static str,
}

#[derive(Debug, Clone)]
pub struct VisibleArmy {
    pub id: Uuid,
    pub player_id: Uuid,
    pub q: i32,
    pub r: i32,
    pub status: String,
    pub troops: Troops,
    pub via: &'static str,
}

#[derive(Debug, Clone)]
pub struct IntelEntry {
    pub province: AxialCoord,
    pub scouted_at: DateTime<Utc>,
    pub snapshot: serde_json::Value,
    pub shared_by: Option<Uuid>,
}

/// A partner's building, shared only at the `full` level.
#[derive(Debug, Clone)]
pub struct VisibleBuilding {
    pub q: i32,
    pub r: i32,
    pub owner: Uuid,
    pub kind: i16,
    pub level: i32,
    /// For a building going up: when the work started and when it ends (unix milliseconds).
    pub site: Option<(i64, i64)>,
}

/// A partner's settlement, shared only at the `full` level.
#[derive(Debug, Clone)]
pub struct VisibleSettlement {
    pub q: i32,
    pub r: i32,
    pub owner: Uuid,
    pub name: String,
    pub level: i32,
}

/// Who an owner seen in a vision answer is: for the name tags and the player card.
#[derive(Debug, Clone)]
pub struct PlayerTag {
    pub player: Uuid,
    pub name: String,
    pub title: String,
    pub avatar: i16,
    pub level: i32,
    pub kingdom: Option<String>,
    /// `ally`, `war` or `none`, as seen by the viewer.
    pub relation: &'static str,
}

#[derive(Debug, Clone, Default)]
pub struct VisionView {
    pub players: Vec<PlayerTag>,
    pub buildings: Vec<VisibleBuilding>,
    pub settlements: Vec<VisibleSettlement>,
    pub tiles: Vec<VisibleTile>,
    pub armies: Vec<VisibleArmy>,
    pub intel: Vec<IntelEntry>,
}

/// Sight sources as parallel arrays `(q, r, radius)`.
#[derive(Debug, Clone, Default)]
struct Sources {
    q: Vec<i32>,
    r: Vec<i32>,
    radius: Vec<i32>,
}

impl Sources {
    fn push(&mut self, q: i32, r: i32, radius: i32) {
        self.q.push(q);
        self.r.push(r);
        self.radius.push(radius);
    }

    fn is_empty(&self) -> bool {
        self.q.is_empty()
    }
}

#[derive(Debug, FromRow)]
struct ArmyView {
    id: Uuid,
    player_id: Uuid,
    q: i32,
    r: i32,
    status: String,
    spearmen: i32,
    archers: i32,
    cavalry: i32,
}

impl WorldService {
    async fn sources_of(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
    ) -> Result<Sources, sqlx::Error> {
        let config = &self.economy().military;
        let mut sources = Sources::default();
        let home: Option<(i32, i32)> = sqlx::query_as(
            "SELECT t.q, t.r FROM settlements s JOIN world_tiles t ON t.id = s.tile_id \
             WHERE s.player_id = $1",
        )
        .bind(player)
        .fetch_optional(&mut **tx)
        .await?;
        if let Some((q, r)) = home {
            sources.push(q, r, config.sight_settlement);
        }
        let armies: Vec<(i32, i32)> =
            sqlx::query_as("SELECT q, r FROM armies WHERE player_id = $1 AND world_id = $2")
                .bind(player)
                .bind(self.record().id)
                .fetch_all(&mut **tx)
                .await?;
        for (q, r) in armies {
            sources.push(q, r, config.sight_army);
        }
        let tiles: Vec<(i32, i32)> = sqlx::query_as(
            "SELECT q, r FROM world_tiles WHERE world_id = $1 AND owner_player_id = $2 \
             ORDER BY q, r LIMIT 400",
        )
        .bind(self.record().id)
        .bind(player)
        .fetch_all(&mut **tx)
        .await?;
        for (q, r) in tiles {
            sources.push(q, r, config.sight_tile);
        }
        Ok(sources)
    }

    /// Partners that currently share vision with `viewer`, with the level.
    /// The owners that appear in `view` (other than the viewer): name, title, avatar, settlement level, kingdom,
    /// and whether they are an ally or at war with the viewer.
    async fn player_tags(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        viewer: Uuid,
        view: &VisionView,
    ) -> Result<Vec<PlayerTag>, sqlx::Error> {
        let mut ids: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
        ids.extend(view.settlements.iter().map(|s| s.owner));
        ids.extend(view.buildings.iter().map(|b| b.owner));
        ids.extend(view.armies.iter().map(|a| a.player_id));
        ids.extend(view.tiles.iter().filter_map(|t| t.owner));
        ids.remove(&viewer);
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<Uuid> = ids.into_iter().collect();
        let now = self.now();
        type TagRow = (Uuid, String, String, i16, i32, Option<String>, bool, bool);
        let rows: Vec<TagRow> =
            sqlx::query_as(
                "SELECT p.id, p.display_name, COALESCE(p.title, ''), p.avatar, COALESCE(s.level, 1), k.name, \
                    EXISTS (SELECT 1 FROM alliances al WHERE al.status = 'active' \
                              AND al.formed_at <= $3 AND $3 < al.ends_at \
                              AND ((al.a_player_id = p.id AND al.b_player_id = $2) \
                                OR (al.b_player_id = p.id AND al.a_player_id = $2))), \
                    EXISTS (SELECT 1 FROM wars w WHERE w.ended_early_at IS NULL AND w.ends_at > $3 \
                              AND ((w.declarer_player_id = p.id AND w.target_player_id = $2) \
                                OR (w.target_player_id = p.id AND w.declarer_player_id = $2))) \
             FROM players p \
             LEFT JOIN settlements s ON s.player_id = p.id \
             LEFT JOIN kingdom_members km ON km.player_id = p.id \
             LEFT JOIN kingdoms k ON k.id = km.kingdom_id AND k.status = 'active' \
             WHERE p.id = ANY($1)",
            )
            .bind(&ids)
            .bind(viewer)
            .bind(now)
            .fetch_all(&mut **tx)
            .await?;
        Ok(rows
            .into_iter()
            .map(
                |(player, name, title, avatar, level, kingdom, ally, war)| PlayerTag {
                    player,
                    name,
                    title,
                    avatar,
                    level,
                    kingdom,
                    relation: if war {
                        "war"
                    } else if ally {
                        "ally"
                    } else {
                        "none"
                    },
                },
            )
            .collect())
    }

    async fn sharing_partners(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        viewer: Uuid,
    ) -> Result<Vec<(Uuid, VisionLevel)>, sqlx::Error> {
        let now = self.now();
        let rows: Vec<(Uuid, String)> = sqlx::query_as(
            "SELECT vs.sharer_player_id, vs.level FROM vision_shares vs \
             JOIN alliances al ON al.id = vs.alliance_id \
             WHERE al.world_id = $1 AND al.status = 'active' AND al.formed_at <= $3 AND $3 < al.ends_at \
               AND vs.sharer_player_id <> $2 \
               AND ((vs.sharer_player_id = al.a_player_id \
                     AND war_side_has(al.b_player_id, al.b_kingdom_id, $2)) \
                 OR (vs.sharer_player_id = al.b_player_id \
                     AND war_side_has(al.a_player_id, al.a_kingdom_id, $2)))",
        )
        .bind(self.record().id)
        .bind(viewer)
        .bind(now)
        .fetch_all(&mut **tx)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(player, level)| {
                (
                    player,
                    if level == "full" {
                        VisionLevel::Full
                    } else {
                        VisionLevel::Map
                    },
                )
            })
            .collect())
    }

    async fn party_alliance(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        player: Uuid,
        alliance: Uuid,
    ) -> Result<(), AllyError> {
        let row: Option<(Uuid, Uuid, String, DateTime<Utc>)> = sqlx::query_as(
            "SELECT a_player_id, b_player_id, status, ends_at FROM alliances WHERE id = $1 AND world_id = $2",
        )
        .bind(alliance)
        .bind(self.record().id)
        .fetch_optional(&mut **tx)
        .await?;
        let (a, b, status, ends) = row.ok_or(AllyError::AllianceNotFound)?;
        if status != "active" || ends <= self.now() {
            return Err(AllyError::AllianceNotFound);
        }
        if player != a && player != b {
            return Err(AllyError::NotAllianceParty);
        }
        Ok(())
    }

    /// Choose what you share with a pact (`None` stops sharing).
    pub async fn set_vision_share(
        &self,
        player: PlayerId,
        alliance: Uuid,
        level: Option<VisionLevel>,
    ) -> Result<(), AllyError> {
        let mut tx = self.pool().begin().await?;
        self.party_alliance(&mut tx, player.as_uuid(), alliance)
            .await?;
        match level {
            Some(level) => {
                sqlx::query(
                    "INSERT INTO vision_shares (alliance_id, sharer_player_id, level, updated_at) \
                     VALUES ($1, $2, $3, $4) ON CONFLICT (alliance_id, sharer_player_id) \
                     DO UPDATE SET level = EXCLUDED.level, updated_at = EXCLUDED.updated_at",
                )
                .bind(alliance)
                .bind(player.as_uuid())
                .bind(level.as_str())
                .bind(self.now())
                .execute(&mut *tx)
                .await?;
            }
            None => {
                sqlx::query(
                    "DELETE FROM vision_shares WHERE alliance_id = $1 AND sharer_player_id = $2",
                )
                .bind(alliance)
                .bind(player.as_uuid())
                .execute(&mut *tx)
                .await?;
            }
        }
        tx.commit().await?;
        Ok(())
    }

    /// What `viewer` can currently see within `radius` of `center`.
    pub async fn vision(
        &self,
        viewer: PlayerId,
        center: AxialCoord,
        radius: i32,
    ) -> Result<VisionView, AllyError> {
        self.vision_with(viewer, center, radius, true).await
    }

    /// [`vision`](Self::vision), optionally without the (large) tile list: for frequent refreshes of just the
    /// moving parts (armies, buildings, building sites).
    pub async fn vision_with(
        &self,
        viewer: PlayerId,
        center: AxialCoord,
        radius: i32,
        with_tiles: bool,
    ) -> Result<VisionView, AllyError> {
        if !(1..=24).contains(&radius) {
            return Err(AllyError::BadRadius);
        }
        let viewer = viewer.as_uuid();
        let mut tx = self.pool().begin().await?;
        let own = self.sources_of(&mut tx, viewer).await?;
        let partners = self.sharing_partners(&mut tx, viewer).await?;
        let mut allied = Sources::default();
        let mut full = Sources::default();
        let mut partner_ids = Vec::new();
        for (partner, level) in &partners {
            let sources = self.sources_of(&mut tx, *partner).await?;
            for index in 0..sources.q.len() {
                allied.push(sources.q[index], sources.r[index], sources.radius[index]);
                if *level == VisionLevel::Full {
                    full.push(sources.q[index], sources.r[index], sources.radius[index]);
                }
            }
            partner_ids.push(*partner);
        }

        let mut view = VisionView::default();
        let covered = |sources: &Sources| -> (Vec<i32>, Vec<i32>, Vec<i32>) {
            (sources.q.clone(), sources.r.clone(), sources.radius.clone())
        };
        let (oq, or, orad) = covered(&own);
        let (aq, ar, arad) = covered(&allied);

        // Tiles: visible through own sight, otherwise through an ally's.
        let tiles: Vec<(i32, i32, Option<Uuid>, String, bool)> = if !with_tiles {
            Vec::new()
        } else {
            sqlx::query_as(
            "SELECT t.q, t.r, t.owner_player_id, t.tile_class, \
                    EXISTS (SELECT 1 FROM unnest($4::int[], $5::int[], $6::int[]) AS s(q, r, rad) \
                            WHERE GREATEST(ABS(t.q - s.q), ABS(t.r - s.r), ABS((t.q - s.q) + (t.r - s.r))) <= s.rad) AS own \
             FROM world_tiles t \
             WHERE t.world_id = $1 AND t.q BETWEEN $2 - $3 AND $2 + $3 AND t.r BETWEEN $7 - $3 AND $7 + $3 \
               AND GREATEST(ABS(t.q - $2), ABS(t.r - $7), ABS((t.q - $2) + (t.r - $7))) <= $3 \
               AND (EXISTS (SELECT 1 FROM unnest($4::int[], $5::int[], $6::int[]) AS s(q, r, rad) \
                            WHERE GREATEST(ABS(t.q - s.q), ABS(t.r - s.r), ABS((t.q - s.q) + (t.r - s.r))) <= s.rad) \
                 OR EXISTS (SELECT 1 FROM unnest($8::int[], $9::int[], $10::int[]) AS s(q, r, rad) \
                            WHERE GREATEST(ABS(t.q - s.q), ABS(t.r - s.r), ABS((t.q - s.q) + (t.r - s.r))) <= s.rad)) \
             ORDER BY t.q, t.r LIMIT 1500",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(radius)
        .bind(&oq)
        .bind(&or)
        .bind(&orad)
        .bind(center.r)
        .bind(&aq)
        .bind(&ar)
        .bind(&arad)
        .fetch_all(&mut *tx)
        .await?
        };
        for (q, r, owner, class, by_self) in tiles {
            view.tiles.push(VisibleTile {
                q,
                r,
                owner,
                tile_class: class,
                via: if by_self { "own" } else { "allied" },
            });
        }

        // Armies in the window.
        let armies = sqlx::query_as::<_, ArmyView>(
            "SELECT id, player_id, q, r, status, spearmen, archers, cavalry FROM armies \
             WHERE world_id = $1 AND q BETWEEN $2 - $3 AND $2 + $3 AND r BETWEEN $4 - $3 AND $4 + $3 \
               AND GREATEST(ABS(q - $2), ABS(r - $4), ABS((q - $2) + (r - $4))) <= $3 \
             ORDER BY id LIMIT 1500",
        )
        .bind(self.record().id)
        .bind(center.q)
        .bind(radius)
        .bind(center.r)
        .fetch_all(&mut *tx)
        .await?;
        let sees = |sources: &Sources, q: i32, r: i32| -> bool {
            (0..sources.q.len()).any(|i| {
                let (dq, dr) = (q - sources.q[i], r - sources.r[i]);
                dq.abs().max(dr.abs()).max((dq + dr).abs()) <= sources.radius[i]
            })
        };
        for army in armies {
            let mine = army.player_id == viewer;
            let allied_owner = partner_ids.contains(&army.player_id);
            let via = if mine || sees(&own, army.q, army.r) {
                Some("own")
            } else if allied_owner || (!full.is_empty() && sees(&full, army.q, army.r)) {
                Some("allied")
            } else {
                None
            };
            if let Some(via) = via {
                view.armies.push(VisibleArmy {
                    id: army.id,
                    player_id: army.player_id,
                    q: army.q,
                    r: army.r,
                    status: army.status,
                    troops: Troops::new(army.spearmen, army.archers, army.cavalry),
                    via,
                });
            }
        }

        // Buildings and settlements: anyone's inside my own sight, plus every one of a partner who shares `full`.
        let full_partners: Vec<Uuid> = partners
            .iter()
            .filter(|(_, level)| *level == VisionLevel::Full)
            .map(|(partner, _)| *partner)
            .collect();
        let buildings: Vec<(i32, i32, Uuid, i16, i32)> = sqlx::query_as(
            "SELECT t.q, t.r, b.player_id, b.kind, b.level FROM buildings b \
             JOIN world_tiles t ON t.id = b.tile_id \
             WHERE t.world_id = $2 AND b.player_id <> $6 \
               AND GREATEST(ABS(t.q - $3), ABS(t.r - $4), ABS((t.q - $3) + (t.r - $4))) <= $5 \
               AND (b.player_id = ANY($1) \
                    OR EXISTS (SELECT 1 FROM unnest($7::int[], $8::int[], $9::int[]) AS s(q, r, rad) \
                               WHERE GREATEST(ABS(t.q - s.q), ABS(t.r - s.r), ABS((t.q - s.q) + (t.r - s.r))) <= s.rad)) \
             ORDER BY t.q, t.r LIMIT 1500",
        )
        .bind(&full_partners)
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .bind(radius)
        .bind(viewer)
        .bind(&oq)
        .bind(&or)
        .bind(&orad)
        .fetch_all(&mut *tx)
        .await?;
        view.buildings = buildings
            .into_iter()
            .map(|(q, r, owner, kind, level)| VisibleBuilding {
                q,
                r,
                owner,
                kind,
                level,
                site: None,
            })
            .collect();
        // Buildings going up inside my sight (or a `full` partner's): others see the work as it happens.
        type SiteRow = (i32, i32, Uuid, i16, i32, DateTime<Utc>, DateTime<Utc>);
        let sites: Vec<SiteRow> = sqlx::query_as(
            "SELECT t.q, t.r, c.player_id, c.building_kind, c.target_level, c.started_at, c.completes_at \
             FROM construction_queue c JOIN world_tiles t ON t.id = c.tile_id \
             WHERE c.status = 'pending' AND c.kind = 'build' AND t.world_id = $2 AND c.player_id <> $6 \
               AND GREATEST(ABS(t.q - $3), ABS(t.r - $4), ABS((t.q - $3) + (t.r - $4))) <= $5 \
               AND (c.player_id = ANY($1) \
                    OR EXISTS (SELECT 1 FROM unnest($7::int[], $8::int[], $9::int[]) AS s(q, r, rad) \
                               WHERE GREATEST(ABS(t.q - s.q), ABS(t.r - s.r), ABS((t.q - s.q) + (t.r - s.r))) <= s.rad)) \
             LIMIT 500",
        )
        .bind(&full_partners)
        .bind(self.record().id)
        .bind(center.q)
        .bind(center.r)
        .bind(radius)
        .bind(viewer)
        .bind(&oq)
        .bind(&or)
        .bind(&orad)
        .fetch_all(&mut *tx)
        .await?;
        view.buildings.extend(
            sites
                .into_iter()
                .map(|(q, r, owner, kind, level, from, to)| VisibleBuilding {
                    q,
                    r,
                    owner,
                    kind,
                    level,
                    site: Some((from.timestamp_millis(), to.timestamp_millis())),
                }),
        );
        let settlements: Vec<(i32, i32, Uuid, String, i32)> = sqlx::query_as(
            "SELECT t.q, t.r, s.player_id, s.name, s.level FROM settlements s \
             JOIN world_tiles t ON t.id = s.tile_id \
             WHERE t.world_id = $2 AND s.player_id <> $3 \
               AND (s.player_id = ANY($1) \
                    OR EXISTS (SELECT 1 FROM unnest($4::int[], $5::int[], $6::int[]) AS o(q, r, rad) \
                               WHERE GREATEST(ABS(t.q - o.q), ABS(t.r - o.r), ABS((t.q - o.q) + (t.r - o.r))) <= o.rad))",
        )
        .bind(&full_partners)
        .bind(self.record().id)
        .bind(viewer)
        .bind(&oq)
        .bind(&or)
        .bind(&orad)
        .fetch_all(&mut *tx)
        .await?;
        view.settlements = settlements
            .into_iter()
            .map(|(q, r, owner, name, level)| VisibleSettlement {
                q,
                r,
                owner,
                name,
                level,
            })
            .collect();

        // Remembered intel: your own, plus what allies chose to share.
        let mut sharers = partner_ids.clone();
        sharers.push(viewer);
        let intel: Vec<(i32, i32, DateTime<Utc>, serde_json::Value, Uuid)> = sqlx::query_as(
            "SELECT p.center_q, p.center_r, i.scouted_at, i.snapshot, i.player_id \
             FROM province_intel i JOIN provinces p ON p.id = i.province_id \
             WHERE p.world_id = $1 AND i.player_id = ANY($2) ORDER BY i.scouted_at DESC LIMIT 100",
        )
        .bind(self.record().id)
        .bind(&sharers)
        .fetch_all(&mut *tx)
        .await?;
        for (q, r, scouted_at, snapshot, by) in intel {
            view.intel.push(IntelEntry {
                province: AxialCoord::new(q, r),
                scouted_at,
                snapshot,
                shared_by: (by != viewer).then_some(by),
            });
        }
        view.players = self
            .player_tags(&mut tx, viewer, &view)
            .await
            .map_err(AllyError::from)?;
        tx.commit().await?;
        Ok(view)
    }

    // ------------------------------------------------------- joint defence

    /// Let (or stop letting) allied armies standing on your land defend it.
    pub async fn set_defence_grant(
        &self,
        player: PlayerId,
        alliance: Uuid,
        enabled: bool,
    ) -> Result<(), AllyError> {
        let mut tx = self.pool().begin().await?;
        self.party_alliance(&mut tx, player.as_uuid(), alliance)
            .await?;
        sqlx::query(
            "INSERT INTO defence_grants (alliance_id, owner_player_id, enabled, updated_at) \
             VALUES ($1, $2, $3, $4) ON CONFLICT (alliance_id, owner_player_id) \
             DO UPDATE SET enabled = EXCLUDED.enabled, updated_at = EXCLUDED.updated_at",
        )
        .bind(alliance)
        .bind(player.as_uuid())
        .bind(enabled)
        .bind(self.now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Ask an ally for help at a tile you own: a message in your direct chat.
    pub async fn request_defence(
        &self,
        player: PlayerId,
        alliance: Uuid,
        at: AxialCoord,
    ) -> Result<(), AllyError> {
        let mut tx = self.pool().begin().await?;
        self.party_alliance(&mut tx, player.as_uuid(), alliance)
            .await?;
        let owned: Option<(i64,)> = sqlx::query_as(
            "SELECT id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3 AND owner_player_id = $4",
        )
        .bind(self.record().id)
        .bind(at.q)
        .bind(at.r)
        .bind(player.as_uuid())
        .fetch_optional(&mut *tx)
        .await?;
        if owned.is_none() {
            return Err(AllyError::TileNotOwned);
        }
        let (a, b): (Uuid, Uuid) =
            sqlx::query_as("SELECT a_player_id, b_player_id FROM alliances WHERE id = $1")
                .bind(alliance)
                .fetch_one(&mut *tx)
                .await?;
        let partner = if a == player.as_uuid() { b } else { a };
        let (low, high) = if player.as_uuid() < partner {
            (player.as_uuid(), partner)
        } else {
            (partner, player.as_uuid())
        };
        sqlx::query(
            "INSERT INTO chat_messages (world_id, channel, kind, sender_player_id, \
             recipient_player_id, body, ref_id, created_at) VALUES ($1, $2, 'system', $3, $4, $5, $6, $7)",
        )
        .bind(self.record().id)
        .bind(format!("dm:{low}:{high}"))
        .bind(player.as_uuid())
        .bind(partner)
        .bind(format!("Defensive aid requested at ({}, {}).", at.q, at.r))
        .bind(alliance)
        .bind(self.now())
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// Armies of allies that may defend `owner`'s land at `tile`, at `at`:
    /// idle on the tile, covered by an enabled grant of a live alliance, and
    /// limited to the joint-defence supply cap so help cannot be unbounded.
    pub(crate) async fn allied_defenders(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        owner: Uuid,
        tile: AxialCoord,
        at: DateTime<Utc>,
    ) -> Result<Vec<Uuid>, sqlx::Error> {
        let candidates: Vec<(Uuid, i32, i32, i32)> = sqlx::query_as(
            "SELECT ar.id, ar.spearmen, ar.archers, ar.cavalry FROM armies ar \
             WHERE ar.world_id = $1 AND ar.status = 'idle' AND ar.q = $2 AND ar.r = $3 \
               AND ar.player_id <> $4 \
               AND EXISTS (SELECT 1 FROM alliances al JOIN defence_grants g ON g.alliance_id = al.id \
                    WHERE al.status = 'active' AND al.formed_at <= $5 AND $5 < al.ends_at \
                      AND g.enabled AND g.owner_player_id = $4 \
                      AND ((war_side_has(al.a_player_id, al.a_kingdom_id, $4) \
                            AND war_side_has(al.b_player_id, al.b_kingdom_id, ar.player_id)) \
                        OR (war_side_has(al.b_player_id, al.b_kingdom_id, $4) \
                            AND war_side_has(al.a_player_id, al.a_kingdom_id, ar.player_id)))) \
             ORDER BY ar.id FOR UPDATE OF ar",
        )
        .bind(self.record().id)
        .bind(tile.q)
        .bind(tile.r)
        .bind(owner)
        .bind(at)
        .fetch_all(&mut **tx)
        .await?;
        let config = &self.economy().military;
        let mut supply = 0;
        let mut chosen = Vec::new();
        for (id, spearmen, archers, cavalry) in candidates {
            let cost =
                tol_core::economy::army_supply(config, &Troops::new(spearmen, archers, cavalry));
            if supply + cost > config.joint_defence_supply_cap {
                continue;
            }
            supply += cost;
            chosen.push(id);
        }
        Ok(chosen)
    }

    /// When a pact ends, armies standing on the former partner's land go home:
    /// nobody is left holding military ground they no longer have a right to.
    pub(crate) async fn recall_allied_armies(
        &self,
        tx: &mut Transaction<'static, Postgres>,
        sides: [(Uuid, Option<Uuid>); 2],
    ) -> Result<(), sqlx::Error> {
        for (mine, theirs) in [(sides[0], sides[1]), (sides[1], sides[0])] {
            sqlx::query(
                "UPDATE armies ar SET q = home.q, r = home.r \
                 FROM settlements s JOIN world_tiles home ON home.id = s.tile_id, world_tiles t \
                 WHERE ar.player_id = s.player_id AND ar.status = 'idle' \
                   AND t.world_id = ar.world_id AND t.q = ar.q AND t.r = ar.r \
                   AND t.owner_player_id IS NOT NULL AND t.owner_player_id <> ar.player_id \
                   AND war_side_has($1, $2, ar.player_id) AND war_side_has($3, $4, t.owner_player_id)",
            )
            .bind(mine.0)
            .bind(mine.1)
            .bind(theirs.0)
            .bind(theirs.1)
            .execute(&mut **tx)
            .await?;
        }
        Ok(())
    }
}

#[allow(dead_code)]
fn _unused(_: Entry) {
    let _ = json!({});
}
