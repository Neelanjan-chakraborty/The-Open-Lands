//! The server connection (Phase VI).
//!
//! A worker thread owns the HTTP session: it signs in with a guest account the device creates for itself (no typing
//! needed on a phone; the credentials live in the app's private storage), founds a settlement on the first run,
//! keeps the player's economy and territory fresh, and sends build orders. The game thread only reads a shared
//! snapshot (`Session`) and queues commands, so a slow network never stalls a frame.
//!
//! The server address is `TOL_API_URL` (read at run time on the desktop, baked in at build time for a phone).
//! `http://` is for development on a LAN; a release build refuses a cleartext address (see build.rs).

use crate::{
    battle::{self, BattleShared},
    netlive::{self, LiveShared},
};
use std::{
    collections::HashSet,
    io::Read,
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
    thread,
    time::Duration,
};

use bevy::prelude::*;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tol_model::{ArmyId, BuildingKind, UnitKind};
use tol_protocol::{
    auth::{AuthResponse, RegisterRequest},
    economy::{BuildRequest, CollectResponse, ConstructionResponse, EconomySnapshotResponse},
    military::{
        ArmiesResponse, ArmyDto, MergeArmyRequest, MoveArmyRequest, TrainRequest, TrainingResponse,
    },
    territory::{
        ClaimTileRequest, ClaimTileResponse, FoundSettlementRequest, FoundSettlementResponse,
        SettlementDto, TerritoryResponse,
    },
};

/// How often the economy is re-read while nothing else happens.
/// Everything is read again this often; between those, a light pulse (buildings and building sites in sight, trees
/// that were cut) runs every [`PULSE`] and whenever the world connection (`netlive`) says something changed.
const REFRESH: Duration = Duration::from_secs(4);
const PULSE: Duration = Duration::from_millis(3000);

pub enum Command {
    /// The world connection saw a change: read what is around me again (not a full refresh).
    Pulse,
    Build {
        kind: BuildingKind,
        q: i32,
        r: i32,
    },
    Collect,
    /// Claim a free tile next to my territory.
    /// Buy the tile and its six neighbours in one go, at a discount.
    ClaimHive {
        q: i32,
        r: i32,
    },
    Claim {
        q: i32,
        r: i32,
    },
    /// Remember how far the walkthrough got (100 = finished).
    TutorialStep {
        step: i16,
    },
    /// Claim every reached tier of an achievement (quietly: nothing to claim is not an error).
    ClaimAchievement {
        id: String,
    },
    /// Link this account to the Google Play Games account the code belongs to.
    LinkGoogle {
        code: String,
    },
    /// Switch to the account linked to the Google Play Games account the code belongs to.
    GoogleLogin {
        code: String,
    },
    /// Show a short message in the toast chip.
    Toast {
        text: String,
    },
    /// Load my achievements and milestones.
    LoadAchievements,
    /// Load another player's public profile.
    LoadPublic {
        id: uuid::Uuid,
    },
    /// Change the avatar, bio or title.
    UpdateProfile {
        avatar: Option<i16>,
        bio: Option<String>,
        title: Option<String>,
    },
    /// Forget this device's account and start a new guest (the old one stays on the server).
    SwitchAccount,
    /// Delete my account for good.
    DeleteAccount,
    /// Ask whether a name is acceptable and free.
    CheckName {
        name: String,
    },
    /// Choose my name.
    SetName {
        name: String,
    },
    /// Put a finished building down on another tile of my land.
    MoveBuilding {
        id: uuid::Uuid,
        q: i32,
        r: i32,
    },
    /// Say something in the world chat.
    Say {
        body: String,
        /// To my kingdom instead of everyone.
        team: bool,
    },
    /// Accept an alliance offer.
    AcceptOffer {
        id: uuid::Uuid,
    },
    /// Open (or close, with `None`) a direct-message conversation: its messages are read from then on.
    DmWith(Option<uuid::Uuid>),
    /// Send a direct message.
    DmSay {
        to: uuid::Uuid,
        body: String,
    },
    DmAccept(uuid::Uuid),
    DmBlock(uuid::Uuid),
    DmUnblock(uuid::Uuid),
    /// Offer a pact (the default terms) to a player.
    Ally {
        target: uuid::Uuid,
    },
    /// End one of my pacts.
    BreakAlliance {
        id: uuid::Uuid,
    },
    /// Declare war on `target` (unless `declare` is false: already at war) and march an army to their town hall.
    Attack {
        target: uuid::Uuid,
        declare: bool,
        army: ArmyId,
        q: i32,
        r: i32,
    },
    /// Cut, mine or forage a prop on my land.
    Harvest {
        q: i32,
        r: i32,
        prop: u8,
    },
    /// Queue training batches of one unit kind (each becomes an army beside its building).
    Train {
        kind: UnitKind,
        batches: i32,
    },
    /// Take a batch out of the training queue (refunded).
    CancelTraining {
        id: uuid::Uuid,
    },
    /// Fold one idle army into another on the same tile.
    Merge {
        from: ArmyId,
        into: ArmyId,
    },
    /// Repair a damaged or ruined building (takes a builder).
    Repair {
        id: uuid::Uuid,
    },
    /// Send an idle army to a tile.
    March {
        id: ArmyId,
        q: i32,
        r: i32,
    },
}

