//! The crew: the builders the town hall provides, and what they do.
//!
//! The server only counts builders (`EconomyConfig::builders`); which one does what is shown here. A builder lives
//! in the town hall until you send it out (tap its tile, or the builders chip in the top bar). Then it can be told
//! to walk somewhere, to gather a tree, rock, ore or bush (it chops, mines or forages, carries the load back to the
//! town hall), or it is sent to a building site by itself when something
//! is under construction. The server decides what a delivery is worth: the harvest order goes out when the load
//! reaches the town hall.

use std::{collections::HashSet, mem::discriminant};

use bevy::prelude::*;
use tol_config::EconomyConfig;
use tol_core::{
    hex,
    props::{self, PropClass},
    worldgen,
};
use tol_model::{QueueKind, ResourceKind};
use uuid::Uuid;

use crate::{
    api::{Api, Command, Session},
    art::{self, Art, GROUND_Y, HEX_SIZE},
    hud::Icons,
    ui::{Action, DIM, INK, Tappable},
    world::{Blockers, WorldMap, tile_pos},
};

/// World units per second.
const SPEED: f32 = 40.0;
const ARRIVE: f32 = 2.0;
/// Seconds between hammer blows.
const BLOW_SECS: f32 = 0.7;
/// How far from the capital (in tiles) a builder will look for something to gather: the server's reach.
const REACH: i32 = 6;
/// How long a gathered prop stays hidden here before the server's word (the depleted list) takes over.
const HIDE_SECS: f32 = 45.0;

/// A tree, rock, ore or bush a builder was sent to.
#[derive(Clone, Copy, Debug)]
pub struct PropRef {
    pub tile: (i32, i32),
    pub index: u8,
    pub class: PropClass,
    pub pos: Vec2,
    pub radius: f32,
}

impl PropRef {
    pub fn of(prop: &art::Prop) -> Self {
        Self {
            tile: prop.tile,
            index: prop.index,
            class: prop.def.class,
            pos: prop.pos,
            radius: prop.radius,
        }
    }

    fn key(self) -> (i32, i32, u8) {
        (self.tile.0, self.tile.1, self.index)
    }

    /// Where a builder stands to work on it: just in front.
    fn stand(self) -> Vec2 {
        self.pos + Vec2::new(0.0, -9.0)
    }

    fn resource(self) -> Option<ResourceKind> {
        props::yield_of(self.class).map(|y| y.resource)
    }
}

/// What to do when a walk ends.
#[derive(Clone, Copy, Debug)]
pub enum Then {
    Nothing,
    Gather(PropRef),
    Build(Uuid),
    /// Go back into the town hall.
    Enter,
}

#[derive(Clone, Copy, Debug)]
pub enum Task {
    /// In the town hall (not drawn).
    Inside,
    Idle,
    Go {
        to: Vec2,
        then: Then,
    },
    /// Chopping, mining or foraging at the prop.
    Gather {
        prop: PropRef,
        left: f32,
    },
    /// Carrying the load to the town hall.
    Carry {
        prop: PropRef,
    },
    /// Hammering at a building site until the server finishes the item.
    Build {
        item: Uuid,
    },
}

pub struct Member {
    pub id: u32,
    pub hp: u8,
    pub task: Task,
    pub pos: Vec2,
    heading: Vec2,
    clock: f32,
    /// What is being carried.
    pub load: Option<(ResourceKind, i64)>,
    /// Keep gathering this kind of resource, prop after prop.
    auto: Option<ResourceKind>,
    entity: Option<Entity>,
    visual: Option<Entity>,
    carry_icon: Option<Entity>,
    look: (&'static str, &'static str, bool, bool),
    /// The way round obstacles to the goal of the current walk (the next waypoint first).
    path: Vec<Vec2>,
    path_goal: Option<Vec2>,
}

impl Member {
    fn new(id: u32) -> Self {
        Self {
            id,
            hp: 100,
            task: Task::Inside,
            pos: Vec2::ZERO,
            heading: Vec2::new(0.0, -1.0),
            clock: 0.0,
            load: None,
            auto: None,
            entity: None,
            visual: None,
            carry_icon: None,
            look: ("", "", false, false),
            path: Vec::new(),
            path_goal: None,
        }
    }

    pub fn is_free(&self) -> bool {
        matches!(self.task, Task::Inside | Task::Idle)
    }

    pub fn outside(&self) -> bool {
        !matches!(self.task, Task::Inside)
    }

    pub fn position(&self) -> Vec2 {
        self.pos
    }

    /// One line for its tile and card.
    pub fn label(&self) -> String {
        let verb = |class: PropClass| match class {
            PropClass::Tree => "Chopping",
            PropClass::Rock | PropClass::Ore => "Mining",
            PropClass::Bush | PropClass::Crop => "Foraging",
            PropClass::Decor => "Working",
        };
        match self.task {
            Task::Inside => "In the hall".to_owned(),
            Task::Idle => "Idle".to_owned(),
            Task::Go { then, .. } => match then {
                Then::Gather(p) => format!("To {}", verb(p.class).to_lowercase()),
                Then::Build(_) => "To a site".to_owned(),
                Then::Enter => "Heading in".to_owned(),
                Then::Nothing => "Walking".to_owned(),
            },
            Task::Gather { prop, .. } => verb(prop.class).to_owned(),
            Task::Carry { .. } => self.load.map_or("Carrying".to_owned(), |(kind, amount)| {
                format!(
                    "Carrying {amount} {}",
                    crate::ui::resource_name(kind).to_lowercase()
                )
            }),
            Task::Build { .. } => "Building".to_owned(),
        }
    }
}

