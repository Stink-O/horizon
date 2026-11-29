# Horizon mods

Horizon gets its own mod system, written in Rust and run in a sandbox, plus
two ways to bring over what Java players use: native Horizon ports of popular
mods and the data-driven parts of packs and mods. Fabric and NeoForge jars do
**not** run as they are: their code calls and patches Minecraft's Java classes, and
Horizon has none. What carries over is the data and assets inside a jar
([modpacks.md](modpacks.md)).

Mods are **off and absent by default**. A fresh install has no `horizon-mods`
folder, loads no runtime and plays exactly like vanilla 26.3.

| Part | Where | State |
|---|---|---|
| The contract (WIT) | `crates/horizon-mod-sdk/wit/horizon.wit` | 0.1: log, game-read, chat, hud, storage; tick, frame, chat and command hooks |
| SDK for mod authors | `crates/horizon-mod-sdk` | 0.1 |
| Example mod | `crates/horizon-mod-sdk/examples/coords-hud` | coordinates, facing and time HUD, `/where`, `/coords` |
| Runtime | `crates/horizon-mods` | wasmtime 36 LTS, component model |
| Authoring tool | `crates/cargo-horizon-mod` | `cargo horizon-mod new / build / run / check`, and the registry's CI (`registry build / review / list`) |
| In the game | `crates/horizon-client/src/game/mods.rs`, Options > Mods | client mods |
| Launcher mod browser (Modrinth, CurseForge with a key) | [mod-browser.md](mod-browser.md) | resource packs, modpacks |
| Registry index (`index.json`, `.hpack`), signatures | `horizon_mods::index`, [api/mod-index.md](api/mod-index.md) | schema 1; launcher and website next |
| Server mods, registries | this page, [Roadmap](#roadmap) | planned |

## Design goals

1. **Safe to install.** A mod is untrusted code. It runs in a WebAssembly
   sandbox with no file, network, process or clock access, a memory cap and a
   time budget per call. It can only do what its capabilities grant, and the
   player sees those before turning it on.
2. **One file for every platform.** The same `.hmod` runs on Windows, macOS
   and Linux, x86-64 and ARM: authors build once, players never meet "wrong
   build for my OS".
3. **Free when unused.** No mod on: no engine, no thread, no compile, one
   branch per hook. Measured below.
4. **Vanilla stays vanilla.** Mods add; they cannot patch the game's code the
   way Mixins do. What they may change is a list of hooks the game calls at
   fixed points, so the parity harnesses keep testing the same game.
5. **Stable for authors.** The contract is a versioned WIT package; a mod
   built for API 0.1 keeps loading on later 0.1.x games.

## How it works

```
 mod crate (Rust)                         Horizon
 ───────────────                          ───────
 impl Mod for MyMod { ... }               horizon-mods::Mods
 export_mod!(MyMod)                         ├─ Engine (cranelift), made on first mod
        │ cargo horizon-mod build           ├─ one Store per mod: 64 MiB, fuel per call
        ▼                                   ├─ Linker: log, game, chat, hud (WIT imports)
 my_mod.hmod = zip {                        └─ calls the events export: init, tick,
   horizon-mod.toml,                             frame, command, chat
   mod.wasm  (a WebAssembly component)
 }
```

- **WebAssembly components.** Mods compile to `wasm32-unknown-unknown`;
  `cargo horizon-mod build` wraps the module into a
  [component](https://component-model.bytecodealliance.org/) for the
  `horizon:mods/horizon-mod` world. The WIT file is the whole API: host
  functions the mod imports (`log`, `game`, `chat`, `hud`) and the `events`
  interface it exports. No WASI: the component cannot even name a file or a
  socket.
- **Capabilities are imports.** Every imported interface except `log` is a
  capability. The manifest declares them; the game reads the component's
  actual imports and refuses a mod whose code imports one its manifest does not
  declare (`uses capability chat, missing from horizon-mod.toml`). So the list
  the player reads is the truth, not a promise.
- **Hooks on request.** `init` returns a `registration`: the commands the mod
  owns and which of `tick`, `frame` and `chat` it wants. The game calls only
  those. A mod that wants nothing per frame costs nothing per frame.
- **Retained HUD.** A mod sets its panel (corner and coloured lines) when it
  changes; the game draws it every frame with the extras' overlay code. Most
  HUD mods need no frame hook at all.
- **Snapshots, not callbacks into the world.** Once per tick (and before a
  command) the game copies what mods may read (player position, look, health,
  food, dimension, world clock) into a snapshot shared by all mods. Mods never
  hold references into the game, so they cannot stall or corrupt it. What
  the snapshot does not hold is asked for and answered later
  (`world.surface-height`, `world.read-columns` and their polls): the world answers
  between its own ticks, on its own thread, and the mod never waits on it.

### What a mod can do (API 0.1)

| Interface | Capability | Functions |
|---|---|---|
| `log` | always | `write(level, message)`, in the game log as `[mod <id>]` |
| `game` | `game-read` | `get-player()`: x y z, yaw, pitch, health, food, dimension; `get-clock()`: game time, day time; `player-flying()`: whether the player flies (creative flight or a spectator) |
| `chat` | `chat` | `show(text)`: a line only the local player sees, after the mod's name (8 per call) |
| `hud` | `hud` | `set-panel(corner, lines)`, `clear()`: up to 16 lines of 256 characters |
| `storage` | `storage` | `get(key)`, `set(key, value)`, `delete(key)`: a per-mod folder of up to 64 files, 4 MiB total, at most 1 MiB written per call |
| `input` | `input` | `claim-items(ids)`: right-clicks with those items are the mod's (`use-start`, `use-stop` with the ticks held; no zoom, placing or swing); `register-key(name, label, key)`: listed in Options > Controls under the mod's name, rebindable (saved in horizon-mod-keys.txt); `held()`; `poll()`: the events since the last call (at most 256 kept); `poll-typed()`: what was typed on its screen since the last call, as text and the names of the keys that type none (Backspace, Enter, the arrows, ...); `poll-scroll()`: the scroll wheel's notches on its screen since the last call, positive away from the player (API 14); `poll-screen-keys()`: its own registered keys pressed on its open screen since the last call, by name, whatever the player bound them to, a held key's repeats left out (while its screen is open a mod gets no `key-down`: this is how the key that opened a screen closes it again once rebound) (API 14) |
| `ui` | `ui` | `show(draws)`: opens the mod's screen (or redraws it) from fills, quads, sprites, items and text in GUI pixels from the centre, up to 4096; `close()`; `cursor()`. From API 14: `paint(shapes)`, as `show` with the old shapes (`basic`) mixed in one ordered list with anti-aliased ring sectors (a radial two-colour fill, an optional dashed outline), lines (round joins), fans, rounded rectangles, images cover-fitted to a rectangle with rounded corners, and labels at a size, alignment, alpha and optional shadow (the size snapped to whole screen pixels a font pixel); `backdrop(blur, dim)`: the world blurred and darkened under the screen until it closes; `overlay(shapes)`: shapes over the HUD while playing, under any screen, hidden with the HUD (F1); `text-width(text, size)`: a label's width as drawn; `metrics()`: the GUI's width, height and scale; `linger(shapes, blur, dim)`: a closed screen's leaving drawn over the game where the screen was, over the same blur and dim, for as long as the mod keeps giving it (dropped a quarter of a second after the last call). Clicks, typing, scrolling and Escape come back through `input`; the screen does not pause |
| `render` | `render` | `set-post(wgsl)`: a post-processing pass (WGSL after the [mod pass prelude](#a-mods-post-pass)), drawn over the world before a shader pack's post-processing, built on a thread of its own (`post-ready()`: whether the one last given is built; `warp-ready()` the same for the world warp; API 14); `set-params(16 floats)`, read as `frame.mod_params`; `set-data(words)`: up to 262,144 `u32` words (1 MiB), read as the storage buffer `mod_data`, uploaded only when they change; `set-history(on)`: the pass is given its own previous picture ([a history](#a-history)); `set-warp-data(floats)`: up to 256 floats a world warp reads as `globals.warp_data` (64 `vec4`), zeros until set and again when the mod stops or the player leaves the world; `set-hand-tint(r, g, b)`: multiplies the first-person hand's and held item's colour (they are drawn after the post pass), 1, 1, 1 by default and again when the mod stops or the player leaves the world; `set-view-offset(x, y, z)`: the world drawn from that far from the local player's eye (first and third person, the hand with it; each at most 512), the picture only: the fluid or block the eye is in, its fog and overlays, the crosshair's ray, the listener, the chunks and the field of view keep to the real eye, and the block outline moves with the view; 0, 0, 0 by default and again on `clear-post`, in another dimension, when the player leaves the world and when the mod stops; `clear-post()` (the source, the parameters, the data and the history); `shake(strength, seconds)`: a camera jolt that fades out (jolts add up; scaled by Distortion Effects); `distances()`: how far the world is drawn, in chunks: the render distance (what a server sends, if less) and the far terrain's (LOD Distance as this graphics adapter uses it; 0 when it is off or the world has none), read only, for a mod whose effect is seen from far off to tell the player when their settings won't show it (API 14) |
| `world` | `world` | `raycast(distance)`: the first block along the view, up to 1024 blocks (past the render distance only across the distant terrain, with LOD Distance on); `run-commands(list)`: at operator level, silently, this tick (up to 8192 per call; single player and LAN hosts only); `play-sound(event, at, volume, pitch)`; `edit-blocks(edit)`: many blocks at once, straight into the chunk sections (a palette of block states, filters, and runs up columns, each from a height or a heightmap; as `fill ... strict`, in order with `run-commands`; each chunk changed is lit again once off the world's thread, remeshed once and sent whole; up to 1,048,576 runs a call; single player and LAN hosts only); `surface-height(tag, columns, heightmap)` and `poll-surface-heights()`: the height of up to 65,536 columns a query on a heightmap (the one `edit-blocks` counts from; none where a chunk is not loaded), read on the world's thread in order with `run-commands` and `edit-blocks`, answered a tick or two later with its `tag` (the mod never waits on the world; on a remote server every height is none); `read-columns(tag, columns, heightmap, below, above)` and `poll-columns()`: the blocks of up to 65,536 columns a query round their height on a heightmap, `below` under it and `above` from it up (at most 64 a column and 1,048,576 in all), as indices into the names of the blocks seen (`minecraft:snow`, no properties), with each column's height (none, and air, where a chunk is not loaded) and its biome's grass, foliage and water tints, read and answered as `surface-height` is; `read-column-states(tag, columns, heightmap, below, above, states)`: the same read, answered through `poll-columns` too, but a block that matches any of `states` (up to 256, each as `fill ... replace` takes a block: `minecraft:iron_bars`, `#minecraft:stairs`, `#minecraft:logs[axis=x]`) is named with its properties as commands write them (`minecraft:oak_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]`), so `edit-blocks` can set it down elsewhere as it was; `set-flying-speed(speed)`: the player's creative flying speed (vanilla's 0.05, at most 50), kept through respawns, game mode changes and other worlds until the mod changes it or stops (single player and LAN hosts only); `push-player(x, y, z)`: adds to the local player's velocity, blocks a tick (each at most 4), as an explosion's knockback does: thrown, colliding, falling back under gravity (not a spectator); `carry-player(x, y, z)`: carries the local player this tick, moving them by that (each at most 4) through the game's own collision move in place of their own motion (no gravity, no drag, their walking left out, no fall distance), drawn smoothly as a ride is, their view their own; they break free by flying (a double jump in creative flight) or sneaking, and the next call answers false (a spectator or a rider is left alone); `shift-player(x, y, z)`: moves the local player at once (each at most 512), through anything in the way, velocity, fall distance and flight kept, not drawn sliding; single player's server thread takes it as theirs, a remote server checks the move that follows as any (a spectator or a rider is left alone and it answers false) |
| `atlas` | `atlas` | `block-sprites(names)`: for each block (`minecraft:grass_block`, `oak_log[axis=x]`), what its model draws on each of its six sides: each face's sprite (array and layer), where it lies on the side, how its texture runs across it (rotations included), its tint source (grass, foliage, dry foliage, water or a fixed colour) and whether it is cut out, translucent or animated, the faces in the order drawn (a grass block's side and then its overlay), its particle sprite, and whether it is a plain cube; `texture-sprites(names)`: a texture's sprite by name; `resources-version()`: changes when the textures load anew. With it, the mod's post pass is given the block sprite arrays ([Block textures in a post pass](#block-textures-in-a-post-pass)) |

| Hook (export) | When |
|---|---|
| `init() -> result<registration, string>` | once, after loading; an error keeps the mod off and is shown |
| `tick(tick)` | each game tick while in a world (20 per second) |
| `frame(seconds)` | each rendered frame |
| `command(name, args) -> result<option<string>, string>` | `/name args` typed in chat, for a command the mod registered |
| `chat(text)` | each chat line the player receives, as plain text |

Commands: vanilla's command names win. A mod asking for `/give` does not get
it (logged), and two mods cannot share a name (the first one loaded keeps it).
The chat box colours and Tab-completes a mod's commands like vanilla's, for
every player whatever their permission level, and takes any text after the
name (the mod reads it as `args`; API 0.1 has no way to declare argument types).

New hooks arrive as events a mod pulls (`input.poll`), not as new exports:
a component built before an interface existed never imports it and loads
unchanged. The game decides when a mod's item use, screen and commands apply
(the use goes to the mod that claimed the item; a screen opens only over
gameplay; commands need a world this game runs).

#### A mod's screen, drawn (API 14)

`ui.paint(shapes)` and `ui.overlay(shapes)` take one ordered list: the old draws (`basic`: fills, quads, sprites,
items, text) mixed with the richer shapes, drawn in the order given, in GUI pixels from the GUI's centre, fractions
honoured. The richer shapes are worked out in screen pixels and drawn as triangles into the GUI's own vertex stream
(the same buffer, pipeline and draw call as the rest of the GUI: a list of a few hundred costs one upload and no
extra pass). Their edges are anti-aliased by a ramp one pixel long in the row or column the edge crosses most, from
full colour half of it inside the edge to nothing half of it outside, so they come out the same at every GUI scale:

- `sector`: arcs are split finely enough that no chord strays a sixth of a pixel from the circle, and set out so the
  sector keeps its area. The fill runs from the inner colour at the inner radius to the outer colour at the outer one.
  Where two filled sectors in one list share an edge (one's inner radius another's outer about the same centre, or
  one's start bearing another's end), both reach a ramp past it, so they close up with nothing of what is under them
  showing through the seam (the later one is on top along it). The outline is centred on the sector's edges (both
  circles of a whole ring); a dashed outline fits a whole number of dashes round, so all of them are alike.
- `line`: round joins (a mitre for a gentle turn, where it stands under a tenth of a pixel proud of the round one) and
  round ends. A dash's length is what is seen, its round ends inside it (a dash shorter than the width is a dot); a
  closed line fits a whole number of dashes round. A translucent line is not darker at its joins.
- A band or line thinner than a pixel is drawn a pixel wide at the strength its width gives: a line a quarter of a GUI
  pixel wide at scale 4 is one even screen pixel at every angle.
- `fan`: the centre colour runs to the rim colour; the rim is anti-aliased. `rounded`: the radius is clamped to half
  the shorter side (a pill); the outline is centred on the edge.
- `image`: a sprite of the GUI atlas scaled to cover the rectangle and cropped about its middle, clipped to the
  rounded corners with an anti-aliased edge, tinted; the tint's alpha fades it. Names as `sprite` takes them: the
  game's GUI sprites by their path under `gui/sprites/` (`hud/heart/full`), a content mod's own pictures by its
  namespace: `assets/<mod>/textures/gui/sprites/<path>.png` is `<mod>:<path>`, and an item texture
  `assets/<mod>/textures/item/<path>.png` is `<mod>:item/<path>`. A name the atlas lacks draws nothing.
- `label`: the game's font, each font pixel `size` GUI pixels rounded to a whole number of screen pixels (at least
  one), set on the screen's pixel grid so it stays crisp; `text-width` answers for that size.

`ui.backdrop(blur, dim)` blurs the world and HUD under the mod's screen with the game's own menu blur, its radius the
player's Menu Background Blurriness times `blur` (a player who turned that blur off sees none), and darkens it by
`dim`. The overlay is drawn with the HUD, after the boss bars and the game's extras: hidden with it (F1), and under
any screen (blurred with the HUD beneath a screen that blurs). However big or finely cut a mod asks for them, one shape
adds at most 262,144 vertices and one list about a million to a frame; what is past that is left out, and so are
shapes with numbers that are not finite.

`ui.linger(shapes, blur, dim)` is for a screen that fades out after it has handed the game back: `close` gives the
player the mouse and the keys at once and takes the backdrop with it, so a mod that wants its screen to leave softly
closes it and from then on gives its fading shapes to `linger` each frame, with what is left of the blur and the dim.
They are drawn while playing exactly where the screen was: after the whole HUD and the overlays, over the world and
HUD blurred by `blur`'s share of the menu blur and darkened by `dim`, and (as a screen is) with the HUD hidden too. It
takes no input and is not drawn under another screen. It ends by itself: the runtime drops it once the mod has not
given it for a quarter of a second of frames (`LINGER_SECS`; a mod that gives it every frame keeps it through a frame
of any length), when the mod's screen opens again, when the mod stops, and at once for an empty list with no blur and
no dim; a mod that crashes mid-fade never leaves the world blurred. Costs nothing while no mod lingers. The blur's
radius may fall between whole pixels (the box of the whole pixels below it, the next pixel each side at the
fraction's weight), so a backdrop eased in or out never steps; the menus' own radius is whole and drawn as before.

### A mod's post pass

`render.set-post` takes a WGSL fragment shader with an `@fragment fn fs_main(in: StageIn) -> @location(0) vec4<f32>`.
The game puts [`gfx/mod_post.wgsl`](../crates/horizon-client/src/gfx/mod_post.wgsl) before it, which gives the pass:

- `scene_color` (the world's picture) and `scene_depth` (its depth: reversed, 1 at the near plane and 0 for the sky),
  with `linear_sampler` and `nearest_sampler`;
- `frame`, a uniform: the camera's `view`, `projection` and their inverses, `camera_position`, `resolution` (width,
  height and their reciprocals), `time` (seconds, frames, the time of day, the partial tick), `sun`, `sky_color`,
  `fog_color`, `view_params` (near, far, render distance, vertical field of view), the mod's sixteen
  `mod_params` and `camera_rest` (what `camera_position`'s f32 rounding leaves out: `(p - camera_position) -
  camera_rest` is a far-off point's offset from the camera without the rounding's jitter);
- `mod_data`, a read-only storage buffer of `u32` (binding 5): the words the mod gives with `render.set-data`, one
  word (0) until it gives some, so read `arrayLength(&mod_data)` before indexing it (`bitcast<f32>` for floats). For
  what does not fit in sixteen floats: per-object poses worked out by the mod, a model's triangles;
- `StageIn` (the pixel's `position` and its `uv`, 0,0 at the top left), and helpers: `depth_at`, `is_sky`,
  `linear_depth`, `view_position`, `world_offset` (a pixel's position relative to the camera), `luminance`,
  `srgb_to_linear`, `linear_to_srgb`.

The view bobbing, hurt tilt and camera shake are in `view` and `camera_position`, so a ray from the camera through a
pixel meets what the world drew there. The pass runs over the world's own target (the world then always renders to
one), and what it returns is what a shader pack's post-processing or the copy to the screen takes.

A pass that does not compile is logged ("a mod's post pass did not compile") and skipped: the world is drawn without
it until the mod gives another source. So is one the graphics driver fails to build (on Metal its shader compiler
service can drop the connection on a very large pass, more so at startup), but that one is tried again 5 and then 30
seconds later, since the next try may work. Neither stops the game.

A pass is built (naga, then the graphics driver: from a tenth of a second for a small one to a minute and more for a
very large one with nothing in the driver's cache) on a thread of its own, from the first frame that has it, and the
game's frames go on meanwhile: until it is ready the world is drawn without it, and a strike or an effect that starts
before then simply shows once it is ("a mod's post pass built in N ms" in the log). The build goes on after
`clear-post`, so a mod can have a pass built ahead by giving it for a frame with its parameters all zero.

One pass is built at a time: the driver's work on a very large pass takes gigabytes of the game's memory while it
lasts, and a build can't be stopped part way. The newest pass given wins. One given while another is being built
waits for that build to end and is built next; what the other build made is let go as it lands ("no longer asked for:
let go" in the log; the driver's own cache has it by then, so it is quick to build if it is given again), and a pass
that waited and was never started is not built at all once a newer one is given. So handing passes over one after
another never piles up builds. What is built and wanted is kept (the 4 last given: each holds some tens of megabytes
of memory and of video memory), so going back to one costs nothing; one let go of is built again when it is given,
in some 50 ms once the graphics driver's own cache has it.

`render.post-ready()` says whether a frame given the pass last given is drawn with it by now, or never will be (API
14): true once it is built, true while its other quality stands in for it (below), and true once its build failed
(logged, and drawn without, as above). So a mod can keep a "loading" note up, or hold an effect back, until it answers
true, and never waits for a pass that will not come. It follows the frames by a frame, and it is false before any
frame had the pass: keep giving the pass (with its parameters, zeros if nothing is to show) until it answers true.
Only on macOS does the frame that first has a pass wait for it, as before.

Two sources of which one is the other with more after it are taken for one pass at two qualities, which is what a mod
gets by leaving the [half-size stage](#a-half-size-stage) off the end of its source for full quality. While one of
the two is being built the other, if it is built, is drawn in its place (the parameters mean the same to both); no
other pass ever stands in. With `HORIZON_MOD_POST_AHEAD=1` in the environment a pass with a half-size stage also has
its `fs_main` built, behind everything else, so a later switch to the same source without the stage costs only naga's
check of it; it is off by default, being a second build as heavy as the first for a quality that may never be picked.

#### A half-size stage

An expensive pass (a ray-marched volume: smoke, clouds, fog) can draw its costly part at a quarter of the pixels. Besides
`fs_main`, the pass defines `@fragment fn fs_half(in: StageIn)` and `@fragment fn fs_join(in: StageIn) -> @location(0)
vec4<f32>`, and declares the half-size pictures itself:

```wgsl
@group(0) @binding(6) var half_picture: texture_2d<f32>;
@group(0) @binding(7) var half_extra: texture_2d<f32>;
```

The game then draws `fs_half` into RGBA16F pictures half the world's width and height (rounded up: half pixel `x, y`
stands for the world's `2x, 2y` to `2x+1, 2y+1`): `half_picture` from its `@location(0)` and, if it returns a struct
with a `@location(1)` too, `half_extra` (for what the join needs besides colour: the depth the stage drew at, say).
Then it draws `fs_join` over the world in place of `fs_main`, with the same bindings and both pictures. `frame` is the
same in both stages (`resolution` is the world's picture's; `in.position` is in the stage's own pixels). `fs_half`
may not read the pictures. A typical stage keeps premultiplied colour and transmittance, marched to a depth taken
from each two by two of `scene_depth` (alternately the nearest and the farthest, so both sides of an edge are kept),
and the join weighs the four nearest half pixels by how close their depth is to its own pixel's (a joint bilateral
upsample), so edges against blocks and the sky stay sharp.

Because the declarations are the pass's own, the same source compiles on a game without the stages (it draws
`fs_main` alone, at full size), and a mod needs no new import to use them: `fs_main` is the whole pass at full size
for that case. A pass with only one of `fs_half` and `fs_join` does not compile.

#### A history

A pass that calls `render.set-history(true)` is given what it returned the frame before, for feedback effects (trails,
echoes, motion smear) and temporal reprojection. It declares the picture itself, as it does the half-size pictures:

```wgsl
@group(0) @binding(17) var history_picture: texture_2d<f32>;
```

`frame.previous_view`, `frame.previous_projection` and `frame.previous_camera_position` are the previous frame's camera
(the current one's on the first frame). `previous_camera_position.w` is 1 when the history holds the pass's previous
picture and 0 when it does not (the first frame, a gap of a quarter second or more since the pass last ran, a resize):
ignore the history then. The views turn and do not move (the camera is the origin), so to find where a pixel's point was
in the previous picture, take its offset from the previous camera, `d = world_offset(uv, depth) + (camera_position.xyz -
previous_camera_position.xyz)`, then `previous_projection * previous_view * vec4(d, 1)` and divide by `w`. A pass that
ignores the camera's motion simply samples the history at its own `uv`. The history is the pass's own output (after
`fs_join` for a split pass; both stages may sample it), in the world's size and colours. It costs one more picture of
memory and a texture read. A pass that declares binding 17 without asking for a history is refused (logged, never a
device fault), and a mod that calls `set-history` does not start on a game before this API.

#### Block textures in a post pass

A mod with capability `atlas` can draw blocks in its pass with the player's own block textures (their resource packs
included; the mod ships none), as the terrain samples them: the game's block sprite arrays, each texture a whole
square layer with UVs 0 to 1 across it. The pass declares them itself, as it does the half-size pictures:

```wgsl
@group(0) @binding(8) var block_sprites: texture_2d_array<f32>;
@group(0) @binding(9) var block_sampler: sampler;
// only for a content mod's textures past the first 2048 layers (`sprite.array` 1 to 7):
@group(0) @binding(10) var block_sprites_1: texture_2d_array<f32>;
```

Arrays 1 to 7 are bindings 10 to 16 (a 1-layer stand-in where the game has fewer); every vanilla texture is in array
0. `block_sampler` is the terrain's (nearest, repeating, the nearest mip level); the arrays have the mip levels the
Mipmap Levels option leaves (`textureNumLevels`), and an animated texture (water, lava, fire, ...) always holds the
frame being shown. The texels are as the world uses them, gamma-encoded like `scene_color`. Sample with
`textureSampleLevel` or `textureSampleGrad`: a ray marcher's hits aren't in uniform control flow. Both stages of a
split pass may sample them.

`atlas.block-sprites(names)` says where each block's textures are. For each side (down, up, north, south, west,
east), its faces in the order drawn, each with its `sprite` (`array`, `layer`), its `rect` on the side and `inset`
from the side's plane (a whole face at 0, 0, 1, 1 and 0), its `uv` map and its `tint`. A side's axes run along x then
z for down and up, x then y for north and south, z then y for west and east, from the block's corner nearest 0, 0, 0;
the point (a, b) of a side shows the texture at `(u0, v0) + a * (du-u, du-v) + b * (dv-u, dv-v)`. For a plain block
on its north side that is `u = 1 - x, v = 1 - y` (seen from outside, the texture's top left at the side's top left);
a log on its side is turned there. A tinted face is multiplied by its source's colour: grass, foliage, dry foliage
and water are the biome's (`world.read-columns` gives a column's), `fixed` a constant (spruce and birch leaves). A
grass block's side is two faces: the dirt-and-grass side, then the grey overlay tinted with grass and laid over it
where its alpha is. `cutout` sprites (leaves, glass, flowers) have clear pixels to leave out. The model is the state's
first random variant: stone and grass have turned variants the mod may turn itself. Faces that don't lie flat on a
side (a flower's crossed planes) are left out, and the block's `particle` sprite stands for them.

The mod packs what it needs into `mod_data` itself, once: say a few words a block, a side's layer and its tint. Ask
again when `atlas.resources-version()` changes (a resource pack turned on or off can move the layers). A pass that
samples the arrays is refused (logged, skipped) by a game without them, or for a mod without the capability; one that
declares them and samples none compiles anywhere.

The capability is new in the fork's API 10 (release `orbital-mod-api-10`): an older game won't start a mod that lists
`atlas` in its manifest or imports the interface, as with every capability before it.

### Planned interfaces

Each is a new capability, added in a 0.x minor version so older mods keep
loading. Ordered by what the first native ports need:

| Interface | For | Notes |
|---|---|---|
| `keys` | keybinds | registered binds appear in Controls; press/release events |
| `target` | the crosshair's block or entity, with its state and NBT summary | Jade/WTHIT-style tooltips |
| `inventory-read` | the player's inventory, held item, open container | AppleSkin, recipe viewers |
| `recipes` | the recipe registry and lookups | JEI/EMI-style viewers |
| `ui` | widgets: text, item icons, lists, a screen the mod owns, a settings page in Options > Mods | built from vanilla's widgets (`ui`) so it matches the menus |
| `world-read` | blocks and biomes around the player, within the render distance | minimaps, schematics |
| `render` | world-space lines, boxes and ghost blocks in a per-frame budget | Litematica-style placement, waypoints |
| `registries` | new blocks, items, entities and recipes, mostly data: JSON models, textures, loot and recipes in the `.hmod`'s `assets/` and `data/` | server side; see [Multiplayer](#multiplayer) |
| `server` | world events (block break/place, entity spawn/death, player join), game rules, server commands | runs where the world is simulated |
| `net` | a mod's own client↔server channel (custom payloads) | only between the two halves of the same mod |

There is no file, socket, process or raw-input interface, on purpose.

## Choosing the runtime

| Option | Sandbox | One file for all OSes | Typed API | Cost | Verdict |
|---|---|---|---|---|---|
| **wasmtime + component model** | yes: memory, fuel, no imports but ours | yes | WIT → Rust on both sides | 85 ns per empty hook call; 50 ms to compile a 64 KB mod on load | **chosen** |
| wasmtime, core modules with a hand ABI | yes | yes | no: pointers and lengths by hand | a few ns less per call | not worth the fragile ABI |
| wasmi (interpreter) | yes | yes | no components | no compile time, execution ~10-50x slower than cranelift code | kept in mind for a platform without JIT |
| Lua (mlua) or another script | partial (strip the stdlib, hope) | yes | no | fast to write | not Rust; weak sandbox |
| native `cdylib` plugins | none | no: per OS and arch, unstable Rust ABI | yes | none | unsafe for players |
| an embedded JVM | none per mod | yes | Java | 100+ MB, seconds of startup | see the research |

wasmtime 36 is a long-term-support line (security fixes until August 2027)
that builds on the client's Rust 1.90. Only its `runtime`, `cranelift`,
`component-model` and `std` features are on: no WASI, no async, no GC
proposal, no profiling. Its cranelift backend generates native code for x86-64
and ARM64 on Windows, macOS and Linux, which is why one `.hmod` serves them
all.

The game links it only with its `mods` feature: every release build turns it
on (`release.yml`), and a build from source needs
`cargo build --release -p horizon-client --features mods` to run code mods.
Without it (the tests and probes) wasmtime and cranelift aren't built, a
quarter of a clean build; content mods still load, and the game logs why the
code mods don't start.

### Performance

Measured on the Mac mini (M4 Pro), release build, `cargo test -p
horizon-mods --features runtime,pack --release --test sandbox -- --ignored --nocapture`:

| | per call |
|---|---|
| tick with no mod loaded | 1.2 ns (one check) |
| empty `tick` hook (call into the sandbox and back, fuel on) | 85.5 ns |
| empty `frame` hook | 87.5 ns |
| coords-hud's `tick` (reads the player and clock, formats 3 lines, compares) | 2.3 µs |
| loading coords-hud (read, compile with cranelift, instantiate, `init`) | 50 ms, once |

In the game, same world and view, `horizon-ctl bench 10` three times each
(4 other sessions shared the machine, so the tails are noisy; the median is
the stable figure):

| | median frame | mean FPS |
|---|---|---|
| no `horizon-mods` folder | 2.62-2.71 ms | 149-163 |
| coords-hud on | 2.72-2.78 ms | 151-254 |

At 20 ticks per second coords-hud costs 46 µs per second of game time: well
under 0.01 ms per frame. The frame-time medians differ by less than the
run-to-run spread.

**Budgets.** Each call gets fuel (about one unit per WebAssembly instruction):
2 billion for `init`, 50 million for `tick`, 10 million for `frame`, 100
million for a command or chat line. A runaway loop ends in a fraction of a
second (the sandbox test's endless `/spin` is cut well within its 5 s limit)
instead of hanging the game. The target budgets a mod should stay under are
tighter: **1 ms per tick and 0.1 ms per frame**. The runtime keeps each mod's
average call time (`Entry::cost`); the Mods page will show it, and a mod over
budget for long will be flagged, then paused.

### Crash isolation

A trap (panic, out-of-bounds access, `unreachable`), running out of fuel or
hitting the 64 MiB memory cap stops **that mod only**. The game says so in
chat (`Mod Test Guest stopped: it took too long (an endless loop?)`), marks it
on the Mods page and carries on; the other mods keep running. Host functions
clip what a mod hands back (chat lines per call, HUD lines and lengths). Tests:
`crates/horizon-mods/tests/sandbox.rs` (an endless loop, a panic and a 1 GiB
allocation, next to a healthy mod; `cargo test -p horizon-mods --features
runtime,pack`).

## Playing with mods

1. Put `.hmod` files (or mod folders holding `horizon-mod.toml` and
   `mod.wasm`) in `horizon-mods/` beside `options.txt` (in the launcher's game
   folder).
2. Options > **Mods** lists them with what each may do ("May see your
   position, health and the time, draw text on your screen, ...") and a
   switch. They start off; the choice is kept in `horizon-mods.txt`
   (`mod.<id>:true`).
3. A mod that failed to load or stopped shows why, in red, on its row.

Two turned-on mods never share an `id` while running (it is also capability
`storage`'s directory): the one `find` lists first starts, the other stays
off with the reason on its row.

Benchmarks (`--benchmark`) never load mods.

## Making a mod

```sh
rustup target add wasm32-unknown-unknown
cargo install --git https://github.com/ludovic111/horizon cargo-horizon-mod
cargo horizon-mod new my-mod        # Cargo.toml, horizon-mod.toml, src/lib.rs
cd my-mod
cargo horizon-mod run               # build, then start the game with it
cargo horizon-mod build             # again after an edit: the running game reloads it
```

`run` starts `horizon-client` (on `PATH`, or `--game PATH`, or
`HORIZON_CLIENT`) with `--dev-mod target/horizon-mod/<id>.hmod`. A dev mod is
always on, and the game checks its file once a second: rebuild and it restarts
with "Mods reloaded" in chat. Its in-memory state starts over; whatever it
saved with capability `storage` survives the reload.

Before you submit it to the registry, run what its CI runs:

```sh
cargo horizon-mod check target/horizon-mod/my_mod.hmod   # --json for the report as JSON
```

It reads the manifest and content, refuses imports the capabilities don't
cover, then plays the mod in the sandbox for 40 ticks, 120 frames, a chat line
and each of its commands: it must start and never trap or overrun. It checks a
`.hpack` and a resource pack `.zip` too, and a signature with `--key <public
key> --signature <file>.minisig`.

### Template layout

```
my-mod/
├── Cargo.toml           # cdylib, horizon-mod-sdk, release: opt-level "s", LTO
├── horizon-mod.toml     # the manifest
└── src/lib.rs           # impl Mod, export_mod!
```

A mod is a type implementing `horizon_mod_sdk::Mod`; its state lives in the
type:

```rust
use horizon_mod_sdk::{Mod, Registration, chat};

struct Hello { greeted: u32 }

impl Mod for Hello {
    fn init() -> Result<(Self, Registration), String> {
        Ok((Hello { greeted: 0 }, Registration::new().command("hello")))
    }
    fn command(&mut self, _name: &str, args: &str) -> Result<Option<String>, String> {
        self.greeted += 1;
        chat::show(&format!("Hello {args}! ({} so far)", self.greeted));
        Ok(None)
    }
}
horizon_mod_sdk::export_mod!(Hello);
```

Hooks not asked for keep their default bodies. The full example is
[`coords-hud`](../crates/horizon-mod-sdk/examples/coords-hud/src/lib.rs). Logic
that does not touch the API (formatting, maths) is ordinary Rust and unit-tests
on the host with `cargo test`.

### The manifest

```toml
id = "coords_hud"            # [a-z0-9_]{1,64}: settings key, log name
name = "Coordinates HUD"
version = "0.1.0"
description = "..."
authors = ["..."]
api = "0.1"                  # the API the SDK targets
side = "client"              # client | server | both
capabilities = ["game-read", "hud", "chat"]
```

Unknown keys are refused, so a typo is an error, not a silently ignored
permission.

### Content mods (API 0.2)

A mod with `api = "0.2"` and capability `registries` may carry `assets/` and
`data/` in the `.hmod`, and needs no `mod.wasm` if it has no code. It adds
blocks and items by declaring them in `data/<id>/horizon/block/*.json` and
`data/<id>/horizon/item/*.json`, each copying a vanilla template
([modpacks.md](modpacks.md#registries-02-data-driven-blocks-and-items)):

```json
{ "template": "minecraft:iron_block",
  "properties": { "hardness": 4.0, "light": 3, "sounds": "minecraft:amethyst_block" },
  "item": true }
```

The fence: files go in the mod's own namespaces (`assets/<id>/`,
`data/<id>/`, and those its manifest lists), plus additions to vanilla tags
(`data/minecraft/tags/`) and to the convention tags NeoForge and Fabric mods
share (`data/c/tags/`).
Templates and `sounds` name vanilla blocks; unknown keys are refused.

Some Java mods ship their files under other names than their mod id (Towns
and Towers, mod id `t_and_t`, under `kaisyn` and `towns_and_towers`). A
content mod lists those in its manifest:

```toml
id = "t_and_t"
api = "0.2"
capabilities = ["registries"]
namespaces = ["kaisyn", "towns_and_towers"]
```

A listed namespace is the mod's as its id is: its `assets/` and `data/`
files load, and the game reads its tags, recipes, names and loot. Blocks and
items are still declared under `data/<id>/horizon/` only. `minecraft`, `c`
and `horizon` cannot be listed. Two mods that are on may not own the same
namespace (one's id or listed namespace being the other's): the game keeps
the first in load order and leaves the other's content out, with
"mods A and B both use the namespace N; turn one of them off" in the log. Paths
use vanilla's resource characters, at most 65,536 files, 16 MiB each and
512 MiB in all. A mod whose content is refused stays off, with the reason on
its row. The game reads this content into its block and item tables
(`horizon_client::mod_content`, docs/modpacks.md). A tag entry naming an id
nobody registers (a block a port left out, another mod's item) is dropped,
so the rest of the tag still loads; vanilla would drop the whole tag.

Tags merge as a data pack's do. Every mod's file for one tag (vanilla's
`data/minecraft/tags/`, the convention `data/c/tags/`, or another mod's) adds
its values after vanilla's and the mods' before it, in load order. A file with
`"replace": true` first drops what came before it, vanilla's entries and the
earlier mods', and the mods after it still add theirs, as a higher data pack
does. Since the result depends on load order, the game says so in the log:
"mod towns replaces data/minecraft/tags/worldgen/biome/has_structure/village_plains.json:
vanilla's entries and those of adds are left out, ...". Tags are the only
`minecraft` files a mod may hold: its other content stays in its own
namespaces.

A mod adds to structure sets and template pools that are not its own
(vanilla's villages, another mod's houses) with a set or pool file in its own
namespace holding `horizon:add_to`, a key vanilla data never has. Its entries
are appended to each set or pool named, after every mod's own files, in mod
and file order; the file is no set or pool itself. A name nobody defines is
skipped.

```json
{ "horizon:add_to": "minecraft:villages",
  "structures": [ { "structure": "mymod:village_beach", "weight": 10 } ] }
```

A pool addition holds `"elements"` as a pool does. This is what lithostitched's
`add_structure_set_entries` and `add_template_pool_elements` modifiers do on
NeoForge and Fabric, and `horizon-port-pack carry` writes them from those.

A structure (and any of its pool elements, in place of the structure's) may
hold `horizon:enhanced_terrain_adaptation`: YUNG's API's and
MoogsStructureLib's terrain kernel, which carves or buries terrain around the
pieces on top of vanilla's `terrain_adaptation`. `kernel_size` and
`kernel_distance` shape the kernel; `top` and `bottom` (`carve`, `bury` or
`none`) act above and below a piece's floor; `bottom_offset`, `padding`
(`x`, `top`, `bottom`, `z`) and MoogsStructureLib's `band` (`bottom`, `top`,
`piece_heights`) move the box it measures from. On a structure,
`rigid_junctions` (YUNG's API) adds rigid pieces' junctions as well and
`inflate` grows the start's box by the kernel radius. `kernel_size` 0 is
none.

```json
{ "horizon:enhanced_terrain_adaptation": { "kernel_size": 24, "kernel_distance": 24,
    "top": "carve", "bottom": "none", "rigid_junctions": true, "inflate": true } }
```

## Versions and compatibility

- The API is the WIT package `horizon:mods@0.1.0`. New functions and
  interfaces arrive in patch versions (0.1.1, ...); a game serving 0.1.N loads
  mods built for 0.1.0 to 0.1.N. A breaking change makes `0.2` (and later
  `1.0`); the game then links both versions side by side for at least one
  release cycle, so existing mods keep working while authors move.
- The manifest's `api` names the line it needs (`0.1`); the game refuses a
  line it does not serve with a clear message.
- Horizon follows Minecraft releases; the mod API does not have to. Vanilla
  concepts mods see (dimensions, block and item ids) are the game's own ids,
  so a version port changes the data, not the API.

## Multiplayer

- **Client mods** (`side = "client"`, all of 0.1) run in the player's game,
  in single player and on any server, vanilla or Horizon. They see only what
  the client already knows (the snapshot), like F3 does, and act only on the
  local screen and chat. A server cannot see them.
- **Server mods** (`side = "server"`) will run where the world is simulated:
  Horizon's integrated server in single player and LAN, and the dedicated
  server. Vanilla clients can join if the mod only uses vanilla content
  (rules, commands, events).
- **Both** (`side = "both"`): a server mod with a client half (new blocks,
  their textures, a custom screen). On join the Horizon server announces its
  mods (id, version, SHA-256) on a `horizon:mods` custom payload channel; a
  Horizon client with matching client halves enables them for that session, or
  offers to download them from the same source the launcher uses. Vanilla
  clients are refused only if the server says its mods need a client.
- Registries (new blocks and items) are server-owned and synced like vanilla's
  registry sync, so ids match on both ends.

## Distribution

- **The file.** `.hmod`: a zip holding `horizon-mod.toml`, `mod.wasm` and,
  later, `assets/` and `data/`. `mod.wasm` is capped at 32 MiB.
- **Integrity.** Every download is checked against the SHA-256 the index
  lists before the file reaches `horizon-mods/`.
- **Signing.** Authors sign `.hmod` files with an Ed25519 key (minisign
  format: a `.hmod.minisig` beside it); the index pins each project's public
  key, so an update signed by another key is refused. Unsigned local files
  stay allowed, with an "unsigned" mark on the Mods page.
- **Where mods come from.** Modrinth is where players already look and it
  stores files with hashes, but its loader list is Modrinth's to extend: we ask
  Modrinth to add a `horizon` loader. Until then (and as a fallback), the
  launcher reads a small index of approved mods: a JSON file in a public Git
  repository (id, versions, file URLs as GitHub release assets, SHA-256,
  signing key). No server of our own is needed.
- **The launcher.** A Mods tab per installation: browse and search the index,
  install, update, turn on and off (it writes the same `horizon-mods.txt`),
  see capabilities before installing. The launcher's CLI and MCP tools gain
  `mods list|search|install|remove|enable|disable`, so agents can set up a
  modded game the same way players do.

## Roadmap

1. Design (this page) and the Java research.
2. SDK, example mod, runtime, `cargo horizon-mod`, the game's Mods page: API 0.1.
3. `storage` (done), `keys`, `target`, `inventory-read`, `ui`: enough for the
   first native ports (zoom presets, AppleSkin-style food HUD, Jade-style
   tooltips).
4. Launcher Mods tab, the index, signatures; the Mods page shows cost and
   update state.
5. `recipes`, `world-read`, `render`: recipe viewer and schematics ports.
6. Server mods, `registries`, `net`, data-driven content from `.hmod`
   `data/` and `assets/`, multiplayer sync.

Modpacks ([modpacks.md](modpacks.md)) move data-driven `registries` first:
API 0.2 is content-only `.hmod`s (blocks, items, recipes, loot, models and
textures), then server hooks (0.3) and block entities, menus, capabilities and
`net` (0.4), in the order the ATM10 inventory needs them.

## A world warp

`render.set-warp` gives the game a WGSL function every terrain vertex (the far terrain's tiles too) and entity vertex goes
through, for bending the real world rather than a picture of it:

```wgsl
fn world_warp(pos: vec3<f32>, copy: u32) -> Warped {
    // pos: from the camera. Warped: { pos: vec3<f32> (from the camera), tint: vec3<f32> (multiplies the colour) }
    return Warped(pos + vec3<f32>(0.0, sin(pos.x * 0.1) * globals.warp[0].x, 0.0), vec3<f32>(1.0));
}
```

`globals.warp` is `array<vec4<f32>, 6>`: `[0..4]` the sixteen floats of `render.set-params`; `[4]` xyz the camera in the
world as f32, w the partial tick; `[5]` xyz what the f32 leaves out, w 1. So `(a - warp[4].xyz) - warp[5].xyz` is where the
world's point `a` is from the camera, exact far from the world's origin. `globals.warp_data` (`array<vec4<f32>, 64>`) holds
what `render.set-warp-data` gave it, zeros past that: room for what the sixteen floats can't hold. The function goes in the terrain's and the
entities' shaders: name what else you declare so it can't clash (a prefix). `render.warp-on` turns it on: the pipelines
are built the first time (without back-face culling), and while it is on no section, tile or face is left out by the
frustum, the cave culling or occlusion, because the warp may bring it into view, so the frame costs more. `copies` draws
the solid sections near a point again with `copy` 1 up, so the mod can multiply a piece of the land. A tint with red
under 0 leaves a vertex's faces out, and faces no light reaches (caves, the rock's insides) are left out while the warp
is on, unless the warp has its own fragments. A warp that doesn't compile is logged ("a mod's world warp did not
compile") and skipped. Its pipelines are built on a thread of their own, as a post pass's are: until they are ready
("a mod's world warp built in N ms" in the log; `render.warp-ready()`) the world is drawn unwarped and the frames go
on, and the last few warps built are kept.

The same source may go on, after a line `// [fragments]`, with a function every pixel of the terrain goes through:

```wgsl
// [fragments]
fn world_fragment(f: Fragment) -> Painted {
    // Fragment: home (where the point really is, from the camera: world_warp's pos), at (where it is drawn, from the
    // camera), uv, layer (sprite(uv, layer) is the block's texture, and it repeats), color (biome tint, light, the warp's
    // tint), light (sky and block light, 0 to 15), cut (over 0 where a tint had red under 0), copy, front (false on a
    // face's back: nothing is culled).
    if f.light.x < 8.0 { return Painted(vec4<f32>(0.0, 0.0, 0.0, -1.0), 1.0); }  // alpha under 0: left out
    return Painted(sprite(f.uv * 2.0, f.layer) * f.color, 1.0);  // Painted: { color, fog (how much of the fog it takes) }
}
```

So a warp can cut, paint or retexture the land by where it really is, to the pixel, however far it has been moved. With a
`world_fragment` the warp decides for itself which faces to leave out. It is only in the terrain's warp pipelines: a frame
with no warp runs none of it, and entities don't go through it (what follows `// [fragments]` stays out of their shader).

In `world_warp`, `warp_section` is the corner of the section or far tile the vertex belongs to, from the camera (for an
entity, its own position). A vertex on the edge between two sections lies on both by position alone; this says which.

## Holding the world

`render.hold-world(true)` keeps the terrain on screen as it stands while the world changes under it, and
`render.hold-world(false)` shows every change on one frame. Use it to make a change too big to go in at a stroke (thousands
of sections) appear at once: the edits go in over seconds at whatever pace suits them, the game lights, meshes and uploads
their sections as ever (uploads are spread over the frames while held), and letting go only swaps which sections are drawn, with
nothing left to upload. Give the game a second or so between the last edit and letting go: a section not ready by then shows late.

The world is not held, only its picture: blocks, collisions, block entities and light change at once, so the land a
player sees may not be the land they stand on. Edits that land under a player are theirs to answer for. Entities are drawn
as they are. Only sections are held; far terrain's tiles are not.

`render.hold-world-within(areas)` lets a held change go a piece at a time: only the sections whose middles lie in the circles
given (x, z, radius) go on waiting, the rest take their place on that frame, and what changes out there from then on shows as
ever. Shrink the circles over a few calls to let a change spread across the land. An empty list holds everything again.

While held, both the old and the new mesh of each changed section are in video memory. A hold is meant for seconds and
is bounded: it lets go by itself after 30 seconds, past 1 GiB of waiting meshes and when video memory runs out, showing what
waited early rather than losing it. It ends with no swap when the sections go (another world or dimension: what waited goes
with them), and ends when the mod calls `clear-post` or stops, so it can't outlive the mod. Ended any of these ways, it stays
off until the mod has turned it off and on again.
