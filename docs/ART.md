# Art pipeline

Style: semi-realistic hand-painted, readable at phone size. Source art is generated with Magnific (every MCP generation spends credits; a 1k image is 50) and processed locally, so the game ships small textures, not AI output.

## Terrain (done)

- 11 terrains (grass, forest, mountain, hills, desert, water, swamp, farmland, beach, snow, cliff), 3 seamless fill variants each (farmland: 1), generated as top-down tileable textures using the painted hex sheet as the style reference.
- `tools/art/build_terrain.py` makes each texture truly seamless (half-offset cross-fade), matches colour statistics across a terrain's variants, downsizes to 256 px WebP and writes `client/android-game/assets/terrain/terrain.json` (`variants`, `rotate`). Total ≈ 0.4 MB.
- Repetition is hidden by choosing variant, rotation and flip per tile from its coordinates (deterministic, identical for every player); directional terrains (farmland) rotate by 180° only.
- Sources are kept in `art-src/` (git-ignored, regenerate from the prompts in the Magnific project).

## Edge strips (done)

5 families (earth, sand, snow, rock, shore) x 2 variants, side-view slab edges and a top-down shoreline, generated as horizontal strips. `tools/art/build_edges.py` keys the background to alpha, crops, makes them wrap horizontally and writes 512 px WebP + `edges.json` to `assets/edges/` (about 166 KB). The renderer draws the side strips along the lower hex edges of landmass borders only.

## Transitions (done, procedural, free)

`tools/art/build_transitions.py` writes 4 organic alpha masks (about 9 KB) to `assets/transitions/`. The renderer draws a neighbouring terrain's texture through a mask along each shared hex edge, so any two terrains blend without hand-made pairs.

## Props (done)

4 sheets x 12 sprites (trees, rocks, plants, rural props), generated on flat magenta. `tools/art/build_props.py` keys them out (soft shadows kept as translucent black), drops specks from neighbouring cells, packs one atlas per sheet and writes `<sheet>.json` with each sprite's rect and bottom-centre anchor. Total about 460 KB in `assets/props/`.

## Buildings and units (done)

Same sheet pipeline (`build_props.py`, per-sheet max size: buildings 256 px, units 144 px):
- `buildings`: farm, lumberyard, quarry, market, house, storehouse, outpost, settlement stages (camp, village, town, castle), construction site.
- `buildings2`: level-3 upgrades of the seven buildings, a burnt ruin, and damaged farm, market, storehouse and outpost (for captured or damaged land).
- `units`: spearman, archer, cavalry, worker, farmer, lumberjack, miner, merchant, settlers, commander, scout, refugees. One neutral pose facing down-right with a white sash or banner meant for team-colour tinting; facing the other way is a horizontal flip.

Total game art so far: about 1.7 MB.

## Animation: walk cycles (done for 9 moving units, 2 facings)

`assets/anim/<unit>_walk_<front|back>.webp` + `.json` (12 frames in a row, 160 px tall, 7-10 fps) for spearman, archer, cavalry, worker, merchant, settlers, commander, scout and refugees (18 clips, about 1.8 MB), indexed in `assets/anim/index.json`. `front` = walking toward the camera, `back` = away from it; the other side is a horizontal mirror; hex diagonals use the same clips. Farmer, lumberjack and miner reuse the worker walk until they get work loops. Idle pose = frame 0.

### What did not work
- **Image-model strips** ("6-frame walk cycle in a row"): two alternating leg poses, jerky. Colour/size metrics looked fine but never measured foot motion.
- **Diagonal (three-quarter) video**: the model drifts the head toward the camera and twists the torso, so the head does not match the heading. Facing straight toward or away from the camera fixes the head.
- **Restyling an existing CC0 sprite sheet** (SR0_Games, CC0) in a single image: the style stays consistent but the model redraws the poses (leg-motion correlation with the source -0.58). Not usable for walks; untested for attacks.
- **Height-based size normalisation** made a zoom that was not in the video (the real upper-body zoom is about 1%).