#[derive(Resource, Default)]
pub struct Crew {
    pub members: Vec<Member>,
    /// Bumped whenever somebody changes what they are doing, so the panels know to redraw.
    pub rev: u64,
    /// The builder whose card and ring are up.
    pub selected: Option<u32>,
    door: Vec2,
}

impl Crew {
    pub fn door(&self) -> Vec2 {
        self.door
    }

    /// (free, total)
    pub fn free_count(&self) -> (usize, usize) {
        (
            self.members.iter().filter(|m| m.is_free()).count(),
            self.members.len(),
        )
    }

    pub fn select(&mut self, id: Option<u32>) {
        self.selected = id;
        self.rev += 1;
    }

    pub fn member(&self, id: u32) -> Option<&Member> {
        self.members.iter().find(|m| m.id == id)
    }

    fn member_mut(&mut self, id: u32) -> Option<&mut Member> {
        self.rev += 1;
        self.members.iter_mut().find(|m| m.id == id)
    }

    /// The free builder to give a job at `near`: one already outside and closest, else one from the hall.
    pub fn pick_free(&self, near: Vec2) -> Option<u32> {
        self.members
            .iter()
            .filter(|m| matches!(m.task, Task::Idle))
            .min_by(|a, b| a.pos.distance(near).total_cmp(&b.pos.distance(near)))
            .or_else(|| self.members.iter().find(|m| matches!(m.task, Task::Inside)))
            .map(|m| m.id)
    }

    /// The builder standing within `within` of a point on the map.
    pub fn nearest_outside(&self, point: Vec2, within: f32) -> Option<u32> {
        self.members
            .iter()
            .filter(|m| m.outside())
            .map(|m| (m.id, (m.pos + Vec2::new(0.0, 14.0)).distance(point)))
            .filter(|(_, d)| *d < within)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(id, _)| id)
    }

    /// Walk out of the town hall and wait outside.
    pub fn send_out(&mut self, id: u32) {
        let door = self.door;
        if let Some(m) = self.member_mut(id)
            && matches!(m.task, Task::Inside)
        {
            m.pos = door;
            m.task = Task::Idle;
        }
    }

    fn start(&mut self, id: u32, task: Task) {
        let door = self.door;
        if let Some(m) = self.member_mut(id) {
            if matches!(m.task, Task::Inside) {
                m.pos = door;
            }
            m.load = None;
            m.auto = None;
            m.path.clear();
            m.path_goal = None;
            m.task = task;
        }
    }

    pub fn go(&mut self, id: u32, to: Vec2) {
        self.start(
            id,
            Task::Go {
                to,
                then: Then::Nothing,
            },
        );
    }

    pub fn home(&mut self, id: u32) {
        let door = self.door;
        self.start(
            id,
            Task::Go {
                to: door,
                then: Then::Enter,
            },
        );
    }

    pub fn assign_gather(&mut self, id: u32, prop: PropRef) {
        self.start(
            id,
            Task::Go {
                to: prop.stand(),
                then: Then::Gather(prop),
            },
        );
    }

    pub fn assign_build(&mut self, id: u32, item: Uuid, site: Vec2) {
        self.start(
            id,
            Task::Go {
                to: site,
                then: Then::Build(item),
            },
        );
    }

    /// Does a builder already work on (or walk to) this queue item?
    pub fn has_builder_for(&self, item: Uuid) -> bool {
        self.members.iter().any(|m| match m.task {
            Task::Build { item: i }
            | Task::Go {
                then: Then::Build(i),
                ..
            } => i == item,
            _ => false,
        })
    }

    /// Something to take props away from: everything a builder is on its way to, working on or carrying.
    fn reserved(&self) -> HashSet<(i32, i32, u8)> {
        self.members
            .iter()
            .filter_map(|m| match m.task {
                Task::Go {
                    then: Then::Gather(p),
                    ..
                }
                | Task::Gather { prop: p, .. }
                | Task::Carry { prop: p } => Some(p.key()),
                _ => None,
            })
            .collect()
    }
}

/// Props taken by a builder and waiting for the server to say so (key, until when).
#[derive(Resource, Default)]
pub struct HiddenProps(pub Vec<((i32, i32, u8), f32)>);

/// Where the camera should glide to (a builder that was just picked).
#[derive(Resource, Default)]
pub struct PanTo(pub Option<Vec2>);

/// A puff of dust at the building site.
#[derive(Component)]
struct Dust {
    age: f32,
}

#[derive(Component)]
struct CrewTag;

pub struct WorkersPlugin;

impl Plugin for WorkersPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Crew>()
            .init_resource::<HiddenProps>()
            .init_resource::<PanTo>()
            .add_systems(
                Update,
                (
                    sync_crew,
                    sync_construction,
                    drive,
                    publish_crew,
                    show_remote_crews,
                    dev_crew_hook,
                    draw_selection,
                    pan_camera,
                    fade_dust,
                )
                    .chain(),
            );
    }
}

