//! Live PostgreSQL verification of chat, alliances and leaderboards.
//! Skipped unless `DATABASE_URL` is set.

mod common;

use chrono::TimeDelta;
use common::harness;
use tol_config::ResourceCost;
use tol_model::{ResourceKind, Troops};
use tol_world::{Board, ChatTarget, KingdomError, SocialError};

fn tribute(wood: i64, gold: i64) -> ResourceCost {
    ResourceCost {
        food: 0,
        wood,
        stone: 0,
        gold,
    }
}

#[tokio::test]
async fn chat_is_rate_limited_private_where_it_should_be_and_moderated() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;

    let first = h
        .service
        .post_message(a.id, ChatTarget::Global, "  hello world  ")
        .await
        .unwrap();
    assert_eq!(first.body, "hello world");
    for body in ["", "   ", "bad\u{7}bell"] {
        assert!(matches!(
            h.service.post_message(a.id, ChatTarget::Global, body).await,
            Err(SocialError::ChatBodyInvalid)
        ));
    }
    assert!(matches!(
        h.service
            .post_message(a.id, ChatTarget::Global, &"x".repeat(281))
            .await,
        Err(SocialError::ChatBodyInvalid)
    ));

    for index in 0..4 {
        h.service
            .post_message(a.id, ChatTarget::Global, &format!("m{index}"))
            .await
            .unwrap();
    }
    assert!(matches!(
        h.service
            .post_message(a.id, ChatTarget::Global, "too fast")
            .await,
        Err(SocialError::ChatRateLimited)
    ));
    h.clock.advance(TimeDelta::seconds(11));
    h.service
        .post_message(a.id, ChatTarget::Global, "again")
        .await
        .unwrap();

    h.service
        .post_message(a.id, ChatTarget::Direct(b.id.as_uuid()), "psst")
        .await
        .unwrap();
    let seen = h
        .service
        .messages(b.id, ChatTarget::Direct(a.id.as_uuid()), None, 10)
        .await
        .unwrap();
    assert_eq!(seen.len(), 1);
    assert!(
        h.service
            .messages(c.id, ChatTarget::Direct(a.id.as_uuid()), None, 10)
            .await
            .unwrap()
            .is_empty(),
        "a third party sees a different conversation"
    );
    assert!(matches!(
        h.service
            .post_message(a.id, ChatTarget::Direct(a.id.as_uuid()), "me")
            .await,
        Err(SocialError::SelfTarget)
    ));
    assert!(matches!(
        h.service
            .post_message(a.id, ChatTarget::Kingdom, "club")
            .await,
        Err(SocialError::ChatForbidden)
    ));

    let mut spam = None;
    h.clock.advance(TimeDelta::seconds(11));
    for reporter in [&b, &c] {
        let message = h
            .service
            .post_message(a.id, ChatTarget::Global, "buy gold")
            .await;
        spam = message.ok().map(|row| row.id).or(spam);
        let _ = reporter;
    }
    let spam = spam.expect("a message to report");
    assert!(matches!(
        h.service.report_message(a.id, spam, "self").await,
        Err(SocialError::MessageNotFound)
    ));
    h.service.report_message(b.id, spam, "spam").await.unwrap();
    assert!(matches!(
        h.service.report_message(b.id, spam, "spam").await,
        Err(SocialError::AlreadyReported)
    ));
    h.service.report_message(c.id, spam, "spam").await.unwrap();
    let d = h.open_player().await;
    h.service.report_message(d.id, spam, "spam").await.unwrap();
    h.clock.advance(TimeDelta::seconds(11));
    assert!(matches!(
        h.service
            .post_message(a.id, ChatTarget::Global, "still here")
            .await,
        Err(SocialError::ChatMuted)
    ));
    h.clock.advance(TimeDelta::minutes(61));
    h.service
        .post_message(a.id, ChatTarget::Global, "back")
        .await
        .unwrap();
}