### Recipe (image-to-video, then extract)
1. **Start frame** (`imagen-nano-banana-2-1`, 1k, 1:1, reference = units sheet): the single unit, large and centred on flat magenta, mid-stride, walking straight toward (or away from) the camera, high three-quarter angle. Anything that can swing (shield, bow, banner) is strapped or held fixed against the body at a fixed angle. 50 credits.
2. **Video** (`kling-25`, 5 s, 720p, 1:1, keyframes.start = the start frame, 140 credits): "walks IN PLACE like on a treadmill ... does not travel toward the camera at all ... same size and same distance for the whole clip ... held items stay fixed ... completely static locked tripod camera, no zoom/dolly/pan/tilt/shake ... flat magenta background never changes", with a negative prompt against approaching, getting bigger, swinging items, torso twisting, zoom, camera movement, head turning, jerky motion. Generate **2 takes** and keep the better one: takes of one prompt differ a lot (a clean loop vs a clip that grows 15-33%).
3. **Extract**: analyse with `art-src/.venv/bin/python tools/art/video_to_loop.py <video.mp4> <name> 12 160 [--min-stride 30] [--no-zoom]` keys the magenta, tracks the rigid upper body to undo zoom, anchors on the low-pass torso position (keeps the natural bob), finds the gait period, picks the loop start whose pose best matches one period later, resamples 12 frames and writes the strip, JSON and a GIF preview. Use `--min-stride 30` for wheeled units (otherwise the wheel rotation is taken as the stride) and `--no-zoom` for groups (donkey + cart + people; the single-rigid-body assumption fails).
4. **Pick**: size drift under about 3%, wrap error clearly below the typical error, stride 30-45 frames, steady held items in the stills.

Cost per clip: about 190 credits (start frame + one take), 330 with two takes. All 18 clips cost about 5,900 credits plus about 1,400 on method tests.

### Clipping bug and the rebuild (fixed)
The first strips cut off toes, hoods, bow tips, shovel blades and spear butts: every frame was pasted onto a fixed 1024px working canvas anchored on the torso, so the lower part of the figure (about 840px tall with its shadow) ran past the canvas bottom and anything near the edges was clipped (14-66 visible pixels on the frame border per clip). `tools/art/rebuild_clips.py` rebuilds all 28 clips from the original videos with a canvas sized from the sprites (3px margin), one shared output scale (0.2 px per video px, so a horse is bigger than a peasant instead of every clip being stretched to 160px), zoom cancelled by rigid upper-body tracking (not for groups: merchant, settlers, refugees), and the torso anchor low-passed. A table in the script maps each clip to the source take it uses. Verified: no clip has any visible pixel on a frame border. `tools/art/diagnose_cut.py` shows what the keyer drops (about 2.7% of non-magenta pixels, mostly the soft shadow fringe). The previous strips are backed up in `art-src/anim_backup/` (git-ignored).

### Known weaker clips (check by watching them)
- `settlers_walk_front`: the people slide relative to the wagon across the loop (stride not truly periodic).
- `settlers_walk_back`: 4.6% size drift. `merchant_walk_back`: loop closure only slightly better than typical.
- `commander_walk_front`: banner cloth ripples, the seam may show; size drift 4%.
- `spearman_walk_front`: the shield is narrower in the first two frames than later (small jump at the seam).
- All judged from still frames and numbers; none has been watched in motion.

## Attack loops, icons and animals (done)