/// How many builders the town hall has, and where its door is.
fn sync_crew(session: Res<Session>, mut crew: ResMut<Crew>) {
    let s = &session.state;
    let (Some(e), Some(home)) = (&s.economy, s.home) else {
        return;
    };
    crew.door = tile_pos(home) + Vec2::new(0.0, -24.0);
    let want = EconomyConfig::default().builders(e.settlement_level);
    while crew.members.len() < want {
        let id = crew.members.len() as u32 + 1;
        crew.members.push(Member::new(id));
        crew.rev += 1;
    }
}

/// The spot beside a site where a builder stands: not on the building, and clear of props if possible.
fn stand_point(tile: (i32, i32), blockers: &Blockers) -> Vec2 {
    let site = tile_pos(tile);
    let spots = [
        Vec2::new(0.85, -0.55),
        Vec2::new(-0.85, -0.55),
        Vec2::new(0.0, -0.95),
        Vec2::new(0.95, 0.1),
        Vec2::new(-0.95, 0.1),
    ]
    .map(|o| site + o * HEX_SIZE);
    spots
        .into_iter()
        .find(|p| !blockers.hits(tile, *p, art::UNIT_RADIUS))
        .unwrap_or(spots[0])
}

/// Everything under construction gets a builder: a free one when there is one, else one taken off its gathering.
fn sync_construction(session: Res<Session>, blockers: Res<Blockers>, mut crew: ResMut<Crew>) {
    let s = &session.state;
    let Some(e) = &s.economy else {
        return;
    };
    for item in &e.queue {
        let id = item.id.as_uuid();
        if crew.has_builder_for(id) {
            continue;
        }
        let site = match (item.kind, item.q, item.r, item.building_id) {
            (QueueKind::Build, Some(q), Some(r), _) => stand_point((q, r), &blockers),
            (QueueKind::UpgradeBuilding, ..) => {
                let tile = e
                    .buildings
                    .iter()
                    .find(|b| Some(b.id) == item.building_id)
                    .map(|b| (b.q, b.r));
                tile.map_or(crew.door, |t| stand_point(t, &blockers))
            }
            _ => crew.door,
        };
        let worker = crew.pick_free(site).or_else(|| {
            crew.members
                .iter()
                .find(|m| {
                    !matches!(
                        m.task,
                        Task::Build { .. }
                            | Task::Go {
                                then: Then::Build(_),
                                ..
                            }
                    )
                })
                .map(|m| m.id)
        });
        if let Some(worker) = worker {
            crew.assign_build(worker, id, site);
        }
    }
}

fn gather_secs(class: PropClass) -> f32 {
    match class {
        PropClass::Tree => 4.0,
        PropClass::Rock | PropClass::Ore => 5.0,
        _ => 3.0,
    }
}

/// Walk `m` towards `goal` the way round whatever is in the way; true once there.
fn walk(m: &mut Member, goal: Vec2, dt: f32, ground: &Ground) -> bool {
    if m.path_goal != Some(goal) {
        m.path = ground.plan(m.pos, goal);
        m.path_goal = Some(goal);
    }
    let target = m.path.first().copied().unwrap_or(goal);
    let d = target - m.pos;
    if d.length() <= (SPEED * dt).max(ARRIVE) {
        m.pos = target;
        if m.path.is_empty() {
            return true;
        }
        m.path.remove(0);
        return m.path.is_empty() && m.pos == goal;
    }
    m.heading = d.normalize();
    m.pos += m.heading * SPEED * dt;
    false
}

/// What stands on the ground: water, other buildings, props.
struct Ground<'a> {
    blockers: &'a Blockers,
    world: &'a WorldMap,
}

/// Size of a cell of the walking grid.
const CELL: f32 = 7.0;
/// A walker's footprint against obstacles.
const BODY: f32 = 4.5;

