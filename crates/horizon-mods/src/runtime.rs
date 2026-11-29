//! Loading and calling mods with wasmtime's component model.
use crate::manifest::{Manifest, Package, Side};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use wasmtime::{
    Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap,
    component::{Component, HasSelf, Linker},
};

mod bindings {
    wasmtime::component::bindgen!({
        path: "../horizon-mod-sdk/wit",
        world: "horizon-mod",
        additional_derives: [PartialEq],
    });
}
pub use bindings::horizon::mods::{
    atlas::{BlockFaces, Face as SpriteFace, Sprite, Tint},
    game::{Clock, Player},
    hud::{Corner, Line},
    input::{Click, Event as InputEvent, HeldItem, ItemUse, Typed},
    render::ViewDistances,
    ui::{Align, Draw, GuiMetrics, LabelStyle, Point, Rect, Sector, Shape, Stroke},
    world::{BlockEdit, BlockRun, ColumnBlocks, Heightmap, Hit, SurfaceHeights},
};
use bindings::{
    HorizonMod,
    exports::horizon::mods::events::Registration,
    horizon::mods::{atlas, chat, game, hud, input, log as mod_log, render, storage, ui, world},
};

/// A mod's linear memory cap.
const MEMORY: usize = 64 << 20;
/// Fuel (about one unit per WebAssembly instruction) per call: a bound on
/// runaway loops, far above the hooks' time budgets.
const FUEL_INIT: u64 = 2_000_000_000;
const FUEL_TICK: u64 = 50_000_000;
const FUEL_FRAME: u64 = 10_000_000;
const FUEL_EVENT: u64 = 100_000_000;
/// How many times a session brings back a mod that stopped while running.
const MAX_RESTARTS: u32 = 3;
/// A call that uses this fraction of its fuel or more (1/2) is logged: a mod near being stopped.
const FUEL_WARN: u64 = 2;
/// Chat lines a mod may show per call, HUD lines and their length.
const CHAT_PER_CALL: usize = 8;
const HUD_LINES: usize = 16;
const LINE_CHARS: usize = 256;
/// Total bytes a mod's `storage` may hold on disk, across all its keys.
const STORAGE_QUOTA: u64 = 4 << 20;
/// Distinct keys a mod's `storage` may hold: `STORAGE_QUOTA` alone doesn't
/// bound a flood of zero- or near-zero-byte files (each still a file name,
/// a directory entry and an inode).
const STORAGE_MAX_KEYS: usize = 64;
/// Bytes `storage::set` may write across one hook call: fuel bounds a
/// mod's CPU time per call, not the time a synchronous disk write takes, so
/// a cheap-in-fuel loop replacing one key with large payloads needs its own
/// cap, separate from the on-disk quota it would otherwise stay under.
const STORAGE_WRITE_BUDGET: u64 = 1 << 20;
/// Input events kept for a mod between `poll`s; older ones are dropped.
const EVENTS_KEPT: usize = 256;
/// Items one mod may claim, keys it may register.
const CLAIMS: usize = 64;
const KEYS: usize = 32;
/// Draw operations in a mod's screen, and in its overlay.
const UI_DRAWS: usize = 4096;
/// Points one `line` or `fan` shape may have (the rest are left out).
pub const UI_POINTS: usize = 4096;
/// Seconds of frames a mod's `ui.linger` lasts after the mod last gave it: a mod that stops asking (or hangs on
/// without drawing) never leaves the world blurred.
pub const LINGER_SECS: f32 = 0.25;
/// Commands one call may queue (`world.run-commands`), sounds per call.
const COMMANDS_PER_CALL: usize = 8192;
const SOUNDS_PER_CALL: usize = 64;
const SHAKES_PER_CALL: usize = 16;
/// `world.edit-blocks`: runs, and palette entries and filters, one call may make.
pub const EDIT_RUNS: usize = 1 << 20;
pub const EDIT_PALETTE: usize = 4096;
/// A post pass's source, and its parameters.
const POST_SOURCE: usize = 256 << 10;
pub const POST_PARAMS: usize = 16;
/// `render.set-data`: the words one call may give the pass (1 MiB).
pub const POST_DATA_WORDS: usize = 1 << 18;
/// `world.surface-height`: the columns one query may ask about, and the answers kept for a mod that does not poll
/// them (the oldest are dropped).
pub const SURFACE_COLUMNS: usize = 1 << 16;
const SURFACE_KEPT: usize = 256;
/// `world.read-columns`: the columns, the blocks a column and the blocks in all one query may ask for, and the answers
/// kept for a mod that does not poll them.
pub const COLUMNS_MAX: usize = 1 << 16;
pub const COLUMN_BLOCKS: u32 = 64;
pub const COLUMNS_BLOCKS_MAX: usize = 1 << 20;
/// `world.read-column-states`: the blocks it may ask to be named with their properties, and the longest of them.
pub const COLUMN_STATES: usize = 256;
const COLUMN_STATE_CHARS: usize = 256;
const COLUMNS_KEPT: usize = 16;
/// `atlas.block-sprites` and `atlas.texture-sprites`: the names one call may ask about (the rest are none), and the
/// longest name looked up.
pub const ATLAS_NAMES: usize = 4096;
const ATLAS_NAME_CHARS: usize = 256;
/// How far `world.raycast` sees: through the loaded chunks, then across the distant terrain (LOD Distance).
pub const RAYCAST_MAX: f32 = 1024.0;
/// The fastest flying speed `world.set-flying-speed` gives (vanilla's is 0.05).
pub const FLYING_SPEED_MAX: f32 = 50.0;

/// Where the game's block textures are (capability `atlas`), for `atlas.block-sprites`: the game gives one with
/// [`Mods::set_atlas`] (or [`Mods::load_with_atlas`]) and again whenever its resources load anew. Called on the
/// game's thread during a mod's call, so keep each answer quick (a model's faces, not a scan of every block).
pub trait AtlasLookup: Send + Sync {
    /// What block `name` (`minecraft:oak_log[axis=x]`) draws; none for one the game doesn't know.
    fn block(&self, name: &str) -> Option<BlockFaces>;
    /// Texture `name`'s sprite (`minecraft:block/stone`); none for one the arrays don't hold.
    fn texture(&self, name: &str) -> Option<Sprite>;
    /// Changes whenever the textures are loaded again; 0 for none loaded.
    fn version(&self) -> u64;
}

/// What mods may read of the game, copied once per tick by the game.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub player: Option<Player>,
    pub clock: Option<Clock>,
    /// The stack in the main hand (capability `input`).
    pub held: Option<HeldItem>,
    /// The first block along the view within `RAYCAST_MAX`, and its
    /// distance (capability `world`).
    pub view_hit: Option<(f32, Hit)>,
    /// Whether the last `world.carry-player` held the player (true when none was asked: the next holds).
    pub carried: bool,
    /// Whether the local player flies (creative flight, or a spectator): `game.player-flying`.
    pub flying: bool,
    /// Whether `world.shift-player` can move the local player: there is one, not a spectator, not riding.
    pub shiftable: bool,
}

/// What mods asked the game to show since the last [`Mods::drain`].
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// `chat.show`: a line after the mod's name.
    Chat { name: String, text: String },
    /// A mod command's feedback, red when `error`.
    Feedback { text: String, error: bool },
    /// The mod was turned off: it trapped, overran or failed to start.
    Stopped { name: String, reason: String },
    /// `ui.show` opened mod `id`'s screen, or `ui.close` closed it.
    Screen { id: String, open: bool },
    /// `world.run-commands`: to run at operator level, silently, in order.
    Commands { id: String, commands: Vec<String> },
    /// `world.edit-blocks`: block changes to make at once, in order with the commands.
    Edit { id: String, edit: BlockEdit },
    /// `world.surface-height`: the heights of `columns` on `heightmap` to read, in order with the commands and the
    /// edits, and give back to mod `id` with [`Mods::push_surface`] (with `tag`).
    Surface {
        id: String,
        tag: u32,
        columns: Vec<(i32, i32)>,
        heightmap: Heightmap,
    },
    /// `world.read-columns`: the blocks of `columns` round their heights on `heightmap` (`below` under, `above` from
    /// it up) to read, in order with the commands and the edits, and give back to mod `id` with
    /// [`Mods::push_columns`] (with `tag`). `states` (`world.read-column-states`; empty for `read-columns`): the
    /// blocks to name with their properties, each as `fill ... replace` takes a block.
    Columns {
        id: String,
        tag: u32,
        columns: Vec<(i32, i32)>,
        heightmap: Heightmap,
        below: u32,
        above: u32,
        states: Vec<String>,
    },
    /// `input.register-key`: the game lists the mods' keybinds again.
    Keys,
    /// `world.play-sound`.
    Sound {
        event: String,
        at: Option<[f64; 3]>,
        volume: f32,
        pitch: f32,
    },
    /// `render.shake`: a jolt of the camera, `strength` 0 to 1, fading out over `seconds`.
    Shake { strength: f32, seconds: f32 },
    /// `world.push-player`: added to the local player's velocity, blocks a tick.
    Push { velocity: [f32; 3] },
    /// `world.carry-player`: the local player moved by `delta` this tick in place of their own motion, their view
    /// turned by `turn` degrees (yaw) over the tick.
    Carry { delta: [f32; 3], turn: f32 },
    /// `world.shift-player`: the local player moved by `delta` at once, nothing in the way, not drawn sliding.
    Shift { delta: [f64; 3] },
}

