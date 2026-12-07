//! The Open Lands: SpacetimeDB mirror module.
//!
//! PostgreSQL is authoritative. This module holds a *projection* of live
//! multiplayer state that clients can subscribe to. It never decides game
//! rules; it only applies events delivered from the PostgreSQL outbox by the
//! scheduler through one reducer, [`apply_outbox_event`], which is:
//!
//! * validating: unknown topics, malformed ids and payloads are rejected,
//!   so the sender keeps the event queued and retries;
//! * idempotent: a delivered key is remembered and ignored when repeated;
//! * order-safe: every entity carries the version (microseconds) of the last
//!   change applied; an older event is acknowledged as `stale` and never
//!   overwrites newer state; deletes leave a tombstone for the same reason.
//!
//! Visibility: public tables hold what everyone may know (ownership,
//! provinces, kingdoms, alliances); buildings, armies and resources are
//! private and exposed only through views that follow the caller's linked
//! player and the vision grants the server derived from alliances.

use hmac::{Hmac, Mac};
use serde_json::Value;
use sha2::{Digest, Sha256};
use spacetimedb::{
    Identity, ReducerContext, ViewContext, Table, reducer, table, view,
};

type HmacSha256 = Hmac<Sha256>;

const MAX_KEY: usize = 256;
const MAX_PAYLOAD: usize = 64 * 1024;

// --------------------------------------------------------------- bookkeeping

/// Every delivered event key, so repeated deliveries are harmless.
#[table(accessor = applied_event)]
pub struct AppliedEvent {
    #[primary_key]
    pub key: String,
    pub topic: String,
    /// `applied`, `stale` or `duplicate-noop`.
    pub outcome: String,
    pub version_us: i64,
    pub applied_at_us: i64,
}

/// Last applied version and content digest per entity (`entity:id`).
/// This is what reconciliation compares against PostgreSQL.
#[table(accessor = entity_version)]
pub struct EntityVersion {
    #[primary_key]
    pub key: String,
    pub entity: String,
    pub id: String,
    pub version_us: i64,
    pub digest: String,
    pub deleted: bool,
}

#[table(accessor = sync_state, public)]
pub struct SyncState {
    #[primary_key]
    pub id: u8,
    pub applied: u64,
    pub stale: u64,
    pub duplicates: u64,
    pub last_version_us: i64,
}

#[table(accessor = config)]
pub struct Config {
    #[primary_key]
    pub id: u8,
    pub link_secret: String,
    /// The identity that first configured the module; only it may reconfigure.
    pub admin: Identity,
}

/// Which SpacetimeDB identity plays which game player. Written only by
/// `link_identity`, which requires a token minted by the game API.
#[table(accessor = identity_link)]
pub struct IdentityLink {
    #[primary_key]
    pub identity: Identity,
    #[index(btree)]
    pub player_id: String,
}

// ---------------------------------------------------------------- public state

#[table(accessor = world_event, public)]
pub struct WorldEvent {
    #[primary_key]
    pub event_id: String,
    pub kind: String,
    pub q: Option<i32>,
    pub r: Option<i32>,
    pub actor: Option<String>,
    pub from_player: Option<String>,
    pub to_player: Option<String>,
    pub occurred_us: i64,
}

#[table(accessor = player, public)]
pub struct Player {
    #[primary_key]
    pub player_id: String,
    pub display_name: String,
    pub civilization: String,
}

#[table(accessor = settlement, public)]
pub struct Settlement {
    #[primary_key]
    pub player_id: String,
    pub name: String,
    pub level: i32,
    pub q: i32,
    pub r: i32,
}

#[table(accessor = tile_owner, public)]
pub struct TileOwner {
    #[primary_key]
    pub tile: i64,
    pub q: i32,
    pub r: i32,
    pub owner: String,
    pub kingdom: Option<String>,
    pub tile_class: String,
}

#[table(accessor = province, public)]
pub struct Province {
    #[primary_key]
    pub province_id: i64,
    pub center_q: i32,
    pub center_r: i32,
    pub status: String,
    pub controller: Option<String>,
    pub kingdom: Option<String>,
    pub governor: Option<String>,
}