/// Chat, ranking and alliance data for the world panel.
#[derive(Default, Clone)]
pub struct Social {
    pub chat: Vec<tol_protocol::ChatMessageDto>,
    /// My kingdom's chat; `None` when I have no kingdom (the server refuses the channel).
    pub team_chat: Option<Vec<tol_protocol::ChatMessageDto>>,
    /// Territory, economy and combat boards (top ten and my own row), in that order.
    pub boards: Vec<tol_protocol::LeaderboardResponse>,
    /// The latest world chronicle entries, newest first.
    pub feed: Vec<tol_protocol::world_state::ChronicleEntryDto>,
    pub offers: Vec<tol_protocol::AllianceProposalDto>,
    /// My pacts (to tell who is an ally, and to break one).
    pub alliances: Vec<tol_protocol::AllianceDto>,
    /// My direct-message conversations, newest first.
    pub dm_threads: Vec<tol_protocol::social::DmThreadDto>,
    /// The conversation that is open, and its messages (oldest first).
    pub dm_with: Option<uuid::Uuid>,
    pub dm_messages: Vec<tol_protocol::ChatMessageDto>,
}

#[derive(Default, Clone)]
pub struct ApiState {
    /// One line for the HUD: what the connection is doing.
    pub status: String,
    pub signed_in: bool,
    pub username: String,
    /// My capital tile.
    pub home: Option<(i32, i32)>,
    pub player_id: Option<uuid::Uuid>,
    /// My profile (name, title, avatar, walkthrough step ...).
    pub profile: Option<tol_protocol::profile::ProfileResponse>,
    /// My achievements and milestones (loaded when the menu opens).
    pub achievements: Vec<tol_protocol::profile::AchievementDto>,
    /// The public profile being looked at.
    pub public: Option<tol_protocol::profile::PublicProfile>,
    /// Google sign-in is set up on this server.
    pub google_enabled: bool,
    /// The web client id to ask Google for a sign-in code with (`dev` on a dev server).
    pub google_client_id: Option<String>,
    /// The last answer to a name check: (the name asked about, the answer).
    pub name_check: Option<(String, tol_protocol::profile::NameCheckResponse)>,
    pub economy: Option<EconomySnapshotResponse>,
    /// My armies.
    pub armies: Vec<ArmyDto>,
    /// The central training queue (batches, oldest first) and its size.
    pub training: Option<TrainingResponse>,
    /// What I can see of other players (their land, armies and any buildings allies share).
    pub vision: Option<tol_protocol::VisionResponse>,
    /// Worn ground (desire paths): tiles that marching armies keep crossing, with their wear.
    pub traffic: Vec<tol_protocol::harvest::TrafficTileDto>,
    /// The last prop I harvested (tile, prop index) and a counter that changes with each one.
    pub last_harvest: Option<(i32, i32, u8)>,
    pub harvest_seq: u64,
    /// Props that are gone for now, until they grow back.
    pub depleted: Vec<tol_protocol::harvest::DepletedPropDto>,
    /// The social side: chat, the leaderboard and alliance offers.
    pub social: Social,
    /// Tiles I own.
    pub territory: HashSet<(i32, i32)>,
    /// Server time minus this device's clock, so countdowns follow the server's clock.
    pub clock_offset_ms: i64,
    /// The last result or error of an order, for a toast.
    pub message: Option<String>,
    /// Bumped on every change, so the game thread copies only when something happened.
    pub revision: u64,
    /// Bumped by every pulse: the game thread then copies only the live parts (vision, depleted props),
    /// so the panels are not rebuilt every second.
    pub live_seq: u64,
}

impl ApiState {
    fn set_economy(&mut self, economy: EconomySnapshotResponse) {
        self.clock_offset_ms = (economy.server_time - chrono::Utc::now()).num_milliseconds();
        self.economy = Some(economy);
    }

    /// Tiles in sight that belong to someone else.
    pub fn foreign_tiles(&self) -> Vec<&tol_protocol::VisibleTileDto> {
        self.vision.as_ref().map_or_else(Vec::new, |v| {
            v.tiles
                .iter()
                .filter(|t| t.owner_player_id.is_some() && !self.territory.contains(&(t.q, t.r)))
                .collect()
        })
    }

    /// Armies in sight that are not mine.
    pub fn foreign_armies(&self) -> Vec<&tol_protocol::VisibleArmyDto> {
        self.vision.as_ref().map_or_else(Vec::new, |v| {
            v.armies
                .iter()
                .filter(|a| !self.armies.iter().any(|m| m.id.as_uuid() == a.id))
                .collect()
        })
    }

    /// The server's idea of now.
    pub fn server_now(&self) -> chrono::DateTime<chrono::Utc> {
        chrono::Utc::now() + chrono::TimeDelta::milliseconds(self.clock_offset_ms)
    }
}

#[derive(serde::Deserialize)]
struct MoveDone {
    army: ArmyDto,
}

/// What the game reads each frame (a copy of the shared state).
#[derive(Resource, Default)]
pub struct Session {
    pub state: ApiState,
}

#[derive(Resource)]
pub struct Api {
    shared: Arc<Mutex<ApiState>>,
    tx: Mutex<mpsc::Sender<Command>>,
    live: Arc<Mutex<LiveShared>>,
    battle: Arc<Mutex<BattleShared>>,
}

impl Api {
    /// The live battle, if it changed since `seen`.
    pub fn battle_view(&self, seen: &mut u64) -> Option<crate::battle::BattleView> {
        let b = self.battle.lock().ok()?;
        if b.seq == *seen {
            return None;
        }
        *seen = b.seq;
        Some(b.view())
    }