/// A keybind a mod registered (capability `input`).
#[derive(Clone, Debug, PartialEq)]
pub struct ModKey {
    pub mod_id: String,
    pub mod_name: String,
    /// The mod's own name for it.
    pub name: String,
    pub label: String,
    /// The default key, as options.txt writes keys.
    pub key: String,
}

/// A mod's post-processing pass (capability `render`).
#[derive(Clone, Debug)]
pub struct Post {
    pub source: Arc<str>,
    /// Changes when the source does: the game recompiles then.
    pub version: u64,
    pub params: [f32; POST_PARAMS],
    /// `render.set-data`'s words, and a version that changes with them (none: never set, or cleared).
    pub data: Option<(Arc<[u32]>, u64)>,
    /// The mod has capability `atlas`: the pass is given the block sprite arrays (bindings 8 to 16).
    pub atlas: bool,
    /// The mod asked for a history (`render.set-history`): the pass is given its previous picture (binding 17).
    pub history: bool,
}

/// The most `render.set-hand-tint` multiplies the hand's colour by.
pub const MAX_HAND_TINT: f32 = 8.0;

/// The most `render.set-view-offset` and `world.shift-player` move the camera or the player, blocks on each axis.
pub const MAX_VIEW_OFFSET: f64 = 512.0;

/// The most times `render.warp-on` draws the land near its anchor again.
pub const MAX_WARP_COPIES: u32 = 8;

/// The most floats `render.set-warp-data` gives the warp (`globals.warp_data`, 64 vec4).
pub const WARP_DATA: usize = 256;

/// A mod's world warp, while it has it on (`render.set-warp`, `render.warp-on`).
#[derive(Clone)]
pub struct Warp {
    pub source: Arc<str>,
    pub version: u64,
    pub params: [f32; POST_PARAMS],
    pub anchor: [f64; 3],
    pub copies: u32,
    pub radius: f32,
    /// `render.set-warp-data`: at most `WARP_DATA` floats (the rest of `globals.warp_data` zeros).
    pub data: Arc<[f32]>,
}

/// A mod's text panel, drawn every frame until it changes.
#[derive(Clone, Debug)]
pub struct Panel {
    pub corner: Corner,
    pub lines: Vec<Line>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Installed and turned off by the player.
    Off,
    Running,
    /// Could not load or start, or stopped while running.
    Failed(String),
}

/// One installed mod, for the Mods page.
pub struct Entry {
    pub path: PathBuf,
    /// None when the manifest could not be read (`status` says why).
    pub manifest: Option<Manifest>,
    pub status: Status,
    /// The mod's average time per call of its busiest hook.
    pub cost: Duration,
    /// The most fuel one call has used, the hook it was (`tick`, `frame`, `command /name`, ...), and that hook's
    /// fuel limit: how near the mod has come to being stopped for taking too long.
    pub fuel_peak: (u64, &'static str, u64),
    /// The fuel its last call used.
    pub fuel_last: u64,
    run: Option<Running>,
    modified: Option<SystemTime>,
    /// Stopped while running (out of fuel, a panic), not refused at start: `restart_stopped` brings it back.
    stopped: bool,
    /// How many times `restart_stopped` has brought it back.
    restarts: u32,
}

struct Running {
    store: Store<State>,
    exports: HorizonMod,
    hooks: Registration,
}

struct State {
    name: String,
    id: String,
    snapshot: Arc<Snapshot>,
    out: Vec<Output>,
    panel: Option<Panel>,
    /// Capability `storage`'s folder; made on first `set`.
    data_dir: PathBuf,
    /// Bytes `storage::set` may still write before this hook call ends
    /// (reset per call in [`Mods::call`]): fuel bounds a mod's CPU time but
    /// not disk I/O time, so a loop of small-fuel, large-payload `set`s
    /// needs its own budget.
    storage_budget: u64,
    limits: StoreLimits,
    /// Capability `input`: claimed item ids, keybinds, queued events.
    claims: Vec<String>,
    keys: Vec<ModKey>,
    events: Vec<InputEvent>,
    /// What was typed on its screen since the last `poll-typed`.
    typed: Vec<Typed>,
    /// Capability `ui`: what the open screen draws (None: closed), and the
    /// cursor while it is open.
    screen: Option<Vec<Shape>>,
    cursor: Option<Point>,
    /// `ui.backdrop`: blur and dim under the open screen (0, 0: none; cleared as the screen closes).
    backdrop: (f32, f32),
    /// `ui.overlay`: drawn over the game while playing (empty: none).
    overlay: Vec<Shape>,
    /// `input.poll-scroll`: notches turned on its open screen since the last call.
    scroll: f32,
    /// `input.poll-screen-keys`: its registered keys pressed on its open screen since the last call, by name.
    screen_keys: Vec<String>,
    /// `ui.linger`: its closed screen's leaving, drawn over the game (none: nothing lingers).
    linger: Option<Linger>,
    /// `ui.metrics`: the GUI's size and scale, as of this call.
    gui: GuiMetrics,
    /// `ui.text-width`: the game font's advances.
    font: Option<Arc<GuiFont>>,
    /// Capability `render`.
    post_source: Option<(Arc<str>, u64)>,
    post_params: Option<[f32; POST_PARAMS]>,
    post_data: Option<(Arc<[u32]>, u64)>,
    post_history: bool,
    /// The version of the source last given to `set-post`, and whether it has a history: kept through `clear-post`,
    /// for `post-ready`.
    post_asked: Option<(u64, bool)>,
    /// Which pass and which warp the game has built, of those this mod last gave (`Mods::set_render_built`).
    post_built: Option<u64>,
    warp_built: Option<u64>,
    /// `render.distances`: how far the game draws the world, as of this call.
    view: ViewDistances,
    warp_source: Option<(Arc<str>, u64)>,
    /// `render.warp-on`: the anchor, the copies, their radius.
    warp_on: Option<([f64; 3], u32, f32)>,
    /// `render.set-warp-data` (empty: zeros).
    warp_data: Arc<[f32]>,
    /// `render.hold-world`.
    world_hold: bool,
    /// `render.hold-world-within`.
    world_hold_within: Vec<(f64, f64, f64)>,
    /// `render.set-hand-tint` (1, 1, 1: none).
    hand_tint: [f32; 3],
    /// `render.set-view-offset` (0, 0, 0: none).
    view_offset: [f64; 3],
    /// Capability `world`: answers to its `surface-height` queries, for its next `poll-surface-heights`.
    surface: Vec<SurfaceHeights>,
    /// Capability `world`: answers to its `read-columns` queries, for its next `poll-columns`.
    columns: Vec<ColumnBlocks>,
    /// Capability `world`: the flying speed it wants the player to have.
    flying_speed: Option<f32>,
    /// Capability `atlas`: where the game's block textures are (none until the game gives them).
    atlas: Option<Arc<dyn AtlasLookup>>,
    /// Feature `fuel-trace` (the soak harness): the call's fuel, and what was left of it as the mod last called the
    /// game; a log line from the mod starting `fuel:` says how much the call had used by then.
    #[cfg(feature = "fuel-trace")]
    fuel_call: u64,
    #[cfg(feature = "fuel-trace")]
    fuel_now: u64,
}

/// The installed mods and the engine running them. `Mods::default()` is
/// the state with none: no engine, and every hook a no-op.
#[derive(Default)]
pub struct Mods {
    engine: Option<(Engine, Linker<State>)>,
    entries: Vec<Entry>,
    snapshot: Arc<Snapshot>,
    out: Vec<Output>,
    /// The cursor over a mod's open screen, from its centre.
    cursor: Option<(f32, f32)>,
    /// Where the game's block textures are (capability `atlas`).
    atlas: Option<Arc<dyn AtlasLookup>>,
    /// The GUI's size and scale (`ui.metrics`), as the game last gave them.
    gui: GuiMetrics,
    /// The game font's advances (`ui.text-width`).
    font: Option<Arc<GuiFont>>,
    /// The post pass and the world warp the game has built, by their sources' versions (`set_render_built`).
    render_built: (Option<u64>, Option<u64>),
    /// How far the game draws the world (`render.distances`), as the game last gave it.
    view: ViewDistances,
}

/// `ui.linger`: the shapes of a closed screen's leaving, the blur and dim under them (0 to 1 each), and the seconds of
/// frames since the mod last gave them (`Mods::frame` drops it at `LINGER_SECS`).
struct Linger {
    shapes: Vec<Shape>,
    blur: f32,
    dim: f32,
    age: f32,
}

impl Default for ViewDistances {
    fn default() -> Self {
        ViewDistances { render: 0, far: 0 }
    }
}

impl Default for GuiMetrics {
    fn default() -> Self {
        GuiMetrics { width: 0.0, height: 0.0, scale: 1.0 }
    }
}

/// The game font's advances, for `ui.text-width` (capability `ui`): the game fills it with [`GuiFont::set`] and
/// answers the characters a mod asked about that it did not have ([`GuiFont::wanted`]) after the call; until then
/// such a character counts as `GuiFont::GUESS` GUI pixels.
#[derive(Default)]
pub struct GuiFont {
    advances: std::sync::Mutex<std::collections::HashMap<char, f32>>,
    wanted: std::sync::Mutex<Vec<char>>,
}
impl GuiFont {
    /// The advance of a character the game has not given yet.
    pub const GUESS: f32 = 6.0;
    /// Character `c` advances `advance` GUI pixels at the game's own text size.
    pub fn set(&self, c: char, advance: f32) {
        if let Ok(mut a) = self.advances.lock() {
            a.insert(c, advance);
        }
    }
    /// Forgets every advance (the font changed); the game gives them again.
    pub fn clear(&self) {
        if let Ok(mut a) = self.advances.lock() {
            a.clear();
        }
    }
    /// The characters asked about that had no advance, since the last call.
    pub fn wanted(&self) -> Vec<char> {
        self.wanted.lock().map(|mut w| std::mem::take(&mut *w)).unwrap_or_default()
    }
    /// The width of `text` at the game's own text size, as the font measures it (its advances summed and rounded up;
    /// `§` and the code after it take no room, bold adds a pixel a character).
    pub fn width(&self, text: &str) -> f32 {
        let Ok(advances) = self.advances.lock() else {
            return 0.0;
        };
        let mut wanted = Vec::new();
        let (mut sum, mut bold, mut chars) = (0.0f32, false, text.chars());
        while let Some(c) = chars.next() {
            if c == '§' {
                match chars.next().map(|c| c.to_ascii_lowercase()) {
                    Some('l') => bold = true,
                    Some('0'..='9' | 'a'..='f' | 'r') => bold = false,
                    _ => {}
                }
                continue;
            }
            let a = match advances.get(&c) {
                Some(a) => *a,
                None => {
                    if wanted.len() < 64 && !wanted.contains(&c) {
                        wanted.push(c);
                    }
                    Self::GUESS
                }
            };
            sum += a + if bold { 1.0 } else { 0.0 };
        }
        drop(advances);
        if !wanted.is_empty()
            && let Ok(mut w) = self.wanted.lock()
        {
            for c in wanted {
                if w.len() < 1024 && !w.contains(&c) {
                    w.push(c);
                }
            }
        }
        sum.ceil()
    }
}

/// The size a `label` is drawn at: `size` GUI pixels a font pixel snapped to a whole number of screen pixels (never
/// below one) at GUI scale `scale`, back in GUI pixels.
pub fn label_size(size: f32, scale: f32) -> f32 {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let size = if size.is_finite() { size } else { 1.0 };
    (size * scale).round().max(1.0) / scale
}

impl Mods {
    /// Reads every mod at `paths` and starts those `enabled` says are on.
    /// A command that `reserved` (vanilla's commands) or an earlier mod
    /// already uses is refused.
    pub fn load(
        paths: &[PathBuf],
        enabled: impl Fn(&str) -> bool,
        reserved: impl Fn(&str) -> bool,
    ) -> Mods {
        Self::load_with_atlas(paths, enabled, reserved, None)
    }
    /// [`Mods::load`], the mods' `atlas` calls answered by `atlas` from their `init` on.
    pub fn load_with_atlas(
        paths: &[PathBuf],
        enabled: impl Fn(&str) -> bool,
        reserved: impl Fn(&str) -> bool,
        atlas: Option<Arc<dyn AtlasLookup>>,
    ) -> Mods {
        let mut mods = Mods {
            atlas,
            ..Mods::default()
        };
        for path in paths {
            let modified = modified(path);
            let mut entry = Entry {
                path: path.clone(),
                manifest: None,
                status: Status::Off,
                cost: Duration::ZERO,
                fuel_peak: (0, "", 0),
                fuel_last: 0,
                run: None,
                modified,
                stopped: false,
                restarts: 0,
            };
            match Package::read(path) {
                Err(e) => entry.status = Status::Failed(e),
                Ok(package) => {
                    let on = enabled(&package.manifest.id);
                    entry.manifest = Some(package.manifest.clone());
                    if on {
                        // Content is read before the world loads; a mod whose
                        // content is refused stays off, with the reason.
                        let content = crate::Content::read(path, &package.manifest);
                        entry.status =
                            match content.and_then(|_| mods.start(path, &package, &reserved)) {
                                Ok(run) => {
                                    entry.run = run;
                                    Status::Running
                                }
                                Err(e) => Status::Failed(e),
                            };
                    }
                }
            }
            if let (Status::Failed(reason), Some(m)) = (&entry.status, &entry.manifest) {
                log::warn!("Horizon: mod {} did not start: {reason}", m.id);
            }
            mods.entries.push(entry);
        }
        mods
    }

