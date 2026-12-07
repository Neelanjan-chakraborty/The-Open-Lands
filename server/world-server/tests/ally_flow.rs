//! Live PostgreSQL verification of shared vision and joint defence.
//! Skipped unless `DATABASE_URL` is set.

mod common;
use common::RecruitTrained;

use common::{Harness, Player, harness};
use tol_config::ResourceCost;
use tol_model::{AxialCoord, Troops};
use tol_world::{AllyError, VisionLevel};
use uuid::Uuid;

fn pledge() -> ResourceCost {
    ResourceCost {
        food: 0,
        wood: 20,
        stone: 0,
        gold: 20,
    }
}

async fn ally(h: &Harness, x: &Player, y: &Player) -> Uuid {
    for player in [x, y] {
        h.set_amounts(player.id, 800, 800, 800, 800).await;
    }
    let offer = h
        .service
        .propose_alliance(x.id, y.id, pledge(), 72)
        .await
        .unwrap();
    h.service.accept_alliance(y.id, offer.id).await.unwrap().id
}

async fn free_tile_near(h: &Harness, target: &Player, from: AxialCoord) -> AxialCoord {
    for tile in &target.granted {
        for next in tol_core::hex::neighbors(*tile) {
            let land = tol_core::worldgen::generate_tile(&tol_config::WorldConfig::default(), next)
                .is_some_and(|generated| generated.terrain.is_claimable());
            if land && h.owner(next).await.is_none() && h.can_reach(from, next) {
                return next;
            }
        }
    }
    panic!("no free tile near the target");
}

#[tokio::test]
async fn shared_vision_is_opt_in_leveled_and_ends_with_the_alliance() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let pact = ally(&h, &a, &b).await;

    h.set_amounts(b.id, 800, 800, 800, 800).await;
    h.service
        .recruit_trained(b.id, Some("Scouts".into()), Troops::new(3, 0, 0))
        .await
        .unwrap();
    let spot = free_tile_near(&h, &b, c.center).await;
    let _ = h.arm_and_march(&c, Troops::new(0, 0, 2), spot).await;
    let trip = h.service.list_armies(c.id).await.unwrap()[0]
        .arrives_at
        .unwrap();
    h.warp_to(trip);
    h.service.resolve_due_arrivals().await.unwrap();

    let around = b.center;
    let alone = h.service.vision(a.id, around, 8).await.unwrap();
    assert!(
        alone
            .tiles
            .iter()
            .all(|tile| tile.owner != Some(b.id.as_uuid())),
        "nothing about the ally is visible until they choose to share"
    );
    assert!(
        alone
            .armies
            .iter()
            .all(|army| army.player_id == a.id.as_uuid())
    );

    h.service
        .set_vision_share(b.id, pact, Some(VisionLevel::Map))
        .await
        .unwrap();
    let mapped = h.service.vision(a.id, around, 8).await.unwrap();
    assert!(
        mapped
            .tiles
            .iter()
            .any(|t| t.owner == Some(b.id.as_uuid()) && t.via == "allied")
    );
    assert!(
        mapped
            .armies
            .iter()
            .any(|army| army.player_id == b.id.as_uuid() && army.via == "allied")
    );
    assert!(
        mapped
            .armies
            .iter()
            .all(|army| army.player_id != c.id.as_uuid()),
        "a map share never reveals enemy units"
    );

    h.service
        .set_vision_share(b.id, pact, Some(VisionLevel::Full))
        .await
        .unwrap();
    let full = h.service.vision(a.id, around, 8).await.unwrap();
    assert!(
        full.armies
            .iter()
            .any(|army| army.player_id == c.id.as_uuid() && army.via == "allied"),
        "a full share includes what the ally can see"
    );
    let outsider = h.service.vision(c.id, around, 8).await.unwrap();
    assert!(
        outsider
            .armies
            .iter()
            .all(|army| army.player_id == c.id.as_uuid() || army.via == "own"),
        "a third party gains nothing from someone else's pact"
    );

    assert!(matches!(
        h.service
            .set_vision_share(c.id, pact, Some(VisionLevel::Map))
            .await,
        Err(AllyError::NotAllianceParty)
    ));
    assert!(matches!(
        h.service.vision(a.id, around, 99).await,
        Err(AllyError::BadRadius)
    ));

    h.service.set_vision_share(b.id, pact, None).await.unwrap();
    let revoked = h.service.vision(a.id, around, 8).await.unwrap();
    assert!(
        revoked
            .tiles
            .iter()
            .all(|t| t.owner != Some(b.id.as_uuid())),
        "turning it off revokes it"
    );

    h.service
        .set_vision_share(b.id, pact, Some(VisionLevel::Full))
        .await
        .unwrap();
    assert!(
        !h.service
            .vision(a.id, around, 8)
            .await
            .unwrap()
            .tiles
            .is_empty()
    );
    h.service.break_alliance(a.id, pact).await.unwrap();
    let ended = h.service.vision(a.id, around, 8).await.unwrap();
    assert!(
        ended.tiles.iter().all(|t| t.owner != Some(b.id.as_uuid())),
        "ending the alliance revokes shared vision"
    );
    assert!(matches!(
        h.service
            .set_vision_share(b.id, pact, Some(VisionLevel::Map))
            .await,
        Err(AllyError::AllianceNotFound)
    ));
}