    /// Send an order to one of my squads in the live battle.
    pub fn battle_order(&self, squad: tol_model::UnitKind, action: tol_core::realtime::Action) {
        if let Ok(mut b) = self.battle.lock() {
            b.outbox
                .push(tol_protocol::LiveClientMessage { squad, action });
        }
    }

    /// Put the battle card away.
    pub fn battle_close(&self) {
        if let Ok(mut b) = self.battle.lock() {
            b.closed = true;
            b.seq += 1;
        }
    }

    /// Show a made-up battle (`TOL_BATTLE=1`).
    pub fn battle_mock(
        &self,
        side: tol_core::realtime::Side,
        snapshot: tol_core::realtime::Snapshot,
    ) {
        if let Ok(mut b) = self.battle.lock() {
            b.battle = Some((uuid::Uuid::nil(), side));
            b.snapshot = Some(snapshot);
            b.seq += 1;
        }
    }

    /// My builders, for the world connection to report (it sends only when they differ from the last report).
    pub fn set_crew(&self, marks: Vec<tol_protocol::presence::CrewMarkDto>) {
        if let Ok(mut s) = self.live.lock()
            && s.out != marks
        {
            s.out = marks;
            s.out_seq += 1;
        }
    }

    /// The other players' builders, if there is a newer snapshot than `seen`.
    pub fn crews_since(
        &self,
        seen: &mut u64,
    ) -> Option<Vec<tol_protocol::presence::RemoteCrewDto>> {
        let s = self.live.lock().ok()?;
        if s.others_seq == *seen {
            return None;
        }
        *seen = s.others_seq;
        Some(s.others.clone())
    }

    pub fn send(&self, command: Command) {
        if let Ok(tx) = self.tx.lock() {
            let _ = tx.send(command);
        }
    }
}

pub struct ApiPlugin;

impl Plugin for ApiPlugin {
    fn build(&self, app: &mut App) {
        let shared = Arc::new(Mutex::new(ApiState {
            status: "connecting".into(),
            ..ApiState::default()
        }));
        let live = Arc::new(Mutex::new(LiveShared::default()));
        let battle_state = Arc::new(Mutex::new(BattleShared::default()));
        let (tx, rx) = mpsc::channel();
        if std::env::var_os("TOL_OFFLINE").is_none() {
            let worker_state = shared.clone();
            let worker_live = live.clone();
            thread::Builder::new()
                .name("tol-api".into())
                .spawn(move || run(&base_url(), &worker_state, &worker_live, &rx))
                .expect("spawn the API thread");
            netlive::spawn(base_url(), live.clone(), tx.clone());
            let token_source = live.clone();
            battle::spawn(
                base_url(),
                move || token_source.lock().ok().and_then(|s| s.token.clone()),
                battle_state.clone(),
            );
        } else if let Ok(mut s) = shared.lock() {
            s.status = "offline".into();
        }
        app.insert_resource(Api {
            shared,
            tx: Mutex::new(tx),
            live,
            battle: battle_state,
        })
        .init_resource::<Session>()
        .add_systems(PreUpdate, sync_session);
    }
}

fn sync_session(api: Res<Api>, mut session: ResMut<Session>) {
    let Ok(shared) = api.shared.lock() else {
        return;
    };
    if shared.revision != session.state.revision {
        session.state = shared.clone();
    } else if shared.live_seq != session.state.live_seq {
        let state = &mut session.state;
        state.vision.clone_from(&shared.vision);
        state.depleted.clone_from(&shared.depleted);
        state.live_seq = shared.live_seq;
    }
}

fn base_url() -> String {
    std::env::var("TOL_API_URL")
        .ok()
        .or_else(|| option_env!("TOL_API_URL").map(str::to_owned))
        .unwrap_or_else(|| "http://127.0.0.1:8080".to_owned())
}

// ------------------------------------------------------------------------------------------------ guest account

#[derive(serde::Serialize, serde::Deserialize)]
struct Guest {
    username: String,
    password: String,
    /// The last access token and when it expires (unix seconds): reused, so a launch does not need to sign in.
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    expires: i64,
    /// Single-use refresh token: exchanged for a new access token without the password.
    #[serde(default)]
    refresh: Option<String>,
}

fn guest_path() -> PathBuf {
    data_dir().join(".the-open-lands-guest.json")
}

fn save_guest(g: &Guest) {
    if let Ok(text) = serde_json::to_string(g) {
        let _ = std::fs::write(guest_path(), text);
    }
}

/// Drop the stored token (it was refused), so the next attempt signs in again.
fn forget_token() {
    if let Some(mut g) = std::fs::read_to_string(guest_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Guest>(&s).ok())
    {
        g.token = None;
        save_guest(&g);
    }
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

pub(crate) fn data_dir() -> PathBuf {
    #[cfg(target_os = "android")]
    if let Some(app) = bevy::android::ANDROID_APP.get() {
        if let Some(dir) = app.internal_data_path() {
            return dir;
        }
    }
    std::env::var_os("TOL_DATA_DIR")
        .or_else(|| std::env::var_os("HOME"))
        .map_or_else(|| PathBuf::from("."), PathBuf::from)
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut buf);
    }
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// The guest account of this device: loaded from its private storage, or made up on the first run.
fn guest() -> Guest {
    if let Some(g) = std::fs::read_to_string(guest_path())
        .ok()
        .and_then(|s| serde_json::from_str::<Guest>(&s).ok())
    {
        return g;
    }
    let g = Guest {
        username: format!("guest_{}", random_hex(5)),
        password: random_hex(16),
        token: None,
        expires: 0,
        refresh: None,
    };
    save_guest(&g);
    g
}

