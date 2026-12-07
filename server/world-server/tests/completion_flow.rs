//! Live PostgreSQL verification of vassal tribute, kingdom policies,
//! outposts and combat history. Skipped unless `DATABASE_URL` is set.

mod common;

use chrono::TimeDelta;
use common::{Harness, Player, harness};
use serde_json::json;
use tol_core::{hex, worldgen};
use tol_model::{AxialCoord, BuildingKind, ResourceKind, Troops};
use tol_world::{EconomyError, KingdomError, Period, Scope, TerritoryError};
use uuid::Uuid;

async fn vassal_pair(h: &Harness) -> (Player, Player, Uuid, Uuid) {
    let overlord = h.open_player().await;
    let vassal = h.open_player().await;
    let o = h
        .service
        .create_kingdom(overlord.id, "High Crown")
        .await
        .unwrap()
        .id;
    let v = h
        .service
        .create_kingdom(vassal.id, "Little Hills")
        .await
        .unwrap()
        .id;
    (overlord, vassal, o, v)
}

async fn make_vassal(h: &Harness, vassal: Uuid, overlord: Uuid, percent: i32) {
    sqlx::query(
        "INSERT INTO vassalages (vassal_kingdom_id, overlord_kingdom_id, tribute_percent, since) \
         VALUES ($1, $2, $3, now())",
    )
    .bind(vassal)
    .bind(overlord)
    .bind(percent)
    .execute(&h.pool)
    .await
    .unwrap();
}

async fn build_farm(h: &Harness, player: &Player) {
    h.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000).await;
    let tile = player
        .granted
        .iter()
        .copied()
        .find(|t| *t != player.center)
        .unwrap();
    h.service
        .queue_build(player.id, tile, BuildingKind::Farm)
        .await
        .unwrap();
    h.clock.advance(TimeDelta::seconds(200));
    h.service.economy_snapshot(player.id).await.unwrap();
    // Leave room to grow: a full store would cap production at zero.
    h.set_amounts(player.id, 200, 1_000, 1_000, 1_000).await;
}

async fn food(h: &Harness, player: &Player) -> i64 {
    h.amount(player.id, ResourceKind::Food).await
}

#[tokio::test]
async fn vassal_tribute_takes_a_share_of_production_only_and_reaches_the_overlord() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let (overlord, vassal, o, v) = vassal_pair(&h).await;
    build_farm(&h, &vassal).await;
    make_vassal(&h, v, o, 20).await;
    h.set_amounts(overlord.id, 500, 500, 500, 500).await;

    let before = food(&h, &vassal).await;
    h.clock.advance(TimeDelta::hours(10));
    let after = food(&h, &vassal).await;
    let rows: Vec<(i64, i64, i32)> = sqlx::query_as(
        "SELECT basis, amount, percent FROM tribute_ledger WHERE from_player_id = $1 AND resource = 0 ORDER BY id",
    )
    .bind(vassal.id.as_uuid())
    .fetch_all(&h.pool)
    .await
    .unwrap();
    assert!(!rows.is_empty(), "production was taxed");
    let (basis, taken): (i64, i64) = rows.iter().fold((0, 0), |(b, t), r| (b + r.0, t + r.1));
    assert!(
        rows.iter()
            .all(|(basis, amount, percent)| *amount == basis * i64::from(*percent) / 100)
    );
    assert_eq!(
        after - before + taken,
        basis,
        "tribute comes out of production, nothing is created or lost"
    );
    assert!(taken > 0 && taken < basis);

    let owed = food(&h, &overlord).await;
    assert_eq!(
        owed,
        500 + taken,
        "the overlord receives exactly what was taken"
    );
    assert_eq!(food(&h, &overlord).await, owed, "delivery is once only");
    let delivered: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM tribute_ledger WHERE overlord_kingdom_id = $1 AND status = 'delivered'",
    )
    .bind(o)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(delivered, rows.len() as i64);
    assert_eq!(
        h.service
            .tribute_history(overlord.id, None, 50)
            .await
            .unwrap()
            .len(),
        rows.len()
    );
    assert_eq!(
        h.service
            .tribute_history(vassal.id, None, 50)
            .await
            .unwrap()
            .len(),
        rows.len(),
        "both sides see the same records"
    );

    // Tribute can be lowered, never silently raised.
    assert!(matches!(
        h.service
            .adjust_tribute(overlord.id, v, Some(25), None)
            .await,
        Err(KingdomError::InvalidTreaty(_))
    ));
    h.service
        .adjust_tribute(overlord.id, v, Some(10), None)
        .await
        .unwrap();
    // Suspension records what was missed without debiting anything.
    h.service
        .adjust_tribute(overlord.id, v, None, Some(true))
        .await
        .unwrap();
    let kept = food(&h, &vassal).await;
    h.clock.advance(TimeDelta::hours(5));
    let grown = food(&h, &vassal).await - kept;
    let missed: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(basis), 0)::bigint FROM tribute_ledger WHERE from_player_id = $1 AND status = 'missed'",
    )
    .bind(vassal.id.as_uuid())
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(grown, missed, "while suspended the vassal keeps all of it");

    // Releasing the vassal stops tribute altogether.
    h.service
        .adjust_tribute(overlord.id, v, None, Some(false))
        .await
        .unwrap();
    h.service.release_vassal(overlord.id, v).await.unwrap();
    let count_before: i64 = sqlx::query_scalar("SELECT count(*) FROM tribute_ledger")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    h.clock.advance(TimeDelta::hours(5));
    food(&h, &vassal).await;
    let count_after: i64 = sqlx::query_scalar("SELECT count(*) FROM tribute_ledger")
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(
        count_before, count_after,
        "no tribute once the relationship ends"
    );
}

