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
6. **Project power.** Recruit armies, fortify borders, raid rivals, or guarantee allies.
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

Phase II must add:

- Settlement levels and building definitions.
- Production and construction queues.
- Population, happiness, and supply.
- Storage caps and overflow behavior.
- Transactional collection and audit events.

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

## Phase I scope

Implemented now:

- Persistent world registry and deterministic terrain.
- Chunk materialization and tile reads.
- Account creation, login, player profile, and starting resources.
- Settlement founding with server-selected or explicit locations.
- Protected starting territory and adjacent tile claims paid in gold.
- Append-only ownership ledger and gameplay events.
- Scheduler for protection expiry, counts, and event retention.
- Client title scene and hex backdrop.

Not yet implemented:

- Resource production, buildings, construction queues, and collection.
- Population, happiness, and storage overflow.
- Armies, combat, alliances, chat, and leaderboards.
- Client authentication, map interaction, and live streaming.

Phase III begins with production and buildings, turning owned territory into an economy that can support armies.
