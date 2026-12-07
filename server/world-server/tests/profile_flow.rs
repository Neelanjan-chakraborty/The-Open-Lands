//! Live PostgreSQL verification of names, profiles, the walkthrough and achievements.
//! Skipped unless `DATABASE_URL` is set.

mod common;

use chrono::TimeDelta;
use common::harness;
use tol_model::ResourceKind;
use tol_world::ProfileError;

#[tokio::test]
async fn a_name_is_unique_across_look_alikes_and_changes_once_a_week() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let tag = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
    let a = h.open_player().await;
    let b = h.open_player().await;
    let name = format!("Neel{tag}");

    let bad = h.service.check_name(b.id, "x!").await.unwrap();
    assert!(!bad.valid && bad.reason.is_some());
    assert!(h.service.check_name(b.id, &name).await.unwrap().available);

    assert_eq!(h.service.set_name(a.id, &name).await.unwrap(), name);
    // the same name, in other cases, with spaces or look-alikes, is taken
    for other in [
        name.to_uppercase(),
        name.replace("Neel", "Ne el"),
        name.replace("Neel", "Ne_el"),
        name.replace("Neel", "NeeI"),
    ] {
        let check = h.service.check_name(b.id, &other).await.unwrap();
        assert!(check.valid && !check.available, "{other}");
        assert!(!check.suggestions.is_empty(), "{other} gets suggestions");
        assert!(matches!(
            h.service.set_name(b.id, &other).await,
            Err(ProfileError::NameTaken)
        ));
    }
    // the owner may keep asking for it
    assert!(h.service.check_name(a.id, &name).await.unwrap().available);
    assert!(matches!(
        h.service.set_name(b.id, "Admin").await,
        Err(ProfileError::InvalidName(_))
    ));

    // a second change inside the cooldown is refused, a week later it works
    assert!(matches!(
        h.service.set_name(a.id, &format!("Quick{tag}")).await,
        Err(ProfileError::NameCooldown(_))
    ));
    h.clock.advance(TimeDelta::days(8));
    h.service
        .set_name(a.id, &format!("Quick{tag}"))
        .await
        .unwrap();
    // and the old name is free again
    h.service.set_name(b.id, &name).await.unwrap();
    // leaderboards read the display name
    assert_eq!(h.service.profile(b.id).await.unwrap().display_name, name);
}

#[tokio::test]
async fn only_one_of_many_racing_claims_wins_a_name() {
    let Some(h) = harness().await else {
        return;
    };
    let tag = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
    let name = format!("Racer{tag}");
    let mut players = Vec::new();
    for _ in 0..6 {
        players.push(h.open_player().await);
    }
    let results = futures_util_join(
        players
            .iter()
            .map(|p| {
                let service = h.service.clone();
                let (id, name) = (p.id, name.clone());
                tokio::spawn(async move { service.set_name(id, &name).await })
            })
            .collect(),
    )
    .await;
    let wins = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(wins, 1, "{results:?}");
    assert!(
        results
            .iter()
            .filter(|r| r.is_err())
            .all(|r| matches!(r, Err(ProfileError::NameTaken)))
    );
}

async fn futures_util_join<T: Send + 'static>(handles: Vec<tokio::task::JoinHandle<T>>) -> Vec<T> {
    let mut out = Vec::new();
    for handle in handles {
        out.push(handle.await.unwrap());
    }
    out
}