#[table(accessor = kingdom, public)]
pub struct Kingdom {
    #[primary_key]
    pub kingdom_id: String,
    pub name: String,
    pub ruler: String,
    pub status: String,
}

#[table(accessor = kingdom_member, public)]
pub struct KingdomMember {
    #[primary_key]
    pub player_id: String,
    pub kingdom_id: String,
    pub role: String,
}

#[table(accessor = alliance, public)]
pub struct Alliance {
    #[primary_key]
    pub alliance_id: String,
    pub a_player: String,
    pub b_player: String,
    pub status: String,
    pub ends_at_us: i64,
}

// --------------------------------------------------------------- private state

#[table(accessor = building)]
pub struct Building {
    #[primary_key]
    pub building_id: String,
    #[index(btree)]
    pub owner: String,
    pub q: i32,
    pub r: i32,
    pub kind: i16,
    pub level: i32,
    /// How it looks: constructing, built, fire, broken or burnt.
    pub state: String,
    /// While constructing: when it started and when it completes (microseconds since the epoch), else 0.
    pub since_us: i64,
    pub until_us: i64,
}

#[table(accessor = army)]
pub struct Army {
    #[primary_key]
    pub army_id: String,
    #[index(btree)]
    pub owner: String,
    pub q: i32,
    pub r: i32,
    pub status: String,
    pub dest_q: Option<i32>,
    pub dest_r: Option<i32>,
    pub spearmen: i32,
    pub archers: i32,
    pub cavalry: i32,
}

#[table(accessor = resource_stock)]
pub struct ResourceStock {
    #[primary_key]
    pub stock_id: String,
    #[index(btree)]
    pub owner: String,
    pub resource: i16,
    pub amount: i64,
    pub capacity: i64,
    pub per_hour: i64,
}

/// What `owner` lets `viewer` see (derived by the server from alliances).
#[table(accessor = vision_grant)]
pub struct VisionGrant {
    #[primary_key]
    pub grant_id: String,
    #[index(btree)]
    pub viewer: String,
    pub owner: String,
    /// `map` or `full`.
    pub level: String,
}

/// Latency probe: the last ping each connection sent, echoed back with the
/// server's clock. Public so the sender sees it arrive through its subscription.
#[table(accessor = pong, public)]
pub struct Pong {
    #[primary_key]
    pub identity: Identity,
    pub nonce: u64,
    pub server_us: i64,
}

// ----------------------------------------------------------------------- views

fn player_of(ctx: &ViewContext) -> Option<String> {
    ctx.db
        .identity_link()
        .identity()
        .find(ctx.sender())
        .map(|link| link.player_id)
}

#[view(accessor = my_buildings, public)]
fn my_buildings(ctx: &ViewContext) -> Vec<Building> {
    match player_of(ctx) {
        Some(player) => ctx.db.building().owner().filter(&player).collect(),
        None => Vec::new(),
    }
}

#[view(accessor = my_armies, public)]
fn my_armies(ctx: &ViewContext) -> Vec<Army> {
    match player_of(ctx) {
        Some(player) => ctx.db.army().owner().filter(&player).collect(),
        None => Vec::new(),
    }
}

#[view(accessor = my_resources, public)]
fn my_resources(ctx: &ViewContext) -> Vec<ResourceStock> {
    match player_of(ctx) {
        Some(player) => ctx.db.resource_stock().owner().filter(&player).collect(),
        None => Vec::new(),
    }
}

/// Allies' buildings, only from those who share at the `full` level.
#[view(accessor = shared_buildings, public)]
fn shared_buildings(ctx: &ViewContext) -> Vec<Building> {
    let Some(me) = player_of(ctx) else {
        return Vec::new();
    };
    ctx.db
        .vision_grant()
        .viewer()
        .filter(&me)
        .filter(|grant| grant.level == "full")
        .flat_map(|grant| ctx.db.building().owner().filter(&grant.owner).collect::<Vec<_>>())
        .collect()
}