impl Ground<'_> {
    fn tile_of(p: Vec2) -> (i32, i32) {
        let t = hex::pixel_to_hex(p.x, p.y / GROUND_Y, HEX_SIZE);
        (t.q, t.r)
    }

    /// Can a builder stand here: dry land, clear of buildings, props and other builders' circles.
    fn blocked(&self, p: Vec2) -> bool {
        let tile = Self::tile_of(p);
        let dry = worldgen::generate_tile(
            &self.world.config,
            tol_model::AxialCoord::new(tile.0, tile.1),
        )
        .is_some_and(|g| g.terrain.is_claimable());
        !dry || self.blockers.hits(tile, p, BODY)
    }

    /// Is the straight walk from `a` to `b` free (the ends, where the job is, always count as free)?
    fn clear_line(&self, a: Vec2, b: Vec2) -> bool {
        let n = (a.distance(b) / 4.0).ceil().max(1.0) as usize;
        (1..n).all(|k| {
            let p = a.lerp(b, k as f32 / n as f32);
            p.distance(b) < 12.0 || p.distance(a) < 12.0 || !self.blocked(p)
        })
    }

    /// The way from `from` to `to`: waypoints, the last being `to`. A* over a grid of cells around the two, then
    /// the corners that are not needed are cut out. When there is no way round, straight there.
    fn plan(&self, from: Vec2, to: Vec2) -> Vec<Vec2> {
        if self.clear_line(from, to) {
            return vec![to];
        }
        let margin = 90.0;
        let min = from.min(to) - Vec2::splat(margin);
        let max = from.max(to) + Vec2::splat(margin);
        let cols = (((max.x - min.x) / CELL).ceil() as i32).clamp(1, 160);
        let rows = (((max.y - min.y) / CELL).ceil() as i32).clamp(1, 160);
        let centre = |c: (i32, i32)| min + Vec2::new(c.0 as f32 + 0.5, c.1 as f32 + 0.5) * CELL;
        let cell_of = |p: Vec2| {
            (
                (((p.x - min.x) / CELL) as i32).clamp(0, cols - 1),
                (((p.y - min.y) / CELL) as i32).clamp(0, rows - 1),
            )
        };
        let (start, goal) = (cell_of(from), cell_of(to));
        let mut memo: std::collections::HashMap<(i32, i32), bool> =
            std::collections::HashMap::new();
        let mut free = |c: (i32, i32)| {
            *memo.entry(c).or_insert_with(|| {
                let p = centre(c);
                p.distance(to) < 12.0 || p.distance(from) < 12.0 || !self.blocked(p)
            })
        };
        let h = |c: (i32, i32)| ((c.0 - goal.0).abs().max((c.1 - goal.1).abs())) as f32;
        let mut best: std::collections::HashMap<(i32, i32), f32> =
            std::collections::HashMap::from([(start, 0.0)]);
        let mut parent: std::collections::HashMap<(i32, i32), (i32, i32)> =
            std::collections::HashMap::new();
        let mut open: std::collections::BinaryHeap<std::cmp::Reverse<(u32, i32, i32)>> =
            std::collections::BinaryHeap::new();
        open.push(std::cmp::Reverse((0, start.0, start.1)));
        let mut found = false;
        let mut steps = 0;
        while let Some(std::cmp::Reverse((_, x, y))) = open.pop() {
            steps += 1;
            if steps > 6000 {
                break;
            }
            let here = (x, y);
            if here == goal {
                found = true;
                break;
            }
            let cost = best[&here];
            for (dx, dy) in [
                (1, 0),
                (-1, 0),
                (0, 1),
                (0, -1),
                (1, 1),
                (1, -1),
                (-1, 1),
                (-1, -1),
            ] {
                let next = (x + dx, y + dy);
                if next.0 < 0 || next.1 < 0 || next.0 >= cols || next.1 >= rows || !free(next) {
                    continue;
                }
                let step = if dx != 0 && dy != 0 { 1.41 } else { 1.0 };
                let next_cost = cost + step;
                if best.get(&next).is_none_or(|known| next_cost < *known) {
                    best.insert(next, next_cost);
                    parent.insert(next, here);
                    let estimate = ((next_cost + h(next)) * 10.0) as u32;
                    open.push(std::cmp::Reverse((estimate, next.0, next.1)));
                }
            }
        }
        if !found {
            return vec![to];
        }
        let mut cells = vec![goal];
        let mut cursor = goal;
        while let Some(prev) = parent.get(&cursor) {
            cells.push(*prev);
            cursor = *prev;
        }
        cells.reverse();
        let mut points: Vec<Vec2> = cells.into_iter().skip(1).map(centre).collect();
        if let Some(last) = points.last_mut() {
            *last = to;
        }
        // cut corners: from each kept point, jump to the furthest one still in clear sight
        let mut out = Vec::new();
        let mut at = from;
        let mut i = 0;
        while i < points.len() {
            let mut j = points.len() - 1;
            while j > i && !self.clear_line(at, points[j]) {
                j -= 1;
            }
            out.push(points[j]);
            at = points[j];
            i = j + 1;
        }
        out
    }

    /// Where to stand to work on a prop: on the side the builder comes from, clear of everything.
    fn stand_for(&self, prop: PropRef, from: Vec2) -> Vec2 {
        // close enough to reach it
        let ring = prop.radius * 0.7 + 5.0;
        (0..12)
            .map(|k| {
                let a = k as f32 / 12.0 * std::f32::consts::TAU;
                prop.pos + Vec2::new(a.cos(), a.sin()) * ring
            })
            .filter(|p| !self.blocked(*p))
            .min_by(|a, b| a.distance(from).total_cmp(&b.distance(from)))
            .unwrap_or_else(|| prop.stand())
    }
}

/// Is this tile one a builder may work on: mine, or free land within the server's reach of the capital?
struct Reach {
    mine: std::collections::HashSet<(i32, i32)>,
    foreign: std::collections::HashSet<(i32, i32)>,
    home: (i32, i32),
}

impl Reach {
    fn of(session: &Session) -> Option<Self> {
        let s = &session.state;
        Some(Self {
            mine: s.territory.clone(),
            foreign: s.foreign_tiles().iter().map(|t| (t.q, t.r)).collect(),
            home: s.home?,
        })
    }

    fn allows(&self, tile: (i32, i32)) -> bool {
        self.mine.contains(&tile)
            || (!self.foreign.contains(&tile)
                && hex::distance(
                    tol_model::AxialCoord::new(tile.0, tile.1),
                    tol_model::AxialCoord::new(self.home.0, self.home.1),
                ) <= REACH)
    }
}