#[tokio::test]
async fn achievements_track_progress_pay_once_and_unlock_titles() {
    let Some(h) = harness().await else {
        return;
    };
    let p = h.open_player().await;
    h.set_amounts(p.id, 0, 0, 0, 0).await;

    let list = h.service.achievements(p.id).await.unwrap();
    let first = list.iter().find(|a| a.def.id == "first_harvest").unwrap();
    assert_eq!(first.progress, 0);
    assert!(matches!(
        h.service.claim_achievement(p.id, "first_harvest").await,
        Err(ProfileError::NothingToClaim)
    ));
    assert!(matches!(
        h.service.claim_achievement(p.id, "nope").await,
        Err(ProfileError::UnknownAchievement)
    ));

    // a harvest counts
    let config = h.service.config();
    let (tile, index) = tol_core::hex::spiral(p.center, 6)
        .into_iter()
        .filter(|c| tol_core::worldgen::contains(&config, *c))
        .find_map(|c| {
            tol_core::props::tile_props(&config, c)
                .into_iter()
                .find(|pr| pr.index >= 200 && tol_core::props::yield_of(pr.def.class).is_some())
                .map(|pr| (c, pr.index))
        })
        .expect("a camp prop");
    h.service.harvest(p.id, tile, index).await.unwrap();
    let profile = h.service.profile(p.id).await.unwrap();
    assert_eq!(profile.stats.harvests, 1);
    assert!(profile.claimable >= 1);

    let before =
        h.amount(p.id, ResourceKind::Food).await + h.amount(p.id, ResourceKind::Wood).await;
    let claim = h
        .service
        .claim_achievement(p.id, "first_harvest")
        .await
        .unwrap();
    assert!(claim.reward.food + claim.reward.wood > 0);
    let after = h.amount(p.id, ResourceKind::Food).await + h.amount(p.id, ResourceKind::Wood).await;
    assert!(after > before, "the reward was paid");
    // paid once
    assert!(matches!(
        h.service.claim_achievement(p.id, "first_harvest").await,
        Err(ProfileError::NothingToClaim)
    ));

    // titles: the walkthrough milestone grants "Settler"; an unearned title is refused
    assert!(matches!(
        h.service
            .update_profile(p.id, None, None, Some("Settler"))
            .await,
        Err(ProfileError::InvalidProfile(_))
    ));
    h.service.set_tutorial_step(p.id, 100).await.unwrap();
    let claim = h.service.claim_achievement(p.id, "tutorial").await.unwrap();
    assert_eq!(claim.title.as_deref(), Some("Settler"));
    h.service
        .update_profile(p.id, Some(3), Some("Hello there"), Some("Settler"))
        .await
        .unwrap();
    let profile = h.service.profile(p.id).await.unwrap();
    assert_eq!(
        (
            profile.avatar,
            profile.bio.as_str(),
            profile.title.as_deref()
        ),
        (3, "Hello there", Some("Settler"))
    );
    assert_eq!(profile.tutorial_step, 100);
    // the walkthrough step only moves forward
    h.service.set_tutorial_step(p.id, 2).await.unwrap();
    assert_eq!(h.service.profile(p.id).await.unwrap().tutorial_step, 100);
    assert!(matches!(
        h.service.update_profile(p.id, Some(99), None, None).await,
        Err(ProfileError::InvalidProfile(_))
    ));
    assert!(matches!(
        h.service
            .update_profile(p.id, None, Some(&"x".repeat(81)), None)
            .await,
        Err(ProfileError::InvalidProfile(_))
    ));

    // what others see
    let public = h.service.public_profile(p.id).await.unwrap();
    assert_eq!(public.title.as_deref(), Some("Settler"));
    assert_eq!(public.stats.harvests, 1);
}

#[tokio::test]
async fn deleting_an_account_frees_the_name() {
    let Some(h) = harness().await else {
        return;
    };
    let tag = uuid::Uuid::new_v4().simple().to_string()[..6].to_string();
    let a = h.open_player().await;
    let b = h.open_player().await;
    let name = format!("Gone{tag}");
    h.service.set_name(a.id, &name).await.unwrap();
    let user: (uuid::Uuid,) = sqlx::query_as("SELECT user_id FROM players WHERE id = $1")
        .bind(a.id.as_uuid())
        .fetch_one(&h.pool)
        .await
        .unwrap();
    h.service.delete_account(user.0, a.id).await.unwrap();
    assert_eq!(
        h.service.profile(a.id).await.unwrap().display_name,
        "Former player"
    );
    h.service.set_name(b.id, &name).await.unwrap();
}