// ------------------------------------------------------------------------------------------------ HTTP

/// A "failure" that only means: start the session over with what is saved now.
const RESTART: u16 = 1000;

struct Failure {
    status: u16,
    message: String,
}

impl Failure {
    fn net(e: impl std::fmt::Display) -> Self {
        Self {
            status: 0,
            message: format!("no connection ({e})"),
        }
    }
}

struct Http {
    agent: ureq::Agent,
    base: String,
    token: Option<String>,
}

impl Http {
    fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<T, Failure> {
        let url = format!("{}/api/v1{path}", self.base);
        let with_auth = |req: ureq::RequestBuilder<ureq::typestate::WithoutBody>| match &self.token
        {
            Some(t) => req.header("Authorization", format!("Bearer {t}")),
            None => req,
        };
        let mut response = match (method, body) {
            ("GET", _) => with_auth(self.agent.get(&url)).call(),
            ("DELETE", _) => with_auth(self.agent.delete(&url)).call(),
            (_, body) => {
                let mut req = self.agent.post(&url);
                if let Some(t) = &self.token {
                    req = req.header("Authorization", format!("Bearer {t}"));
                }
                req.send_json(body.unwrap_or_else(|| json!({})))
            }
        }
        .map_err(Failure::net)?;
        let status = response.status().as_u16();
        let json: Value = response.body_mut().read_json().unwrap_or(Value::Null);
        if (200..300).contains(&status) {
            serde_json::from_value(json).map_err(Failure::net)
        } else {
            let message = json
                .pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("the server refused that")
                .to_owned();
            Err(Failure {
                status,
                message: format!("{message} (HTTP {status})"),
            })
        }
    }
}

fn set(shared: &Arc<Mutex<ApiState>>, change: impl FnOnce(&mut ApiState)) {
    if let Ok(mut s) = shared.lock() {
        change(&mut s);
        s.revision += 1;
    }
}

/// Sign in with the device's guest account, creating it on the server the first time.
fn sign_in(http: &mut Http, shared: &Arc<Mutex<ApiState>>) -> Result<(), Failure> {
    let mut g = guest();
    if let Some(token) = g.token.clone().filter(|_| g.expires > unix_now() + 120) {
        http.token = Some(token);
        set(shared, |s| {
            s.signed_in = true;
            s.username = g.username.clone();
            s.status = "signed in".into();
        });
        return Ok(());
    }
    set(shared, |s| {
        s.status = format!("signing in as {}", g.username)
    });
    // A refresh token first (no password on the wire); a refused one falls back to the password.
    let refreshed: Option<AuthResponse> = g.refresh.take().and_then(|refresh_token| {
        let body = serde_json::to_value(tol_protocol::RefreshRequest { refresh_token }).ok()?;
        http.call("POST", "/auth/refresh", Some(body)).ok()
    });
    let login = json!({ "username": g.username, "password": g.password });
    let auth: AuthResponse =
        match refreshed.map_or_else(|| http.call("POST", "/auth/login", Some(login)), Ok) {
            Ok(a) => a,
            Err(f) if f.status == 401 => {
                let register = RegisterRequest {
                    username: g.username.clone(),
                    password: g.password.clone(),
                    civilization: None,
                };
                http.call(
                    "POST",
                    "/auth/register",
                    Some(serde_json::to_value(register).map_err(Failure::net)?),
                )?
            }
            Err(f) => return Err(f),
        };
    g.token = Some(auth.token.clone());
    g.expires = auth.expires_at.timestamp();
    g.refresh = auth.refresh_token.clone();
    save_guest(&g);
    http.token = Some(auth.token);
    set(shared, |s| {
        s.signed_in = true;
        s.username = g.username;
        s.status = "signed in".into();
    });
    Ok(())
}

/// Chat, the leaderboards, the chronicle and alliance offers; whatever fails to load is simply left empty. The
/// slow-moving parts (boards, chronicle) are read every third call and otherwise carried over from `previous`.
fn read_social(http: &Http, previous: &Social) -> Social {
    static CALLS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let slow = CALLS
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .is_multiple_of(3)
        || previous.boards.is_empty();
    let chat: Option<tol_protocol::MessagesResponse> = http
        .call("GET", "/chat/messages?channel=global&limit=30", None)
        .ok();
    let team: Option<tol_protocol::MessagesResponse> = http
        .call("GET", "/chat/messages?channel=kingdom&limit=30", None)
        .ok();
    let alliances: Option<tol_protocol::AlliancesResponse> =
        http.call("GET", "/alliances", None).ok();
    let dm_threads: Option<tol_protocol::social::DmThreadsResponse> =
        http.call("GET", "/dm", None).ok();
    let dm_messages: Option<tol_protocol::MessagesResponse> = previous.dm_with.and_then(|with| {
        http.call(
            "GET",
            &format!("/chat/messages?channel=direct&player_id={with}&limit=40"),
            None,
        )
        .ok()
    });
    let (boards, feed) = if slow {
        let boards = ["territory", "economy", "combat"]
            .iter()
            .filter_map(|b| {
                http.call::<tol_protocol::LeaderboardResponse>(
                    "GET",
                    &format!("/leaderboards/{b}?limit=10"),
                    None,
                )
                .ok()
            })
            .collect();
        let feed: Option<tol_protocol::world_state::ChronicleResponse> =
            http.call("GET", "/chronicle?limit=30", None).ok();
        (boards, feed.map(|f| f.entries).unwrap_or_default())
    } else {
        (previous.boards.clone(), previous.feed.clone())
    };
    Social {
        chat: chat.map(|c| c.messages).unwrap_or_default(),
        team_chat: team.map(|c| c.messages),
        boards,
        feed,
        offers: alliances
            .as_ref()
            .map(|a| a.proposals.clone())
            .unwrap_or_default(),
        alliances: alliances.map(|a| a.alliances).unwrap_or_default(),
        dm_threads: dm_threads.map(|d| d.threads).unwrap_or_default(),
        dm_with: previous.dm_with,
        dm_messages: dm_messages.map(|m| m.messages).unwrap_or_default(),
    }
}