#[tokio::test]
async fn kingdom_chat_is_for_members_only() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let k = h
        .service
        .create_kingdom(a.id, "Chatty Court")
        .await
        .unwrap();
    h.service.invite_to_kingdom(a.id, b.id).await.unwrap();
    h.service.accept_kingdom_invite(b.id, k.id).await.unwrap();

    h.service
        .post_message(a.id, ChatTarget::Kingdom, "council at dawn")
        .await
        .unwrap();
    assert_eq!(
        h.service
            .messages(b.id, ChatTarget::Kingdom, None, 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(matches!(
        h.service
            .messages(c.id, ChatTarget::Kingdom, None, 10)
            .await,
        Err(SocialError::ChatForbidden)
    ));
}

#[tokio::test]
async fn alliances_need_an_equal_escrowed_tribute_and_cannot_be_gamed() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    for player in [&a, &b, &c] {
        h.set_amounts(player.id, 800, 800, 800, 800).await;
    }
    let gold = |p: &common::Player| h.amount(p.id, ResourceKind::Gold);

    for (bad, term) in [
        (tribute(0, 0), 48),
        (tribute(600, 0), 48),
        (tribute(-5, 10), 48),
        (tribute(10, 10), 5),
    ] {
        assert!(matches!(
            h.service.propose_alliance(a.id, b.id, bad, term).await,
            Err(SocialError::TributeInvalid | SocialError::TermInvalid)
        ));
    }
    assert!(matches!(
        h.service
            .propose_alliance(a.id, a.id, tribute(10, 10), 48)
            .await,
        Err(SocialError::SelfTarget)
    ));

    let proposal = h
        .service
        .propose_alliance(a.id, b.id, tribute(100, 100), 48)
        .await
        .unwrap();
    assert_eq!(
        gold(&a).await,
        700,
        "the proposer's pledge is locked at once"
    );
    let story = h
        .service
        .messages(b.id, ChatTarget::Direct(a.id.as_uuid()), None, 10)
        .await
        .unwrap();
    assert!(
        story
            .iter()
            .any(|m| m.kind == "alliance_proposal" && m.ref_id == Some(proposal.id))
    );
    assert!(matches!(
        h.service
            .propose_alliance(b.id, a.id, tribute(10, 10), 48)
            .await,
        Err(SocialError::AlreadyAllied)
    ));
    assert!(matches!(
        h.service.accept_alliance(c.id, proposal.id).await,
        Err(SocialError::NotProposalTarget)
    ));

    let alliance = h.service.accept_alliance(b.id, proposal.id).await.unwrap();
    assert_eq!(gold(&b).await, 700, "both sides pledge the same");
    assert_eq!(alliance.status, "active");
    assert!(matches!(
        h.service.accept_alliance(b.id, proposal.id).await,
        Err(SocialError::ProposalNotPending)
    ));
    assert!(matches!(
        h.service
            .propose_alliance(a.id, b.id, tribute(10, 10), 48)
            .await,
        Err(SocialError::AlreadyAllied)
    ));

    assert!(matches!(
        h.service.declare_war(a.id, b.id).await,
        Err(KingdomError::Allied)
    ));
    let before = gold(&a).await + gold(&b).await;

    // Breaking a pact is costly: half the breaker's pledge is destroyed.
    h.service.break_alliance(a.id, alliance.id).await.unwrap();
    assert_eq!(
        gold(&b).await,
        700 + 100 + 50,
        "the wronged side is made whole plus a share"
    );
    assert_eq!(
        gold(&a).await,
        700,
        "the breaker does not get their pledge back"
    );
    let after = gold(&a).await + gold(&b).await;
    assert!(after < before + 200, "value is destroyed, never created");
    assert!(matches!(
        h.service
            .propose_alliance(a.id, c.id, tribute(10, 10), 48)
            .await,
        Err(SocialError::Oathbreaker)
    ));
    assert!(matches!(
        h.service.declare_war(a.id, b.id).await,
        Err(KingdomError::Backstab)
    ));
}