    fn engine(&mut self) -> Result<&(Engine, Linker<State>), String> {
        if self.engine.is_none() {
            let mut config = Config::new();
            config
                .wasm_component_model(true)
                .consume_fuel(true)
                .wasm_backtrace(true);
            let engine = Engine::new(&config).map_err(|e| e.to_string())?;
            let mut linker = Linker::new(&engine);
            HorizonMod::add_to_linker::<State, HasSelf<State>>(&mut linker, |s| s)
                .map_err(|e| e.to_string())?;
            self.engine = Some((engine, linker));
        }
        Ok(self.engine.as_ref().expect("made above"))
    }

    /// Starts a mod's code; `Ok(None)` for a content-only mod, which has
    /// nothing to run (the game reads its content before the world loads).
    /// `path` is the mod's own `.hmod` or folder, for capability `storage`'s
    /// per-mod directory.
    fn start(
        &mut self,
        path: &Path,
        package: &Package,
        reserved: &dyn Fn(&str) -> bool,
    ) -> Result<Option<Running>, String> {
        let m = &package.manifest;
        let Some(wasm) = &package.wasm else {
            return Ok(None);
        };
        if m.side == Side::Server {
            return Err("server mods do not run yet".into());
        }
        // Two running mods with the same id would share one `data_dir`
        // (capability `storage`): the first loaded keeps the id.
        if self
            .entries
            .iter()
            .any(|e| e.run.is_some() && e.manifest.as_ref().is_some_and(|other| other.id == m.id))
        {
            return Err(format!("another running mod already uses id {}", m.id));
        }
        let taken: Vec<String> = self
            .entries
            .iter()
            .filter_map(|e| e.run.as_ref())
            .flat_map(|r| r.hooks.commands.iter().cloned())
            .collect();
        let snapshot = self.snapshot.clone();
        let atlas = self.atlas.clone();
        let (gui, font) = (self.gui, self.font.clone());
        let view = self.view;
        let (engine, linker) = self.engine()?;
        let component =
            Component::new(engine, wasm).map_err(|e| format!("not a component: {e}"))?;
        let ty = component.component_type();
        let imports: Vec<String> = ty
            .imports(engine)
            .map(|(name, _)| name.to_string())
            .collect();
        m.check_imports(imports.iter().map(String::as_str))?;
        let data_dir = path
            .parent()
            .unwrap_or(Path::new("."))
            .join(crate::manifest::STORAGE_DIR)
            .join(&m.id);
        let state = State {
            name: m.name.clone(),
            id: m.id.clone(),
            snapshot,
            out: Vec::new(),
            panel: None,
            data_dir,
            storage_budget: STORAGE_WRITE_BUDGET,
            limits: StoreLimitsBuilder::new()
                .memory_size(MEMORY)
                .instances(16)
                .build(),
            claims: Vec::new(),
            keys: Vec::new(),
            events: Vec::new(),
            typed: Vec::new(),
            screen: None,
            cursor: None,
            backdrop: (0.0, 0.0),
            overlay: Vec::new(),
            scroll: 0.0,
            screen_keys: Vec::new(),
            linger: None,
            gui,
            font,
            post_source: None,
            post_params: None,
            post_data: None,
            post_history: false,
            post_asked: None,
            post_built: None,
            warp_built: None,
            view,
            warp_source: None,
            warp_on: None,
            warp_data: Arc::from(Vec::new()),
            world_hold: false,
            world_hold_within: Vec::new(),
            hand_tint: [1.0; 3],
            view_offset: [0.0; 3],
            surface: Vec::new(),
            columns: Vec::new(),
            flying_speed: None,
            atlas,
            #[cfg(feature = "fuel-trace")]
            fuel_call: FUEL_INIT,
            #[cfg(feature = "fuel-trace")]
            fuel_now: FUEL_INIT,
        };
        let mut store = Store::new(engine, state);
        store.limiter(|s| &mut s.limits);
        #[cfg(feature = "fuel-trace")]
        store.call_hook(|mut ctx, hook| {
            if matches!(hook, wasmtime::CallHook::CallingHost) {
                let f = ctx.get_fuel().unwrap_or(0);
                ctx.data_mut().fuel_now = f;
            }
            Ok(())
        });
        store.set_fuel(FUEL_INIT).map_err(|e| e.to_string())?;
        let exports =
            HorizonMod::instantiate(&mut store, &component, linker).map_err(|e| reason(&e))?;
        let mut hooks = exports
            .horizon_mods_events()
            .call_init(&mut store)
            .map_err(|e| reason(&e))??;
        hooks.commands.retain(|c| {
            let free = !reserved(c) && !taken.contains(c);
            if !free {
                log::warn!("Horizon: mod {} cannot take /{c}: already a command", m.id);
            }
            free
        });
        self.out.append(&mut store.data_mut().out);
        Ok(Some(Running {
            store,
            exports,
            hooks,
        }))
    }