**Attacks** (`assets/anim/<unit>_attack_<front|back>.webp`, listed under `attack` in `index.json`): spearman, archer, commander, cavalry, scout, each in two facings (10 clips, about 1 MB). Same recipe as walks but the start frame is a ready/combat stance and the prompt is "rooted to the spot, repeats one attack with a wind-up, strike and return to the exact starting stance". The shared loop script finds the stride from the legs, which is wrong for attacks (legs stay planted); the agents used local copies that detect the period from the whole silhouette (`art-src/anim/atk_loop.py`). `tools/art/video_to_loop.py --period whole-body` now does the same (and reports the strike amplitude).
Known flaws (judged from stills only, none watched in motion): most attacks have a slow 40-59 frame period (about 2 s); spearman back twists the torso and shield; archer front turns into profile with little visible release; commander front turns his body at the loop ends; all four cavalry takes exceed 3% size drift; commander back 4.8%.

**Icons** (`assets/props/icons_economy|icons_military|icons_ui.webp/.json`, 12 each, 96 px): food, wood, stone, gold, population, storage, production, build, upgrade, repair, time, trade; army, march, attack, defend, scout, declare war, peace treaty, alliance, siege, retreat, recruit, supply; kingdom, territory claim, province, chat, settings, notifications, leaderboard, chronicle, map, profile, home, close. The alliance icon has a pink-gold ring around it (a generated glow); regenerate or recolour if it looks wrong.

**Animals** (`assets/props/animals.webp/.json`, 12 at 128 px): deer, wolf, bear, boar, horse, cow, sheep, chicken, rabbit, eagle, goat, camel (one static pose each; walking cycles would use the video recipe).

Total game art: about 4.7 MB in `client/android-game/assets/`. Credits spent on art: about 14,300 of 106,217.

## Renderer (first slice, done)