/// The nearest prop of this resource that is still standing and free to take.
fn next_prop(
    kind: ResourceKind,
    from: Vec2,
    props: &Query<(&art::Prop, &Visibility)>,
    reserved: &HashSet<(i32, i32, u8)>,
    hidden: &HiddenProps,
    session: &Session,
    reach: &Reach,
) -> Option<PropRef> {
    let now = session.state.server_now();
    props
        .iter()
        .filter(|(_, v)| **v != Visibility::Hidden)
        .map(|(p, _)| PropRef::of(p))
        .filter(|p| p.resource() == Some(kind))
        .filter(|p| !reserved.contains(&p.key()))
        .filter(|p| !hidden.0.iter().any(|(k, _)| *k == p.key()))
        .filter(|p| reach.allows(p.tile))
        .filter(|p| {
            !session
                .state
                .depleted
                .iter()
                .any(|d| (d.q, d.r, d.prop) == p.key() && d.respawn_at > now)
        })
        .min_by(|a, b| a.pos.distance(from).total_cmp(&b.pos.distance(from)))
}

/// The clip for what a builder is doing: (action, facing, mirrored).
fn look_of(m: &Member) -> (&'static str, &'static str, bool) {
    let toward = |p: Vec2| p.x < m.pos.x;
    let walk = || {
        (
            "walk",
            if m.heading.y > 0.0 { "back" } else { "front" },
            m.heading.x < 0.0,
        )
    };
    match m.task {
        Task::Inside | Task::Idle => ("idle", "front", false),
        Task::Go { .. } | Task::Carry { .. } => walk(),
        Task::Gather { prop, .. } => (
            match prop.class {
                PropClass::Tree => "woodcutting",
                PropClass::Rock | PropClass::Ore => "mining",
                _ => "food",
            },
            "front",
            // the swing is to the right: turn it towards the prop
            toward(prop.pos),
        ),
        Task::Build { .. } => ("building", "front", false),
    }
}

/// Run every builder one step and keep their pictures up to date.
#[allow(clippy::too_many_arguments)]
fn drive(
    mut commands: Commands,
    time: Res<Time>,
    art: Option<Res<Art>>,
    icons: Res<Icons>,
    session: Res<Session>,
    api: Res<Api>,
    mut crew: ResMut<Crew>,
    mut hidden: ResMut<HiddenProps>,
    props: Query<(&art::Prop, &Visibility)>,
    mut transforms: Query<&mut Transform>,
    blockers: Res<Blockers>,
    world: Res<WorldMap>,
) {
    let Some(art) = art else {
        return;
    };
    let ground = Ground {
        blockers: &blockers,
        world: &world,
    };
    let Some(reach) = Reach::of(&session) else {
        return;
    };
    let Some(economy) = &session.state.economy else {
        return;
    };
    let (dt, now) = (time.delta_secs(), time.elapsed_secs());
    let door = crew.door;
    let queue: HashSet<Uuid> = economy.queue.iter().map(|i| i.id.as_uuid()).collect();
    let depleted_now = session.state.server_now();
    hidden.0.retain(|(key, until)| {
        *until > now
            && !session
                .state
                .depleted
                .iter()
                .any(|d| (d.q, d.r, d.prop) == *key && d.respawn_at > depleted_now)
    });
    let mut reserved = crew.reserved();
    let selected = crew.selected;
    let mut changed = false;
    for i in 0..crew.members.len() {
        let m = &mut crew.members[i];
        let before = discriminant(&m.task);
        match m.task {
            Task::Inside | Task::Idle => {}
            Task::Go { to, then } => {
                // a gathering trip ends on the side of the prop the builder comes from
                let to = match then {
                    Then::Gather(prop) if m.path_goal.is_none() => {
                        let stand = ground.stand_for(prop, m.pos);
                        m.task = Task::Go { to: stand, then };
                        stand
                    }
                    _ => to,
                };
                if walk(m, to, dt, &ground) {
                    m.clock = 0.0;
                    m.task = match then {
                        Then::Nothing => Task::Idle,
                        Then::Gather(prop) => Task::Gather {
                            prop,
                            left: gather_secs(prop.class),
                        },
                        Then::Build(item) => Task::Build { item },
                        Then::Enter => Task::Inside,
                    };
                }
            }
            Task::Gather { prop, left } => {
                let left = left - dt;
                if left > 0.0 {
                    m.task = Task::Gather { prop, left };
                } else {
                    m.load = props::yield_of(prop.class).map(|y| (y.resource, y.amount));
                    hidden.0.push((prop.key(), now + HIDE_SECS));
                    m.task = Task::Carry { prop };
                }
            }
            Task::Carry { prop } => {
                if walk(m, door, dt, &ground) {
                    api.send(Command::Harvest {
                        q: prop.tile.0,
                        r: prop.tile.1,
                        prop: prop.index,
                    });
                    m.load = None;
                    reserved.remove(&prop.key());
                    let next = m.auto.and_then(|kind| {
                        next_prop(kind, m.pos, &props, &reserved, &hidden, &session, &reach)
                    });
                    m.task = match next {
                        Some(p) => {
                            reserved.insert(p.key());
                            Task::Go {
                                to: p.stand(),
                                then: Then::Gather(p),
                            }
                        }
                        None => Task::Idle,
                    };
                }
            }
            Task::Build { item } => {
                m.clock += dt;
                if (m.clock % BLOW_SECS) < dt {
                    spawn_dust(&mut commands, m.pos + Vec2::new(-10.0, 8.0));
                }
                if !queue.contains(&item) {
                    m.task = Task::Go {
                        to: door,
                        then: Then::Enter,
                    };
                }
            }
        }
        if discriminant(&m.task) != before {
            changed = true;
            m.path.clear();
            m.path_goal = None;
        }
        let outlined = selected == Some(m.id);
        present(&mut commands, &art, &icons, m, outlined, &mut transforms);
    }
    if changed {
        crew.rev += 1;
    }
}

