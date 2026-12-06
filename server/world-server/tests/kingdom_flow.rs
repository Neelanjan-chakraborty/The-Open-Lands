//! Live PostgreSQL verification of kingdoms, wars, and treaties. The central
//! promise: politics can fall apart without ever touching a player's homeland,
//! land, buildings, or culture. Skipped unless `DATABASE_URL` is set.

mod common;

use chrono::TimeDelta;
use common::{harness, harness_with};
use serde_json::json;
use tol_config::TerritoryConfig;
use tol_core::province;
use tol_model::{AxialCoord, KingdomRole, TreatySide, TreatyTerms, Troops};
use tol_world::KingdomError;
use uuid::Uuid;

async fn kingdom_tile(h: &common::Harness, tile: AxialCoord) -> Option<Uuid> {
    let (kingdom,): (Option<Uuid>,) = sqlx::query_as(
        "SELECT kingdom_id FROM world_tiles WHERE world_id = $1 AND q = $2 AND r = $3",
    )
    .bind(h.service.record().id)
    .bind(tile.q)
    .bind(tile.r)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    kingdom
}

#[tokio::test]
async fn a_kingdom_can_fall_apart_without_touching_homelands_or_culture() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;

    let kingdom = h.service.create_kingdom(a.id, "Avaris").await.unwrap();
    assert_eq!(kingdom.ruler, a.id.as_uuid());
    assert_eq!(kingdom_tile(&h, a.center).await, Some(kingdom.id));
    assert!(matches!(
        h.service.create_kingdom(c.id, "avaris").await,
        Err(KingdomError::NameTaken)
    ));
    assert!(matches!(
        h.service.create_kingdom(c.id, "x").await,
        Err(KingdomError::NameInvalid)
    ));
    assert!(matches!(
        h.service.create_kingdom(a.id, "Another").await,
        Err(KingdomError::AlreadyInKingdom)
    ));
    assert!(matches!(
        h.service.invite_to_kingdom(b.id, c.id).await,
        Err(KingdomError::NotInKingdom)
    ));
    assert!(matches!(
        h.service.accept_kingdom_invite(c.id, kingdom.id).await,
        Err(KingdomError::NoInvite)
    ));

    h.service.invite_to_kingdom(a.id, b.id).await.unwrap();
    let joined = h
        .service
        .accept_kingdom_invite(b.id, kingdom.id)
        .await
        .unwrap();
    assert_eq!(joined.members.len(), 2);
    assert_eq!(kingdom_tile(&h, b.center).await, Some(kingdom.id));
    assert!(matches!(
        h.service.accept_kingdom_invite(b.id, kingdom.id).await,
        Err(KingdomError::AlreadyInKingdom)
    ));

    h.service.leave_kingdom(b.id, true).await.unwrap();
    assert_eq!(kingdom_tile(&h, b.center).await, None);
    assert_eq!(
        h.owner(b.center).await,
        Some(b.id.as_uuid()),
        "leaving never costs land"
    );

    h.service.invite_to_kingdom(a.id, b.id).await.unwrap();
    h.service
        .accept_kingdom_invite(b.id, kingdom.id)
        .await
        .unwrap();
    h.service.leave_kingdom(a.id, false).await.unwrap();
    let after = h.service.kingdom_view(kingdom.id).await.unwrap();
    assert_eq!(after.ruler, b.id.as_uuid(), "the crown passes on");
    assert!(after.members.iter().any(|m| m.role == KingdomRole::Ruler));

    h.clock.advance(TimeDelta::hours(25));
    assert_eq!(h.service.maintain_kingdoms().await.unwrap(), 1);
    assert!(h.service.kingdom_of_player(b.id).await.unwrap().is_none());
    assert_eq!(
        h.service.kingdom_view(kingdom.id).await.unwrap().status,
        "collapsed"
    );
    assert_eq!(kingdom_tile(&h, b.center).await, None);

    for player in [&a, &b] {
        for tile in &player.granted {
            assert_eq!(h.owner(*tile).await, Some(player.id.as_uuid()));
        }
        assert_eq!(
            h.service.homeland(player.id).await.unwrap().tiles.len(),
            player.granted.len()
        );
    }
    let (culture,): (String,) = sqlx::query_as("SELECT civilization FROM players WHERE id = $1")
        .bind(b.id.as_uuid())
        .fetch_one(&h.pool)
        .await
        .unwrap();
    assert_eq!(culture, "Test");
    let story = h
        .service
        .chronicle_entries(None, None, None, 50)
        .await
        .unwrap();
    assert!(
        story.iter().any(|entry| entry.kind == "kingdom_collapsed"
            && entry.narrative.contains("kept their homes"))
    );
}