fn previous_social(shared: &Arc<Mutex<ApiState>>) -> Social {
    shared.lock().map(|s| s.social.clone()).unwrap_or_default()
}

/// Read my settlement (founding one on the first run), economy and territory.
fn refresh(http: &Http, shared: &Arc<Mutex<ApiState>>, full: bool) -> Result<(), Failure> {
    if full {
        let home: SettlementDto = match http.call("GET", "/settlements/me", None) {
            Ok(h) => h,
            Err(f) if f.status == 404 => {
                let found = FoundSettlementRequest {
                    name: None,
                    q: None,
                    r: None,
                };
                let r: FoundSettlementResponse = http.call(
                    "POST",
                    "/settlements",
                    Some(serde_json::to_value(found).map_err(Failure::net)?),
                )?;
                r.settlement
            }
            Err(f) => return Err(f),
        };
        let territory: TerritoryResponse = http.call("GET", "/territory", None)?;
        // A settled player always owns land. None means this saved guest belongs to another (older) world:
        // forget it, so the next sign-in makes a fresh guest that settles on a starter camp here.
        if territory.tiles.is_empty() {
            let _ = std::fs::remove_file(guest_path());
            return Err(Failure {
                status: 401,
                message: "that saved account belongs to another world; starting a new one".into(),
            });
        }
        set(shared, |s| {
            s.home = Some((home.q, home.r));
            s.player_id = Some(home.player_id.as_uuid());
            s.territory = territory.tiles.iter().map(|t| (t.q, t.r)).collect();
        });
    }
    // The live mirror's link (only when the server runs one): asked for again before it lapses, and at most
    // every five minutes (a server without a mirror refuses every time).
    static LINK_ASKED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    if crate::live::link_expires().is_none_or(|at| at < unix_now() + 600)
        && LINK_ASKED.load(std::sync::atomic::Ordering::Relaxed) < unix_now() - 300
        && {
            LINK_ASKED.store(unix_now(), std::sync::atomic::Ordering::Relaxed);
            true
        }
        && let Ok(link) =
            http.call::<tol_protocol::MirrorLinkResponse>("POST", "/mirror/link", None)
    {
        crate::live::offer_link(&link);
    }
    let profile: Option<tol_protocol::profile::ProfileResponse> =
        http.call("GET", "/profile", None).ok();
    let google: Option<tol_protocol::profile::AuthConfigResponse> =
        http.call("GET", "/auth/config", None).ok();
    let economy: EconomySnapshotResponse = http.call("GET", "/economy", None)?;
    let armies: ArmiesResponse = http.call("GET", "/armies", None)?;
    let training: Option<TrainingResponse> = http.call("GET", "/training", None).ok();
    let home = shared.lock().ok().and_then(|s| s.home);
    // Other players: what my sight reaches around the capital (a failure here never stops the game).
    let vision: Option<tol_protocol::VisionResponse> = home.and_then(|(q, r)| {
        http.call("GET", &format!("/vision?q={q}&r={r}&radius=20"), None)
            .ok()
    });
    let depleted: Option<tol_protocol::harvest::DepletedPropsResponse> = home.and_then(|(q, r)| {
        http.call("GET", &format!("/harvested?q={q}&r={r}&radius=30"), None)
            .ok()
    });
    let traffic: Option<tol_protocol::harvest::TrafficResponse> = home.and_then(|(q, r)| {
        http.call("GET", &format!("/traffic?q={q}&r={r}&radius=30"), None)
            .ok()
    });
    let social = read_social(http, &previous_social(shared));
    set(shared, |s| {
        s.traffic = traffic.map(|t| t.tiles).unwrap_or_default();
        s.depleted = depleted.map(|d| d.props).unwrap_or_default();
        s.set_economy(economy);
        s.profile = profile.or(s.profile.take());
        s.google_enabled = google.as_ref().is_some_and(|g| g.google);
        s.google_client_id = google.and_then(|g| g.google_client_id);
        s.armies = armies.armies;
        s.training = training.or(s.training.take());
        s.vision = vision;
        s.social = social;
        s.status = "ready".into();
    });
    Ok(())
}

/// The light refresh between full ones: what is being built or has been built in my sight (without the tile
/// list), and the trees and rocks that are gone. A failure here is ignored.
fn pulse(http: &Http, shared: &Arc<Mutex<ApiState>>) {
    let Some((q, r)) = shared.lock().ok().and_then(|s| s.home) else {
        return;
    };
    let vision: Option<tol_protocol::VisionResponse> = http
        .call(
            "GET",
            &format!("/vision?q={q}&r={r}&radius=20&tiles=false"),
            None,
        )
        .ok();
    let depleted: Option<tol_protocol::harvest::DepletedPropsResponse> = http
        .call("GET", &format!("/harvested?q={q}&r={r}&radius=30"), None)
        .ok();
    if let Ok(mut s) = shared.lock() {
        if let Some(mut v) = vision {
            // the tile list only comes with the full refresh: keep the last one
            if let Some(old) = s.vision.take() {
                v.tiles = old.tiles;
                v.intel = old.intel;
            }
            s.vision = Some(v);
        }
        if let Some(d) = depleted {
            s.depleted = d.props;
        }
        s.live_seq += 1;
    }
}