    /// True when at least one mod runs: the game skips its mod work otherwise.
    pub fn is_running(&self) -> bool {
        self.entries.iter().any(|e| e.run.is_some())
    }
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
    /// Where the game's block textures are, for the mods' `atlas` calls from their next call on (none: every
    /// answer none). Give it again when the game's resources load anew.
    pub fn set_atlas(&mut self, atlas: Option<Arc<dyn AtlasLookup>>) {
        self.atlas = atlas;
    }
    /// What mods read until the next snapshot.
    pub fn set_snapshot(&mut self, snapshot: Snapshot) {
        self.snapshot = Arc::new(snapshot);
    }

    /// Calls `f` on every running mod whose hooks `wants`, with `fuel`.
    fn each(
        &mut self,
        hook: &'static str,
        fuel: u64,
        wants: impl Fn(&Registration) -> bool,
        mut f: impl FnMut(&HorizonMod, &mut Store<State>) -> wasmtime::Result<()>,
    ) {
        for i in 0..self.entries.len() {
            if self.entries[i]
                .run
                .as_ref()
                .is_some_and(|r| wants(&r.hooks))
            {
                self.call(i, hook, fuel, &mut f);
            }
        }
    }

    /// One call into mod `i`; a trap or an overrun turns the mod off.
    fn call<R>(
        &mut self,
        i: usize,
        hook: &'static str,
        fuel: u64,
        f: impl FnOnce(&HorizonMod, &mut Store<State>) -> wasmtime::Result<R>,
    ) -> Option<R> {
        let entry = &mut self.entries[i];
        let run = entry.run.as_mut()?;
        run.store.data_mut().snapshot = self.snapshot.clone();
        run.store.data_mut().atlas.clone_from(&self.atlas);
        run.store.data_mut().gui = self.gui;
        run.store.data_mut().font.clone_from(&self.font);
        (run.store.data_mut().post_built, run.store.data_mut().warp_built) = self.render_built;
        run.store.data_mut().view = self.view;
        run.store.data_mut().storage_budget = STORAGE_WRITE_BUDGET;
        let screen_open = run.store.data().screen.is_some();
        run.store.data_mut().cursor = self
            .cursor
            .filter(|_| screen_open)
            .map(|(x, y)| Point { x, y });
        let started = Instant::now();
        #[cfg(feature = "fuel-trace")]
        {
            run.store.data_mut().fuel_call = fuel;
        }
        let result = run
            .store
            .set_fuel(fuel)
            .and_then(|()| f(&run.exports, &mut run.store));
        // An average over about the last 64 calls.
        entry.cost = (entry.cost * 63 + started.elapsed()) / 64;
        // (fuel used: all of it when it ran out)
        let used = fuel.saturating_sub(run.store.get_fuel().unwrap_or(0));
        entry.fuel_last = used;
        if used > entry.fuel_peak.0 {
            entry.fuel_peak = (used, hook, fuel);
        }
        if used >= fuel / FUEL_WARN && result.is_ok() {
            log::warn!(
                "Horizon: mod {}'s {hook} used {:.1}M of its {:.0}M fuel ({:.0}%, {:.1} ms)",
                run.store.data().id,
                used as f64 / 1e6,
                fuel as f64 / 1e6,
                used as f64 * 100.0 / fuel as f64,
                started.elapsed().as_secs_f64() * 1000.0,
            );
        }
        self.out.append(&mut run.store.data_mut().out);
        match result {
            Ok(r) => Some(r),
            Err(e) => {
                let reason = reason(&e);
                log::warn!("Horizon: mod {} stopped: {reason}", run.store.data().id);
                // (where: the hook, and the mod's functions on the stack when it stopped, innermost first)
                log::warn!(
                    "Horizon: mod {} stopped in its {hook} ({:.1}M fuel used, {:.1} ms){}",
                    run.store.data().id,
                    used as f64 / 1e6,
                    started.elapsed().as_secs_f64() * 1000.0,
                    backtrace(&e),
                );
                let name = run.store.data().name.clone();
                self.out.push(Output::Stopped {
                    name,
                    reason: reason.clone(),
                });
                entry.status = Status::Failed(reason);
                entry.run = None;
                entry.stopped = true;
                None
            }
        }
    }

    /// A game tick.
    pub fn tick(&mut self, tick: u64) {
        self.each(
            "tick",
            FUEL_TICK,
            |h| h.tick,
            |m, s| m.horizon_mods_events().call_tick(s, tick),
        );
    }
    /// A rendered frame, `seconds` after the last.
    pub fn frame(&mut self, seconds: f32) {
        // (`ui.linger` ends by itself: it ages by the frames, a call of the mod's makes it new again, and one not
        // given for `LINGER_SECS` is dropped)
        let gone = if seconds.is_finite() { seconds.max(0.0) } else { LINGER_SECS };
        self.each_linger(|l| {
            if let Some(l) = l {
                l.age += gone;
            }
        });
        self.each(
            "frame",
            FUEL_FRAME,
            |h| h.frame,
            |m, s| m.horizon_mods_events().call_frame(s, seconds),
        );
        self.each_linger(|l| {
            if l.as_ref().is_some_and(|l| l.age >= LINGER_SECS) {
                *l = None;
            }
        });
    }
    fn each_linger(&mut self, f: impl Fn(&mut Option<Linger>)) {
        for e in &mut self.entries {
            if let Some(r) = e.run.as_mut() {
                f(&mut r.store.data_mut().linger);
            }
        }
    }
    /// A chat line the player received, as plain text.
    pub fn chat(&mut self, text: &str) {
        self.each(
            "chat",
            FUEL_EVENT,
            |h| h.chat,
            |m, s| m.horizon_mods_events().call_chat(s, text),
        );
    }
    /// Whether a running mod owns `/name`.
    pub fn has_command(&self, name: &str) -> bool {
        self.command_owner(name).is_some()
    }
    fn command_owner(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| {
            e.run
                .as_ref()
                .is_some_and(|r| r.hooks.commands.iter().any(|c| c == name))
        })
    }
    /// Runs `line` (without its slash) if a mod owns its command; false
    /// when none does.
    pub fn command(&mut self, line: &str) -> bool {
        let (name, args) = line.split_once(' ').unwrap_or((line, ""));
        let Some(i) = self.command_owner(name) else {
            return false;
        };
        let result = self.call(i, "command", FUEL_EVENT, |m, s| {
            m.horizon_mods_events().call_command(s, name, args)
        });
        match result {
            Some(Ok(Some(text))) => self.out.push(Output::Feedback { text, error: false }),
            Some(Err(text)) => self.out.push(Output::Feedback { text, error: true }),
            Some(Ok(None)) | None => {}
        }
        true
    }
    /// The commands running mods own, for suggestions.
    pub fn commands(&self) -> impl Iterator<Item = &str> {
        self.entries
            .iter()
            .filter_map(|e| e.run.as_ref())
            .flat_map(|r| r.hooks.commands.iter().map(String::as_str))
    }

    /// The running mods' HUD panels.
    pub fn panels(&self) -> impl Iterator<Item = &Panel> {
        self.entries
            .iter()
            .filter_map(|e| e.run.as_ref()?.store.data().panel.as_ref())
    }
    /// What mods asked to show since the last call.
    pub fn drain(&mut self) -> Vec<Output> {
        std::mem::take(&mut self.out)
    }