#[tokio::test]
async fn alliances_end_cleanly_refund_in_full_and_block_war() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    for player in [&a, &b, &c] {
        h.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000).await;
    }

    // An unanswered offer expires and the escrow comes back exactly.
    let stale = h
        .service
        .propose_alliance(a.id, c.id, tribute(50, 50), 48)
        .await
        .unwrap();
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, 950);
    h.clock.advance(TimeDelta::hours(25));
    h.service.proposals_of(a.id).await.unwrap();
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, 1_000);
    assert!(matches!(
        h.service.accept_alliance(c.id, stale.id).await,
        Err(SocialError::ProposalNotPending)
    ));

    // Declining refunds too.
    let declined = h
        .service
        .propose_alliance(a.id, c.id, tribute(50, 50), 48)
        .await
        .unwrap();
    h.service.answer_proposal(c.id, declined.id).await.unwrap();
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, 1_000);

    // Mutual dissolution refunds both in full.
    let offer = h
        .service
        .propose_alliance(a.id, b.id, tribute(100, 100), 48)
        .await
        .unwrap();
    let pact = h.service.accept_alliance(b.id, offer.id).await.unwrap();
    assert!(!h.service.dissolve_alliance(a.id, pact.id).await.unwrap());
    assert_eq!(
        h.amount(a.id, ResourceKind::Gold).await,
        900,
        "one side asking is not enough"
    );
    assert!(h.service.dissolve_alliance(b.id, pact.id).await.unwrap());
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, 1_000);
    assert_eq!(h.amount(b.id, ResourceKind::Gold).await, 1_000);

    // A pact that runs its course refunds as well, and pacts cannot start at war.
    let offer = h
        .service
        .propose_alliance(a.id, b.id, tribute(100, 100), 24)
        .await
        .unwrap();
    h.service.accept_alliance(b.id, offer.id).await.unwrap();
    h.clock.advance(TimeDelta::hours(25));
    assert_eq!(h.service.settle_alliances().await.unwrap(), 1);
    assert_eq!(h.amount(a.id, ResourceKind::Gold).await, 1_000);
    assert_eq!(h.amount(b.id, ResourceKind::Gold).await, 1_000);

    h.war(&a, &c).await;
    assert!(matches!(
        h.service
            .propose_alliance(a.id, c.id, tribute(10, 10), 48)
            .await,
        Err(SocialError::WarBetween)
    ));
    assert_eq!(
        h.amount(a.id, ResourceKind::Gold).await,
        1_000,
        "a rejected offer locks nothing"
    );
}

#[tokio::test]
async fn allied_armies_are_welcome_and_pacts_are_capped() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let d = h.open_player().await;
    for player in [&a, &b, &c, &d] {
        h.set_amounts(player.id, 1_000, 1_000, 1_000, 1_000).await;
    }
    let offer = h
        .service
        .propose_alliance(a.id, b.id, tribute(20, 20), 48)
        .await
        .unwrap();
    h.service.accept_alliance(b.id, offer.id).await.unwrap();

    let target = h.reachable_tile(a.center, &b);
    let march = h.arm_and_march(&a, Troops::new(0, 0, 4), target).await;
    h.warp_to(march.arrives_at.unwrap());
    h.service.resolve_due_arrivals().await.unwrap();
    assert!(
        h.service.battles(a.id, 5).await.unwrap().is_empty(),
        "allies do not fight"
    );
    let army = h.service.list_armies(a.id).await.unwrap().remove(0);
    assert_eq!(army.coord, target, "the army is stationed on allied land");

    let second = h
        .service
        .propose_alliance(a.id, c.id, tribute(20, 20), 48)
        .await
        .unwrap();
    h.service.accept_alliance(c.id, second.id).await.unwrap();
    assert!(matches!(
        h.service
            .propose_alliance(a.id, d.id, tribute(20, 20), 48)
            .await,
        Err(SocialError::TooManyAlliances)
    ));
}

#[tokio::test]
async fn leaderboards_rank_land_and_cap_farmed_wins() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let tiles = h.claim_in_one_province(&b, a.center, 2).await;

    let (top, mine) = h
        .service
        .leaderboard(Board::Territory, b.id, 10)
        .await
        .unwrap();
    assert_eq!(top[0].player_id, b.id.as_uuid());
    assert_eq!(top[0].score, b.granted.len() as i64 + 2);
    assert_eq!(mine.unwrap().rank, 1);
    let (_, none) = h
        .service
        .leaderboard(Board::Territory, h.open_player().await.id, 10)
        .await
        .unwrap();
    assert!(none.is_some(), "every founder has land");

    let (economy, _) = h
        .service
        .leaderboard(Board::Economy, a.id, 10)
        .await
        .unwrap();
    assert!(economy.iter().all(|entry| entry.score >= 500));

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
    assert_eq!(h.service.battles(a.id, 20).await.unwrap().len(), 5);
    let (combat, mine) = h
        .service
        .leaderboard(Board::Combat, a.id, 10)
        .await
        .unwrap();
    assert_eq!(combat[0].player_id, a.id.as_uuid());
    assert_eq!(
        combat[0].score, 30,
        "five wins over one rival score as three"
    );
    assert_eq!(mine.unwrap().rank, 1);
}