/// Allies' armies (map level shares their own armies; full is the same here).
#[view(accessor = shared_armies, public)]
fn shared_armies(ctx: &ViewContext) -> Vec<Army> {
    let Some(me) = player_of(ctx) else {
        return Vec::new();
    };
    ctx.db
        .vision_grant()
        .viewer()
        .filter(&me)
        .flat_map(|grant| ctx.db.army().owner().filter(&grant.owner).collect::<Vec<_>>())
        .collect()
}

// -------------------------------------------------------------------- reducers

#[reducer(init)]
pub fn init(ctx: &ReducerContext) {
    ctx.db.sync_state().insert(SyncState {
        id: 0,
        applied: 0,
        stale: 0,
        duplicates: 0,
        last_version_us: 0,
    });
}

/// Round-trip probe for measuring real-network latency from a device.
#[reducer]
pub fn ping(ctx: &ReducerContext, nonce: u64) {
    ctx.db.pong().identity().delete(ctx.sender());
    ctx.db.pong().insert(Pong {
        identity: ctx.sender(),
        nonce,
        server_us: ctx.timestamp.to_micros_since_unix_epoch(),
    });
}

/// Set the secret the game API uses to sign identity links. The first caller
/// becomes the admin (the deploy script calls this right after publishing);
/// afterwards only that identity may change it.
#[reducer]
pub fn configure(ctx: &ReducerContext, link_secret: String) -> Result<(), String> {
    if link_secret.len() < 32 {
        return Err("link secret must be at least 32 characters".into());
    }
    if let Some(existing) = ctx.db.config().id().find(0u8) {
        if existing.admin != ctx.sender() {
            return Err("only the module admin may configure it".into());
        }
        ctx.db.config().id().delete(0u8);
    }
    ctx.db.config().insert(Config {
        id: 0,
        link_secret,
        admin: ctx.sender(),
    });
    Ok(())
}

/// Bind the caller's identity to a player. `mac` is
/// `HMAC-SHA256(secret, "<player_id>|<expires_unix>")`, issued by the game API
/// after it authenticated the player, so a client cannot claim another player.
#[reducer]
pub fn link_identity(
    ctx: &ReducerContext,
    player_id: String,
    expires_unix: i64,
    mac: String,
) -> Result<(), String> {
    let now = ctx.timestamp.to_micros_since_unix_epoch() / 1_000_000;
    if expires_unix < now {
        return Err("link token expired".into());
    }
    if uuid_ok(&player_id).is_none() {
        return Err("invalid player id".into());
    }
    let secret = ctx
        .db
        .config()
        .id()
        .find(0u8)
        .ok_or("module is not configured")?
        .link_secret;
    let expected = hex::decode(&mac).map_err(|_| "invalid mac")?;
    let mut hasher = HmacSha256::new_from_slice(secret.as_bytes()).map_err(|_| "bad secret")?;
    hasher.update(format!("{player_id}|{expires_unix}").as_bytes());
    hasher
        .verify_slice(&expected)
        .map_err(|_| "link token rejected".to_string())?;
    ctx.db.identity_link().identity().delete(ctx.sender());
    ctx.db.identity_link().insert(IdentityLink {
        identity: ctx.sender(),
        player_id,
    });
    Ok(())
}

/// Event types accepted by [`apply_outbox_event`].
const STATE_ENTITIES: &[&str] = &[
    "player", "settlement", "tile", "province", "kingdom", "member", "alliance", "building",
    "army", "resource", "grant",
];
const CHRONICLE_KINDS: &[&str] = &[
    "alliance_broken", "alliance_ended", "alliance_formed", "governor_appointed",
    "homeland_founded", "homeland_occupied", "homeland_relieved", "independence_declared",
    "kingdom_collapsed", "kingdom_founded", "kingdom_joined", "kingdom_left",
    "kingdom_succession", "occupation_started", "peace_signed", "province_captured",
    "province_ceded", "province_liberated", "reconciled", "siege_lifted", "siege_started",
    "territory_abandoned", "territory_captured", "territory_claimed", "vassalage_sworn",
    "war_declared", "war_ended",
];