/// Keep one builder's entity, clip and carried load in step with what it is doing.
fn present(
    commands: &mut Commands,
    art: &Art,
    icons: &Icons,
    m: &mut Member,
    outlined: bool,
    transforms: &mut Query<&mut Transform>,
) {
    if matches!(m.task, Task::Inside) {
        if let Some(e) = m.entity.take() {
            commands.entity(e).despawn();
        }
        m.visual = None;
        m.carry_icon = None;
        m.look = ("", "", false, false);
        return;
    }
    let root = *m.entity.get_or_insert_with(|| {
        commands
            .spawn((
                CrewTag,
                Transform::from_xyz(m.pos.x, m.pos.y, art::depth(m.pos.y)),
                Visibility::default(),
            ))
            .id()
    });
    if let Ok(mut t) = transforms.get_mut(root) {
        t.translation = Vec3::new(m.pos.x, m.pos.y, art::depth(m.pos.y));
    }
    let (action, facing, mirror) = look_of(m);
    let want = (action, facing, mirror, outlined);
    if want != m.look || m.visual.is_none() {
        if let Some(old) = m.visual.take() {
            commands.entity(old).despawn();
        }
        let facing = if art.has_worker(action, facing) {
            facing
        } else {
            "front"
        };
        m.visual = art::attach_worker(
            commands,
            art,
            root,
            action,
            facing,
            art::team_colour(1),
            mirror,
            true,
            outlined,
        );
        m.look = want;
    }
    match (m.load, m.carry_icon) {
        (Some((kind, _)), None) => {
            let name = match kind {
                ResourceKind::Food => "food",
                ResourceKind::Wood => "wood",
                ResourceKind::Stone => "stone",
                ResourceKind::Gold => "gold",
            };
            if let Some(sprite) = icons.sprite("economy", name, 16.0) {
                m.carry_icon = Some(
                    commands
                        .spawn((sprite, Transform::from_xyz(0.0, 46.0, 0.05), ChildOf(root)))
                        .id(),
                );
            }
        }
        (None, Some(icon)) => {
            commands.entity(icon).despawn();
            m.carry_icon = None;
        }
        _ => {}
    }
}

/// A ring under the selected builder, so it can be found on the map.
fn draw_selection(mut gizmos: Gizmos, time: Res<Time>, crew: Res<Crew>) {
    let Some(m) = crew.selected.and_then(|id| crew.member(id)) else {
        return;
    };
    if !m.outside() {
        return;
    }
    let t = time.elapsed_secs();
    let pulse = 1.0 + 0.12 * (t * 5.0).sin();
    let colour = Color::srgba(1.0, 0.9, 0.35, 0.95);
    let (rx, ry) = (15.0 * pulse, 15.0 * pulse * GROUND_Y);
    let feet = m.pos + Vec2::new(0.0, 6.0);
    let points: Vec<Vec2> = (0..=20)
        .map(|k| {
            let a = k as f32 / 20.0 * std::f32::consts::TAU;
            feet + Vec2::new(a.cos() * rx, a.sin() * ry)
        })
        .collect();
    for pair in points.windows(2) {
        gizmos.line_2d(pair[0], pair[1], colour);
    }
}

/// Glide the camera to a point (a builder that was just picked).
fn pan_camera(
    time: Res<Time>,
    mut pan: ResMut<PanTo>,
    mut camera: Query<&mut Transform, With<Camera2d>>,
) {
    let (Some(target), Ok(mut cam)) = (pan.0, camera.single_mut()) else {
        return;
    };
    let here = cam.translation.truncate();
    let k = (time.delta_secs() * 7.0).min(1.0);
    let next = here.lerp(target, k);
    cam.translation.x = next.x;
    cam.translation.y = next.y;
    if next.distance(target) < 1.0 {
        pan.0 = None;
    }
}

/// `TOL_CREW_OUT=1` sends every builder out of the hall; `TOL_GATHER=1` also sends the first to the nearest
/// harvestable prop (for checking the crew without a pointer).
fn dev_crew_hook(
    session: Res<Session>,
    mut crew: ResMut<Crew>,
    props: Query<(&art::Prop, &Visibility)>,
    hidden: Res<HiddenProps>,
    mut step: Local<u8>,
) {
    if *step >= 2 || crew.members.is_empty() || session.state.economy.is_none() {
        return;
    }
    if std::env::var_os("TOL_CREW_OUT").is_none()
        && std::env::var_os("TOL_GATHER").is_none()
        && std::env::var_os("TOL_CREW_BEHIND").is_none()
    {
        *step = 2;
        return;
    }
    let Some(reach) = Reach::of(&session) else {
        return;
    };
    let ids: Vec<u32> = crew.members.iter().map(|m| m.id).collect();
    for id in &ids {
        crew.send_out(*id);
    }
    // TOL_CREW_BEHIND=1: stand the first builder just behind the town hall (to check depth and the outline)
    if std::env::var_os("TOL_CREW_BEHIND").is_some()
        && let (Some(id), Some(home)) = (ids.first(), session.state.home)
    {
        let behind = tile_pos(home) + Vec2::new(8.0, 12.0);
        crew.go(*id, behind);
        crew.select(Some(*id));
    }
    if std::env::var_os("TOL_GATHER").is_some() {
        let kind = std::env::var("TOL_GATHER_KIND")
            .ok()
            .and_then(|k| match k.as_str() {
                "stone" => Some(ResourceKind::Stone),
                "gold" => Some(ResourceKind::Gold),
                "food" => Some(ResourceKind::Food),
                _ => None,
            })
            .unwrap_or(ResourceKind::Wood);
        let door = crew.door;
        let found = next_prop(
            kind,
            door,
            &props,
            &crew.reserved(),
            &hidden,
            &session,
            &reach,
        );
        if let (Some(prop), Some(id)) = (found, ids.first()) {
            crew.assign_gather(*id, prop);
            crew.select(Some(*id));
        } else {
            return; // props are not loaded yet; try again next frame
        }
    }
    *step = 2;
}