#[tokio::test]
async fn tribute_owed_to_a_full_treasury_is_held_and_idle_vassals_pay_nothing() {
    let Some(h) = harness().await else {
        return;
    };
    let (overlord, vassal, o, v) = vassal_pair(&h).await;
    make_vassal(&h, v, o, 30).await;

    h.clock.advance(TimeDelta::hours(5));
    food(&h, &vassal).await;
    assert_eq!(
        h.count(
            "SELECT count(*) FROM tribute_ledger WHERE from_player_id = $1",
            vassal.id.as_uuid()
        )
        .await,
        0,
        "nothing produced, nothing owed"
    );

    build_farm(&h, &vassal).await;
    h.set_amounts(overlord.id, 1_000, 1_000, 1_000, 1_000).await;
    h.clock.advance(TimeDelta::hours(8));
    food(&h, &vassal).await;
    let owed: i64 = sqlx::query_scalar(
        "SELECT COALESCE(sum(amount), 0)::bigint FROM tribute_ledger WHERE overlord_kingdom_id = $1 AND resource = 0",
    )
    .bind(o)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert!(owed > 0);
    let snapshot = h.service.economy_snapshot(overlord.id).await.unwrap();
    assert_eq!(
        snapshot.held.food, owed,
        "a full store holds the tribute instead of destroying it"
    );
}

#[tokio::test]
async fn kingdom_policies_are_ruler_only_recorded_delayed_and_enforced() {
    let Some(h) = harness().await else {
        return;
    };
    let ruler = h.open_player().await;
    let governor = h.open_player().await;
    let member = h.open_player().await;
    let rival = h.open_player().await;
    let k = h
        .service
        .create_kingdom(ruler.id, "Lawful Realm")
        .await
        .unwrap()
        .id;
    for p in [&governor, &member] {
        h.service.invite_to_kingdom(ruler.id, p.id).await.unwrap();
        h.service.accept_kingdom_invite(p.id, k).await.unwrap();
    }
    h.service
        .appoint_governor(ruler.id, governor.id, None)
        .await
        .unwrap();

    assert!(matches!(
        h.service.declare_war(governor.id, rival.id).await,
        Err(KingdomError::PolicyForbids)
    ));
    assert!(matches!(
        h.service
            .set_policy(
                governor.id,
                "military.war_declaration",
                json!("ruler_and_governors")
            )
            .await,
        Err(KingdomError::NotRuler)
    ));
    assert!(matches!(
        h.service
            .set_policy(ruler.id, "military.war_declaration", json!("everyone"))
            .await,
        Err(KingdomError::PolicyInvalid(_))
    ));
    assert!(matches!(
        h.service
            .set_policy(ruler.id, "mystery.law", json!(1))
            .await,
        Err(KingdomError::PolicyInvalid(_))
    ));

    let scheduled = h
        .service
        .set_policy(
            ruler.id,
            "military.war_declaration",
            json!("ruler_and_governors"),
        )
        .await
        .unwrap();
    assert_eq!(scheduled.active, json!("ruler"));
    assert!(scheduled.effective_at.is_some());
    assert!(
        matches!(
            h.service.declare_war(governor.id, rival.id).await,
            Err(KingdomError::PolicyForbids)
        ),
        "a change is not in force until its delay passes"
    );
    let listed = h.service.policies_of(member.id).await.unwrap();
    assert!(
        listed
            .iter()
            .any(|p| p.key == "military.war_declaration" && p.pending.is_some())
    );

    h.clock.advance(TimeDelta::minutes(61));
    let war = h.service.declare_war(governor.id, rival.id).await.unwrap();
    assert_eq!(
        war.declarer_kingdom_id,
        Some(k),
        "the governor acts for the kingdom"
    );
    assert!(matches!(
        h.service.declare_war(member.id, rival.id).await,
        Err(KingdomError::PolicyForbids)
    ));

    h.service
        .set_policy(ruler.id, "territorial.expansion", json!("governors"))
        .await
        .unwrap();
    h.clock.advance(TimeDelta::minutes(61));
    h.set_amounts(member.id, 1_000, 1_000, 1_000, 1_000).await;
    h.set_amounts(governor.id, 1_000, 1_000, 1_000, 1_000).await;
    let tile = member
        .granted
        .iter()
        .flat_map(|t| hex::neighbors(*t))
        .find(|n| {
            worldgen::generate_tile(&tol_config::WorldConfig::default(), *n)
                .is_some_and(|g| g.terrain.is_claimable())
        })
        .unwrap();
    let blocked = h.service.claim_tile(member.id, tile).await;
    assert!(
        matches!(blocked, Err(TerritoryError::PolicyForbids)),
        "{blocked:?}"
    );

    let log = h.service.policy_log(member.id, None, 10).await.unwrap();
    assert_eq!(log.len(), 2, "every change is recorded");
    assert_eq!(log[0].key, "territorial.expansion");
    assert_eq!(log[1].old_value, Some(json!("ruler")));
}

