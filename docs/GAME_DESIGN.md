# Game Design

## Vision

A persistent shared frontier where every hex matters. Players arrive in the same world, found a settlement, and expand through exploration, production, diplomacy, and war. The tone is grounded and strategic rather than arcade: quiet terrain, deliberate expansion, meaningful borders.

Design pillars:

1. **One shared world.** The map persists. Other players are real neighbours, not instances.
2. **Server authority.** Outcomes are computed by the server, never trusted from the client.
3. **Meaningful geography.** Terrain, resources, chokepoints, and distance shape strategy.
4. **Respect for time.** Offline accrual is real, but active play creates advantage through decisions rather than grind.
5. **Self-hosted.** The world belongs to whoever runs the server.

## World

- Rectangular logical bounds measured in odd-r offset cells, stored and served as axial `(q, r)` coordinates.
- Ten terrain classes: plains, forest, mountains, hills, desert, river, lake, swamp, fertile land, coastal land.
- Resources: food, wood, stone, gold. Tiles may carry one resource and a richness value from 1 to 5.
- A world is generated from a seed. The terrain is identical everywhere it is generated, including offline tools.
- Chunks are materialized on first access, so an untouched frontier costs nothing to store.

## Core loop

1. **Found.** Register, choose a civilization name, and receive a starting settlement and protected territory.
2. **Survey.** Explore nearby chunks and evaluate terrain, resources, and neighbours.
3. **Claim.** Spend gold to claim adjacent claimable hexes. Water cannot be claimed.
4. **Produce.** Build resource buildings and upgrade the settlement. Food, wood, stone, and gold accrue over time.
5. **Expand.** Increase supply range and population capacity. Choose dense tall development or wide territorial control.
6. **Project power.** Builders (from the Town Hall) raise Barracks, Archery Ranges and Stables, which train the armies; recruit armies, fortify borders, raid rivals, or guarantee allies.
7. **Persist.** The world continues while offline; returning players collect production and respond to events.

## Territory and claiming

Claim rules are defined in `shared/game-core/src/rules.rs`:

- The tile must be claimable. Water is not.
- The tile must not be owned by another player.
- The tile must be adjacent to the player's supply network.
- The tile must be within the maximum supply distance.
- The player must have enough gold.
- Protected tiles cannot be claimed.
- Claiming a tile already owned by the same player is rejected as `AlreadyOwned`.

Claim cost scales with distance from supply. Beginner protection defaults to 72 hours and can be extended up to seven days by game configuration.

## Economy

Offline accrual is computed from elapsed time:

- Each resource has a rate and a capacity.
- Accrual is capped by storage capacity and settlement level.
- The server clamps elapsed time to avoid overflow and abuse.
- The client should display projected production and collection windows, but the server remains authoritative.

### Phase III implementation

- **Accrual:** lazy and automatic. Each command settles the player: due construction completes in order, with accrual up to each completion instant, then accrual up to now. There is no manual collection step; `POST /economy/collect` only forces a settle and audits the gain.
- **Capacity:** `1000 + settlement storage bonus + Σ storehouse bonuses (500 × level)`, applied to every resource.
- **Buildings (level 1 base):** farm +40 food/h, lumberyard +40 wood/h, quarry +25 stone/h, market +20 gold/h (each scales ×level, 2 workers); house +4 housing per level; storehouse +500 storage per level (1 worker). Cost and build time scale with level (level 1 farm: 60 wood, 20 stone, 2 minutes).
- **Population:** cap = settlement base (6, +4 per level) + housing. Workers in use plus workers reserved by pending items must stay within the cap.
- **Happiness:** starts at 70; +15/+5/0/−20 by worker-to-housing ratio; +15 when food production covers 2 food per worker per hour, otherwise up to −30. Production multiplier = 50% + 0.6 × happiness (50–110%).
- **Settlement levels (1–5):** upgrading to level *n* costs `(n−1) × (200 wood, 150 stone, 100 gold)`, takes `(n−1) × 5` minutes, and needs `2(n−1)` completed buildings. Each level adds 4 base population and 500 storage; supply range grows by 1 at levels 3 and 5.
- **Queue:** two pending items per player, 50% refund on cancel.

Balance values live in `EconomyConfig::default()` (`shared/game-config`).

### Building placement