fn uuid_ok(text: &str) -> Option<()> {
    let bytes = text.as_bytes();
    let shape = [8, 4, 4, 4, 12];
    let mut parts = text.split('-');
    for len in shape {
        let part = parts.next()?;
        if part.len() != len || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
    }
    (parts.next().is_none() && bytes.len() == 36).then_some(())
}

/// Canonical JSON: keys sorted at every level, so both ends hash the same text.
fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

fn digest_of(value: &Value) -> String {
    let mut text = String::new();
    canonical(value, &mut text);
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn field<'a>(data: &'a Value, name: &str) -> Result<&'a Value, String> {
    data.get(name).ok_or_else(|| format!("missing field `{name}`"))
}
fn text(data: &Value, name: &str) -> Result<String, String> {
    field(data, name)?
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("`{name}` must be text"))
}
fn opt_text(data: &Value, name: &str) -> Result<Option<String>, String> {
    match data.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        _ => Err(format!("`{name}` must be text or null")),
    }
}
fn int(data: &Value, name: &str) -> Result<i64, String> {
    field(data, name)?
        .as_i64()
        .ok_or_else(|| format!("`{name}` must be an integer"))
}
fn opt_int(data: &Value, name: &str) -> Result<Option<i64>, String> {
    match data.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v.as_i64().map(Some).ok_or_else(|| format!("`{name}` must be an integer")),
    }
}
fn i32_of(data: &Value, name: &str) -> Result<i32, String> {
    i32::try_from(int(data, name)?).map_err(|_| format!("`{name}` out of range"))
}
fn id_uuid(data: &Value, name: &str) -> Result<String, String> {
    let value = text(data, name)?;
    uuid_ok(&value).ok_or_else(|| format!("`{name}` must be a uuid"))?;
    Ok(value)
}

fn tile_key(q: i32, r: i32) -> i64 {
    (i64::from(q) << 32) | i64::from(r as u32)
}

#[derive(PartialEq)]
enum Verdict {
    Apply,
    Stale,
}

/// Compare with the stored version; equal versions re-apply (idempotent).
fn check(ctx: &ReducerContext, entity: &str, id: &str, version: i64) -> Verdict {
    let key = format!("{entity}:{id}");
    match ctx.db.entity_version().key().find(&key) {
        Some(existing) if existing.version_us > version => Verdict::Stale,
        _ => Verdict::Apply,
    }
}

fn record(ctx: &ReducerContext, entity: &str, id: &str, version: i64, digest: String, deleted: bool) {
    let key = format!("{entity}:{id}");
    ctx.db.entity_version().key().delete(&key);
    ctx.db.entity_version().insert(EntityVersion {
        key,
        entity: entity.to_owned(),
        id: id.to_owned(),
        version_us: version,
        digest,
        deleted,
    });
}

/// Apply one `state.<entity>` event: `{entity, op, id, version, data}`.
fn apply_state(ctx: &ReducerContext, payload: &Value) -> Result<bool, String> {
    let entity = text(payload, "entity")?;
    if !STATE_ENTITIES.contains(&entity.as_str()) {
        return Err(format!("unknown entity `{entity}`"));
    }
    let op = text(payload, "op")?;
    if op != "upsert" && op != "delete" {
        return Err(format!("unknown op `{op}`"));
    }
    let id = text(payload, "id")?;
    if id.is_empty() || id.len() > 128 {
        return Err("invalid id".into());
    }
    let version = int(payload, "version")?;
    if version <= 0 {
        return Err("version must be positive".into());
    }
    if check(ctx, &entity, &id, version) == Verdict::Stale {
        return Ok(false);
    }
    let null = Value::Null;
    let data = payload.get("data").unwrap_or(&null);
    let digest = digest_of(data);
    if op == "delete" {
        remove(ctx, &entity, &id)?;
        record(ctx, &entity, &id, version, digest, true);
        return Ok(true);
    }
    if !data.is_object() {
        return Err("data must be an object".into());
    }
    upsert(ctx, &entity, &id, data)?;
    record(ctx, &entity, &id, version, digest, false);
    Ok(true)
}