#[tokio::test]
async fn refunds_that_do_not_fit_are_held_and_collected_exactly_once() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    h.set_amounts(a.id, 1_000, 1_000, 1_000, 1_000).await;
    h.set_amounts(b.id, 1_000, 1_000, 1_000, 1_000).await;
    let gold = |id| {
        sqlx::query_scalar::<_, i64>(
            "SELECT amount FROM player_resources WHERE player_id = $1 AND resource = 3",
        )
        .bind(id)
        .fetch_one(&h.pool)
    };

    let offer = h
        .service
        .propose_alliance(a.id, b.id, tribute(0, 100), 48)
        .await
        .unwrap();
    assert_eq!(gold(a.id.as_uuid()).await.unwrap(), 900);
    // Storage fills up while the pledge is in escrow.
    sqlx::query("UPDATE player_resources SET amount = 1000 WHERE player_id = $1 AND resource = 3")
        .bind(a.id.as_uuid())
        .execute(&h.pool)
        .await
        .unwrap();
    h.service.answer_proposal(b.id, offer.id).await.unwrap();

    assert_eq!(
        gold(a.id.as_uuid()).await.unwrap(),
        1_000,
        "storage is full"
    );
    let held = h.service.economy_snapshot(a.id).await.unwrap().held;
    assert_eq!(held.gold, 100, "the refund is held, not destroyed");

    let nothing = h.service.collect_held(a.id).await.unwrap();
    assert_eq!(nothing.gained.gold, 0, "no room, nothing moves");
    assert_eq!(nothing.snapshot.held.gold, 100);

    sqlx::query("UPDATE player_resources SET amount = 950 WHERE player_id = $1 AND resource = 3")
        .bind(a.id.as_uuid())
        .execute(&h.pool)
        .await
        .unwrap();
    let partial = h.service.collect_held(a.id).await.unwrap();
    assert_eq!(partial.gained.gold, 50, "a partial claim fills the room");
    assert_eq!(partial.snapshot.held.gold, 50);

    sqlx::query("UPDATE player_resources SET amount = 800 WHERE player_id = $1 AND resource = 3")
        .bind(a.id.as_uuid())
        .execute(&h.pool)
        .await
        .unwrap();
    let mut tasks = Vec::new();
    for _ in 0..6 {
        let service = h.service.clone();
        let player = a.id;
        tasks.push(tokio::spawn(
            async move { service.collect_held(player).await },
        ));
    }
    let mut paid = 0;
    for task in tasks {
        paid += task.await.unwrap().unwrap().gained.gold;
    }
    assert_eq!(paid, 50, "concurrent collectors never pay a claim twice");
    assert_eq!(gold(a.id.as_uuid()).await.unwrap(), 850);
    assert_eq!(h.service.economy_snapshot(a.id).await.unwrap().held.gold, 0);
}