fn handle(http: &Http, shared: &Arc<Mutex<ApiState>>, command: Command) -> Result<(), Failure> {
    match command {
        Command::Build { kind, q, r } => {
            let body = serde_json::to_value(BuildRequest { kind, q, r }).map_err(Failure::net)?;
            let done: ConstructionResponse = http.call("POST", "/buildings", Some(body))?;
            set(shared, |s| {
                s.set_economy(done.economy);
                s.message = Some(format!("Started building a {kind:?} at {q},{r}"));
            });
        }
        Command::MoveBuilding { id, q, r } => {
            let body = serde_json::to_value(tol_protocol::economy::MoveBuildingRequest { q, r })
                .map_err(Failure::net)?;
            let economy: EconomySnapshotResponse =
                http.call("POST", &format!("/buildings/{id}/move"), Some(body))?;
            set(shared, |s| {
                s.set_economy(economy);
                s.message = Some(format!("Moved the building to {q},{r}"));
            });
        }
        Command::TutorialStep { step } => {
            let body = serde_json::to_value(tol_protocol::profile::TutorialRequest { step })
                .map_err(Failure::net)?;
            let profile: tol_protocol::profile::ProfileResponse =
                http.call("POST", "/profile/tutorial", Some(body))?;
            set(shared, |s| s.profile = Some(profile));
        }
        Command::ClaimAchievement { id } => {
            let claim: Result<tol_protocol::profile::ClaimResponse, Failure> =
                http.call("POST", &format!("/achievements/{id}/claim"), None);
            if let Ok(claim) = claim {
                let r = claim.reward;
                let economy: EconomySnapshotResponse = http.call("GET", "/economy", None)?;
                let profile: tol_protocol::profile::ProfileResponse =
                    http.call("GET", "/profile", None)?;
                let list: Option<tol_protocol::profile::AchievementsResponse> =
                    http.call("GET", "/achievements", None).ok();
                set(shared, |s| {
                    s.set_economy(economy);
                    s.profile = Some(profile);
                    if let Some(list) = list {
                        s.achievements = list.achievements;
                    }
                    s.message = Some(format!(
                        "Reward: {} food, {} wood, {} stone, {} gold",
                        r.food, r.wood, r.stone, r.gold
                    ));
                });
            }
        }
        Command::Pulse => {}
        Command::Toast { text } => set(shared, |s| s.message = Some(text)),
        Command::LinkGoogle { code } => {
            let body = serde_json::to_value(tol_protocol::profile::GoogleCodeRequest { code })
                .map_err(Failure::net)?;
            let profile: tol_protocol::profile::ProfileResponse =
                http.call("POST", "/profile/google", Some(body))?;
            set(shared, |s| {
                s.profile = Some(profile);
                s.message = Some("Google Play Games is linked to your account".into());
            });
        }
        Command::GoogleLogin { code } => {
            let body = serde_json::to_value(tol_protocol::profile::GoogleCodeRequest { code })
                .map_err(Failure::net)?;
            let done: tol_protocol::profile::GoogleLoginResponse =
                http.call("POST", "/auth/google/login", Some(body))?;
            // this device now holds that account's login: save it and start over as that player
            save_guest(&Guest {
                username: done.username,
                password: done.password,
                token: Some(done.auth.token),
                expires: done.auth.expires_at.timestamp(),
                refresh: done.auth.refresh_token,
            });
            set(shared, |s| *s = ApiState::default());
            return Err(Failure {
                status: RESTART,
                message: "signed in with Google".into(),
            });
        }
        Command::LoadAchievements => {
            let list: tol_protocol::profile::AchievementsResponse =
                http.call("GET", "/achievements", None)?;
            set(shared, |s| s.achievements = list.achievements);
        }
        Command::LoadPublic { id } => {
            let p: tol_protocol::profile::PublicProfile =
                http.call("GET", &format!("/players/{id}/profile"), None)?;
            set(shared, |s| s.public = Some(p));
        }
        Command::UpdateProfile { avatar, bio, title } => {
            let body = serde_json::to_value(tol_protocol::profile::UpdateProfileRequest {
                avatar,
                bio,
                title,
            })
            .map_err(Failure::net)?;
            let profile: tol_protocol::profile::ProfileResponse =
                http.call("PUT", "/profile", Some(body))?;
            set(shared, |s| s.profile = Some(profile));
        }
        Command::SwitchAccount => {
            let _ = std::fs::remove_file(guest_path());
            set(shared, |s| *s = ApiState::default());
            return Err(Failure {
                status: 401,
                message: "starting a new guest account".into(),
            });
        }
        Command::DeleteAccount => {
            let _: Value = http.call("DELETE", "/player", None)?;
            let _ = std::fs::remove_file(guest_path());
            set(shared, |s| *s = ApiState::default());
            return Err(Failure {
                status: 401,
                message: "account deleted; starting a new guest account".into(),
            });
        }
        Command::CheckName { name } => {
            let path = format!("/names/check?name={}", name.replace(' ', "%20"));
            let answer: tol_protocol::profile::NameCheckResponse = http.call("GET", &path, None)?;
            set(shared, |s| s.name_check = Some((name, answer)));
        }
        Command::SetName { name } => {
            let body =
                serde_json::to_value(tol_protocol::profile::SetNameRequest { name: name.clone() })
                    .map_err(Failure::net)?;
            let _: Value = http.call("POST", "/player/name", Some(body))?;
            let profile: tol_protocol::profile::ProfileResponse =
                http.call("GET", "/profile", None)?;
            set(shared, |s| {
                s.profile = Some(profile);
                s.message = Some(format!("Welcome, {name}!"));
            });
        }
        Command::ClaimHive { q, r } => {
            let body = serde_json::to_value(tol_protocol::territory::ClaimHiveRequest { q, r })
                .map_err(Failure::net)?;
            let done: tol_protocol::territory::ClaimHiveResponse =
                http.call("POST", "/territory/hives", Some(body))?;
            let territory: TerritoryResponse = http.call("GET", "/territory", None)?;
            let economy: EconomySnapshotResponse = http.call("GET", "/economy", None)?;
            set(shared, |s| {
                s.territory = territory.tiles.iter().map(|t| (t.q, t.r)).collect();
                s.set_economy(economy);
                s.message = Some(format!(
                    "Claimed {} tiles for {} gold (saved {})",
                    done.tiles.len(),
                    done.gold_spent,
                    done.saved
                ));
            });
        }
        Command::Claim { q, r } => {
            let body = serde_json::to_value(ClaimTileRequest { q, r }).map_err(Failure::net)?;
            let done: ClaimTileResponse = http.call("POST", "/territory/claims", Some(body))?;
            let territory: TerritoryResponse = http.call("GET", "/territory", None)?;
            let economy: EconomySnapshotResponse = http.call("GET", "/economy", None)?;
            set(shared, |s| {
                s.territory = territory.tiles.iter().map(|t| (t.q, t.r)).collect();
                s.set_economy(economy);
                s.message = Some(format!("Claimed ({q}, {r}) for {} gold", done.gold_spent));
            });
        }
        Command::Say { body, team } => {
            let body = serde_json::to_value(tol_protocol::PostMessageRequest {
                channel: if team {
                    tol_protocol::ChatChannelDto::Kingdom
                } else {
                    tol_protocol::ChatChannelDto::Global
                },
                body,
            })
            .map_err(Failure::net)?;
            let _: Value = http.call("POST", "/chat/messages", Some(body))?;
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| s.social = social);
        }
        Command::DmWith(with) => {
            set(shared, |s| {
                s.social.dm_with = with;
                s.social.dm_messages.clear();
            });
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| s.social = social);
        }
        Command::DmSay { to, body } => {
            let body = serde_json::to_value(tol_protocol::PostMessageRequest {
                channel: tol_protocol::ChatChannelDto::Direct {
                    player_id: tol_model::PlayerId::from_uuid(to),
                },
                body,
            })
            .map_err(Failure::net)?;
            let _: Value = http.call("POST", "/chat/messages", Some(body))?;
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| s.social = social);
        }
        Command::DmAccept(who) | Command::DmBlock(who) | Command::DmUnblock(who) => {
            let (verb, note) = match command {
                Command::DmAccept(_) => ("accept", "Conversation opened"),
                Command::DmBlock(_) => ("block", "Blocked"),
                _ => ("unblock", "Unblocked"),
            };
            let _: Value = http.call("POST", &format!("/dm/{who}/{verb}"), None)?;
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| {
                s.social = social;
                s.message = Some(note.into());
            });
        }
        Command::Ally { target } => {
            let body = serde_json::to_value(tol_protocol::ProposeAllianceRequest {
                target_player_id: tol_model::PlayerId::from_uuid(target),
                tribute: tol_protocol::economy::ResourceAmountsDto {
                    food: 0,
                    wood: tol_core::rules::ALLY_DEFAULT_WOOD,
                    stone: 0,
                    gold: tol_core::rules::ALLY_DEFAULT_GOLD,
                },
                term_hours: tol_core::rules::ALLY_DEFAULT_TERM_HOURS,
            })
            .map_err(Failure::net)?;
            let _: Value = http.call("POST", "/alliances/proposals", Some(body))?;
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| {
                s.social = social;
                s.message = Some("Alliance offer sent".into());
            });
        }
        Command::BreakAlliance { id } => {
            let _: Value = http.call("POST", &format!("/alliances/{id}/break"), None)?;
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| {
                s.social = social;
                s.message = Some("Alliance ended".into());
            });
        }
        Command::Attack {
            target,
            declare,
            army,
            q,
            r,
        } => {
            if declare {
                let body = serde_json::to_value(tol_protocol::world_state::DeclareWarRequest {
                    target_player_id: tol_model::PlayerId::from_uuid(target),
                })
                .map_err(Failure::net)?;
                let _: Value = http.call("POST", "/wars", Some(body))?;
            }
            let body = serde_json::to_value(MoveArmyRequest { q, r }).map_err(Failure::net)?;
            let done: MoveDone = http.call("POST", &format!("/armies/{army}/move"), Some(body))?;
            let armies: ArmiesResponse = http.call("GET", "/armies", None)?;
            set(shared, |s| {
                s.armies = armies.armies;
                s.message = Some(format!("{} marches on ({q}, {r})", done.army.name));
            });
        }
        Command::AcceptOffer { id } => {
            let _: Value = http.call("POST", &format!("/alliances/proposals/{id}/accept"), None)?;
            let social = read_social(http, &previous_social(shared));
            set(shared, |s| {
                s.social = social;
                s.message = Some("Alliance formed".into());
            });
        }
        Command::Harvest { q, r, prop } => {
            let body = serde_json::to_value(tol_protocol::harvest::HarvestRequest { q, r, prop })
                .map_err(Failure::net)?;
            let done: CollectResponse = http.call("POST", "/harvest", Some(body))?;
            let depleted: tol_protocol::harvest::DepletedPropsResponse =
                http.call("GET", &format!("/harvested?q={q}&r={r}&radius=30"), None)?;
            set(shared, |s| {
                s.set_economy(done.economy);
                s.depleted = depleted.props;
                s.last_harvest = Some((q, r, prop));
                s.harvest_seq += 1;
                s.message = Some(format!(
                    "Gathered {} food, {} wood, {} stone, {} gold",
                    done.gained.food, done.gained.wood, done.gained.stone, done.gained.gold
                ));
            });
        }
        Command::Train { kind, batches } => {
            let body =
                serde_json::to_value(TrainRequest { kind, batches }).map_err(Failure::net)?;
            let done: TrainingResponse = http.call("POST", "/training", Some(body))?;
            set(shared, |s| {
                s.set_economy(done.economy.clone());
                s.message = Some(format!(
                    "Training {} {} ({} of {} batches queued)",
                    batches * done.queue.last().map_or(0, |b| b.troops),
                    kind.name(),
                    done.queue.len(),
                    done.slots
                ));
                s.training = Some(done);
            });
        }
        Command::CancelTraining { id } => {
            let done: TrainingResponse = http.call("DELETE", &format!("/training/{id}"), None)?;
            set(shared, |s| {
                s.set_economy(done.economy.clone());
                s.training = Some(done);
                s.message = Some("Training cancelled; its cost was refunded".into());
            });
        }
        Command::Merge { from, into } => {
            let body = serde_json::to_value(MergeArmyRequest { into }).map_err(Failure::net)?;
            let done: MoveDone = http.call("POST", &format!("/armies/{from}/merge"), Some(body))?;
            let armies: ArmiesResponse = http.call("GET", "/armies", None)?;
            set(shared, |s| {
                s.armies = armies.armies;
                s.message = Some(format!("Armies merged into {}", done.army.name));
            });
        }
        Command::Repair { id } => {
            let done: ConstructionResponse =
                http.call("POST", &format!("/buildings/{id}/repair"), None)?;
            set(shared, |s| {
                s.set_economy(done.economy);
                s.message = Some("Repairs started".into());
            });
        }
        Command::March { id, q, r } => {
            let body = serde_json::to_value(MoveArmyRequest { q, r }).map_err(Failure::net)?;
            let done: MoveDone = http.call("POST", &format!("/armies/{id}/move"), Some(body))?;
            let armies: ArmiesResponse = http.call("GET", "/armies", None)?;
            set(shared, |s| {
                s.armies = armies.armies;
                s.message = Some(format!("{} marches to ({q}, {r})", done.army.name));
            });
        }
        Command::Collect => {
            let done: CollectResponse = http.call("POST", "/economy/collect", None)?;
            set(shared, |s| {
                s.set_economy(done.economy);
                s.message = Some(format!(
                    "Collected {} food, {} wood, {} stone, {} gold",
                    done.gained.food, done.gained.wood, done.gained.stone, done.gained.gold
                ));
            });
        }
    }
    Ok(())
}