pub(crate) fn spawn_dust(commands: &mut Commands, at: Vec2) {
    for k in 0..3 {
        let off = Vec2::new(k as f32 * 3.0 - 3.0, k as f32 * 1.5);
        commands.spawn((
            Sprite::from_color(
                Color::srgba(0.86, 0.80, 0.68, 0.55),
                Vec2::splat(2.5 + k as f32),
            ),
            Transform::from_xyz(at.x + off.x, at.y + off.y, art::depth(at.y) + 0.001),
            Dust {
                age: -(k as f32) * 0.05,
            },
        ));
    }
}

/// My builders as the server's presence marks: what other players see of them.
fn crew_marks(crew: &Crew) -> Vec<tol_protocol::presence::CrewMarkDto> {
    use tol_protocol::presence::ACTIONS;
    crew.members
        .iter()
        .filter(|m| !matches!(m.task, Task::Inside))
        .map(|m| {
            let (action, facing, flip) = look_of(m);
            tol_protocol::presence::CrewMarkDto {
                id: m.id as u16,
                x: m.pos.x,
                y: m.pos.y,
                action: ACTIONS.iter().position(|a| *a == action).unwrap_or(0) as u8,
                back: facing == "back",
                flip,
                carry: match m.load {
                    Some((ResourceKind::Food, _)) => 1,
                    Some((ResourceKind::Wood, _)) => 2,
                    Some((ResourceKind::Stone, _)) => 3,
                    Some((ResourceKind::Gold, _)) => 4,
                    None => 0,
                },
            }
        })
        .collect()
}

/// Hand the world connection my builders' marks ten times a second (it sends them only when they changed).
fn publish_crew(time: Res<Time>, api: Res<Api>, crew: Res<Crew>, mut clock: Local<f32>) {
    *clock += time.delta_secs();
    if *clock < 0.1 {
        return;
    }
    *clock = 0.0;
    api.set_crew(crew_marks(&crew));
}

/// A builder of another player: drawn where the server last said, gliding there between reports.
struct Remote {
    entity: Entity,
    visual: Option<Entity>,
    carry: Option<Entity>,
    pos: Vec2,
    target: tol_protocol::presence::CrewMarkDto,
    look: (u8, bool, bool),
}

/// Other players' builders, by (player, builder).
#[derive(Default)]
struct Remotes {
    by_key: std::collections::HashMap<(Uuid, u16), Remote>,
    seen: u64,
}

/// Other players' builders are drawn red, like their land.
fn rival_colour() -> Color {
    art::team_colour(0)
}

fn show_remote_crews(
    mut commands: Commands,
    time: Res<Time>,
    art: Option<Res<Art>>,
    icons: Res<Icons>,
    api: Res<Api>,
    mut remotes: Local<Remotes>,
    mut transforms: Query<&mut Transform>,
) {
    let Some(art) = art else {
        return;
    };
    let dt = time.delta_secs();
    // a snapshot is everybody, whole: whoever is not in it is gone
    if let Some(snapshot) = api.crews_since(&mut remotes.seen) {
        let mut keep = std::collections::HashSet::new();
        for other in &snapshot {
            for mark in &other.crew {
                let key = (other.player_id, mark.id);
                keep.insert(key);
                match remotes.by_key.get_mut(&key) {
                    Some(r) => r.target = *mark,
                    None => {
                        let entity = commands
                            .spawn((
                                CrewTag,
                                Transform::from_xyz(mark.x, mark.y, art::depth(mark.y)),
                                Visibility::default(),
                            ))
                            .id();
                        remotes.by_key.insert(
                            key,
                            Remote {
                                entity,
                                visual: None,
                                carry: None,
                                pos: Vec2::new(mark.x, mark.y),
                                target: *mark,
                                look: (u8::MAX, false, false),
                            },
                        );
                    }
                }
            }
        }
        remotes.by_key.retain(|key, r| {
            if keep.contains(key) {
                return true;
            }
            commands.entity(r.entity).despawn();
            false
        });
    }
    for r in remotes.by_key.values_mut() {
        // glide to the last reported place (a snap when it is far, e.g. just came out of the hall)
        let to = Vec2::new(r.target.x, r.target.y);
        let gap = to - r.pos;
        r.pos = if gap.length() > 120.0 {
            to
        } else {
            r.pos + gap * (1.0 - (-14.0 * dt).exp())
        };
        if let Ok(mut tr) = transforms.get_mut(r.entity) {
            tr.translation = Vec3::new(r.pos.x, r.pos.y, art::depth(r.pos.y));
        }
        let moving = gap.length() > 1.0;
        // a builder that is moving is shown walking even if the last report was an idle one
        let action = if moving && r.target.action == 0 {
            1
        } else {
            r.target.action
        };
        let flip = if moving && gap.x.abs() > 0.5 {
            gap.x < 0.0
        } else {
            r.target.flip
        };
        let want = (action, r.target.back, flip);
        if want != r.look || r.visual.is_none() {
            if let Some(old) = r.visual.take() {
                commands.entity(old).despawn();
            }
            let name = tol_protocol::presence::ACTIONS
                .get(usize::from(action))
                .copied()
                .unwrap_or("idle");
            let facing = if r.target.back { "back" } else { "front" };
            let facing = if art.has_worker(name, facing) {
                facing
            } else {
                "front"
            };
            r.visual = art::attach_worker(
                &mut commands,
                &art,
                r.entity,
                name,
                facing,
                rival_colour(),
                flip,
                true,
                false,
            );
            r.look = want;
        }
        let icon_name = match r.target.carry {
            1 => Some("food"),
            2 => Some("wood"),
            3 => Some("stone"),
            4 => Some("gold"),
            _ => None,
        };
        match (icon_name, r.carry) {
            (Some(name), None) => {
                if let Some(sprite) = icons.sprite("economy", name, 16.0) {
                    r.carry = Some(
                        commands
                            .spawn((
                                sprite,
                                Transform::from_xyz(0.0, 46.0, 0.05),
                                ChildOf(r.entity),
                            ))
                            .id(),
                    );
                }
            }
            (None, Some(icon)) => {
                commands.entity(icon).despawn();
                r.carry = None;
            }
            _ => {}
        }
    }
}