fn upsert(ctx: &ReducerContext, entity: &str, id: &str, data: &Value) -> Result<(), String> {
    match entity {
        "player" => {
            uuid_ok(id).ok_or("player id must be a uuid")?;
            let row = Player {
                player_id: id.to_owned(),
                display_name: text(data, "display_name")?,
                civilization: text(data, "civilization")?,
            };
            ctx.db.player().player_id().delete(&row.player_id);
            ctx.db.player().insert(row);
        }
        "settlement" => {
            uuid_ok(id).ok_or("settlement key must be the player uuid")?;
            let row = Settlement {
                player_id: id.to_owned(),
                name: text(data, "name")?,
                level: i32_of(data, "level")?,
                q: i32_of(data, "q")?,
                r: i32_of(data, "r")?,
            };
            ctx.db.settlement().player_id().delete(&row.player_id);
            ctx.db.settlement().insert(row);
        }
        "tile" => {
            let (q, r) = (i32_of(data, "q")?, i32_of(data, "r")?);
            let row = TileOwner {
                tile: tile_key(q, r),
                q,
                r,
                owner: id_uuid(data, "owner")?,
                kingdom: opt_text(data, "kingdom")?,
                tile_class: text(data, "tile_class")?,
            };
            ctx.db.tile_owner().tile().delete(row.tile);
            ctx.db.tile_owner().insert(row);
        }
        "province" => {
            let row = Province {
                province_id: id.parse().map_err(|_| "province id must be an integer")?,
                center_q: i32_of(data, "center_q")?,
                center_r: i32_of(data, "center_r")?,
                status: text(data, "status")?,
                controller: opt_text(data, "controller")?,
                kingdom: opt_text(data, "kingdom")?,
                governor: opt_text(data, "governor")?,
            };
            ctx.db.province().province_id().delete(row.province_id);
            ctx.db.province().insert(row);
        }
        "kingdom" => {
            uuid_ok(id).ok_or("kingdom id must be a uuid")?;
            let row = Kingdom {
                kingdom_id: id.to_owned(),
                name: text(data, "name")?,
                ruler: id_uuid(data, "ruler")?,
                status: text(data, "status")?,
            };
            ctx.db.kingdom().kingdom_id().delete(&row.kingdom_id);
            ctx.db.kingdom().insert(row);
        }
        "member" => {
            uuid_ok(id).ok_or("member key must be the player uuid")?;
            let row = KingdomMember {
                player_id: id.to_owned(),
                kingdom_id: id_uuid(data, "kingdom_id")?,
                role: text(data, "role")?,
            };
            ctx.db.kingdom_member().player_id().delete(&row.player_id);
            ctx.db.kingdom_member().insert(row);
        }
        "alliance" => {
            uuid_ok(id).ok_or("alliance id must be a uuid")?;
            let row = Alliance {
                alliance_id: id.to_owned(),
                a_player: id_uuid(data, "a_player")?,
                b_player: id_uuid(data, "b_player")?,
                status: text(data, "status")?,
                ends_at_us: int(data, "ends_at_us")?,
            };
            ctx.db.alliance().alliance_id().delete(&row.alliance_id);
            ctx.db.alliance().insert(row);
        }
        "building" => {
            uuid_ok(id).ok_or("building id must be a uuid")?;
            let row = Building {
                building_id: id.to_owned(),
                owner: id_uuid(data, "owner")?,
                q: i32_of(data, "q")?,
                r: i32_of(data, "r")?,
                kind: i16::try_from(int(data, "kind")?).map_err(|_| "kind out of range")?,
                level: i32_of(data, "level")?,
                // older events carry no state: they are plain built buildings
                state: data.get("state").and_then(|v| v.as_str()).unwrap_or("built").to_owned(),
                since_us: data.get("since_us").and_then(|v| v.as_i64()).unwrap_or(0),
                until_us: data.get("until_us").and_then(|v| v.as_i64()).unwrap_or(0),
            };
            ctx.db.building().building_id().delete(&row.building_id);
            ctx.db.building().insert(row);
        }
        "army" => {
            uuid_ok(id).ok_or("army id must be a uuid")?;
            let status = text(data, "status")?;
            if !["idle", "moving", "fighting"].contains(&status.as_str()) {
                return Err("unknown army status".into());
            }
            let row = Army {
                army_id: id.to_owned(),
                owner: id_uuid(data, "owner")?,
                q: i32_of(data, "q")?,
                r: i32_of(data, "r")?,
                status,
                dest_q: opt_int(data, "dest_q")?.map(|v| v as i32),
                dest_r: opt_int(data, "dest_r")?.map(|v| v as i32),
                spearmen: i32_of(data, "spearmen")?,
                archers: i32_of(data, "archers")?,
                cavalry: i32_of(data, "cavalry")?,
            };
            ctx.db.army().army_id().delete(&row.army_id);
            ctx.db.army().insert(row);
        }
        "resource" => {
            let row = ResourceStock {
                stock_id: id.to_owned(),
                owner: id_uuid(data, "owner")?,
                resource: i16::try_from(int(data, "resource")?).map_err(|_| "resource out of range")?,
                amount: int(data, "amount")?,
                capacity: int(data, "capacity")?,
                per_hour: int(data, "per_hour")?,
            };
            if row.amount < 0 || row.capacity <= 0 {
                return Err("resource amounts out of range".into());
            }
            ctx.db.resource_stock().stock_id().delete(&row.stock_id);
            ctx.db.resource_stock().insert(row);
        }
        "grant" => {
            let level = text(data, "level")?;
            if level != "map" && level != "full" {
                return Err("unknown vision level".into());
            }
            let row = VisionGrant {
                grant_id: id.to_owned(),
                viewer: id_uuid(data, "viewer")?,
                owner: id_uuid(data, "owner")?,
                level,
            };
            ctx.db.vision_grant().grant_id().delete(&row.grant_id);
            ctx.db.vision_grant().insert(row);
        }
        other => return Err(format!("unknown entity `{other}`")),
    }
    Ok(())
}