    /// The running mod with manifest id `id`.
    fn running(&self, id: &str) -> Option<&Running> {
        self.entries
            .iter()
            .filter(|e| e.manifest.as_ref().is_some_and(|m| m.id == id))
            .find_map(|e| e.run.as_ref())
    }
    fn running_mut(&mut self, id: &str) -> Option<&mut Running> {
        self.entries
            .iter_mut()
            .filter(|e| e.manifest.as_ref().is_some_and(|m| m.id == id))
            .find_map(|e| e.run.as_mut())
    }
    /// The id of the running mod that claims the use of item `item`.
    pub fn claimant(&self, item: &str) -> Option<&str> {
        self.entries.iter().find_map(|e| {
            let run = e.run.as_ref()?;
            run.store
                .data()
                .claims
                .iter()
                .any(|c| c == item)
                .then(|| run.store.data().id.as_str())
        })
    }
    /// The running mods' keybinds.
    pub fn keys(&self) -> Vec<ModKey> {
        self.entries
            .iter()
            .filter_map(|e| e.run.as_ref())
            .flat_map(|r| r.store.data().keys.iter().cloned())
            .collect()
    }
    /// Queues an input event for mod `id`'s next `poll`.
    pub fn push_event(&mut self, id: &str, event: InputEvent) {
        if let Some(run) = self.running_mut(id) {
            let events = &mut run.store.data_mut().events;
            if events.len() >= EVENTS_KEPT {
                events.remove(0);
            }
            events.push(event);
        }
    }
    /// Queues what was typed on mod `id`'s open screen for its next `poll-typed`.
    pub fn push_typed(&mut self, id: &str, typed: Typed) {
        if let Some(run) = self.running_mut(id)
            && run.store.data().screen.is_some()
        {
            let queue = &mut run.store.data_mut().typed;
            if queue.len() >= EVENTS_KEPT {
                queue.remove(0);
            }
            queue.push(typed);
        }
    }
    /// Mod `id`'s registered key `name` went down on its own open screen (not a repeat), for its next
    /// `poll-screen-keys`.
    pub fn push_screen_key(&mut self, id: &str, name: &str) {
        if let Some(run) = self.running_mut(id)
            && run.store.data().screen.is_some()
        {
            let queue = &mut run.store.data_mut().screen_keys;
            if queue.len() >= EVENTS_KEPT {
                queue.remove(0);
            }
            queue.push(name.to_owned());
        }
    }
    /// The answer to mod `id`'s `surface-height` query, for its next `poll-surface-heights`.
    pub fn push_surface(&mut self, id: &str, answer: SurfaceHeights) {
        if let Some(run) = self.running_mut(id) {
            let queue = &mut run.store.data_mut().surface;
            if queue.len() >= SURFACE_KEPT {
                queue.remove(0);
            }
            queue.push(answer);
        }
    }
    /// The answer to mod `id`'s `read-columns` query, for its next `poll-columns`.
    pub fn push_columns(&mut self, id: &str, answer: ColumnBlocks) {
        if let Some(run) = self.running_mut(id) {
            let queue = &mut run.store.data_mut().columns;
            if queue.len() >= COLUMNS_KEPT {
                queue.remove(0);
            }
            queue.push(answer);
        }
    }
    /// The first running mod's world warp, while it has it on (with parameters: the post pass's).
    pub fn warp(&self) -> Option<Warp> {
        self.entries.iter().find_map(|e| {
            let s = e.run.as_ref()?.store.data();
            let (source, version) = s.warp_source.clone()?;
            let (anchor, copies, radius) = s.warp_on?;
            Some(Warp { source, version, params: s.post_params?, anchor, copies, radius, data: s.warp_data.clone() })
        })
    }
    /// Whether a running mod holds the world as it is drawn (`render.hold-world`). A mod that stopped holds nothing.
    pub fn world_hold(&self) -> bool {
        self.entries.iter().any(|e| e.run.as_ref().is_some_and(|r| r.store.data().world_hold))
    }
    /// The circles a running mod's hold is kept to (`render.hold-world-within`): empty, all of the world.
    pub fn world_hold_within(&self) -> &[(f64, f64, f64)] {
        self.entries.iter().find_map(|e| e.run.as_ref().map(|r| r.store.data()).filter(|d| d.world_hold)).map_or(&[], |d| &d.world_hold_within)
    }
    /// The first running mod's hand tint (`render.set-hand-tint`), when it has one other than 1, 1, 1.
    pub fn hand_tint(&self) -> Option<[f32; 3]> {
        self.entries.iter().find_map(|e| Some(e.run.as_ref()?.store.data().hand_tint).filter(|t| *t != [1.0; 3]))
    }
    /// The first running mod's warp data (`render.set-warp-data`), whether or not its warp is on.
    pub fn warp_data(&self) -> Option<Arc<[f32]>> {
        self.entries.iter().find_map(|e| e.run.as_ref().map(|r| r.store.data().warp_data.clone()))
    }
    /// Puts every mod's warp data back to zeros (the player left the world).
    pub fn clear_warp_data(&mut self) {
        for e in &mut self.entries {
            if let Some(r) = e.run.as_mut() {
                r.store.data_mut().warp_data = Arc::from(Vec::new());
            }
        }
    }
    /// Puts every mod's hand tint back to 1, 1, 1 (the player left the world).
    pub fn clear_hand_tints(&mut self) {
        for e in &mut self.entries {
            if let Some(r) = e.run.as_mut() {
                r.store.data_mut().hand_tint = [1.0; 3];
            }
        }
    }
    /// The first running mod's view offset (`render.set-view-offset`), when it has one other than 0, 0, 0.
    pub fn view_offset(&self) -> Option<[f64; 3]> {
        self.entries.iter().find_map(|e| Some(e.run.as_ref()?.store.data().view_offset).filter(|o| *o != [0.0; 3]))
    }
    /// Puts every mod's view offset back to 0, 0, 0 (the player left the world, or went to another dimension).
    pub fn clear_view_offsets(&mut self) {
        for e in &mut self.entries {
            if let Some(r) = e.run.as_mut() {
                r.store.data_mut().view_offset = [0.0; 3];
            }
        }
    }
    /// What mod `id`'s screen draws, while it is open (`ui.show`'s draws as `Shape::Basic`).
    pub fn screen(&self, id: &str) -> Option<&[Shape]> {
        self.running(id)?.store.data().screen.as_deref()
    }
    /// What mod `id`'s screen is drawn over (`ui.backdrop`): blur and dim, 0 to 1 each (0, 0 while closed).
    pub fn backdrop(&self, id: &str) -> (f32, f32) {
        self.running(id).map_or((0.0, 0.0), |r| r.store.data().backdrop)
    }
    /// The running mods' overlays (`ui.overlay`), in load order, each with the mod's id.
    pub fn overlays(&self) -> impl Iterator<Item = (&str, &[Shape])> {
        self.entries.iter().filter_map(|e| {
            let s = e.run.as_ref()?.store.data();
            (!s.overlay.is_empty()).then(|| (s.id.as_str(), s.overlay.as_slice()))
        })
    }
    /// The running mods' lingering screens (`ui.linger`), in load order: each mod's id, its shapes, and the blur and
    /// dim under them (0 to 1 each). None of a mod that stopped, or that has not given its own for `LINGER_SECS`.
    pub fn lingers(&self) -> impl Iterator<Item = (&str, &[Shape], f32, f32)> {
        self.entries.iter().filter_map(|e| {
            let s = e.run.as_ref()?.store.data();
            let l = s.linger.as_ref()?;
            Some((s.id.as_str(), l.shapes.as_slice(), l.blur, l.dim))
        })
    }
    /// The GUI's size in GUI pixels and its scale (screen pixels a GUI pixel), for `ui.metrics` from the next call.
    pub fn set_gui_metrics(&mut self, width: f32, height: f32, scale: f32) {
        self.gui = GuiMetrics { width, height, scale };
    }
    /// The game font's advances that `ui.text-width` measures with, for the game to fill (made on first call).
    pub fn gui_font(&mut self) -> Arc<GuiFont> {
        self.font.get_or_insert_with(Default::default).clone()
    }
    /// The scroll wheel turned `notches` on mod `id`'s open screen (positive away from the player), for its next
    /// `poll-scroll`.
    pub fn push_scroll(&mut self, id: &str, notches: f32) {
        if let Some(run) = self.running_mut(id)
            && run.store.data().screen.is_some()
            && notches.is_finite()
        {
            let s = &mut run.store.data_mut().scroll;
            *s = (*s + notches).clamp(-1.0e6, 1.0e6);
        }
    }
    /// The player closed mod `id`'s screen.
    pub fn screen_closed(&mut self, id: &str) {
        if let Some(run) = self.running_mut(id)
            && run.store.data_mut().screen.take().is_some()
        {
            let s = run.store.data_mut();
            s.typed.clear();
            s.screen_keys.clear();
            s.scroll = 0.0;
            s.backdrop = (0.0, 0.0);
            self.push_event(id, InputEvent::ScreenClosed);
        }
    }
    /// The cursor over an open mod screen, from its centre in GUI pixels.
    pub fn set_cursor(&mut self, cursor: Option<(f32, f32)>) {
        self.cursor = cursor;
    }
    /// What the first running mod with a pass or a warp last gave, for the game to say which of them it has built
    /// (`set_render_built`): the pass's version, whether it takes the atlas and a history (kept through
    /// `clear-post`), and the warp's version.
    pub fn render_asked(&self) -> (Option<(u64, bool, bool)>, Option<u64>) {
        let asked = self.entries.iter().find_map(|e| {
            let s = e.run.as_ref()?.store.data();
            let warp = s.warp_source.as_ref().map(|(_, version)| *version);
            let atlas = e
                .manifest
                .as_ref()
                .is_some_and(|m| m.capabilities.contains(&crate::Capability::Atlas));
            let post = s.post_asked.map(|(version, history)| (version, atlas, history));
            (post.is_some() || warp.is_some()).then_some((post, warp))
        });
        asked.unwrap_or_default()
    }
    /// The game has built this pass and this warp (their sources' versions; none: not built), of those
    /// `render_asked` gave: what `render.post-ready` and `render.warp-ready` answer from the mods' next call on.
    pub fn set_render_built(&mut self, post: Option<u64>, warp: Option<u64>) {
        self.render_built = (post, warp);
    }
    /// How far the game draws the world, in chunks, for `render.distances` from the mods' next call on: the
    /// render distance, and the far terrain's distance (0: off, or none in this world).
    pub fn set_view_distances(&mut self, render: u32, far: u32) {
        self.view = ViewDistances { render, far };
    }
    /// The first running mod's post-processing pass, when it has a source
    /// and parameters.
    pub fn post(&self) -> Option<Post> {
        self.entries.iter().find_map(|e| {
            let s = e.run.as_ref()?.store.data();
            let (source, version) = s.post_source.clone()?;
            Some(Post {
                source,
                version,
                params: s.post_params?,
                data: s.post_data.clone(),
                atlas: e
                    .manifest
                    .as_ref()
                    .is_some_and(|m| m.capabilities.contains(&crate::Capability::Atlas)),
                history: s.post_history,
            })
        })
    }