async fn resource_tile(h: &Harness, player: &Player, from: AxialCoord) -> AxialCoord {
    resource_tile_away(h, player, from, None).await
}

/// Like `resource_tile`, but at least three steps from `away` (buildings keep a gap).
async fn resource_tile_away(
    h: &Harness,
    player: &Player,
    from: AxialCoord,
    away: Option<AxialCoord>,
) -> AxialCoord {
    h.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000).await;
    for tile in &player.granted {
        for next in hex::neighbors(*tile) {
            let generated = worldgen::generate_tile(&tol_config::WorldConfig::default(), next);
            let good = generated.is_some_and(|g| {
                g.terrain.is_claimable() && g.resource.is_some_and(|r| r != ResourceKind::Gold)
            });
            if good
                && hex::distance(next, player.center) >= 2
                && away.is_none_or(|a| hex::distance(next, a) >= 3)
                && h.owner(next).await.is_none()
                && h.can_reach(from, next)
                && h.service.claim_tile(player.id, next).await.is_ok()
            {
                return next;
            }
        }
    }
    panic!("no resource tile to claim");
}

#[tokio::test]
async fn outposts_extract_cost_upkeep_defend_and_are_limited() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;

    assert!(
        matches!(
            h.service
                .queue_build(a.id, a.granted[1], BuildingKind::Outpost)
                .await,
            Err(EconomyError::OutpostNeedsFrontier)
        ),
        "a homeland never hosts an outpost"
    );

    let post = resource_tile(&h, &a, b.center).await;
    let resource = worldgen::generate_tile(&tol_config::WorldConfig::default(), post)
        .unwrap()
        .resource
        .unwrap();
    let before = h.service.economy_snapshot(a.id).await.unwrap();
    let gold_before = before.stocks[ResourceKind::Gold.index()].production_per_hour;
    let res_before = before.stocks[resource.index()].production_per_hour;

    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    h.service
        .queue_build(a.id, post, BuildingKind::Outpost)
        .await
        .unwrap();
    h.clock.advance(TimeDelta::seconds(400));
    let built = h.service.economy_snapshot(a.id).await.unwrap();
    assert!(
        built
            .buildings
            .iter()
            .any(|b| b.kind == BuildingKind::Outpost)
    );
    assert!(
        built.stocks[resource.index()].production_per_hour > res_before,
        "the outpost extracts the local resource"
    );
    assert!(
        built.stocks[ResourceKind::Gold.index()].production_per_hour < gold_before,
        "and it costs gold to keep manned"
    );

    // A second post is allowed within the cap.
    let second = resource_tile_away(&h, &a, b.center, Some(post)).await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    let queued = h
        .service
        .queue_build(a.id, second, BuildingKind::Outpost)
        .await;
    assert!(queued.is_ok(), "{queued:?}");
    h.clock.advance(TimeDelta::seconds(400));
    h.service.economy_snapshot(a.id).await.unwrap();

    // Defence: a post adds fortification and a garrison on its tile.
    h.war(&b, &a).await;
    let march = h.arm_and_march(&b, Troops::new(0, 0, 3), post).await;
    h.warp_to(march.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let report = h.service.battles(b.id, 5).await.unwrap().remove(0);
    assert_eq!(report.fortification_percent, 25);
    assert_eq!(report.militia.spearmen, 2);

    // Abandoning needs the post to be torn down first.
    assert!(matches!(
        h.service.abandon_tile(a.id, second).await,
        Err(tol_world::ConquestError::TileInUse)
    ));
}