- `shared/game-core/src/visual.rs`: pure, deterministic choices from `(seed, q, r)`: terrain variant, rotation (quarter turns), flip and texture offset per tile, and prop placement (inside the hex, spaced, bounded). Directional terrain (farmland) is never turned sideways. Tested: every variant/rotation is used, neighbours rarely match, props stay inside the hex.
- `client/android-game/src/art.rs`: loads `assets/terrain`, `props`, `anim` (embedded manifests + `index.json`), draws each tile as a hex mesh with UVs into a repeating texture, places props from the atlases anchored at their base (lower on screen draws in front), plays strip animations (`Anim`, frame by fps) and mirrors for the left-hand facings (`front_left`, `back_left`).
- `lib.rs`: backdrop uses the art; when no live mirror is configured it shows a showcase (9 units walking, 5 attacking, the 7 buildings). `TOL_SCREENSHOT=/path.png` saves a frame and quits (desktop check). The Android gradle project now packages `client/android-game/assets`.
- Terrain blending (art.rs `bake_tiles`, maths in `tol_core::visual::{value_noise, blend_weights}`): each tile is baked into its own RGBA image (2 texels per world unit) once the terrain textures are loaded. A pixel's colour mixes the tile's own terrain with its six neighbours' by a softmax of distance to the tile centres, perturbed by per-tile noise, so borders fade organically (and both tiles of a border compute the same weights, so there is no seam). Textures are sampled in WORLD space, so one terrain is seamless across tile borders; two variants per terrain are mixed by slow noise to hide repetition. The image overscans the hex by 1.5 units and the texels outside the hex keep their real colour at alpha 0, so GPU filtering fades the edge instead of darkening it. Baking ~127 tiles costs about a second at startup (debug build); larger maps should bake per chunk.
- Layout rules (art.rs): one depth order for everything standing on the map (`depth(base_y)`: the lower a base is on screen, the nearer to the camera, so units walk in front of and behind trees and buildings); a building occupies exactly one hex, its ground plate 1.5 hexes wide, and clears the props on its tile; showcase buildings keep a free hex between them. World scale is `HEX_SIZE = 28` and all sprite scales follow it.
- Soft shadows (`add_shadow`): every prop, building and unit gets a soft round shadow (alpha falls off smoothly from the middle, generated at startup), stretched to the object's width, offset toward the lower right (light from the upper left) and drawn on one layer above the ground and below everything standing. Strength/width per kind in `Shadow` (trees, rocks, plants, buildings, units).
- Building blend: the building atlases have the hard outline of their ground plate feathered into transparency (`tools/art/feather_buildings.py`, 26px fade in the lower band of each sprite using the distance to the nearest transparent pixel; walls, roofs and towers keep their crisp edge) so plates melt into the terrain. Originals are in `art-src/props_backup/`; the script always starts from them. Units and armies (including live ones) have the same soft shadow as other objects, sized to 1.1x the frame width at strength 0.75.
- Slab edges (`spawn_slab_edges`): a land tile whose lower edge (facing the viewer) borders water or the edge of the drawn map gets the soil/sand/rock side (`assets/edges`) as a strip skewed along that hex edge and dropped down 0.95 hex, with a random offset into the strip per edge. Material by terrain: grass/forest/hills/swamp/farmland = earth, desert/coast = sand, mountains = rock.
- Camera (`camera.rs`): mouse drag + wheel on desktop; on a phone one finger drags and two fingers pinch (zoom 0.3-3x, pan limited). `TOL_CAMERA=x,y,scale` starts it elsewhere (for screenshots). Touch gestures are written to Bevy's `Touches` API but only the mouse/zoom path was run on desktop; check on the phone.
- Live world (`sync_live_world` in lib.rs, `live.rs`): buildings and armies from the mirror's views (mine and allies') are drawn with the building and unit sprites, rebuilt only when the snapshot's contents change; a building clears its tile's props; an army that is moving walks (facing front or back by direction, mirrored for left), a standing army holds its first frame; the army's art unit is the largest of cavalry / archers / spearmen. Checked end to end on desktop against the real SpacetimeDB test mirror (`scripts/stdb-device-driver.py seed_near`).
- Streaming world (`world.rs`): the client no longer draws a fixed patch. `stream_tiles` spawns the tiles in view plus a 3-hex margin (nearest first, 40 per frame; baking is time-budgeted to 6 ms per frame, at least one tile) and drops tiles 2 extra rings outside, from the same deterministic generator as the server (seed 42, 256x256). Every entity of a tile carries `TileOf` so it is dropped with the tile. Camera starts on `TOL_START=q,r` (dev default 38,176: grass, desert, lake, coast, farmland, forest) or on the player's first building from the mirror, and is clamped to the map; zoom 0.3-1.6. `hex::pixel_to_hex` (tol-core, tested) is the inverse of `hex_to_pixel`. Slab edges now only appear at the map edge, not on lakes. `depth()` was rescaled for the 11000-unit-tall map.
- Reveal (`bake.rs`, `Fade` in art.rs): see "Tile baking" below. Props, shadows, slab edges, buildings and units still fade in (props staggered by 0.35-0.95 s).
- Collision zones (`world::Blockers`): props are placed only when baked ground exists, and only if their footprint (16% of drawn width) clears the middle of the tile, every building (radius 40% of its width), every unit (9 units) and previously placed props, including those of neighbouring tiles. A building or army appearing later (live mirror, showcase) removes the props under it. Buildings are 1.9 hexes wide and units 0.12 scale (was 1.5 / 0.17).
- Camera: zoom eases toward a target and stays anchored on the cursor or between the fingers; mouse wheel, trackpad pinch, +/- keys, touch pinch; a released drag glides to a stop. It is smooth 2D zoom/pan, not a tilted perspective camera.
- Not done yet: tapping a tile, animals and UI icons in the HUD (done in `hud.rs` with the three icon sheets; panel, button and screen art still placeholders), team colour on the white sashes, attack animations when armies fight, and watching all animations in motion.

Total game art: about 4.2 MB in `client/android-game/assets/`.

## Still to do

Farmer, lumberjack and miner work loops; animal animations if wanted; fix the weakest clips (listed above) by regenerating a take; the Bevy renderer (terrain fills with deterministic variant/rotation, edge strips, transition masks, props scattered by seeded randomness, team-colour tint on the white sashes, animation playback from `index.json`); and watching every animation in motion before shipping.