    /// The flying speed the first running mod that set one wants (capability
    /// `world`); none when no running mod wants one.
    pub fn flying_speed(&self) -> Option<f32> {
        self.entries
            .iter()
            .find_map(|e| e.run.as_ref()?.store.data().flying_speed)
    }

    /// Starts again the mods that stopped while running, up to `MAX_RESTARTS` times each (one that keeps stopping stays
    /// stopped, its reason on the Mods page). A restart is a fresh instance: whatever it held in memory is gone, what it
    /// kept in storage is not. The names of those that came back.
    pub fn restart_stopped(&mut self, reserved: impl Fn(&str) -> bool) -> Vec<String> {
        let mut back = Vec::new();
        for i in 0..self.entries.len() {
            if !self.entries[i].stopped || self.entries[i].restarts >= MAX_RESTARTS {
                continue;
            }
            self.entries[i].stopped = false;
            self.entries[i].restarts += 1;
            let path = self.entries[i].path.clone();
            let started = Package::read(&path).and_then(|p| self.start(&path, &p, &reserved));
            let entry = &mut self.entries[i];
            let id = entry.manifest.as_ref().map_or("?", |m| m.id.as_str()).to_string();
            match started {
                Ok(run) => {
                    log::info!("Horizon: mod {id} restarted after stopping ({} of {MAX_RESTARTS})", entry.restarts);
                    entry.run = run;
                    entry.status = Status::Running;
                    back.push(entry.manifest.as_ref().map_or(id, |m| m.name.clone()));
                }
                Err(e) => {
                    log::warn!("Horizon: mod {id} did not restart: {e}");
                    entry.status = Status::Failed(e);
                }
            }
        }
        back
    }

    /// Restarts the mods whose file changed since they loaded (mod
    /// development: rebuild, and the game picks it up). True when any did.
    pub fn reload_changed(&mut self, reserved: impl Fn(&str) -> bool) -> bool {
        let mut any = false;
        for i in 0..self.entries.len() {
            let entry = &self.entries[i];
            let now = modified(&entry.path);
            let was_on = entry.status != Status::Off;
            if now == entry.modified || !was_on {
                continue;
            }
            any = true;
            self.entries[i].modified = now;
            self.entries[i].run = None;
            let path = self.entries[i].path.clone();
            let started = Package::read(&path).and_then(|p| {
                self.entries[i].manifest = Some(p.manifest.clone());
                self.start(&path, &p, &reserved)
            });
            let entry = &mut self.entries[i];
            let id = entry.manifest.as_ref().map_or("?", |m| m.id.as_str());
            match started {
                Ok(run) => {
                    log::info!("Horizon: mod {id} reloaded");
                    entry.run = run;
                    entry.status = Status::Running;
                }
                Err(e) => {
                    log::warn!("Horizon: mod {id} did not reload: {e}");
                    entry.status = Status::Failed(e);
                }
            }
        }
        any
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.is_dir() {
        // A folder mod changes when its component does.
        return std::fs::metadata(path.join(crate::manifest::WASM))
            .ok()?
            .modified()
            .ok();
    }
    meta.modified().ok()
}

/// The mod's functions on the stack when `e` was raised, innermost first (their names, when the mod keeps its name
/// section), as one log line's tail.
fn backtrace(e: &wasmtime::Error) -> String {
    let Some(bt) = e.downcast_ref::<wasmtime::WasmBacktrace>() else {
        return String::new();
    };
    let frames: Vec<String> = bt
        .frames()
        .iter()
        .take(24)
        .map(|f| match f.func_name() {
            Some(n) => n.to_string(),
            None => format!("#{}", f.func_index()),
        })
        .collect();
    format!(": {}", frames.join(" < "))
}

/// A trap or error, as the player reads it.
fn reason(e: &wasmtime::Error) -> String {
    match e.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => "it took too long (an endless loop?)".into(),
        Some(Trap::UnreachableCodeReached) => "it crashed (a panic)".into(),
        Some(trap) => format!("it crashed: {trap}"),
        None => format!("{e:#}"),
    }
}

fn clip(text: String) -> String {
    match text.char_indices().nth(LINE_CHARS) {
        Some((at, _)) => text[..at].to_string(),
        None => text,
    }
}

impl mod_log::Host for State {
    fn write(&mut self, level: mod_log::Level, message: String) {
        let level = match level {
            mod_log::Level::Debug => log::Level::Debug,
            mod_log::Level::Info => log::Level::Info,
            mod_log::Level::Warn => log::Level::Warn,
            mod_log::Level::Error => log::Level::Error,
        };
        #[cfg(feature = "fuel-trace")]
        if message.starts_with("fuel:") {
            let used = self.fuel_call.saturating_sub(self.fuel_now);
            log::log!(
                level,
                "[mod {}] {} @ {:.2}M",
                self.id,
                clip(message),
                used as f64 / 1e6
            );
            return;
        }
        log::log!(level, "[mod {}] {}", self.id, clip(message));
    }
}
impl game::Host for State {
    fn get_player(&mut self) -> Option<Player> {
        self.snapshot.player.clone()
    }
    fn get_clock(&mut self) -> Option<Clock> {
        self.snapshot.clock
    }
    fn player_flying(&mut self) -> bool {
        self.snapshot.flying
    }
}
impl chat::Host for State {
    fn show(&mut self, text: String) {
        let shown = self
            .out
            .iter()
            .filter(|o| matches!(o, Output::Chat { .. }))
            .count();
        if shown < CHAT_PER_CALL {
            let name = self.name.clone();
            self.out.push(Output::Chat {
                name,
                text: clip(text),
            });
        }
    }
}
impl hud::Host for State {
    fn set_panel(&mut self, corner: Corner, lines: Vec<Line>) {
        let lines = lines
            .into_iter()
            .take(HUD_LINES)
            .map(|l| Line {
                text: clip(l.text),
                color: l.color & 0xFF_FFFF,
            })
            .collect();
        self.panel = Some(Panel { corner, lines });
    }
    fn clear(&mut self) {
        self.panel = None;
    }
}
impl storage::Host for State {
    fn get(&mut self, key: String) -> Option<Vec<u8>> {
        storage_key_ok(&key)
            .then(|| std::fs::read(self.data_dir.join(&key)).ok())
            .flatten()
    }
    fn set(&mut self, key: String, value: Vec<u8>) -> Result<(), String> {
        if !storage_key_ok(&key) {
            return Err(format!("{key:?} is not [a-z0-9_.-]{{1,64}}"));
        }
        let len = value.len() as u64;
        if len > self.storage_budget {
            return Err("too much storage traffic in one call".into());
        }
        // Everything already on disk but the file this call replaces.
        let existing: Vec<std::fs::DirEntry> = std::fs::read_dir(&self.data_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy() != key)
            .collect();
        if existing.len() >= STORAGE_MAX_KEYS {
            return Err(format!("would hold over {STORAGE_MAX_KEYS} keys"));
        }
        let used: u64 = existing
            .iter()
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.len())
            .sum();
        if used + len > STORAGE_QUOTA {
            return Err(format!(
                "would use over {} MiB of storage",
                STORAGE_QUOTA >> 20
            ));
        }
        std::fs::create_dir_all(&self.data_dir).map_err(|e| e.to_string())?;
        std::fs::write(self.data_dir.join(&key), value).map_err(|e| e.to_string())?;
        self.storage_budget -= len;
        Ok(())
    }
    fn delete(&mut self, key: String) {
        if storage_key_ok(&key) {
            let _ = std::fs::remove_file(self.data_dir.join(&key));
        }
    }
}