fn remove(ctx: &ReducerContext, entity: &str, id: &str) -> Result<(), String> {
    match entity {
        "player" => {
            ctx.db.player().player_id().delete(id.to_owned());
        }
        "settlement" => {
            ctx.db.settlement().player_id().delete(id.to_owned());
        }
        "tile" => {
            let (q, r) = id.split_once(',').ok_or("tile id must be `q,r`")?;
            let q: i32 = q.parse().map_err(|_| "bad tile id")?;
            let r: i32 = r.parse().map_err(|_| "bad tile id")?;
            ctx.db.tile_owner().tile().delete(tile_key(q, r));
        }
        "province" => {
            ctx.db.province().province_id().delete(id.parse::<i64>().map_err(|_| "bad id")?);
        }
        "kingdom" => {
            ctx.db.kingdom().kingdom_id().delete(id.to_owned());
        }
        "member" => {
            ctx.db.kingdom_member().player_id().delete(id.to_owned());
        }
        "alliance" => {
            ctx.db.alliance().alliance_id().delete(id.to_owned());
        }
        "building" => {
            ctx.db.building().building_id().delete(id.to_owned());
        }
        "army" => {
            ctx.db.army().army_id().delete(id.to_owned());
        }
        "resource" => {
            ctx.db.resource_stock().stock_id().delete(id.to_owned());
        }
        "grant" => {
            ctx.db.vision_grant().grant_id().delete(id.to_owned());
        }
        other => return Err(format!("unknown entity `{other}`")),
    }
    Ok(())
}

/// Chronicle events append to `world_event` (idempotent on `event_id`).
fn apply_chronicle(ctx: &ReducerContext, kind: &str, payload: &Value) -> Result<bool, String> {
    let event_id = id_uuid(payload, "event_id")?;
    if ctx.db.world_event().event_id().find(&event_id).is_some() {
        return Ok(false);
    }
    let kind_in_payload = text(payload, "kind")?;
    if kind_in_payload != kind {
        return Err("topic and payload kind disagree".into());
    }
    let occurred = text(payload, "occurred_at")?;
    let occurred_us = parse_rfc3339_us(&occurred).ok_or("occurred_at must be RFC 3339")?;
    ctx.db.world_event().insert(WorldEvent {
        event_id,
        kind: kind.to_owned(),
        q: opt_int(payload, "q")?.map(|v| v as i32),
        r: opt_int(payload, "r")?.map(|v| v as i32),
        actor: opt_text(payload, "actor_player_id")?,
        from_player: opt_text(payload, "from_player_id")?,
        to_player: opt_text(payload, "to_player_id")?,
        occurred_us,
    });
    Ok(true)
}