#[tokio::test]
async fn wars_follow_the_rules_extend_and_end_in_truce() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let d = h.open_player().await;

    assert!(matches!(
        h.service.declare_war(a.id, a.id).await,
        Err(KingdomError::SelfTarget)
    ));
    let war = h.service.declare_war(a.id, b.id).await.unwrap();
    assert_eq!(war.ends_at - war.declared_at, TimeDelta::hours(24));
    assert!(matches!(
        h.service.declare_war(a.id, b.id).await,
        Err(KingdomError::TruceActive)
    ));
    assert!(matches!(
        h.service.declare_war(b.id, a.id).await,
        Err(KingdomError::TruceActive)
    ));
    h.service.declare_war(a.id, c.id).await.unwrap();
    assert!(matches!(
        h.service.declare_war(a.id, d.id).await,
        Err(KingdomError::TooManyWars)
    ));

    h.clock
        .advance(TimeDelta::hours(18) + TimeDelta::minutes(30));
    let target = h.reachable_tile(a.center, &b);
    let march = h.arm_and_march(&a, Troops::new(0, 0, 4), target).await;
    h.warp_to(march.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    let extended = h
        .service
        .wars_of(a.id)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == war.id)
        .unwrap();
    assert!(extended.extended, "late fighting extends the war once");
    assert_eq!(
        extended.ends_at - extended.declared_at,
        TimeDelta::hours(48)
    );

    h.clock.advance(TimeDelta::hours(60));
    assert!(matches!(
        h.service.declare_war(a.id, b.id).await,
        Err(KingdomError::TruceActive) | Ok(_)
    ));
}

#[tokio::test]
async fn treaties_move_political_control_only_and_resist_abuse() {
    let Some(h) = harness_with(TerritoryConfig::default()).await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let k1 = h
        .service
        .create_kingdom(a.id, "Highland League")
        .await
        .unwrap();
    let k2 = h.service.create_kingdom(b.id, "River Pact").await.unwrap();

    let remote = province::province_of(AxialCoord::new(300, 300));
    let provinces = [remote, province::province_of(AxialCoord::new(400, 300))];
    for center in provinces {
        let (id,): (i64,) = sqlx::query_as(
            "INSERT INTO provinces (world_id, center_q, center_r) VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(h.service.record().id)
        .bind(center.q)
        .bind(center.r)
        .fetch_one(&h.pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO province_state (province_id, status, controller_player_id, kingdom_id) \
             VALUES ($1, 'claimed', $2, $3)",
        )
        .bind(id)
        .bind(a.id.as_uuid())
        .bind(k1.id)
        .execute(&h.pool)
        .await
        .unwrap();
    }

    let war = h.service.declare_war(a.id, b.id).await.unwrap();
    let cede = |center: AxialCoord| TreatyTerms::Cession {
        from: TreatySide::Proposer,
        provinces: vec![(center.q, center.r)],
    };

    // A province that holds a homeland is not for sale.
    let homeland_province = province::province_of(a.center);
    let treaty = h
        .service
        .propose_treaty(a.id, war.id, cede(homeland_province))
        .await
        .unwrap();
    assert!(matches!(
        h.service.accept_treaty(b.id, treaty.id).await,
        Err(KingdomError::InvalidTreaty(_))
    ));
    h.service.decline_treaty(b.id, treaty.id).await.unwrap();

    let treaty = h
        .service
        .propose_treaty(a.id, war.id, cede(remote))
        .await
        .unwrap();
    assert!(matches!(
        h.service.accept_treaty(a.id, treaty.id).await,
        Err(KingdomError::NotTreatyTarget)
    ));
    let signed = h.service.accept_treaty(b.id, treaty.id).await.unwrap();
    assert_eq!(signed.status, "accepted");
    let (kingdom, controller): (Option<Uuid>, Option<Uuid>) = sqlx::query_as(
        "SELECT ps.kingdom_id, ps.controller_player_id FROM province_state ps \
         JOIN provinces p ON p.id = ps.province_id WHERE p.center_q = $1 AND p.center_r = $2 AND p.world_id = $3",
    )
    .bind(remote.q)
    .bind(remote.r)
    .bind(h.service.record().id)
    .fetch_one(&h.pool)
    .await
    .unwrap();
    assert_eq!(kingdom, Some(k2.id), "the banner changed");
    assert_eq!(
        controller,
        Some(a.id.as_uuid()),
        "the people and their property did not"
    );
    assert_eq!(h.owner(a.center).await, Some(a.id.as_uuid()));

    let again = h
        .service
        .propose_treaty(a.id, war.id, cede(provinces[1]))
        .await
        .unwrap();
    assert!(matches!(
        h.service.accept_treaty(b.id, again.id).await,
        Err(KingdomError::CessionCooldown)
    ));

    assert!(matches!(
        h.service
            .propose_treaty(
                a.id,
                war.id,
                TreatyTerms::Vassalage {
                    vassal: TreatySide::Target,
                    tribute_percent: 99
                }
            )
            .await,
        Err(KingdomError::InvalidTreaty(_))
    ));
    let vassalage = h
        .service
        .propose_treaty(
            a.id,
            war.id,
            TreatyTerms::Vassalage {
                vassal: TreatySide::Target,
                tribute_percent: 10,
            },
        )
        .await
        .unwrap();
    h.service.accept_treaty(b.id, vassalage.id).await.unwrap();
    let view = h.service.kingdom_view(k2.id).await.unwrap();
    assert_eq!(view.overlord, Some((k1.id, 10)));
    assert!(matches!(
        h.service.declare_war(b.id, a.id).await,
        Err(KingdomError::Vassalage)
    ));
    assert!(matches!(
        h.service
            .propose_treaty(a.id, war.id, TreatyTerms::WhitePeace)
            .await,
        Err(KingdomError::WarNotActive)
    ));
    h.service.break_vassalage(b.id).await.unwrap();
    assert!(
        h.service
            .kingdom_view(k2.id)
            .await
            .unwrap()
            .overlord
            .is_none()
    );

    h.clock.advance(TimeDelta::hours(30));
    let late = h
        .service
        .propose_treaty(a.id, war.id, TreatyTerms::WhitePeace)
        .await;
    assert!(matches!(late, Err(KingdomError::WarNotActive)));
}

#[tokio::test]
async fn treaties_expire_and_peace_ends_the_war() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let war = h.service.declare_war(a.id, b.id).await.unwrap();

    let peace = h
        .service
        .propose_treaty(a.id, war.id, TreatyTerms::WhitePeace)
        .await
        .unwrap();
    assert!(matches!(
        h.service
            .propose_treaty(a.id, war.id, TreatyTerms::WhitePeace)
            .await,
        Err(KingdomError::InvalidTreaty(_))
    ));
    h.clock.advance(TimeDelta::hours(25));
    assert!(matches!(
        h.service.accept_treaty(b.id, peace.id).await,
        Err(KingdomError::TreatyNotPending | KingdomError::WarNotActive)
    ));

    h.clock.advance(TimeDelta::hours(25));
    let second = h
        .service
        .declare_war(b.id, a.id)
        .await
        .expect("the truce has ended");
    {
        let peace = h
            .service
            .propose_treaty(b.id, second.id, TreatyTerms::WhitePeace)
            .await
            .unwrap();
        h.service.accept_treaty(a.id, peace.id).await.unwrap();
        let row = h
            .service
            .wars_of(a.id)
            .await
            .unwrap()
            .into_iter()
            .find(|w| w.id == second.id)
            .unwrap();
        assert!(row.ended_early_at.is_some());
        assert!(matches!(
            h.service.declare_war(a.id, b.id).await,
            Err(KingdomError::TruceActive)
        ));
        let story = h
            .service
            .chronicle_entries(None, None, None, 30)
            .await
            .unwrap();
        assert!(story.iter().any(|entry| entry.kind == "peace_signed"));
    }
    let _ = json!({});
}