impl input::Host for State {
    fn claim_items(&mut self, ids: Vec<String>) {
        self.claims = ids.into_iter().take(CLAIMS).collect();
    }
    fn register_key(&mut self, name: String, label: String, key: String) {
        let key = ModKey {
            mod_id: self.id.clone(),
            mod_name: self.name.clone(),
            name: clip(name),
            label: clip(label),
            key: clip(key),
        };
        if self.keys.contains(&key) {
            return;
        }
        self.keys.retain(|k| k.name != key.name);
        if self.keys.len() < KEYS {
            self.keys.push(key);
            self.out.push(Output::Keys);
        }
    }
    fn held(&mut self) -> Option<HeldItem> {
        self.snapshot.held.clone()
    }
    fn poll(&mut self) -> Vec<InputEvent> {
        std::mem::take(&mut self.events)
    }
    fn poll_typed(&mut self) -> Vec<Typed> {
        std::mem::take(&mut self.typed)
    }
    fn poll_scroll(&mut self) -> f32 {
        std::mem::take(&mut self.scroll)
    }
    fn poll_screen_keys(&mut self) -> Vec<String> {
        std::mem::take(&mut self.screen_keys)
    }
}
/// A mod's shapes made safe to keep: at most `UI_DRAWS`, texts clipped, at most `UI_POINTS` points a shape.
fn tidy_shapes(mut shapes: Vec<Shape>) -> Vec<Shape> {
    static WARNED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let mut cut = shapes.len() > UI_DRAWS;
    shapes.truncate(UI_DRAWS);
    for s in &mut shapes {
        match s {
            Shape::Basic(Draw::Text((text, ..))) | Shape::Label((text, ..)) => {
                *text = clip(std::mem::take(text));
            }
            Shape::Line((points, ..)) | Shape::Fan((_, points, ..)) => {
                cut |= points.len() > UI_POINTS;
                points.truncate(UI_POINTS);
            }
            _ => {}
        }
    }
    if cut && !WARNED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log::warn!(
            "a mod drew more than {UI_DRAWS} shapes or {UI_POINTS} points in one shape: the rest are left out \
             (said once)"
        );
    }
    shapes
}
impl State {
    fn open_screen(&mut self, shapes: Vec<Shape>) {
        if self.screen.replace(tidy_shapes(shapes)).is_none() {
            // (the screen is back: nothing of its last leaving lingers under it)
            self.linger = None;
            let id = self.id.clone();
            self.out.push(Output::Screen { id, open: true });
        }
    }
}
impl ui::Host for State {
    fn show(&mut self, draws: Vec<Draw>) {
        let mut draws = draws;
        draws.truncate(UI_DRAWS);
        self.open_screen(draws.into_iter().map(Shape::Basic).collect());
    }
    fn paint(&mut self, shapes: Vec<Shape>) {
        self.open_screen(shapes);
    }
    fn close(&mut self) {
        if self.screen.take().is_some() {
            self.typed.clear();
            self.screen_keys.clear();
            self.scroll = 0.0;
            self.backdrop = (0.0, 0.0);
            let id = self.id.clone();
            self.out.push(Output::Screen { id, open: false });
        }
    }
    fn cursor(&mut self) -> Option<Point> {
        self.cursor
    }
    fn backdrop(&mut self, blur: f32, dim: f32) {
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        self.backdrop = (unit(blur), unit(dim));
    }
    fn overlay(&mut self, shapes: Vec<Shape>) {
        self.overlay = tidy_shapes(shapes);
    }
    fn linger(&mut self, shapes: Vec<Shape>, blur: f32, dim: f32) {
        let unit = |v: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
        let (blur, dim) = (unit(blur), unit(dim));
        // (nothing to draw and nothing under it: removed)
        self.linger = (!shapes.is_empty() || blur > 0.0 || dim > 0.0).then(|| Linger {
            shapes: tidy_shapes(shapes),
            blur,
            dim,
            age: 0.0,
        });
    }
    fn text_width(&mut self, text: String, size: f32) -> f32 {
        let text = clip(text);
        let width = self.font.as_ref().map_or(text.chars().count() as f32 * GuiFont::GUESS, |f| f.width(&text));
        width * label_size(size, self.gui.scale)
    }
    fn metrics(&mut self) -> GuiMetrics {
        self.gui
    }
}
impl render::Host for State {
    fn set_post(&mut self, wgsl: String) {
        if wgsl.len() > POST_SOURCE {
            log::warn!(
                "[mod {}] post pass over {} KiB, ignored",
                self.id,
                POST_SOURCE >> 10
            );
            return;
        }
        if self.post_source.as_ref().is_some_and(|(s, _)| **s == *wgsl) {
            return;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.id.hash(&mut h);
        wgsl.hash(&mut h);
        let version = h.finish();
        self.post_source = Some((Arc::from(wgsl), version));
        self.post_asked = Some((version, self.post_history));
    }
    fn post_ready(&mut self) -> bool {
        self.post_asked.is_some_and(|(version, _)| self.post_built == Some(version))
    }
    fn warp_ready(&mut self) -> bool {
        self.warp_source.as_ref().is_some_and(|(_, version)| self.warp_built == Some(*version))
    }
    fn distances(&mut self) -> ViewDistances {
        self.view
    }
    fn set_params(&mut self, params: Vec<f32>) {
        let mut p = [0.0; POST_PARAMS];
        for (to, from) in p.iter_mut().zip(params) {
            *to = if from.is_finite() { from } else { 0.0 };
        }
        self.post_params = Some(p);
    }
    fn clear_post(&mut self) {
        self.post_source = None;
        self.post_params = None;
        self.post_data = None;
        self.post_history = false;
        self.world_hold = false;
        self.world_hold_within.clear();
        self.view_offset = [0.0; 3];
    }
    fn set_history(&mut self, on: bool) {
        self.post_history = on;
        // (the pass with a history is another pass than without: `post-ready` is of the one now asked for)
        if self.post_source.is_some()
            && let Some((_, history)) = &mut self.post_asked
        {
            *history = on;
        }
    }
    fn set_warp(&mut self, wgsl: String) {
        if wgsl.len() > POST_SOURCE {
            log::warn!("[mod {}] world warp over {} KiB, ignored", self.id, POST_SOURCE >> 10);
            return;
        }
        if self.warp_source.as_ref().is_some_and(|(s, _)| **s == *wgsl) {
            return;
        }
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.id.hash(&mut h);
        wgsl.hash(&mut h);
        self.warp_source = (!wgsl.is_empty()).then(|| (Arc::from(wgsl), h.finish()));
    }
    fn warp_on(&mut self, on: bool, x: f64, y: f64, z: f64, copies: u32, radius: f32) {
        self.warp_on = on.then_some(([x, y, z], copies.min(MAX_WARP_COPIES), radius.clamp(0.0, 1024.0)));
    }
    fn set_warp_data(&mut self, data: Vec<f32>) {
        if data.len() > WARP_DATA {
            log::warn!("[mod {}] world warp data over {WARP_DATA} floats, the rest left out", self.id);
        }
        let v: Vec<f32> = data.into_iter().take(WARP_DATA).map(|f| if f.is_finite() { f } else { 0.0 }).collect();
        if *self.warp_data != *v {
            self.warp_data = Arc::from(v);
        }
    }
    fn hold_world(&mut self, on: bool) {
        self.world_hold = on;
        if !on {
            self.world_hold_within.clear();
        }
    }
    fn hold_world_within(&mut self, areas: Vec<(f64, f64, f64)>) {
        self.world_hold_within = areas;
    }
    fn set_hand_tint(&mut self, r: f32, g: f32, b: f32) {
        self.hand_tint = [r, g, b].map(|c| if c.is_finite() { c.clamp(0.0, MAX_HAND_TINT) } else { 1.0 });
    }
    fn set_view_offset(&mut self, x: f64, y: f64, z: f64) {
        if x.is_finite() && y.is_finite() && z.is_finite() {
            self.view_offset = [x, y, z].map(|c| c.clamp(-MAX_VIEW_OFFSET, MAX_VIEW_OFFSET));
        }
    }
    fn set_data(&mut self, words: Vec<u32>) {
        if words.len() > POST_DATA_WORDS {
            log::warn!(
                "[mod {}] post pass data over {} KiB, ignored",
                self.id,
                (POST_DATA_WORDS * 4) >> 10
            );
            return;
        }
        if self.post_data.as_ref().is_some_and(|(d, _)| **d == *words) {
            return;
        }
        let version = self.post_data.as_ref().map_or(1, |(_, v)| v + 1);
        self.post_data = Some((Arc::from(words), version));
    }
    fn shake(&mut self, strength: f32, seconds: f32) {
        let shakes = self
            .out
            .iter()
            .filter(|o| matches!(o, Output::Shake { .. }))
            .count();
        if shakes < SHAKES_PER_CALL && strength.is_finite() && seconds.is_finite() && strength > 0.0
        {
            self.out.push(Output::Shake {
                strength: strength.min(1.0),
                seconds: seconds.clamp(0.05, 30.0),
            });
        }
    }
}
impl atlas::Host for State {
    fn block_sprites(&mut self, names: Vec<String>) -> Vec<Option<BlockFaces>> {
        let atlas = self.atlas.as_deref();
        names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let atlas = atlas.filter(|_| i < ATLAS_NAMES && name.len() <= ATLAS_NAME_CHARS)?;
                atlas.block(name)
            })
            .collect()
    }
    fn texture_sprites(&mut self, names: Vec<String>) -> Vec<Option<Sprite>> {
        let atlas = self.atlas.as_deref();
        names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let atlas = atlas.filter(|_| i < ATLAS_NAMES && name.len() <= ATLAS_NAME_CHARS)?;
                atlas.texture(name)
            })
            .collect()
    }
    fn resources_version(&mut self) -> u64 {
        self.atlas.as_ref().map_or(0, |a| a.version())
    }
}