/// Minimal RFC 3339 parser (UTC `Z` or numeric offset) to microseconds.
fn parse_rfc3339_us(text: &str) -> Option<i64> {
    let (date, rest) = text.split_once('T')?;
    let mut d = date.split('-');
    let (y, mo, da): (i64, i64, i64) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let (clock, offset_secs) = if let Some(c) = rest.strip_suffix('Z') {
        (c, 0)
    } else {
        let pos = rest.rfind(['+', '-'])?;
        let (c, off) = rest.split_at(pos);
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let (oh, om) = off[1..].split_once(':')?;
        (c, sign * (oh.parse::<i64>().ok()? * 3600 + om.parse::<i64>().ok()? * 60))
    };
    let (hms, frac) = clock.split_once('.').unwrap_or((clock, "0"));
    let mut t = hms.split(':');
    let (h, mi, s): (i64, i64, i64) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    let mut micros = frac.chars().take(6).collect::<String>();
    while micros.len() < 6 {
        micros.push('0');
    }
    let micros: i64 = micros.parse().ok()?;
    // days from civil (Howard Hinnant)
    let y = if mo <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if mo > 2 { mo - 3 } else { mo + 9 }) + 2) / 5 + da - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + h * 3600 + mi * 60 + s - offset_secs) * 1_000_000) + micros)
}

/// Only the service identity that configured the module may feed or repair it.
fn require_admin(ctx: &ReducerContext) -> Result<(), String> {
    match ctx.db.config().id().find(0u8) {
        Some(config) if config.admin == ctx.sender() => Ok(()),
        Some(_) => Err("not authorised".into()),
        None => Err("module is not configured".into()),
    }
}

/// The single entry point for mirrored events.
#[reducer]
pub fn apply_outbox_event(
    ctx: &ReducerContext,
    topic: String,
    idempotency_key: String,
    payload_json: String,
) -> Result<(), String> {
    require_admin(ctx)?;
    if idempotency_key.is_empty() || idempotency_key.len() > MAX_KEY {
        return Err("invalid idempotency key".into());
    }
    if payload_json.len() > MAX_PAYLOAD {
        return Err("payload too large".into());
    }
    let now_us = ctx.timestamp.to_micros_since_unix_epoch();
    let mut state = ctx
        .db
        .sync_state()
        .id()
        .find(0u8)
        .ok_or("module not initialised")?;

    if ctx.db.applied_event().key().find(&idempotency_key).is_some() {
        state.duplicates += 1;
        ctx.db.sync_state().id().update(state);
        return Ok(());
    }

    let payload: Value = serde_json::from_str(&payload_json).map_err(|e| format!("invalid payload json: {e}"))?;
    if !payload.is_object() {
        return Err("payload must be an object".into());
    }

    let (applied, version) = if let Some(entity) = topic.strip_prefix("state.") {
        if payload.get("entity").and_then(Value::as_str) != Some(entity) {
            return Err("topic and entity disagree".into());
        }
        let version = int(&payload, "version")?;
        (apply_state(ctx, &payload)?, version)
    } else if CHRONICLE_KINDS.contains(&topic.as_str()) {
        (apply_chronicle(ctx, &topic, &payload)?, now_us)
    } else {
        return Err(format!("unknown event type `{topic}`"));
    };

    ctx.db.applied_event().insert(AppliedEvent {
        key: idempotency_key,
        topic,
        outcome: if applied { "applied" } else { "stale" }.into(),
        version_us: version,
        applied_at_us: now_us,
    });
    if applied {
        state.applied += 1;
        state.last_version_us = state.last_version_us.max(version);
    } else {
        state.stale += 1;
    }
    ctx.db.sync_state().id().update(state);
    Ok(())
}