fn fade_dust(
    mut commands: Commands,
    time: Res<Time>,
    mut dust: Query<(Entity, &mut Dust, &mut Transform, &mut Sprite)>,
) {
    for (entity, mut d, mut t, mut sprite) in &mut dust {
        d.age += time.delta_secs();
        if d.age < 0.0 {
            continue;
        }
        let life = d.age / 0.9;
        if life >= 1.0 {
            commands.entity(entity).try_despawn();
            continue;
        }
        t.translation.y += 9.0 * time.delta_secs();
        t.scale = Vec3::splat(1.0 + life * 1.6);
        sprite.color = sprite.color.with_alpha(0.45 * (1.0 - life));
    }
}

/// The builders as small tiles for the town hall's card: a portrait, health and what they are doing. Tapping a tile
/// sends the builder out of the hall (or, if it is outside, finds it on the map).
pub fn spawn_tiles(
    p: &mut ChildSpawnerCommands,
    crew: &Crew,
    selected: Option<u32>,
    art: Option<&Art>,
) {
    p.spawn(Node {
        flex_wrap: FlexWrap::Wrap,
        column_gap: Val::Px(6.0),
        row_gap: Val::Px(6.0),
        ..default()
    })
    .with_children(|row| {
        for m in &crew.members {
            let chosen = selected == Some(m.id);
            row.spawn((
                Tappable {
                    action: Action::CrewTap(m.id),
                    enabled: true,
                },
                Node {
                    width: Val::Px(66.0),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    padding: UiRect::all(Val::Px(4.0)),
                    row_gap: Val::Px(2.0),
                    border: UiRect::all(Val::Px(2.0)),
                    ..default()
                },
                BackgroundColor(if m.outside() {
                    Color::srgb(0.34, 0.24, 0.12)
                } else {
                    Color::srgb(0.22, 0.16, 0.10)
                }),
                BorderColor::all(if chosen {
                    Color::srgb(1.0, 0.9, 0.35)
                } else {
                    Color::NONE
                }),
            ))
            .with_children(|tile| {
                if let Some((base, team, rect)) = art.and_then(Art::worker_portrait) {
                    let aspect = rect.width() / rect.height();
                    let mut base_node = ImageNode::new(base);
                    base_node.rect = Some(rect);
                    tile.spawn((
                        base_node,
                        Node {
                            height: Val::Px(46.0),
                            aspect_ratio: Some(aspect),
                            ..default()
                        },
                    ))
                    .with_children(|layer| {
                        let mut team_node = ImageNode::new(team);
                        team_node.rect = Some(rect);
                        team_node.color = art::team_tint(art::team_colour(1));
                        layer.spawn((
                            team_node,
                            Node {
                                position_type: PositionType::Absolute,
                                width: Val::Percent(100.0),
                                height: Val::Percent(100.0),
                                ..default()
                            },
                        ));
                    });
                }
                // health
                tile.spawn((
                    Node {
                        width: Val::Percent(100.0),
                        height: Val::Px(4.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.6)),
                ))
                .with_child((
                    Node {
                        width: Val::Percent(f32::from(m.hp)),
                        height: Val::Percent(100.0),
                        ..default()
                    },
                    BackgroundColor(Color::srgb(0.35, 0.8, 0.35)),
                ));
                tile.spawn((
                    Text::new(format!("HP {}", m.hp)),
                    TextFont::from_font_size(10.0),
                    TextColor(INK),
                ));
                tile.spawn((
                    Text::new(m.label()),
                    TextFont::from_font_size(10.0),
                    TextColor(DIM),
                ));
            });
        }
    });
}