#[tokio::test]
async fn allied_armies_defend_only_with_permission_and_are_credited_correctly() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    if !h.can_reach(b.center, a.center) || !h.can_reach(c.center, a.center) {
        return;
    }
    let pact = ally(&h, &a, &b).await;
    h.war(&c, &a).await;

    // b's spearmen come to a's capital. Without a grant they only watch.
    h.set_amounts(b.id, 800, 800, 800, 800).await;
    let helper = h.arm_and_march(&b, Troops::new(10, 0, 0), a.center).await;
    h.warp_to(helper.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    h.service
        .request_defence(a.id, pact, a.center)
        .await
        .unwrap();
    let asked = h
        .service
        .messages(
            b.id,
            tol_world::ChatTarget::Direct(a.id.as_uuid()),
            None,
            10,
        )
        .await
        .unwrap();
    assert!(
        asked
            .iter()
            .any(|m| m.body.contains("Defensive aid requested"))
    );
    assert!(matches!(
        h.service.request_defence(a.id, pact, c.center).await,
        Err(AllyError::TileNotOwned)
    ));

    h.service.set_defence_grant(a.id, pact, true).await.unwrap();
    let attack = h.arm_and_march(&c, Troops::new(0, 0, 8), a.center).await;
    h.warp_to(attack.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    let report = h.service.battles(c.id, 5).await.unwrap().remove(0);
    assert_eq!(
        report.defender_troops.spearmen, 10,
        "the ally's army fought"
    );
    assert!(!report.attacker_wins, "ten spearmen stop eight cavalry");
    let rows: Vec<(String, uuid::Uuid, i64)> = sqlx::query_as(
        "SELECT role, player_id, (troops_in->>'spearmen')::bigint FROM battle_participants \
         WHERE battle_id = $1 ORDER BY role",
    )
    .bind(report.id.as_uuid())
    .fetch_all(&h.pool)
    .await
    .unwrap();
    assert!(
        rows.iter()
            .any(|(role, who, entered)| role == "ally_defender"
                && *who == b.id.as_uuid()
                && *entered == 10)
    );
    assert!(
        rows.iter()
            .any(|(role, who, _)| role == "defender" && *who == a.id.as_uuid())
    );
    assert!(
        rows.iter()
            .any(|(role, who, _)| role == "attacker" && *who == c.id.as_uuid())
    );
    let helper_now = h.service.list_armies(b.id).await.unwrap();
    assert!(helper_now[0].owner_check(b.id));
    assert!(
        helper_now[0].troops.spearmen <= 10,
        "losses land on the ally who owns the army"
    );
}

#[tokio::test]
async fn without_a_grant_or_after_a_pact_ends_allied_armies_do_not_defend() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    if !h.can_reach(b.center, a.center) || !h.can_reach(c.center, a.center) {
        return;
    }
    let pact = ally(&h, &a, &b).await;
    h.war(&c, &a).await;
    h.set_amounts(b.id, 800, 800, 800, 800).await;
    let helper = h.arm_and_march(&b, Troops::new(10, 0, 0), a.center).await;
    h.warp_to(helper.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();

    // No grant: the guests stay out of it.
    let attack = h.arm_and_march(&c, Troops::new(0, 0, 8), a.center).await;
    h.warp_to(attack.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let report = h.service.battles(c.id, 5).await.unwrap().remove(0);
    assert_eq!(
        report.defender_troops.spearmen, 0,
        "no permission, no defence"
    );
    let guest = h.service.list_armies(b.id).await.unwrap().remove(0);
    assert_eq!(
        guest.troops.spearmen, 10,
        "an uninvolved ally loses nothing"
    );

    // When the pact ends the guest army goes home instead of staying on foreign land.
    h.service.set_defence_grant(a.id, pact, true).await.unwrap();
    h.service.break_alliance(b.id, pact).await.unwrap();
    let recalled = h.service.list_armies(b.id).await.unwrap().remove(0);
    assert_eq!(recalled.coord, b.center, "recalled to its own settlement");
    assert!(matches!(
        h.service.set_defence_grant(a.id, pact, true).await,
        Err(AllyError::AllianceNotFound)
    ));
}

trait OwnerCheck {
    fn owner_check(&self, player: tol_model::PlayerId) -> bool;
}

impl OwnerCheck for tol_model::Army {
    fn owner_check(&self, player: tol_model::PlayerId) -> bool {
        self.player_id == player
    }
}

#[tokio::test]
async fn kingdom_battle_records_are_for_members_and_allies_only() {
    let Some(h) = harness().await else {
        return;
    };
    let ruler = h.open_player().await;
    let friend = h.open_player().await;
    let stranger = h.open_player().await;
    let k = h
        .service
        .create_kingdom(ruler.id, "Closed Book")
        .await
        .unwrap()
        .id;

    assert!(
        h.service
            .can_view_kingdom_record(ruler.id, k)
            .await
            .unwrap(),
        "members see detail"
    );
    assert!(
        !h.service
            .can_view_kingdom_record(friend.id, k)
            .await
            .unwrap()
    );
    assert!(
        !h.service
            .can_view_kingdom_record(stranger.id, k)
            .await
            .unwrap()
    );

    ally(&h, &ruler, &friend).await;
    assert!(
        h.service
            .can_view_kingdom_record(friend.id, k)
            .await
            .unwrap(),
        "an ally of a member sees detail"
    );
    assert!(
        !h.service
            .can_view_kingdom_record(stranger.id, k)
            .await
            .unwrap()
    );

    let summary = h.service.kingdom_combat_summary(k).await.unwrap();
    assert_eq!(summary.battles, 0, "the public summary is always available");
}

#[tokio::test]
async fn buildings_and_settlements_are_shared_only_at_full_level() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let pact = ally(&h, &a, &b).await;
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    let tile = b.granted.iter().copied().find(|t| *t != b.center).unwrap();
    h.service
        .queue_build(b.id, tile, tol_model::BuildingKind::Farm)
        .await
        .unwrap();
    h.clock.advance(chrono::TimeDelta::seconds(200));
    h.service.economy_snapshot(b.id).await.unwrap();

    let look = || h.service.vision(a.id, b.center, 6);
    assert!(
        look().await.unwrap().buildings.is_empty(),
        "nothing shared yet"
    );

    h.service
        .set_vision_share(b.id, pact, Some(VisionLevel::Map))
        .await
        .unwrap();
    let map = look().await.unwrap();
    assert!(!map.tiles.is_empty());
    assert!(
        map.buildings.is_empty() && map.settlements.is_empty(),
        "map shares land, not interiors"
    );

    h.service
        .set_vision_share(b.id, pact, Some(VisionLevel::Full))
        .await
        .unwrap();
    let full = look().await.unwrap();
    assert!(full.buildings.iter().any(|x| x.owner == b.id.as_uuid()));
    assert_eq!(full.settlements.len(), 1);

    h.service.set_vision_share(b.id, pact, None).await.unwrap();
    let revoked = look().await.unwrap();
    assert!(revoked.buildings.is_empty() && revoked.settlements.is_empty());
}
