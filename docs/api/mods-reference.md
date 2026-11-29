<!-- Generated from crates/horizon-mod-sdk/wit/horizon.wit and the manifest's capabilities by crates/horizon-mods/tests/api_reference.rs; a test fails when this file is out of date. Update it with: HORIZON_WRITE_DOCS=1 cargo test -p horizon-mods --features pack --test api_reference -->
# Mod API reference

The contract between Horizon and its mods: the WIT package `horizon:mods@0.1.0`, every interface, type, function and hook in it, and the capabilities a manifest may list. The guide is [mods.md](../mods.md); stability and versions: [stability.md](stability.md). Manifest `api` lines this game serves: `0.1`, `0.2`.

## Capabilities

| In `capabilities` | Grants | The player reads "May …" |
| --- | --- | --- |
| `game-read` | [`game`](#game) | see your position, health and the time |
| `chat` | [`chat`](#chat) | show you chat messages |
| `hud` | [`hud`](#hud) | draw text on your screen |
| `storage` | [`storage`](#storage) | save its own settings to disk |
| `registries` | data files (`assets/`, `data/`), no interface | add blocks and items to your worlds |
| `input` | [`input`](#input) | react to its items, its keys, and clicks and typing on its screen |
| `ui` | [`ui`](#ui) | open a screen of its own |
| `render` | [`render`](#render) | draw effects over the world |
| `world` | [`world`](#world) | change the world you play in as an operator would, set your flying speed and play sounds |
| `atlas` | [`atlas`](#atlas) | draw with your block textures in its effects |

## World `horizon-mod`

- Imports (what the game offers): `log`, `game`, `chat`, `hud`, `storage`, `input`, `ui`, `render`, `world`, `atlas`
- Exports (what the mod provides): `events`

## `log`

Access: always granted.

The mod's log, in the game's log under the mod's id. Always granted.

### enum `level`

| Case | |
| --- | --- |
| `debug` |  |
| `info` |  |
| `warn` |  |
| `error` |  |

| Function | Signature | What it does |
| --- | --- | --- |
| `write` | `func(level: level, message: string)` | One line in the game's log as `[mod <id>] message`, at that level. |

## `game`

Access: capability `game-read`.

Capability `game-read`: the local player and the world clock.

### record `player`

| Field | Type | |
| --- | --- | --- |
| `x` | `f64` | Feet position, in blocks. |
| `y` | `f64` |  |
| `z` | `f64` |  |
| `yaw` | `f32` | Degrees, as F3 shows them. |
| `pitch` | `f32` | Degrees: -90 looks straight up, 90 straight down. |
| `health` | `f32` | Hit points as vanilla counts them: 20 is full health without effects. |
| `food` | `u32` | 0 to 20, as the hunger bar. |
| `dimension` | `string` | `minecraft:overworld`, `minecraft:the_nether`, ... |

### record `clock`

| Field | Type | |
| --- | --- | --- |
| `game-time` | `u64` | Ticks since the world was created. |
| `day-time` | `u64` | 24000 ticks per day; 0 is 6:00 on the first day. |

| Function | Signature | What it does |
| --- | --- | --- |
| `get-player` | `func() -> option<player>` | None on the title screen. |
| `get-clock` | `func() -> option<clock>` | None on the title screen. |
| `player-flying` | `func() -> bool` | Whether the local player is flying (creative flight, or a spectator), as the game has them this tick; false on the title screen. |

## `chat`

Access: capability `chat`.

Capability `chat`: messages only the local player sees.

| Function | Signature | What it does |
| --- | --- | --- |
| `show` | `func(text: string)` | Shown in chat after the mod's name, like a system message. |

## `hud`

Access: capability `hud`.

Capability `hud`: one panel of text lines per mod, drawn by the game every frame until the mod changes or clears it (no call per frame).

### enum `corner`

| Case | |
| --- | --- |
| `top-left` |  |
| `top-right` |  |
| `bottom-left` |  |
| `bottom-right` |  |

### record `line`

| Field | Type | |
| --- | --- | --- |
| `text` | `string` | Plain text, up to 256 characters. |
| `color` | `u32` | 0xRRGGBB. |

| Function | Signature | What it does |
| --- | --- | --- |
| `set-panel` | `func(corner: corner, lines: list<line>)` | Replaces the mod's panel: up to 16 lines in that corner of the screen. |
| `clear` | `func()` | Removes the mod's panel. |

## `storage`

Access: capability `storage`.

Capability `storage`: a per-mod folder of small key/value files, quota'd (docs/mods.md). Keys are `[a-z0-9_.-]{1,64}`, one path segment.

| Function | Signature | What it does |
| --- | --- | --- |
| `get` | `func(key: string) -> option<list<u8>>` | None if `key` has never been `set`, or the key is not well-formed. |
| `set` | `func(key: string, value: list<u8>) -> result<_, string>` | Errs on a malformed key or over quota (bytes for the whole mod). |
| `delete` | `func(key: string)` | No error if `key` was already absent. |

## `input`

Access: capability `input`.

Capability `input`: right-clicks with items the mod claims, keybinds it registers, and clicks and typing on its screen (capability `ui`). Events queue up between calls; the mod collects them with `poll`, usually each tick.

### record `held-item`

An item stack as the mod sees it.

| Field | Type | |
| --- | --- | --- |
| `id` | `string` | `minecraft:spyglass`, `mymod:wand`, ... |
| `count` | `u32` |  |
| `slot` | `u32` | 0-8 the hotbar, 40 the offhand. |
| `custom-name` | `option<string>` | `minecraft:custom_name` as plain text. |
| `custom-data` | `option<string>` | `minecraft:custom_data` as SNBT. |

### record `item-use`

| Field | Type | |
| --- | --- | --- |
| `item` | `held-item` |  |
| `ticks` | `u32` | Game ticks the button was held (0 on `use-start`). |

### record `click`

| Field | Type | |
| --- | --- | --- |
| `x` | `f32` | GUI pixels from the centre of the screen (as `ui.show` draws). |
| `y` | `f32` |  |
| `button` | `u32` | 0 left, 1 right, 2 middle. |

### variant `event`

| Case | Payload | |
| --- | --- | --- |
| `use-start` | `item-use` | The use button went down with a claimed item in hand. The game does nothing else with the click: no zoom, no placing, no swing. |
| `use-stop` | `item-use` | It came up again (or the player switched slots, or a screen opened). |
| `key-down` | `string` | A registered key went down or up while playing (no screen open). |
| `key-up` | `string` |  |
| `screen-click` | `click` | A click on the mod's screen. |
| `screen-closed` |  | The player closed the mod's screen (Escape). |

### variant `typed`

A key pressed on the mod's screen (capability `ui`), held keys repeating. Escape is the game's: it closes the screen.

| Case | Payload | |
| --- | --- | --- |
| `text` | `string` | The characters it typed, as a text box takes them (no control characters). |
| `key` | `string` | A key that types nothing (Backspace, Delete, Enter, Tab, the arrows, Home, End, ...), as options.txt writes keys (`key.keyboard.backspace`, `key.keyboard.enter`). |

| Function | Signature | What it does |
| --- | --- | --- |
| `claim-items` | `func(ids: list<string>)` | Items whose use the mod handles instead of the game, by id. Replaces the previous list. |
| `register-key` | `func(name: string, label: string, key: string)` | A keybind, listed in Options > Controls under the mod's name, where the player can rebind it: `name` is the mod's own (it comes back in `key-down`), `label` what Controls shows, `key` the default as options.txt writes keys (`key.keyboard.r`). |
| `held` | `func() -> option<held-item>` | The stack in the main hand, as of this tick. |
| `poll` | `func() -> list<event>` | The events since the last call, oldest first (at most 256 are kept). |
| `poll-typed` | `func() -> list<typed>` | What was typed on the mod's screen since the last call, oldest first (at most 256 are kept; what is left when the screen closes is dropped). A mod with a text field calls it with `poll`, each tick. |
| `poll-scroll` | `func() -> f32` | The scroll wheel's turns on the mod's screen since the last call, in notches, positive away from the player (as `poll-typed`, a mod with a scrolling screen calls it each tick or frame; what is left when the screen closes is dropped) (API 14). |
| `poll-screen-keys` | `func() -> list<string>` | The mod's registered keys pressed on its own open screen since the last call, oldest first, by their names (as `key-down` gives them while playing): whatever the player has bound each to in Controls. A held key's repeats are left out. What the key types still comes through `poll-typed`; what is left when the screen closes is dropped (at most 256 are kept) (API 14). |

## `ui`

Access: capability `ui`.

Capability `ui`: one screen the mod owns. The mod hands the game what to draw; the game draws it every frame, releases the mouse, and sends clicks and Escape back as `input` events. It does not pause the game.

### record `rect`

| Field | Type | |
| --- | --- | --- |
| `x` | `f32` |  |
| `y` | `f32` |  |
| `w` | `f32` |  |
| `h` | `f32` |  |

### record `point`

| Field | Type | |
| --- | --- | --- |
| `x` | `f32` |  |
| `y` | `f32` |  |

### variant `draw`

| Case | Payload | |
| --- | --- | --- |
| `fill` | `tuple<rect, u32>` | A filled rectangle, colour 0xAARRGGBB. |
| `quad` | `tuple<list<point>, u32>` | Any four-cornered shape (wheel segments, arrows), 0xAARRGGBB. |
| `sprite` | `tuple<string, rect, u32>` | A GUI sprite (`gui/sprites/...`, or a mod's `gui/...` texture) stretched over a rectangle, tinted 0xAARRGGBB. |
| `item` | `tuple<string, string, point, f32>` | An item, drawn as the hotbar draws it, at 16 x 16 times `scale`. The second string is an item model id to use instead (or empty). |
| `text` | `tuple<string, point, u32, bool>` | Text with a shadow, 0xRRGGBB; centred on `x` when the bool is set. |

### record `stroke`

A line's look: width in GUI pixels, colour 0xAARRGGBB, and its dashes (lengths in GUI pixels along the line of what is drawn and what is left out; 0 and 0 for a solid line) (API 14).

| Field | Type | |
| --- | --- | --- |
| `width` | `f32` |  |
| `color` | `u32` |  |
| `dash-on` | `f32` |  |
| `dash-off` | `f32` |  |

### record `sector`

Part of a ring: its centre, inner and outer radius, and the bearings it runs between, in radians, clockwise on screen from the +x axis. A whole ring when `end - start` is 2 pi or more; a disc (or pie slice) when `inner` is 0 (API 14).

| Field | Type | |
| --- | --- | --- |
| `center` | `point` |  |
| `inner` | `f32` |  |
| `outer` | `f32` |  |
| `start` | `f32` |  |
| `end` | `f32` |  |

### enum `align`

Where a label's anchor sits along its line (API 14).

| Case | |
| --- | --- |
| `left` |  |
| `center` |  |
| `right` |  |

### record `label-style`

How a label is set: `size` is the height of the font's pixel in GUI pixels (1 is the game's own text size; the game draws it at the nearest whole number of screen pixels, never below one), colour 0xAARRGGBB, where the anchor point sits along the line, and whether it has the game's drop shadow (API 14).

| Field | Type | |
| --- | --- | --- |
| `size` | `f32` |  |
| `color` | `u32` |  |
| `align` | `align` |  |
| `shadow` | `bool` |  |

### variant `shape`

What `paint` and `overlay` draw: the old shapes and richer ones, in one ordered list (API 14). (`draw` itself never changes: a component's variants must match the game's case for case.)

| Case | Payload | |
| --- | --- | --- |
| `basic` | `draw` | One of the old shapes, unchanged, so one ordered list can mix old and new. |
| `sector` | `tuple<sector, u32, u32, option<stroke>>` | A ring sector filled with a colour that runs from `inner-color` at the inner radius to `outer-color` at the outer one (the same colour twice for a flat fill; 0 for no fill), with an optional outline. Edges are anti-aliased. |
| `line` | `tuple<list<point>, stroke, bool>` | A line through the points, anti-aliased, with round joins and ends; closed back to the first when the bool is set. |
| `fan` | `tuple<point, list<point>, u32, u32>` | A filled shape given by a centre and the points round its rim in order (any shape whose rim is seen whole from the centre: a disc, a star, a ragged crater): `center-color` at the centre running to `rim-color` at the rim, the rim's edge anti-aliased. |
| `rounded` | `tuple<rect, f32, u32, option<stroke>>` | A rectangle with rounded corners (radius in GUI pixels; half the shorter side or more makes its ends round), filled 0xAARRGGBB, with an optional outline. Anti-aliased. |
| `image` | `tuple<string, rect, u32, f32>` | A texture (as `sprite` names one) scaled to cover the rectangle keeping its shape (cropped, not stretched), tinted 0xAARRGGBB (its alpha fades it), clipped to rounded corners of that radius. |
| `label` | `tuple<string, point, label-style>` | Text in the game's font at a size, colour and alignment; `point` is the anchor on the text's top edge. |

### record `gui-metrics`

The GUI's width and height in GUI pixels, and how many screen pixels a GUI pixel is (API 14).

| Field | Type | |
| --- | --- | --- |
| `width` | `f32` |  |
| `height` | `f32` |  |
| `scale` | `f32` |  |

| Function | Signature | What it does |
| --- | --- | --- |
| `show` | `func(draws: list<draw>)` | Opens the mod's screen (or redraws it): coordinates are GUI pixels from the screen's centre, drawn in order. |
| `close` | `func()` | Closes the mod's screen, if it is open (the player's Escape closes it too). |
| `cursor` | `func() -> option<point>` | The cursor in GUI pixels from the centre while the screen is open. |
| `paint` | `func(shapes: list<shape>)` | As `show` (opens the mod's screen, or redraws it), with the richer shapes (API 14). |
| `backdrop` | `func(blur: f32, dim: f32)` | What the mod's screen is drawn over: the world blurred (0 none to 1, the game's own menu blur at full strength) and darkened (0 none to 1 black). Stays until changed; the screen closing clears it (API 14). |
| `overlay` | `func(shapes: list<shape>)` | Shapes drawn over the game while playing, under any open screen, without taking the mouse: replaces the overlay; an empty list removes it. Coordinates as `show`'s. Not drawn while the HUD is hidden (F1) (API 14). |
| `text-width` | `func(text: string, size: f32) -> f32` | The width in GUI pixels a `label` of this text takes at this size (API 14). |
| `metrics` | `func() -> gui-metrics` | The GUI's size and scale (API 14). |
| `linger` | `func(shapes: list<shape>, blur: f32, dim: f32)` | A closed screen's leaving, drawn over the game it has handed back: shapes drawn while playing where the mod's screen was (over the world, the HUD and any `overlay`, without taking the mouse or the keys), over the world and HUD blurred and darkened as `backdrop` does (each 0 to 1). It lasts only as long as the mod keeps giving it: it is dropped a quarter of a second after the last call, at once when the mod's screen opens or the mod stops, and by an empty list with no blur and no dim. Not drawn under another screen (API 14). |

## `atlas`

Access: capability `atlas`.

Capability `atlas`: the game's block textures, for the mod's post pass (capability `render`) to draw blocks with, as the world draws them. With it the pass is also given the block sprite arrays, which it declares itself (docs/mods.md, "Block textures in a post pass"): @group(0) @binding(8) var block_sprites: texture_2d_array<f32>; @group(0) @binding(9) var block_sampler: sampler; and, for a content mod's textures past the first 2048 layers, arrays 1 to 7 at bindings 10 to 16 (`block_sprites_1` ...). Each texture is a whole layer, square, its UVs 0 to 1 within it; animated ones always hold the frame being shown. The textures are the player's own (their resource packs included): the mod ships none.

### variant `tint`

What a face is coloured with, as the game colours the block: the colour of the biome where it is (grass, foliage, dry foliage, water; `read-columns` gives them) or a fixed one (0xRRGGBB). Multiply the texture by it.

| Case | Payload | |
| --- | --- | --- |
| `none` |  |  |
| `grass` |  |  |
| `foliage` |  |  |
| `dry-foliage` |  |  |
| `water` |  |  |
| `fixed` | `u32` |  |

### record `sprite`

A texture in the sprite arrays: `array` (0 for every vanilla texture: binding 8; 1 to 7 at bindings 10 to 16) and its `layer` there.

| Field | Type | |
| --- | --- | --- |
| `array` | `u32` |  |
| `layer` | `u32` |  |
| `animated` | `bool` | It animates (water, lava, fire, ...); the arrays hold its frame. |
| `cutout` | `bool` | Some of its pixels are clear (alpha 0): leaves, glass, flowers. |

### record `face`

One face of a block's model, on one side of the block. A side's two axes run along x then z for down and up, x then y for north and south, z then y for west and east, from 0 at the block's corner nearest 0, 0, 0 to 1.

| Field | Type | |
| --- | --- | --- |
| `sprite` | `sprite` |  |
| `rect` | `tuple<f32, f32, f32, f32>` | Where it lies on the side, in the side's axes: a0, b0, a1, b1 (0, 0, 1, 1 for a whole face). |
| `inset` | `f32` | How far into the block from the side's plane (0 for a cube's face, 0.5 for the top of a bottom slab). |
| `uv` | `tuple<f32, f32, f32, f32, f32, f32>` | The texture across the side: the point a, b of it shows the sprite at u = u0 + a * du-u + b * dv-u, v = v0 + a * du-v + b * dv-v; given as u0, v0, du-u, du-v, dv-u, dv-v. A rotated model (a log on its side) is rotated here. |
| `tint` | `tint` |  |
| `translucent` | `bool` | Partly clear pixels: drawn blended, as the world draws glass. |

### record `block-faces`

What a block draws.

| Field | Type | |
| --- | --- | --- |
| `sides` | `list<list<face>>` | Six lists, one a side: down, up, north, south, west, east. Each holds its faces in the order drawn (a grass block's side: its dirt and grass, then the grass overlay tinted over it); empty for a side with none. Faces that don't lie flat on a side (a flower's crossed planes) are left out: use `particle`. |
| `particle` | `option<sprite>` | The model's particle texture (what breaking it scatters). |
| `cube` | `bool` | A plain cube: a whole face on every side at its plane (and overlays on them), nothing else. |

| Function | Signature | What it does |
| --- | --- | --- |
| `block-sprites` | `func(names: list<string>) -> list<option<block-faces>>` | For each name (`minecraft:grass_block`, `oak_log[axis=x]`: properties left out take the block's default), what its model draws, as the world draws that state (the first of its random variants); none for a block the game doesn't know. A fluid has its still texture on all six sides; a block drawn only as a block entity (a chest) has none. At most 4,096 names a call; the rest are none. Resource packs may change the layers: ask again when the game says the pack changed (`resources-version`). |
| `texture-sprites` | `func(names: list<string>) -> list<option<sprite>>` | For each texture name (`minecraft:block/stone`, `block/stone`), its sprite; none for one the arrays don't hold (they hold the textures block and item models use). At most 4,096 names a call. |
| `resources-version` | `func() -> u64` | Changes whenever the textures are loaded again (a resource pack turned on or off): the layers may have moved. 0 until they load. |

## `render`

Access: capability `render`.

Capability `render`: a post-processing pass the mod supplies, drawn over the world (under the hand and the HUD), before a shader pack's own post-processing, if any.

### record `view-distances`

How far the game draws the world round the player, in chunks, as the player's settings and this computer have it (API 14).

| Field | Type | |
| --- | --- | --- |
| `render` | `u32` | The render distance: how far the world's own blocks are drawn (on a server that sends less, what it sends). |
| `far` | `u32` | How far the far terrain is drawn (the LOD Distance setting, as this graphics adapter uses it); 0 when it is off or this world has none. |

| Function | Signature | What it does |
| --- | --- | --- |
| `set-post` | `func(wgsl: string)` | The pass: a WGSL fragment shader with an `fs_main` entry, after the mod pass prelude (docs/mods.md, "A mod's post pass": the world's colour and depth, a `Frame` uniform and helpers). Compiled once per distinct source; an error is logged and the pass skipped. A pass may also draw its costly part at half size: `fs_half` and `fs_join` beside `fs_main` (docs/mods.md, "A half-size stage"). |
| `post-ready` | `func() -> bool` | Whether a frame given the pass last given to `set-post` is drawn with it by now, or never will be: the pass is built (or, while it is being built, the same pass at its other quality is and stands in for it), or its build failed (logged; drawn without, as before). The game builds a pass on a thread of its own, from the first frame that has it (so once `set-params` is given too), for as long as that takes (a big pass with nothing in the graphics driver's cache: up to a minute), and its frames go on without the pass meanwhile. One pass is built at a time and the newest given wins: one given while another is being built waits for that build to end. The build goes on after `clear-post`, and what is built is kept (docs/mods.md, "A mod's post pass"). False while it is being built and before any frame had it. It follows the frames by a frame. A build without this function builds a pass on the frame that first has it, which waits (API 14). |
| `set-params` | `func(params: list<f32>)` | Sixteen floats the pass reads as `frame.mod_params[0..4]`, kept until changed. The pass runs only while some are set. |
| `clear-post` | `func()` | Stops the pass: no source, no parameters and no data until the next `set-post` and `set-params`. |
| `set-data` | `func(words: list<u32>)` | Words the pass reads as `mod_data` (`var<storage, read> mod_data: array<u32>`, binding 5 of the prelude; `bitcast<f32>` for floats), kept until changed or the pass is cleared. Until some are set it holds one word, 0: read `arrayLength(&mod_data)` before indexing. Uploaded to the GPU only when they change. At most 262,144 words (1 MiB) a call; more are ignored (logged). |
| `set-history` | `func(on: bool)` | Asks for the pass's history (default off, off again by `clear-post`): the game keeps what the pass returned the frame before and gives it back as `history_picture` (binding 17 of the prelude, which the pass declares itself) with the previous frame's camera (`frame.previous_view`, `previous_projection`, `previous_camera_position`), for feedback, trails and temporal reprojection (docs/mods.md, "A history"). Costs one more picture of memory and a texture read; a pass that declares the binding without asking for it is refused (logged). |
| `set-warp` | `func(wgsl: string)` | Gives the game a world warp (empty: none): the WGSL `fn world_warp(pos: vec3<f32>, copy: u32) -> Warped`, which takes the place of the identity every terrain vertex (the far terrain's tiles too) and entity vertex goes through. `pos` is the vertex from the camera; `Warped` is `{ pos: vec3<f32>, tint: vec3<f32> }`, where to draw it from the camera and what to multiply its colour by. It reads `globals.warp` (docs/mods.md, "A world warp"). It may be any function of the position, so the mod can bend the real world, and is built when first turned on. It runs only while `warp-on` holds it on. After a line `// [fragments]` the source may go on with `world_fragment`, every pixel of the terrain with where it really is, where it is drawn, its texture and its light (docs/mods.md). |
| `warp-ready` | `func() -> bool` | Whether the build of the world warp last given to `set-warp` is over (built, or refused and logged), as `post-ready` for the pass: it is built on a thread of its own from the first frame it is on (`warp-on`), and until then the world is drawn unwarped (API 14). |
| `warp-on` | `func(on: bool, x: f64, y: f64, z: f64, copies: u32, radius: f32)` | Turns the world warp on or off (off by default, and when the mod stops). While on, nothing is left out of a frame by where it was: more is drawn. `copies` (at most 8) draws the solid sections within `radius` blocks of (x, y, z) that many times more, each with its number (1 up) as the warp's `copy`. |
| `set-warp-data` | `func(data: list<f32>)` | Floats the world warp reads as `globals.warp_data` (`array<vec4<f32>, 64>`: `data[4 * i + k]` is `warp_data[i][k]`), up to 256 (more are left out, logged; a value that is not a number is 0), for what its sixteen params can't hold: it can't read `mod_data`. Zeros until set, kept until changed, and zeros again when the mod stops and when the player leaves the world. Changing them builds nothing: they are uploaded with the frame. |
| `hold-world` | `func(on: bool)` | Holds the terrain as it is drawn (off by default): sections that change are worked out and uploaded behind the ones on screen, and all take their place on the one frame this is turned off, so a mod can change a great deal of land and show it at a stroke, with no pop-in and no hitch. The world itself changes at once, collisions included. Ends by itself after 30 s, past 1 GiB of new meshes, when video memory runs out, when the sections go (another world or dimension), when the mod clears its pass and when it stops; once ended that way, it stays off until the mod has turned it off and on again (docs/mods.md, "Holding the world"). |
| `hold-world-within` | `func(areas: list<tuple<f64, f64, f64>>)` | While `hold-world` is on, holds only the sections whose middles lie in these circles (x, z, radius, in blocks): the ones outside take their place on this frame, and what changes out there from now on shows as ever. So a mod can let a held change go a piece at a time. It stays until it is called again or the hold ends; an empty list holds everything again. |
| `set-hand-tint` | `func(r: f32, g: f32, b: f32)` | Tints the first-person hand and the held item, which are drawn after the post pass and so out of its reach: their colour is multiplied by (r, g, b), 1, 1, 1 (the default) changing nothing, each clamped to 0 to 8 (not a number: 1). So a pass that darkens or lights the world can take the hand with it. Kept until changed, and back to 1, 1, 1 when the mod stops and when the player leaves the world. |
| `set-view-offset` | `func(x: f64, y: f64, z: f64)` | Draws the world from `x`, `y`, `z` blocks away from the local player's eye, from this frame on (the camera, in first and third person; the first-person hand goes with it): for a player standing on land a world warp draws moved, so they see it from where it is drawn while they walk and collide where it really is. Only the picture moves: what the game decides by where the eye is (the block or fluid the head is in and its overlay and fog, what the crosshair is on, what is heard, the chunks loaded and drawn) still goes by the real eye. (0, 0, 0) puts it back; so do `clear-post`, another dimension and leaving the world. A value that is not a number is left out; each component is clamped to -512..512. |
| `shake` | `func(strength: f32, seconds: f32)` | Shakes the camera: a jolt of `strength` (0 to 1, 1 the hardest) that fades out over `seconds` (at most 30). Jolts add up. The game turns the view (not the player) with smooth noise, scaled by the player's Distortion Effects option. |
| `distances` | `func() -> view-distances` | How far the world is drawn as the settings stand, as of this call: for a mod whose effect is seen from far off to tell the player when their settings won't show it. Read only: a mod can't change them. 0 and 0 before a world is drawn (API 14). |

## `world`

Access: capability `world`.

Capability `world`: the world around the player, and changes to it. Changes need a world this game runs (single player, or hosting LAN); on a remote server they are ignored and logged.

### record `hit`

| Field | Type | |
| --- | --- | --- |
| `block-x` | `s32` | The block hit and the point on its face. |
| `block-y` | `s32` |  |
| `block-z` | `s32` |  |
| `x` | `f64` |  |
| `y` | `f64` |  |
| `z` | `f64` |  |
| `block` | `string` | `minecraft:stone`, ... |

### enum `heightmap`

Which of a column's heights a run's `y` counts from (vanilla's heightmaps): one above the highest block that is not air, that blocks motion or holds a fluid, that does so and is not leaves, or that is solid.

| Case | |
| --- | --- |
| `world-surface` |  |
| `motion-blocking` |  |
| `motion-blocking-no-leaves` |  |
| `ocean-floor` |  |

### record `block-run`

A run of blocks up one column: `height` blocks from `y` up, set to palette entry `block`.

| Field | Type | |
| --- | --- | --- |
| `x` | `s32` |  |
| `z` | `s32` |  |
| `y` | `s32` | The lowest block it changes: a height in the world, or with `surface` the blocks over (under, when negative) the column's height on that heightmap. |
| `height` | `u32` |  |
| `surface` | `option<heightmap>` |  |
| `block` | `u32` | An index into the edit's `palette`. |
| `only` | `option<u32>` | An index into the edit's `filters`: only the blocks that match it change. None changes every block of the run. |

### record `block-edit`

Block changes made at once, straight into the world's chunk sections (see `edit-blocks`).

| Field | Type | |
| --- | --- | --- |
| `palette` | `list<string>` | The block states the runs set, as commands write them: `minecraft:stone`, `minecraft:oak_log[axis=x]`. |
| `filters` | `list<string>` | What a run may require of the block it replaces, as `fill ... replace` takes it: `minecraft:air`, `#minecraft:logs`. |
| `runs` | `list<block-run>` | Made in order, each seeing the changes of those before it. |

### record `surface-heights`

The answer to a `surface-height` query: its `tag`, and for each of its columns, in order, the height asked for (one above the highest block that counts on that heightmap, as `edit-blocks` reads it), or none where the column's chunk is not loaded.

| Field | Type | |
| --- | --- | --- |
| `tag` | `u32` |  |
| `heights` | `list<option<s32>>` |  |

### record `column-blocks`

The answer to a `read-columns` query: its `tag`; the names of the blocks it saw (`minecraft:snow`, without their properties), which `blocks` index; for each of its columns, in order, the height it counted from (as `surface-height` answers it), or none where the column's chunk is not loaded; and each column's blocks, `below` + `above` of them a column, bottom first: from `below` under that height up to `above` - 1 over it (a column that is not loaded, and what is outside the world's height, reads as air); and each column's biome tints, three a column: the grass's, the foliage's and the water's colour there (0xRRGGBB, as the game tints its blocks; 0 where the column is not loaded).

| Field | Type | |
| --- | --- | --- |
| `tag` | `u32` |  |
| `palette` | `list<string>` |  |
| `bases` | `list<option<s32>>` |  |
| `blocks` | `list<u16>` |  |
| `tints` | `list<u32>` |  |

| Function | Signature | What it does |
| --- | --- | --- |
| `raycast` | `func(distance: f32) -> option<hit>` | The first block along the player's view (fluids pass), up to `distance` blocks (at most 1024; past the loaded chunks, across the distant terrain when LOD Distance is on), as of this tick. |
| `run-commands` | `func(commands: list<string>)` | Runs commands as the server would (operator level, no chat feedback), in order, right after this call returns, all in this tick. |
| `play-sound` | `func(event: string, at: option<tuple<f64, f64, f64>>, volume: f32, pitch: f32)` | A sound event (vanilla's or a resource pack's) at a point, or following the player when `at` is none. |
| `set-flying-speed` | `func(speed: option<f32>)` | The local player's flying speed (creative flight), as vanilla's abilities hold it: 0.05 is vanilla's, sprinting doubles it, at most 50. The game keeps it until the mod changes it or stops, through respawns, game mode changes and other worlds; none (or a value that is not a number) puts vanilla's back. A spectator keeps the scroll wheel's speed. On a remote server it is ignored and logged. |
| `push-player` | `func(x: f32, y: f32, z: f32)` | Adds to the local player's velocity, in blocks a tick (`x`, `y`, `z`), as an explosion's knockback does: the player is thrown and falls back under gravity, flying or not, colliding as they move. Each component is clamped to -4..4 a call; a spectator, or a value that is not a number, is left alone. |
| `carry-player` | `func(x: f32, y: f32, z: f32, turn: f32) -> bool` | Carries the local player this tick: moves them by `x`, `y`, `z` blocks through the game's own collision move in place of their own motion (no gravity, no drag, their walking input left out, their fall distance kept at nothing), drawn smoothly between ticks as a ride is, and turns their view by `turn` degrees of yaw over the tick (spread over its frames; clamped to -6..6, 0 to leave it alone). Each component is clamped to -4..4. Out of creative flight and any glide while carried; jumping, a double jump or a tap of sneak do nothing. They break free only by holding sneak for half a second (10 ticks running): that tick they move as their own, and the next call answers false; they stay free until a tick with no carry asked. Let go (broken free, or no carry asked the tick after one), they keep only a little of the carry's motion and, if they may fly and are off the ground, are put back into creative flight; unless the mod threw them: a `push-player` while carried is kept as the throw, and the first tick with no carry asked lets them go with exactly that velocity, out of flight, their fall distance counted from there. True while the carries hold (and on the first call); a spectator, someone riding, or a value that is not a number is left alone and answers false. |
| `shift-player` | `func(x: f64, y: f64, z: f64) -> bool` | Moves the local player by `x`, `y`, `z` blocks at once: nothing on the way stops them, their velocity, fall distance and flight are kept, and they are not drawn sliding there (the next frame shows them there, their last position moved with them). Made in the same call into the mod as a `render.set-view-offset`, the picture does not jump: a player seen from an offset is put where they were seen from. Each component is clamped to -512..512; a spectator, someone riding, or a value that is not a number is left alone and answers false. |
| `edit-blocks` | `func(edit: block-edit)` | Sets many blocks at once, far faster than `fill` and `setblock`: a run per span of a column, each block its own palette entry if need be. Made on the world's thread right after this call returns, in order with `run-commands`, as `fill ... strict` makes them: nothing round them is told (no neighbour or shape updates, no drops, sand and gravel stay up, water and lava keep still), and a block entity goes with its block. Light is worked out again once for each chunk changed, off the world's thread, each chunk is remeshed once, and the players who see a chunk are sent it whole. Heights (`surface`) are read before any of the edit's changes. Only loaded chunks change, within the world's height; the rest of a run is left out. At most 1,048,576 runs and 4,096 palette entries and filters a call. A block or filter that does not parse, or an index past the end, leaves the whole edit out (logged). On a remote server it is ignored and logged. |
| `surface-height` | `func(tag: u32, columns: list<tuple<s32, s32>>, heightmap: heightmap)` | Asks the world for the height of each of `columns` (x, z) on `heightmap`. The world is read where `edit-blocks` changes it, on its own thread, in order with `run-commands` and `edit-blocks` (a query made after an edit sees it), and the answer comes back through `poll-surface-heights`, with the `tag` given here: a tick or two later in single player (the world answers between two of its ticks; the mod never waits on it). Chunks a mod keeps loaded (`forceload`) are read as any other. At most 65,536 columns a call; a query with more is left out (logged). On a remote server every height is none, answered at once. |
| `poll-surface-heights` | `func() -> list<surface-heights>` | The answers to `surface-height` queries that came back since the last call, oldest first. |
| `read-columns` | `func(tag: u32, columns: list<tuple<s32, s32>>, heightmap: heightmap, below: u32, above: u32)` | Asks the world for the blocks of each of `columns` (x, z) round its height on `heightmap`: `below` blocks under it and `above` from it up. Read and answered as `surface-height` is, in order with `run-commands` and `edit-blocks`, through `poll-columns` with the `tag` given here, a tick or two later in single player. At most 65,536 columns, 64 blocks a column and 1,048,576 blocks a call; a query with more is left out (logged). On a remote server every column is none, answered at once. |
| `read-column-states` | `func(tag: u32, columns: list<tuple<s32, s32>>, heightmap: heightmap, below: u32, above: u32, states: list<string>)` | As `read-columns`, answered through `poll-columns` the same way, but a block that matches any of `states` (each as `fill ... replace` takes it: `minecraft:iron_bars`, `#minecraft:stairs`) is named with its properties, as commands write them (`minecraft:oak_stairs[facing=east,half=bottom,shape=straight,waterlogged=false]`), so `edit-blocks` can set it down elsewhere as it was. Every other block is named as `read-columns` names it. At most 256 of them, each at most 256 characters; a query with more is left out (logged), and one that does not read as a block is passed over (logged). |
| `poll-columns` | `func() -> list<column-blocks>` | The answers to `read-columns` queries that came back since the last call, oldest first. |

## `events`

Access: exported by the mod: the game calls it.

What the game calls. Only the hooks `init` asks for are ever called.

### record `registration`

| Field | Type | |
| --- | --- | --- |
| `commands` | `list<string>` | Chat commands, without the slash. A name vanilla already uses is refused (vanilla's command runs). |
| `tick` | `bool` | Call `tick` every game tick (20 per second while playing). |
| `frame` | `bool` | Call `frame` every rendered frame. Budget: 0.1 ms. |
| `chat` | `bool` | Call `chat` for each chat line the player receives. |

| Function | Signature | What it does |
| --- | --- | --- |
| `init` | `func() -> result<registration, string>` | Once, after loading. An error keeps the mod off and is shown. |
| `tick` | `func(tick: u64)` | Each game tick while in a world, with the game's tick counter. |
| `frame` | `func(seconds: f32)` | Each rendered frame, with the seconds since the last one. |
| `command` | `func(name: string, args: string) -> result<option<string>, string>` | `/name args`: ok(some(text)) is shown as feedback, err(text) in red. |
| `chat` | `func(text: string)` | Each chat line the player receives, as plain text. |