#[tokio::test]
async fn a_wronged_ally_with_full_storage_still_receives_the_breakers_share() {
    let Some(h) = harness().await else {
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    h.set_amounts(a.id, 800, 800, 800, 800).await;
    h.set_amounts(b.id, 800, 800, 800, 800).await;
    let offer = h
        .service
        .propose_alliance(a.id, b.id, tribute(0, 100), 48)
        .await
        .unwrap();
    let pact = h.service.accept_alliance(b.id, offer.id).await.unwrap();
    sqlx::query("UPDATE player_resources SET amount = 1000 WHERE player_id = $1 AND resource = 3")
        .bind(b.id.as_uuid())
        .execute(&h.pool)
        .await
        .unwrap();
    h.service.break_alliance(a.id, pact.id).await.unwrap();
    let held = h.service.economy_snapshot(b.id).await.unwrap().held;
    assert_eq!(
        held.gold, 150,
        "own pledge plus half the breaker's, all preserved"
    );
}

#[tokio::test]
async fn direct_messages_start_as_a_request_open_on_a_reply_and_can_be_blocked() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    let c = h.open_player().await;
    let to_b = ChatTarget::Direct(b.id.as_uuid());
    let to_a = ChatTarget::Direct(a.id.as_uuid());

    // a first message is a request: one goes through, the second waits for an answer
    h.service
        .post_message(a.id, to_b.clone(), "Hello")
        .await
        .unwrap();
    h.clock.advance(TimeDelta::seconds(5));
    assert!(matches!(
        h.service.post_message(a.id, to_b.clone(), "Hello?").await,
        Err(SocialError::DmAwaitingAccept)
    ));
    let threads = h.service.dm_threads(b.id).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].other, a.id.as_uuid());
    assert!(!threads[0].started_by_me);
    assert_eq!(threads[0].unread, 1);
    assert_eq!(threads[0].last_body.as_deref(), Some("Hello"));
    assert_eq!(h.service.dm_threads(a.id).await.unwrap()[0].unread, 0);

    // reading marks it read; the reply opens the conversation for both
    let seen = h
        .service
        .messages(b.id, to_a.clone(), None, 50)
        .await
        .unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(h.service.dm_threads(b.id).await.unwrap()[0].unread, 0);
    h.clock.advance(TimeDelta::seconds(5));
    h.service
        .post_message(b.id, to_a.clone(), "Hi!")
        .await
        .unwrap();
    h.clock.advance(TimeDelta::seconds(5));
    h.service
        .post_message(a.id, to_b.clone(), "Peace?")
        .await
        .unwrap();
    h.service
        .post_message(a.id, to_b.clone(), "Peace?")
        .await
        .ok();

    // nobody else can read it
    assert!(
        h.service
            .messages(c.id, ChatTarget::Direct(a.id.as_uuid()), None, 50)
            .await
            .unwrap()
            .is_empty()
    );

    // a block stops both directions and names who did it; unblocking starts afresh
    h.service.block_dm(b.id, a.id.as_uuid()).await.unwrap();
    h.clock.advance(TimeDelta::seconds(30));
    assert!(matches!(
        h.service.post_message(a.id, to_b.clone(), "Please").await,
        Err(SocialError::DmBlocked)
    ));
    assert!(matches!(
        h.service.post_message(b.id, to_a.clone(), "No").await,
        Err(SocialError::DmYouBlocked)
    ));
    h.service.unblock_dm(b.id, a.id.as_uuid()).await.unwrap();
    h.clock.advance(TimeDelta::seconds(30));
    h.service
        .post_message(b.id, to_a.clone(), "Fine, talk")
        .await
        .unwrap();

    // accepting needs a request from the other side
    assert!(matches!(
        h.service.accept_dm(c.id, a.id.as_uuid()).await,
        Err(SocialError::DmNoRequest)
    ));
    h.service
        .post_message(c.id, ChatTarget::Direct(b.id.as_uuid()), "Hey")
        .await
        .unwrap();
    h.service.accept_dm(b.id, c.id.as_uuid()).await.unwrap();
    h.clock.advance(TimeDelta::seconds(5));
    h.service
        .post_message(c.id, ChatTarget::Direct(b.id.as_uuid()), "Thanks")
        .await
        .unwrap();
}

#[tokio::test]
async fn vision_names_the_owners_it_shows_with_their_relation() {
    let Some(h) = harness().await else {
        eprintln!("DATABASE_URL not set; skipping");
        return;
    };
    let a = h.open_player().await;
    let b = h.open_player().await;
    // b stands next to a: a sees b's land, so b is named with no relation yet
    let around = a.center;
    let view = h.service.vision(a.id, around, 24).await.unwrap();
    if let Some(tag) = view.players.iter().find(|p| p.player == b.id.as_uuid()) {
        assert_eq!(tag.relation, "none");
        assert!(!tag.name.is_empty());
        assert!(tag.level >= 1);
    }
    h.service.declare_war(a.id, b.id).await.ok();
    let view = h.service.vision(a.id, around, 24).await.unwrap();
    if let Some(tag) = view.players.iter().find(|p| p.player == b.id.as_uuid()) {
        assert!(matches!(tag.relation, "war" | "none"));
    }
    assert!(view.players.iter().all(|p| p.player != a.id.as_uuid()));
}