A building is anchored on one tile and covers a footprint (`tol-core::placement`): one tile for most buildings, a seven-tile flower for the Market. Every footprint tile must be the player's own, dry and buildable; forest, mountains and swamp are obstructed unless the building works that land (Lumberyard on forest, Quarry on mountains). Buildings need no overlap between their footprints (they may stand side by side; the sprites are drawn small enough to leave visible gaps). The client shows the same verdict as a green/red halo before the order is sent; the server enforces it (`TILE_OCCUPIED`, `TOO_CLOSE`, `TILE_OBSTRUCTED`, `TILE_NOT_OWNED`, `WATER_TILE`). Construction workers and the health bar are client-side presentation: a built building shows 100% (50% when `damaged`); fire/ruin states are not in the REST snapshot yet.

## Combat and armies

Combat is intentionally deferred until the persistent world and economy are stable.

Intended model:

- Armies have composition, supply cost, movement speed, and stance.
- Movement uses hex pathfinding with terrain costs.
- Battles are resolved server-side from army stats, terrain, fortifications, and deterministic or seeded randomness.
- The server records battle events, losses, and ownership transitions atomically.
- Real-time tactical battles, if added, use Lightyear and remain server-authoritative. The persistent result must reconcile with the world state.

Anti-cheat requirements:

- Clients send intents, never outcomes.
- Validate ownership, adjacency, cooldowns, and resource balances on the server.
- Rate-limit commands and reject impossible actions.
- Keep an append-only event ledger for investigation.

### Phase IV implementation

Balance lives in `MilitaryConfig` (`shared/game-config`) and can be overridden through `ECONOMY_CONFIG_PATH` (the `military` key is optional in older files). Combat math is in `tol-core::combat`, routing in `tol-core::pathfinding`, orchestration in `server/world-server/src/military.rs`. See `docs/API.md` for the rules table. Sieges (three breaches within 24 hours topple a capital, which becomes a refugee camp with comeback bonuses; see `docs/API.md`) and hunger desertion (10% per hour while food is empty) are in. Alliances, shared vision, army merging (`POST /armies/{id}/merge`) and real-time battles came later and are in.

## Land, homelands and kingdoms (Phase -5)

**Principle:** players can lose territory, but never everything they built. Territories can change hands, kingdoms can fall, history remains.

- **Homeland**: capital plus starting ring; permanent. It can be threatened and occupied for a while (production halves, plunder once) but never taken, and every occupation is followed by a recovery shield.
- **Frontier**: claimed land. Conquered a province at a time through scouting → war → siege → occupation → capture, then administration and recovery. Captured settlements keep their buildings (damaged), their builder and culture.
- **Kingdoms**: political bodies over provinces. They can found, grow, take vassals, sign treaties, and collapse without deleting any player's homeland, culture or property.
- **The Chronicle** records founding, claims, wars, sieges, captures, liberations, treaties and collapses as narrated history that is never overwritten.
- **Comeback**: refuge bonuses, restitution discounts and war exhaustion make losing meaningful but recoverable. Every protection has a clear rule and an expiry, and none is a way to avoid war entirely.

## Real-time battles and diplomacy (Phase 5)

- **Every clash is a match.** Wars only exist between rivals within range, so an arrival is the matchmaking: instant, nearby, and between exactly the armies involved. Unwatched fights resolve headless in the same engine, so waiting never happens.
- **Epic:** three squad kinds with counters, abilities, flanking and retreat, 20 ticks per second, three-minute battles. **Fair:** server-authoritative, identical information, rate-limited validated orders, deterministic replays.
- **Wars are 1-2 days** with a truce afterward so players can recover; alliances need an equal escrowed pledge agreed in chat and are hard to abuse.
- Chat, leaderboards (territory, economy, combat with farming caps) and the chronicle tie the world's story together.

### Allies, vassals and outposts

Allies can lend their eyes (opt-in vision, never revealing enemy units unless they choose to) and their spears (an owner permits allied armies on their land to defend it, within a cap). Vassals pay a share of what they produce; overlords can ease or pause it. Kingdoms govern through policies the ruler sets and everyone then lives under. Outposts turn resource-rich frontier into income at the cost of upkeep, a limit, and exposure: they are the easiest land to lose and the hardest to leave undefended.

## Social systems