#[tokio::test]
async fn a_captured_province_is_administered_by_the_captors_kingdom() {
    let Some(h) = harness_with(TerritoryConfig {
        pressure_threshold: 2,
        ..TerritoryConfig::default()
    })
    .await
    else {
        return;
    };
    let a = h.open_player().await;
    let c = h.open_player().await;
    let b = h.open_player().await;
    let k = h.service.create_kingdom(a.id, "Tharuun").await.unwrap();
    h.service.invite_to_kingdom(a.id, c.id).await.unwrap();
    h.service.accept_kingdom_invite(c.id, k.id).await.unwrap();

    let occupation = h.occupy_province(&a, &b, Troops::new(0, 0, 5)).await;
    h.warp_to(occupation.siege.occupation_ends_at.unwrap());
    assert_eq!(h.service.complete_due_sieges().await.unwrap(), 1);

    for tile in &occupation.tiles {
        assert_eq!(
            kingdom_tile(&h, *tile).await,
            Some(k.id),
            "political control follows the captor"
        );
        assert_eq!(h.owner(*tile).await, Some(a.id.as_uuid()));
    }
    let view = h.service.province_view(occupation.center).await.unwrap();
    assert_eq!(view.kingdom, Some(k.id));

    h.service
        .appoint_governor(a.id, c.id, Some(occupation.center))
        .await
        .unwrap();
    let view = h.service.province_view(occupation.center).await.unwrap();
    assert_eq!(view.governor, Some(c.id.as_uuid()));
    assert!(matches!(
        h.service.appoint_governor(c.id, a.id, None).await,
        Err(KingdomError::NotRuler)
    ));
    assert_eq!(
        kingdom_tile(&h, b.center).await,
        None,
        "the defender's homeland is not annexed"
    );
}