fn run(
    base: &str,
    shared: &Arc<Mutex<ApiState>>,
    live: &Arc<Mutex<LiveShared>>,
    rx: &mpsc::Receiver<Command>,
) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .build()
        .into();
    let mut http = Http {
        agent,
        base: base.trim_end_matches('/').to_owned(),
        token: None,
    };
    let mut full = true;
    let mut due = true;
    let mut last_refresh = std::time::Instant::now();
    let mut failures = 0_u32;
    loop {
        let result = (|| {
            if http.token.is_none() {
                sign_in(&mut http, shared)?;
                full = true;
                due = true;
            }
            if due {
                refresh(&http, shared, full)?;
                full = false;
                last_refresh = std::time::Instant::now();
            } else {
                pulse(&http, shared);
            }
            Ok::<(), Failure>(())
        })();
        if let Ok(mut l) = live.lock()
            && l.token != http.token
        {
            l.token.clone_from(&http.token);
        }
        if let Err(f) = result {
            if f.status == 401 {
                http.token = None; // the token expired: sign in again
                forget_token();
            }
            set(shared, |s| s.status = format!("offline: {}", f.message));
            // Back off (3 s, 6 s, 12 s ... up to 30 s; a rate-limited server gets a longer rest).
            failures += 1;
            let wait = if f.status == 429 {
                20
            } else {
                (3_u64 << failures.min(4)).min(30)
            };
            thread::sleep(Duration::from_secs(wait));
            continue;
        }
        failures = 0;
        // Wait for an order, or refresh again when the time is up.
        due = last_refresh.elapsed() >= REFRESH;
        match rx.recv_timeout(PULSE) {
            // the world connection says something changed: only the light read
            Ok(Command::Pulse) => {}
            Ok(command) => {
                due = true; // an order changes things: read everything again
                if let Err(f) = handle(&http, shared, command) {
                    if f.status == RESTART {
                        // sign in again with the saved account (no token to forget)
                        http.token = None;
                    }
                    if f.status == 401 {
                        http.token = None;
                        forget_token();
                    }
                    set(shared, |s| s.message = Some(f.message));
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}