Phase II and III:

- Alliances with membership roles, shared vision, and diplomacy states.
- Kingdoms that aggregate player territory under a banner.
- Chat with rate limits and moderation hooks.
- Treaties, non-aggression pacts, and war declarations.
- Leaderboards for territory, economy, and battle performance.

## Progression

Short term: settle, claim a compact territory, secure food and wood, build the first production buildings.

Mid term: specialize by biome, expand toward stone and gold, fortify chokepoints, negotiate borders, and field a credible army.

Long term: control a kingdom, shape the map's political structure, and compete for scarce high-richness regions.

Progression should reward planning and geography, not repetitive tapping. Timers create pacing; decisions create advantage.

## Current scope

Everything in Phases I–VII is implemented: the persistent world and deterministic terrain; accounts, guest sign-in and
Google Play Games linking; settlements, claims and hives; the lazily settled economy with buildings, upgrades, repairs
and population growth; batch training, armies, marching, merging and deterministic battles (headless or live); homelands,
provinces, sieges and kingdoms; chat, alliances, leaderboards, tribute, policies, outposts, shared vision and combat
history; the chronicle; and the Bevy client for desktop and Android. Not built: per-account phases beyond the first
(names, profile, achievements), and a measured Android performance pass.

## Land, props and paths

Terrain (`tol-core::worldgen`, version 2) comes from a few broad fields so regions are logical: lakes are single
bodies with a shore, rivers are continuous ribbons, farmland and swamp only form on lowland by the water, deserts in
the hot dry belt, forest on wet ground, hills and mountains from a separate relief field. Open meadows (`props::in_clearing`)
carry almost no props, and new players are placed in open meadow beside the previous settler. Trees and bushes keep off
the shore; water carries only reeds and lilies. Tap a tree, rock, bush, ore or crop on your own land to gather it; it
grows back later. Roads between finished buildings are visual; separately, ground that armies keep marching over wears
into a faint path that grows clearer with use and fades when abandoned.

Changing the generator changes terrain for a given seed: a world created earlier keeps its cached tiles but the client
would draw the new terrain, so start a fresh world (`WORLD_NAME`) after pulling a generator change.

## Starter camps and the crew

Capitals are founded on starter camps, a lattice of sites 14 tiles apart, each with a ring of trees, berry bushes, rocks and iron ore at distance 4 to 5, so every new settlement can earn wood, food, stone and gold from the start. Harvesting is allowed on your own land and on free land within 6 tiles of your capital. The town hall's builders do the work: they walk out, gather, carry the load to the town hall and deliver it (the delivery is what the server pays), and they build whatever is under construction. Armies march anywhere on the map (up to 256 tiles per order).

## Builders and training buildings

The Town Hall produces builders, never troops. The number of builders is how many constructions or upgrades can run at once: `max_queue_items` (2) at settlement level 1, plus `builders_per_level` (1) for each level above. Troops come from buildings that builders construct: Barracks (spearmen), Archery Range (archers) and Stable (cavalry); an Outpost only adds militia. A damaged or unfinished training building cannot train. Troops are trained in **batches** (`batch_size`, 5) through **one central training queue** per player: each batch takes one queue slot (`max_training_batches`, 4, plus one per settlement level above 1), batches run one after another, and a batch is trained by the player's best intact building of its kind (10% faster per building level above 1). The cost is paid when the batch is queued and refunded in full if it is cancelled; queued troops count against the supply cap. A finished batch becomes an army standing **next to the building that trained it**. Armies on the same tile can be merged. Each training building has its own art (six states, team colour, logo slot).

## Population

People live in the settlement and grow toward its housing cap (settlement base plus houses): each hour, while food production is positive, the population closes `population_growth_percent_per_hour` (20%) of the gap; while the food store is empty, `starvation_population_loss_percent_per_hour` (5%) leave. Buildings employ workers from the people who live there, so new housing pays off over hours, not at once. A settlement that has never been tracked starts full.

## Damage, ruin and repair

A building on captured land is damaged (half output). Left damaged for `ruin_after_hours` (48) it falls into ruin: no output, no training, drawn burnt. Repair is a construction item that needs a builder; it costs `repair_cost_percent` (50%) of the building's current level, or `ruined_repair_cost_percent` (100%) for a ruin, and restores the building to intact.