impl world::Host for State {
    fn raycast(&mut self, distance: f32) -> Option<Hit> {
        let max = distance.clamp(0.0, RAYCAST_MAX);
        self.snapshot
            .view_hit
            .as_ref()
            .filter(|(d, _)| *d <= max)
            .map(|(_, hit)| hit.clone())
    }
    fn run_commands(&mut self, commands: Vec<String>) {
        let queued: usize = self
            .out
            .iter()
            .map(|o| match o {
                Output::Commands { commands, .. } => commands.len(),
                _ => 0,
            })
            .sum();
        let room = COMMANDS_PER_CALL.saturating_sub(queued);
        if commands.len() > room {
            log::warn!(
                "[mod {}] over {COMMANDS_PER_CALL} commands in one call; the rest dropped",
                self.id
            );
        }
        let commands: Vec<String> = commands.into_iter().take(room).collect();
        if !commands.is_empty() {
            let id = self.id.clone();
            self.out.push(Output::Commands { id, commands });
        }
    }
    fn edit_blocks(&mut self, edit: BlockEdit) {
        if edit.runs.len() > EDIT_RUNS
            || edit.palette.len() > EDIT_PALETTE
            || edit.filters.len() > EDIT_PALETTE
        {
            log::warn!(
                "[mod {}] edit-blocks over {EDIT_RUNS} runs or {EDIT_PALETTE} palette entries or filters; left out",
                self.id
            );
            return;
        }
        let palette = edit.palette.len();
        let filters = edit.filters.len();
        if let Some(bad) = edit
            .runs
            .iter()
            .find(|r| r.block as usize >= palette || r.only.is_some_and(|f| f as usize >= filters))
        {
            log::warn!(
                "[mod {}] edit-blocks: a run at {} {} {} names palette entry {} or filter {:?}, past the end; left out",
                self.id,
                bad.x,
                bad.y,
                bad.z,
                bad.block,
                bad.only
            );
            return;
        }
        if !edit.runs.is_empty() {
            let id = self.id.clone();
            self.out.push(Output::Edit { id, edit });
        }
    }
    fn surface_height(&mut self, tag: u32, columns: Vec<(i32, i32)>, heightmap: Heightmap) {
        if columns.len() > SURFACE_COLUMNS {
            log::warn!(
                "[mod {}] surface-height over {SURFACE_COLUMNS} columns; left out",
                self.id
            );
            return;
        }
        let id = self.id.clone();
        self.out.push(Output::Surface {
            id,
            tag,
            columns,
            heightmap,
        });
    }
    fn poll_surface_heights(&mut self) -> Vec<SurfaceHeights> {
        std::mem::take(&mut self.surface)
    }
    fn read_columns(
        &mut self,
        tag: u32,
        columns: Vec<(i32, i32)>,
        heightmap: Heightmap,
        below: u32,
        above: u32,
    ) {
        self.read_column_states(tag, columns, heightmap, below, above, Vec::new());
    }
    fn read_column_states(
        &mut self,
        tag: u32,
        columns: Vec<(i32, i32)>,
        heightmap: Heightmap,
        below: u32,
        above: u32,
        states: Vec<String>,
    ) {
        let per = u64::from(below) + u64::from(above);
        if columns.len() > COLUMNS_MAX
            || per > u64::from(COLUMN_BLOCKS)
            || columns.len() as u64 * per > COLUMNS_BLOCKS_MAX as u64
        {
            log::warn!(
                "[mod {}] read-columns over {COLUMNS_MAX} columns, {COLUMN_BLOCKS} blocks a column or \
                 {COLUMNS_BLOCKS_MAX} blocks; left out",
                self.id
            );
            return;
        }
        if states.len() > COLUMN_STATES || states.iter().any(|s| s.len() > COLUMN_STATE_CHARS) {
            log::warn!(
                "[mod {}] read-column-states over {COLUMN_STATES} blocks to name with their properties, or one \
                 over {COLUMN_STATE_CHARS} characters; left out",
                self.id
            );
            return;
        }
        let id = self.id.clone();
        self.out.push(Output::Columns {
            id,
            tag,
            columns,
            heightmap,
            below,
            above,
            states,
        });
    }
    fn poll_columns(&mut self) -> Vec<ColumnBlocks> {
        std::mem::take(&mut self.columns)
    }
    fn push_player(&mut self, x: f32, y: f32, z: f32) {
        if x.is_finite() && y.is_finite() && z.is_finite() {
            self.out.push(Output::Push {
                velocity: [x.clamp(-4.0, 4.0), y.clamp(-4.0, 4.0), z.clamp(-4.0, 4.0)],
            });
        }
    }
    fn carry_player(&mut self, x: f32, y: f32, z: f32, turn: f32) -> bool {
        if !(x.is_finite() && y.is_finite() && z.is_finite()) {
            return false;
        }
        self.out.retain(|o| !matches!(o, Output::Carry { .. }));
        self.out.push(Output::Carry {
            delta: [x.clamp(-4.0, 4.0), y.clamp(-4.0, 4.0), z.clamp(-4.0, 4.0)],
            turn: if turn.is_finite() { turn.clamp(-6.0, 6.0) } else { 0.0 },
        });
        self.snapshot.carried
    }
    fn shift_player(&mut self, x: f64, y: f64, z: f64) -> bool {
        if !(x.is_finite() && y.is_finite() && z.is_finite()) || !self.snapshot.shiftable {
            return false;
        }
        self.out.push(Output::Shift {
            delta: [x, y, z].map(|c| c.clamp(-MAX_VIEW_OFFSET, MAX_VIEW_OFFSET)),
        });
        true
    }
    fn set_flying_speed(&mut self, speed: Option<f32>) {
        self.flying_speed = speed
            .filter(|s| s.is_finite())
            .map(|s| s.clamp(0.0, FLYING_SPEED_MAX));
    }
    fn play_sound(&mut self, event: String, at: Option<(f64, f64, f64)>, volume: f32, pitch: f32) {
        let sounds = self
            .out
            .iter()
            .filter(|o| matches!(o, Output::Sound { .. }))
            .count();
        if sounds < SOUNDS_PER_CALL {
            self.out.push(Output::Sound {
                event: clip(event),
                at: at.map(|(x, y, z)| [x, y, z]),
                volume: if volume.is_finite() {
                    volume.clamp(0.0, 16.0)
                } else {
                    1.0
                },
                pitch: if pitch.is_finite() {
                    pitch.clamp(0.0, 4.0)
                } else {
                    1.0
                },
            });
        }
    }
}

/// A storage key: one path segment of `[a-z0-9_.-]{1,64}`, not `.` or `..`.
/// No `/`, so a key can never leave the mod's own directory.
fn storage_key_ok(key: &str) -> bool {
    let chars_ok = (1..=64).contains(&key.len())
        && key
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b));
    chars_ok && key != "." && key != ".."
}