## Blender buildings (house, six states)

`art-src/blender/tol_house.py` builds a detailed half-timber house parametrically in Blender (run through the Blender MCP; see its docstring) and renders each state at 768px, transparent, from one fixed isometric camera (ortho, 58 deg / 35 deg):

- States: `foundation`, `building` (under construction), `built`, `fire`, `broken`, `burnt` (ash and charred timber).
- Detail: stone-block plinth and steps, jettied upper floor, braced half-timber walls, arched door with hinges, windows with mullions, flower boxes, individual shingles with per-shingle colour, dormer, external stone chimney with pots, porch with lantern, barrel/crates/firewood. Procedural noise + bump materials.
- Each state renders three layers: `<state>_base.png`; `<state>_team.png` (shutters, eave and rake trim, banner, porch awning stripes, shaded grey so the game can tint it with `Sprite.color` = the player's colour); `<state>_logo.png` (white mask over the two blank emblem slots, the round medallion and the hanging sign, for the player's emblem).
- `tools/art/compose_house.py` stacks the layers for previews (`preview_states.png`, `preview_teams.png`) and applies a light painterly pass (median/soften, canvas grain, warm grade) to the base. Run it with the art venv.
- Magnific-painted detail (5 generations, 25 credits total with Z-Image at 5 credits each; one retry because "mask" was read as face masks): `art-src/blender/magnific/{materials,ornaments,foliage,masks}.png`. `tools/art/build_house_maps.py` cuts them locally (free) into `art-src/blender/maps/`: seamless colour tiles (roll-and-blend) for plaster, shingle, stone and wood with derived bump, normal and cavity maps; alpha-keyed ornament cards (finial, corbel, rosette, crests, hinge, bargeboard, trim, lantern); foliage cards (ivy, rose vine, moss, geranium box, marigold, daisy, lavender, shrub, hanging vine, grass and fern); and nine weathering masks (soot, damp, wear, scorch, peel, mold, spots, grime). In Blender the materials use box-projected colour + bump + a cavity multiply (crevices darken for the stylised look) + vertex tint per stone/shingle/plank; the fire and broken states use the soot mask on plaster, the burnt ones the scorch mask on charred wood, shingle and ash. Ornaments and foliage are alpha cards on the walls and ground.
- Not done yet: the other six buildings, an animated flame loop for the fire state, packing into the game's atlases and wiring the states into the client (the server only tracks level today), and applying the painterly pass at the final sprite size.

## Blender buildings: all seven, lighting and shadows

`art-src/blender/tol_buildings.py` builds farm, lumberyard, quarry, market, storehouse and outpost (six states each, like the house) from the same kit as `tol_house.py`: the house walls, roof, chimney, doors, windows, banner, ornament and foliage cards, flames, smoke, rubble and scaffold are reused at any size through `tol_house.dims(...)`, plus new pieces (barn door, open shed, crop field, log pile, stall, well, crane, stone tower, palisade). Every building has a team layer (banner, roof trim, shutters, awning stripes, pennants) and a blank logo slot (sign or shield plaque). Run `tol_buildings.render_building("farm")` in Blender; `tools/art/compose_house.py <dir>` composes a directory and `tools/art/sheet.py <dir>` makes a contact sheet. Outputs per building (`art-src/blender/<name>/`): `<state>_base.png`, `_team.png`, `_logo.png`, `_shadow.png`, plus `preview_states.png` / `preview_teams.png`. `overview_built.png` and `overview_fire_burnt.png` show the whole set.