#[tokio::test]
async fn outposts_respect_policy_limits_and_need_resources() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let k = h
        .service
        .create_kingdom(a.id, "Frontier Folk")
        .await
        .unwrap()
        .id;
    let _ = k;
    h.service
        .set_policy(a.id, "territorial.outposts_per_member", json!(0))
        .await
        .unwrap();
    h.clock.advance(TimeDelta::minutes(61));
    let post = resource_tile(&h, &a, b.center).await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    assert!(
        matches!(
            h.service
                .queue_build(a.id, post, BuildingKind::Outpost)
                .await,
            Err(EconomyError::OutpostLimit)
        ),
        "kingdom law caps outposts per member"
    );
}

#[tokio::test]
async fn combat_history_is_permanent_attributed_and_paginated() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let tiles = h.claim_in_one_province(&b, a.center, 2).await;
    let k = h
        .service
        .create_kingdom(a.id, "War Hawks")
        .await
        .unwrap()
        .id;
    h.war(&a, &b).await;

    let first = h.arm_and_march(&a, Troops::new(0, 0, 8), tiles[0]).await;
    h.warp_to(first.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let army = h.service.list_armies(a.id).await.unwrap().remove(0);
    for next in [tiles[1], tiles[0], tiles[1], tiles[0]] {
        h.clock.advance(TimeDelta::minutes(11));
        let moved = h.service.move_army(a.id, army.id, next).await.unwrap();
        h.warp_to(moved.arrives_at.unwrap());
        h.service.resolve_due_arrivals().await.unwrap();
    }

    let stats = h.service.lifetime_stats(a.id).await.unwrap();
    assert_eq!((stats.battles, stats.wins, stats.losses), (5, 5, 0));
    assert!(stats.units_deployed >= 5 * 8 - 5 * 8 / 2);
    let loser = h.service.lifetime_stats(b.id).await.unwrap();
    assert_eq!((loser.wins, loser.losses), (0, 5));

    let day = h
        .service
        .combat_ranking(Scope::Player, Period::Day, 10, 0)
        .await
        .unwrap();
    assert_eq!(day[0].id, a.id.as_uuid());
    assert_eq!(
        day[0].score, 30,
        "farming one rival scores three wins a day"
    );
    assert_eq!(day[0].wins, 5);
    let all = h
        .service
        .combat_ranking(Scope::Player, Period::All, 10, 0)
        .await
        .unwrap();
    assert!(
        all.iter()
            .any(|row| row.id == b.id.as_uuid() && row.losses == 5)
    );
    assert!(
        h.service
            .combat_ranking(Scope::Player, Period::Week, 1, 0)
            .await
            .unwrap()
            .len()
            <= 1
    );
    let kingdoms = h
        .service
        .combat_ranking(Scope::Kingdom, Period::Season, 10, 0)
        .await
        .unwrap();
    assert_eq!(kingdoms[0].id, k);
    assert_eq!(kingdoms[0].name, "War Hawks");

    let page = h
        .service
        .player_combat_history(a.id, None, 2)
        .await
        .unwrap();
    assert_eq!(page.len(), 2);
    let next = h
        .service
        .player_combat_history(a.id, Some(page[1].seq), 10)
        .await
        .unwrap();
    assert_eq!(
        next.len(),
        3,
        "pagination continues where the last page ended"
    );
    assert!(page.iter().all(|row| row.war_id.is_some() && row.won));

    // History outlives the kingdom and the membership.
    h.service.leave_kingdom(a.id, false).await.unwrap();
    h.clock.advance(TimeDelta::hours(25));
    h.service.maintain_kingdoms().await.unwrap();
    let after = h.service.kingdom_combat_history(k, None, 10).await.unwrap();
    assert_eq!(after.len(), 5, "a collapsed kingdom keeps its record");
    let war = h.service.wars_of(a.id).await.unwrap().remove(0);
    let report = h.service.war_report(war.id).await.unwrap();
    let attacker = report
        .iter()
        .find(|row| row.player_id == Some(a.id.as_uuid()))
        .unwrap();
    assert_eq!((attacker.battles, attacker.wins), (5, 5));
    let defender = report
        .iter()
        .find(|row| row.player_id == Some(b.id.as_uuid()))
        .unwrap();
    assert_eq!(defender.wins, 0);
}