- Lighting: warm key sun (3.1, 14 deg soft, 50 deg elevation), cool sky fill, cool rim light, Nishita sky ambient (0.38), Eevee raytracing and ambient occlusion, Standard view transform (the earlier lighting blew out light surfaces).
- Shadows: a separate pass hides the building from the camera but lets it cast onto a sun-lit ground plane; `compose_house.py` turns the shaded-vs-lit ratio into `<state>_shadow.png` (black, soft alpha 0.58, blurred). The game draws it under the building and replaces the elliptical blob shadow; shadows fall to the lower right, matching the in-game light.
- Not done yet: packing into game atlases and wiring (the server tracks only building level and kind today, so the client can show only "built" until construction/damage/fire states exist server-side), animated flame loops, and the painterly pass at final sprite size.

## Buildings in the game (packed atlases, fire loop)

- Fire loop: the burning state's flames, smoke and sparks are a separate 8-frame layer (`fire_fx_<k>.png`, rendered by `tol_buildings.render_fire_loop`). They are pure functions of `tol_house.PHASE`, so the loop is seamless: tongues sway and flicker, smoke puffs rise, swell and shrink away, sparks drift up. The burning base image has no flames, so one burning building sprite carries the loop. `pack_buildings.py` grades the flat yellow emission into an orange-to-yellow flame with soft edges and an orange halo.
- Packing: `tools/art/pack_buildings.py` crops each building's six states to one shared cell (so it never shifts between states), bakes the cast shadow under the base, downsizes to 30 px per metre and writes `client/android-game/assets/buildings/<name>_{base,team,logo}.webp` (six states stacked), `<name>_fire.webp` (the 8-frame strip) and `buildings.json` (cell, anchor, footprint, fire frame size/offset/fps). About 1 MB for all seven buildings. Kinds follow the server's building kind order: farm, lumberyard, quarry, market, house, storehouse, outpost.
- Client (`art.rs`): `spawn_building(commands, art, kind, state, team_colour, centre)` draws the base layer, a team layer multiplied by the player's colour (brightened 1.25x because the layer is shaded grey), the logo layer (placeholder: the same colour), and for `fire` the looping overlay. Everything fades in like other objects. `building_radius(art, kind)` is the collision zone from the footprint (0.4 x footprint metres x 15 world units per metre). The old single-sprite building atlases are gone.
- Player colour: until players choose one, mine = azure and allies = crimson (`team_colour(i)` has an eight-colour palette). Building state: live buildings now draw the state the server derives (ADR-027): foundation then building while a build is in progress (40% split, device clock), built, fire while a battle is open on the tile, broken when damaged, burnt when ruined. The showcase's second row still shows one building through all six states (`TOL_SHOW_KIND=n` picks which).
- Bug fixed on the way: Bevy's `Anchor` is the point of the sprite that sits at the entity position (the sprite is drawn at `-anchor * size`, y up). The client had both signs flipped, so every sprite hung below its position by about its own size (props, units and buildings). All three now use `anchor_px / size - 0.5` and `0.5 - anchor_py / size`.

## Chunked baking and the cloud cover (bake.rs)

Baking the blended ground is the expensive part of drawing the map (several ms per tile on a desktop, several times that on a phone). What the research and the measurements pointed to: bake the blend into a cache instead of blending per frame (procedural hex blending in a shader costs roughly 4x the texture reads, which is why mobile projects bake it), draw one mesh per chunk instead of one per tile, and hide the frontier behind a low-resolution fog layer (Clash of Clans' own internals are not public, so the cloud behaviour here is our own take).

- **Chunks, not tiles:** the map is drawn in chunks of 4x4 tiles, one baked sprite each (about 16x fewer sprites and draw calls). Every pixel takes the terrain of the hex it lies in and blends it with the six neighbours by the same noise-perturbed softmax as before, sampled in world space, so chunks meet without seams (they overlap by 2 units). A pixel whose hex is surrounded by its own terrain skips the blend.
- **Off the main thread:** chunks bake in parallel on Bevy's compute pool (12 at a time); the main thread only uploads the image and spawns the props and slab edges of the chunk's tiles, within a 5 ms-per-frame budget. The tile specs (worldgen of each tile and its neighbours) are computed on the worker too.
- **No re-baking:** finished chunks sit in an LRU cache (90 chunks, about 55 MB of GPU memory). A chunk that scrolls away and back reappears instantly with no fade. The log reports `N chunks baked, M reused`.
- **Hiding the wait:** every chunk that is loading is covered by procedural cloud puffs (fractal-noise masked, lit from above, drifting a little) on a top layer above everything on the map. When the ground is ready it appears underneath and the clouds part: they drift outward from the chunk's middle, thin and go over 1.7 s. Chunks beyond the edge of the world keep their clouds for good, so the world ends in mist instead of a black void. The clear colour and the Android window background (`res/values/styles.xml`) are the same mist colour, so launching never flashes black. The earlier versions (faded ground tiles, mist-coloured blobs) showed the tile edges as a hex lattice, which is why the ground is now opaque and only soft, edge-less clouds fade.
- **Numbers:** desktop, first full screen: about 6 s with the original per-tile main-thread baking, about 0.7 s now (51 chunks). Phone (SM-M146B, throttled, 45 C): first wave of 31 chunks in about 2 s, the clouds covering the screen meanwhile.
- Dev: `TOL_PAN_TEST=1` scrolls the camera away and back; screenshot runs (`TOL_SCREENSHOT`) ignore input; avoid `adb shell monkey` when measuring (it injects a random touch that pans the camera).

Sources used for the approach: texture-splatting and mobile terrain notes (InnoGames splatmap blog, PlayCanvas / Babylon.js forums on atlases and mobile texture limits), Unity's Shader Graph terrain performance page (hex blending about 4x the baseline cost, texture fetches dominate), the JCGT paper on histogram-preserving hex tiling, bevy_ecs_tilemap / bevy_entitiles (one mesh per chunk), and itch.io devlogs on fog-of-war as a low-resolution image scaled up.

## Roads

Roads are visual only and tile-based (`client/android-game/src/roads.rs`). Each finished building has a door tile on its
front; door tiles are joined into one network (minimum spanning tree over real hex routes that go around buildings,
avoid the tiles behind them, and cross water at a high cost). A road tile is a hub plus one arm per connected
neighbour, so every junction auto-tiles from two small images per biome.

The pieces come from `tools/art/build_roads.py`: five seamless surface textures made with Magnific (`art-src/roads/raw`:
dirt, desert, swamp, snow, ford) are cut into a hub disc and a half-tile arm with noisy, feathered edges so they blend
into the terrain, into `client/android-game/assets/roads/` (about 24 KB). Biome by terrain: plains, forest, hills and
farmland use dirt; desert and beach use desert; swamp uses swamp; mountains use the snow trail (there is no snow terrain
yet); rivers and lakes use the ford, a wider sandbar with ferns that reads as shallow land.

## Town hall (level -1)

The town hall stands on every capital: a primitive community hall (stone footing, mud walls in a timber frame, a deep
golden thatch roof, a covered porch on two posts) with the settlement's identity: a carved sun-over-horizon plaque on the
porch roof, a large flag on a pole, a smaller hanging banner and a carved emblem on a corner post. Source:
`art-src/blender/tol_townhall.py` (built in Blender through the MCP with the house kit) and the saved project
`art-src/blender/townhall/TOL_Townhall_Level_Minus_1.blend` (collections Townhall_Foundation / Structure / Roof /
Details / Flag / Branding / Environment / Cameras / Lighting; cameras CAM_Gameplay_Iso, CAM_Front_ThreeQuarter,
CAM_TopDown; presentation renders `render_*.png` beside it). About 10k triangles, 21 materials, 41 objects.

The flag cloth, its border/emblem and the banner are separate objects and materials, so a culture can replace them.
In the game the flag border, banner and trim take the player's colour (the `team` layer) and the banner has the blank
logo slot. `tools/art/pack_townhall.py` packs the renders (`th_*.png`) into `townhall_{base,team,logo,mask}.webp` and
`townhall.json`; the client draws it at 1.8x a normal building (`art::spawn_townhall`). It has one state; the fire /
broken / burnt states of the other buildings are not made for it. No `.glb` is exported: the game's pipeline packs
atlases, it does not load glTF.

## Worker actions and the recolourable costume

The worker has a costume built for player colour and branding: a flat cyan tabard, sash and headband (the player-colour
parts) and a blank white round patch on the chest (the logo slot). Clips (`assets/anim/worker_<action>_<front|back>*.webp`,
listed in `worker_actions.json`): idle, building (mallet and plank), food (picking into a basket), woodcutting (axe),
mining (pickaxe), fighting (shovel as a club), hunting (spear thrust), and walk in both facings (shovel on the shoulder).
Each is three strips: the base with the cyan turned neutral grey, a player-colour layer (grey shading, alpha where it
was cyan) and a logo layer (white, alpha where the patch was). The client tints the colour layer with the player's colour
(`art::attach_worker`) and draws the logo layer plain white; a culture's emblem would replace the logo layer.

Made with Magnific: one start frame with the costume (nano-banana, reference = the old worker sprite) and six more start
frames from it (one per action), then one 5 s Kling 2.5 video per action (rooted to the spot, loops back to the start
pose), about 1,500 credits in all. `tools/art/build_worker_actions.py` keys the magenta, finds each action's period
from the whole silhouette, picks the cleanest loop, splits the costume into the three layers by colour, and scales
every action by one factor (from the idle figure) so the worker keeps its size. In the game: construction workers walk
(new costume, walking towards or away from the viewer, mirrored for the left) and then use the building clip at the
site; harvesting a tree, bush or rock shows a worker doing woodcutting, food or mining beside it for a few seconds.
Idle, fighting and hunting are made but nothing plays them yet.

## HUD art, home screen and loading page

Five Magnific images (nano-banana, painted fantasy style, 250 credits in all; sources in `art-src/ui`, which is
git-ignored): the home key art (golden-hour valley with the town hall), the loading art (misty dusk lake), the title
banner "THE OPEN LANDS" (carved brass on walnut), an empty wooden button plate and an empty leather-and-brass panel.
`tools/art/build_ui.py` keys the magenta out, trims, resizes and writes `client/android-game/assets/ui/*.webp`.
`theme.rs` cuts the button and panel into nine slices (`TextureSlicer`) so one picture fits any size: cards, drawers
and the Build shop use the panel, every button uses the plate (greyed when it cannot be used). `screens.rs` shows the
loading page (progress bar, rotating tips) until the account, economy and terrain art are ready, then the home screen
with Play. `TOL_SCREEN=home|loading` holds a screen for checking; screenshot runs and `TOL_SKIP_HOME=1` skip them.
Text and numbers use the default UI font, not generated text.

## Training buildings (barracks, archery range, stable)

Built in `art-src/blender/tol_buildings.py` from the same kit as the other buildings (cottage, shed, palisade, fence, haystack, pole banners, plaques) plus four small pieces: `weapon_rack`, `dummy`, `target`, `trough`. Each has all six states, a team layer (roof trim, banners, shields, target centres, saddle cloths on the paddock rail) and a blank logo plaque. Render headless with Blender (`Blender -b --factory-startup --python <script calling tol_buildings.render_building(name) and render_fire_loop(name)>`; Metal is needed, so not inside a sandbox), then `tools/art/compose_house.py art-src/blender/<name>`, `tools/art/pack_buildings.py` and `PYTHONPATH=tools/art tools/art/pack_masks.py`. `pack_buildings.KINDS` follows the server's building codes (7 barracks, 8 archery range, 9 stable). The client no longer borrows the outpost, storehouse and lumberyard art for them.

