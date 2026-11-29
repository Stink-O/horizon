//! Horizon mods in the game (`docs/mods.md`): loading the ones turned on,
//! their tick, frame, chat and command hooks, their HUD panels and what
//! they print. With no mod on, `horizon_mods::Mods` holds no engine and
//! every hook here returns after one check.
//!
//! Code mods run only in builds with the `mods` feature (release builds):
//! without it the game links no wasmtime, and every hook does nothing.
//! Content mods (`content_root`) load in every build.
use super::Game;
use horizon_client::{
    command::{Dispatcher, vanilla},
    extras_hud::Corners,
    hud::HudBatch,
    mod_list,
};
use std::{path::PathBuf, time::Duration};
use winit::{event::MouseButton, keyboard::KeyCode};
#[cfg(feature = "mods")]
mod shapes;
#[cfg(feature = "mods")]
use {
    super::{ItemStack, Screen},
    horizon_client::{
        extras::Corner,
        extras_hud,
        hud::rgba,
        keybinds,
        mod_list::Installed,
        text::{self, Text},
    },
    horizon_mods::{
        Click, Clock, HeldItem, Hit, InputEvent, ItemUse, Mods, Output, Player, Snapshot,
        Status, Typed,
    },
    std::time::Instant,
};

#[derive(Default)]
pub(super) struct ModsState {
    #[cfg(feature = "mods")]
    mods: Mods,
    /// `--dev-mod PATH`: always on, reloaded when rebuilt.
    pub(super) dev: Vec<PathBuf>,
    /// When dev mods were last checked for a rebuild.
    #[cfg(feature = "mods")]
    checked: Option<Instant>,
    /// When to bring back a mod that stopped while running.
    #[cfg(feature = "mods")]
    restart_at: Option<Instant>,
    /// The chat's command tree while a running mod owns commands.
    #[cfg(feature = "mods")]
    tree: Option<Dispatcher>,
    /// The server's tree (single player's own included) plus the running mods' commands, while a mod owns any: the
    /// chat parses and completes with the server's tree once it has one, so the mods' commands go into it too.
    #[cfg(feature = "mods")]
    served: Option<Dispatcher>,
    /// The mod whose screen is open (`Screen::Mod`).
    #[cfg(feature = "mods")]
    pub(super) screen: Option<String>,
    /// The font's printable ASCII and Latin-1 have been given to `ui.text-width`.
    #[cfg(feature = "mods")]
    font_filled: bool,
    /// The mod claiming the item in use (`Game.using`), for its `use-stop`.
    #[cfg(feature = "mods")]
    pub(super) using: Option<String>,
    /// The flying speed the mods wanted last tick (`world.set-flying-speed`), and the tick it was last sent to the
    /// world.
    #[cfg(feature = "mods")]
    flying: Option<f32>,
    #[cfg(feature = "mods")]
    flying_sent: Option<u64>,
    /// The carry a mod asked for this tick (`world.carry-player`: the move, and the turn of the view in degrees),
    /// whether the last one asked for held the player (they broke free, or none was asked: `refused` false), what
    /// the carry keeps from tick to tick, and the turn of the view while it holds (degrees a tick, spread over the
    /// frames).
    pub(super) carry: Option<([f32; 3], f32)>,
    pub(super) carry_refused: bool,
    pub(super) carry_state: horizon_client::motion::CarryState,
    pub(super) carry_turn: f32,
    /// Answers to the mods' `world.surface-height` queries, read on the world's thread, for their next tick.
    #[cfg(feature = "mods")]
    surface: std::sync::Arc<std::sync::Mutex<Vec<(String, horizon_mods::SurfaceHeights)>>>,
    /// Answers to the mods' `world.read-columns` queries, read on the world's thread, for their next tick.
    #[cfg(feature = "mods")]
    columns: std::sync::Arc<std::sync::Mutex<Vec<(String, horizon_mods::ColumnBlocks)>>>,
    /// The dimension the mods last saw the player in: in another, their view offsets go (`render.set-view-offset`).
    #[cfg(feature = "mods")]
    dimension: Option<super::Dim>,
    /// The resources the mods' `atlas` calls were last answered from, and how many times they changed.
    #[cfg(feature = "mods")]
    atlas: Option<(std::sync::Arc<horizon_client::streaming::WorkerContext>, u64)>,
}
impl ModsState {
    /// The local player's tick, as both the game's own tick (`Game::tick`) and a connected one (single player's
    /// included: `tick_remote_level`) make it: carried by a mod's carry (`world.carry-player`) if one was asked and
    /// holds them (`MotionWorld::carry_step`), else their own motion; the answer for the mod's next call and the turn
    /// of the view the frames draw while it holds.
    pub(super) fn player_tick(
        &mut self,
        motion: &mut horizon_client::motion::MotionWorld<'_, '_, '_>,
        keys: horizon_client::sprint::Keys,
    ) -> horizon_client::Result<()> {
        let carry = self.carry.take();
        let delta = carry.map(|([x, y, z], _)| {
            horizon_core::geometry::Vec3::new(f64::from(x), f64::from(y), f64::from(z))
        });
        let held = motion.carry_step(keys, delta, &mut self.carry_state)?;
        self.carry_refused = carry.is_some() && !held;
        self.carry_turn = carry.filter(|_| held).map_or(0.0, |(_, turn)| turn);
        if !held {
            motion.controlled_simulation_tick(keys)?;
        }
        Ok(())
    }
    /// The chat's tree on a server: `server`'s, plus the running mods' commands when a mod owns any.
    pub(super) fn over_server<'a>(&'a self, server: &'a Dispatcher) -> &'a Dispatcher {
        #[cfg(feature = "mods")]
        if let Some(tree) = &self.served {
            return tree;
        }
        server
    }
    /// The chat's command tree: vanilla's, plus the running mods' commands.
    pub(super) fn dispatcher(&self) -> &Dispatcher {
        #[cfg(feature = "mods")]
        if let Some(tree) = &self.tree {
            return tree;
        }
        vanilla::game_dispatcher()
    }
    /// Whether a mod runs: the chat keeps its lines for them.
    pub(super) fn running(&self) -> bool {
        #[cfg(feature = "mods")]
        if self.mods.is_running() {
            return true;
        }
        false
    }
    /// Whether a mod draws a HUD panel.
    pub(super) fn has_panels(&self) -> bool {
        #[cfg(feature = "mods")]
        if self.mods.panels().next().is_some() {
            return true;
        }
        false
    }
}
/// How often dev mods are checked for a rebuild.
#[cfg(feature = "mods")]
const RELOAD_CHECK: Duration = Duration::from_secs(1);

/// A vanilla command name: mods may not take it.
#[cfg(feature = "mods")]
fn vanilla_command(name: &str) -> bool {
    let d = vanilla::game_dispatcher();
    d.nodes[0]
        .children
        .iter()
        .any(|&c| d.nodes[c].name() == name)
}

/// `root` with the content mods that are on layered over it
/// (docs/modpacks.md): their blocks, items, data and assets. Read once at
/// start, before the resources load; a mod whose content is refused is left
/// out here and its row on the Mods page says why.
pub(super) fn content_root(
    root: &std::path::Path,
    enabled: &std::collections::BTreeSet<String>,
    dev: &[std::path::PathBuf],
) -> std::path::PathBuf {
    use horizon_client::mod_content::{self, ContentMod};
    use horizon_mods::{Capability, Content, Package};
    let here = std::env::current_dir().unwrap_or_default();
    let mut paths = horizon_mods::find(&here.join(mod_list::DIR));
    paths.retain(|p| !dev.contains(p));
    paths.extend(dev.iter().cloned());
    let mut mods: Vec<ContentMod> = Vec::new();
    for path in &paths {
        let Ok(package) = Package::read(path) else {
            continue;
        };
        let m = &package.manifest;
        let on = enabled.contains(&m.id) || dev.contains(path);
        if !on
            || !m.capabilities.contains(&Capability::Registries)
            || mods.iter().any(|c| c.id == m.id)
        {
            continue;
        }
        let content = Content::read(path, m).and_then(|content| {
            // The first of two mods owning one namespace stays on.
            let own = (m.id.as_str(), content.namespaces.as_slice());
            match mods
                .iter()
                .find_map(|c| horizon_mods::content::clash((&c.id, &c.content.namespaces), own))
            {
                Some(e) => Err(e),
                None => Ok(content),
            }
        });
        match content {
            Ok(content) => mods.push(ContentMod {
                id: m.id.clone(),
                content,
            }),
            Err(e) => log::warn!("Horizon: mod {} content not loaded: {e}", m.id),
        }
    }
    match mod_content::resource_root(root, &mods, &here.join(".horizon-cache")) {
        Ok(out) => {
            if out != root {
                log::info!(
                    "Horizon: content from {} mod(s) in {}",
                    mods.len(),
                    out.display()
                );
            }
            out
        }
        Err(e) => {
            log::warn!("Horizon: content mods not loaded: {e}");
            root.to_owned()
        }
    }
}

/// A build without the `mods` feature: no mod runs.
#[cfg(not(feature = "mods"))]
impl Game<'_> {
    /// Says why the installed and dev mods don't run.
    pub(super) fn start_mods(&mut self) {
        let dir = Self::options_path().with_file_name(mod_list::DIR);
        let found = horizon_mods::find(&dir).len() + self.mods.dev.len();
        if found > 0 {
            log::warn!(
                "Horizon: {found} mod(s) not started: this build has no mod runtime (build with --features mods)"
            );
        }
    }
    pub(super) fn sync_mods(&mut self) {}
    pub(super) fn tick_mods(&mut self) {}
    pub(super) fn mods_frame(&mut self, _elapsed: Duration) {}
    pub(super) fn carry_look(&mut self, _seconds: f32) {}
    pub(super) fn mod_command(&mut self, _command: &str) -> bool {
        false
    }
    pub(super) fn mods_chat(&mut self, _line: &str) {}
    pub(super) fn draw_mod_panels(&self, _batch: &mut HudBatch, _corners: &mut Corners) {}
    pub(super) fn mod_post_pass(&self) -> Option<super::ModPostPass> {
        None
    }
    pub(super) fn mod_world_warp(&self) -> Option<super::ModWorldWarp> {
        None
    }
    pub(super) fn mod_world_hold(&self) -> bool {
        false
    }
    pub(super) fn mod_world_hold_within(&self) -> &[(f64, f64, f64)] {
        &[]
    }
    pub(super) fn mod_hand_tint(&self) -> Option<[f32; 3]> {
        None
    }
    pub(super) fn mod_view_offset(&self) -> Option<[f64; 3]> {
        None
    }
    pub(super) fn mods_left_world(&mut self) {}
    pub(super) fn mod_use_start(&mut self) -> bool {
        false
    }
    pub(super) fn mod_use_tick(&mut self, _slot: usize, _ticks: u32, _released: bool) -> bool {
        false
    }
    pub(super) fn mods_key(&mut self, _key: KeyCode, _pressed: bool, _repeat: bool) {}
    pub(super) fn close_mod_screen(&mut self) {}
    pub(super) fn mod_screen_click(&mut self, _button: MouseButton) {}
    pub(super) fn mod_screen_key(&mut self, _key: KeyCode, _text: Option<&str>, _repeat: bool) {}
    pub(super) fn mod_screen_type(&mut self, _text: &str) {}
    pub(super) fn draw_mod_screen(&self, _batch: &mut HudBatch) {}
    pub(super) fn draw_mod_overlays(&self, _batch: &mut HudBatch) {}
    pub(super) fn draw_mod_lingers(&self, _batch: &mut HudBatch) {}
    pub(super) fn mod_backdrop_blur(&self) -> f32 {
        0.0
    }
    pub(super) fn mod_linger_blur(&self) -> f32 {
        0.0
    }
    pub(super) fn mod_screen_scroll(&mut self, _notches: f32) {}
}

#[cfg(feature = "mods")]
impl Game<'_> {
    /// A running mod's post pass (capability `render`): its source, the source's version, its parameters and its
    /// data (with the data's version).
    pub(super) fn mod_post_pass(&self) -> Option<super::ModPostPass> {
        self.mods
            .mods
            .post()
            .map(|p| (p.source, p.version, p.params, p.data, p.atlas, p.history))
    }
    /// A running mod's world warp, while it has it on.
    pub(super) fn mod_world_warp(&self) -> Option<super::ModWorldWarp> {
        self.mods.mods.warp().map(|w| (w.source, w.version, w.params, w.anchor, w.copies, w.radius, w.data))
    }
    /// Whether a running mod holds the world as it is drawn.
    pub(super) fn mod_world_hold(&self) -> bool {
        self.mods.mods.world_hold()
    }
    /// The circles it keeps that hold to: none, all of the world.
    pub(super) fn mod_world_hold_within(&self) -> &[(f64, f64, f64)] {
        self.mods.mods.world_hold_within()
    }
    /// A running mod's tint of the first-person hand and held item (`render.set-hand-tint`), while in a world.
    pub(super) fn mod_hand_tint(&self) -> Option<[f32; 3]> {
        self.player.as_ref()?;
        self.mods.mods.hand_tint()
    }
    /// A running mod's view offset (`render.set-view-offset`): how far from the player's eye the world is drawn, while
    /// in a world.
    pub(super) fn mod_view_offset(&self) -> Option<[f64; 3]> {
        self.player.as_ref()?;
        self.mods.mods.view_offset()
    }
    /// The player left the world: what the mods set for it that would outlast it goes.
    pub(super) fn mods_left_world(&mut self) {
        self.mods.mods.clear_hand_tints();
        self.mods.mods.clear_warp_data();
        self.mods.mods.clear_view_offsets();
        self.mods.dimension = None;
    }
    /// Before each call into the mods: with no player, or in another dimension than they last saw, the view offsets
    /// they set go.
    fn mods_follow_dimension(&mut self) {
        let now = self.player.as_ref().map(|_| self.dim);
        if self.mods.dimension != now {
            if self.mods.dimension.is_some() {
                self.mods.mods.clear_view_offsets();
            }
            self.mods.dimension = now;
        }
    }
    /// `world.shift-player`: the window's player moved at once, the position the frames interpolate from with them, so
    /// no frame draws them sliding; velocity, fall distance and flight as they were. Single player's server thread
    /// is told first, on the connection the move that follows goes on, so it takes that move as the small one it is.
    fn shift_local_player(&mut self, delta: [f64; 3]) {
        let Some(p) = self.player.as_mut() else {
            return;
        };
        if p.spectator || self.riding.is_some() {
            return;
        }
        horizon_client::player_sync::shift(&mut p.position, &mut self.previous_position, delta);
        if self.integrated.is_some() {
            self.send(horizon_protocol::packets::play::Serverbound::CustomPayload(
                horizon_protocol::packets::configuration::CustomPayload {
                    channel: horizon_client::player_sync::SHIFT_CHANNEL.into(),
                    data: horizon_client::player_sync::shift_payload(delta),
                },
            ));
        }
    }
    /// Reads `horizon-mods/` and the dev mods, and starts the ones turned on.
    pub(super) fn start_mods(&mut self) {
        let dir = Self::options_path().with_file_name(mod_list::DIR);
        let atlas = self.mod_atlas();
        let dev = &self.mods.dev;
        let mut paths = horizon_mods::find(&dir);
        paths.retain(|p| !dev.contains(p));
        paths.extend(dev.iter().cloned());
        // A dev mod is on whatever the list says.
        let dev_ids: Vec<String> = dev
            .iter()
            .filter_map(|p| horizon_mods::Package::read(p).ok())
            .map(|p| p.manifest.id)
            .collect();
        let enabled = &self.settings.mods.enabled;
        let on = |id: &str| enabled.contains(id) || dev_ids.iter().any(|d| d == id);
        let mods = Mods::load_with_atlas(&paths, on, vanilla_command, atlas);
        self.mods.mods = mods;
        self.list_mods();
        self.sync_mod_commands();
        self.show_mod_output();
    }
    /// The Mods page's rows, from what loaded.
    fn list_mods(&mut self) {
        let dev = &self.mods.dev;
        self.settings.mods.installed = self
            .mods
            .mods
            .entries()
            .iter()
            .map(|e| {
                let file = e.path.file_name().unwrap_or_default().to_string_lossy();
                let problem = match &e.status {
                    Status::Failed(reason) => Some(format!("Stopped: {reason}")),
                    _ => None,
                };
                let Some(m) = &e.manifest else {
                    return Installed {
                        id: String::new(),
                        title: file.into_owned(),
                        description: String::new(),
                        problem,
                        dev: false,
                    };
                };
                // What it may do first: the row cuts long descriptions.
                let may: Vec<&str> = m.capabilities.iter().map(|c| c.describe()).collect();
                let may = if may.is_empty() {
                    "Asks for nothing.".to_owned()
                } else {
                    format!("May {}.", may.join(", "))
                };
                Installed {
                    id: m.id.clone(),
                    title: format!("{} {}", m.name, m.version),
                    description: format!("{may} {}", m.description).trim().to_owned(),
                    problem,
                    dev: dev.contains(&e.path),
                }
            })
            .collect();
    }
    /// The chat's tree after the running mods changed.
    fn sync_mod_commands(&mut self) {
        let mut names = self.mods.mods.commands().peekable();
        self.mods.tree = names
            .peek()
            .is_some()
            .then(|| vanilla::game_dispatcher().with_mod_commands(names));
        self.sync_served_commands();
    }
    /// The server's tree with the running mods' commands added, after either changed.
    pub(super) fn sync_served_commands(&mut self) {
        let server = self.remote.as_ref().and_then(|r| r.commands.as_ref());
        let mut names = self.mods.mods.commands().peekable();
        self.mods.served = match server {
            Some(tree) if names.peek().is_some() => Some(tree.with_mod_commands(names)),
            _ => None,
        };
    }
    /// After the options changed: restart the mods if the list of the ones
    /// turned on did.
    pub(super) fn sync_mods(&mut self) {
        let running: Vec<&str> = self
            .mods
            .mods
            .entries()
            .iter()
            .filter(|e| e.status != Status::Off)
            .filter_map(|e| Some(e.manifest.as_ref()?.id.as_str()))
            .collect();
        let wanted: Vec<&str> = self
            .settings
            .mods
            .installed
            .iter()
            .enumerate()
            .filter(|&(i, _)| self.settings.mods.is_on(i))
            .map(|(_, m)| m.id.as_str())
            .collect();
        if running != wanted {
            self.start_mods();
        }
    }
    /// What mods read this tick.
    /// Past the resident chunks: the view walked across the distant terrain's ground heights (`lod::Lod::ground`),
    /// a block at a time, so a mod can aim as far as Horizon draws. Columns in loaded chunks are left to `clip_ray`,
    /// which has already missed them.
    fn lod_ray(
        &self,
        eye: [f64; 3],
        dir: [f64; 3],
        reach: f64,
    ) -> Option<([i32; 3], [f64; 3], horizon_world::registry::BlockStateId)> {
        let lod = self.lod.as_ref()?;
        let mut t = 0.0;
        while t <= reach {
            let p = [
                eye[0] + dir[0] * t,
                eye[1] + dir[1] * t,
                eye[2] + dir[2] * t,
            ];
            let (x, z) = (p[0].floor() as i32, p[2].floor() as i32);
            if !self.world.loaded(x, z)
                && let Some((height, state)) = lod.ground(x, z)
                && p[1] <= f64::from(height)
            {
                return Some(([x, height - 1, z], [p[0], f64::from(height), p[2]], state));
            }
            t += 1.0;
        }
        None
    }
    fn mod_snapshot(&self) -> Snapshot {
        let player = self.player.as_ref().map(|p| Player {
            x: p.position.x,
            y: p.position.y,
            z: p.position.z,
            yaw: self.yaw,
            pitch: self.pitch,
            health: p.health.health(),
            food: p.health.food.food.max(0) as u32,
            dimension: self.dim.id().to_owned(),
        });
        let clock = player.is_some().then(|| Clock {
            game_time: self.world.game_time.max(0) as u64,
            day_time: self.world.day_time.max(0) as u64,
        });
        let held = player.as_ref().and(self.mod_held(self.selected));
        let view_hit = player.as_ref().and_then(|_| {
            let eye = self.eye_position()?;
            let dir = super::view_vector(self.yaw, self.pitch);
            let reach = f64::from(horizon_mods::RAYCAST_MAX);
            let (pos, point, state) = match self.clip_ray(eye, dir, reach) {
                Some(hit) => (
                    hit.pos,
                    hit.point,
                    self.world.block(hit.pos[0], hit.pos[1], hit.pos[2]),
                ),
                None => self.lod_ray(eye, dir, reach)?,
            };
            let distance = (0..3)
                .map(|i| (point[i] - eye[i]).powi(2))
                .sum::<f64>()
                .sqrt();
            Some((
                distance as f32,
                Hit {
                    block_x: pos[0],
                    block_y: pos[1],
                    block_z: pos[2],
                    x: point[0],
                    y: point[1],
                    z: point[2],
                    block: self.res.facts().get(state).name.to_string(),
                },
            ))
        });
        Snapshot {
            player,
            clock,
            held,
            view_hit,
            carried: !self.mods.carry_refused,
            flying: self.player.as_ref().is_some_and(|p| p.flying || p.spectator),
            shiftable: self.player.as_ref().is_some_and(|p| !p.spectator) && self.riding.is_none(),
        }
    }
    /// The stack in inventory slot `slot` as mods see it.
    fn mod_held(&self, slot: usize) -> Option<HeldItem> {
        let stack = self.stack_in(slot)?;
        let extra = stack.extra.as_deref();
        Some(HeldItem {
            id: stack.item.to_string(),
            count: stack.count,
            slot: slot as u32,
            custom_name: extra.and_then(|e| e.custom_name.clone()),
            custom_data: extra
                .and_then(|e| e.other("minecraft:custom_data"))
                .map(horizon_client::snbt::to_snbt),
        })
    }
    /// A game tick.
    /// Where the block textures are, for the mods' `atlas` calls: from the pack's resources in use, a new answer
    /// (and version) when they change.
    fn mod_atlas(&mut self) -> Option<std::sync::Arc<dyn horizon_mods::AtlasLookup>> {
        let context = &self.pack.context;
        let version = match &self.mods.atlas {
            Some((c, v)) if std::sync::Arc::ptr_eq(c, context) => *v,
            Some((_, v)) => v + 1,
            None => 1,
        };
        self.mods.atlas = Some((context.clone(), version));
        Some(std::sync::Arc::new(atlas::GameAtlas {
            context: context.clone(),
            version,
        }))
    }
    pub(super) fn tick_mods(&mut self) {
        if self.mods.mods.is_running()
            && !self
                .mods
                .atlas
                .as_ref()
                .is_some_and(|(c, _)| std::sync::Arc::ptr_eq(c, &self.pack.context))
        {
            // (the resources loaded anew: a resource pack turned on or off)
            let atlas = self.mod_atlas();
            self.mods.mods.set_atlas(atlas);
        }
        if self.mods.mods.is_running() {
            // (the world's answers to their height queries since the last tick)
            let answers = self
                .mods
                .surface
                .lock()
                .map(|mut a| std::mem::take(&mut *a))
                .unwrap_or_default();
            for (id, answer) in answers {
                self.mods.mods.push_surface(&id, answer);
            }
            let answers = self
                .mods
                .columns
                .lock()
                .map(|mut a| std::mem::take(&mut *a))
                .unwrap_or_default();
            for (id, answer) in answers {
                self.mods.mods.push_columns(&id, answer);
            }
            self.mods_follow_dimension();
            let snapshot = self.mod_snapshot();
            self.mods.mods.set_snapshot(snapshot);
            self.sync_mod_gui();
            self.sync_mod_view();
            let ticks = self.ticks;
            horizon_client::spans::time("tick_mods", || self.mods.mods.tick(ticks));
            self.show_mod_output();
        }
        // (also once the mod that wanted one has stopped)
        self.sync_mod_flying_speed();
    }
    /// `world.set-flying-speed`: sent to the world when the player's differs from what a mod wants (the mod set a
    /// new one, or a new world came with vanilla's), at most once a second while the world's answer is on its way;
    /// vanilla's again once no mod wants one. A spectator keeps the scroll wheel's.
    fn sync_mod_flying_speed(&mut self) {
        const VANILLA: f32 = 0.05;
        let want = self.mods.mods.flying_speed();
        let was = std::mem::replace(&mut self.mods.flying, want);
        if want.is_none() && was.is_none() {
            return;
        }
        let Some(player) = self.player.as_ref() else {
            return;
        };
        let speed = match want {
            Some(_) if player.spectator => return,
            Some(speed) => speed,
            None => VANILLA,
        };
        let changed = want != was;
        let waiting = self.mods.flying_sent.is_some_and(|t| self.ticks < t + 20);
        if !changed && (player.flying_speed == speed || waiting) {
            return;
        }
        self.mods.flying_sent = Some(self.ticks);
        // Single player's player is its server thread's: the speed goes in its abilities there, which the window's
        // player takes from the abilities packet, as a respawn or a game mode change later does.
        if let Some(server) = &self.integrated {
            server.execute(move |g| g.owner_flying_speed(speed));
        } else if self.remote.is_some() {
            if changed {
                log::warn!("a mod's flying speed ignored: the world is on a remote server");
            }
        } else if let Some(player) = self.player.as_mut() {
            player.flying_speed = speed;
        }
    }
    /// A mod's carry turns the view (`world.carry-player`'s `turn`, degrees a tick), spread over the frames so it
    /// turns smoothly; a long frame (a hitch) turns it no more than a tenth of a second's worth.
    pub(super) fn carry_look(&mut self, seconds: f32) {
        let turn = self.mods.carry_turn;
        if turn != 0.0 && self.screen == Screen::Playing && self.player.is_some() {
            self.yaw += turn * seconds.min(0.1) * 20.0;
        }
    }
    /// Once per frame: the frame hook, and dev mods' rebuilds.
    pub(super) fn mods_frame(&mut self, elapsed: Duration) {
        if !self.mods.dev.is_empty()
            && self
                .mods
                .checked
                .is_none_or(|t| t.elapsed() >= RELOAD_CHECK)
        {
            self.mods.checked = Some(Instant::now());
            if self.mods.mods.reload_changed(vanilla_command) {
                self.list_mods();
                self.sync_mod_commands();
                self.system_message(Text::literal("Mods reloaded").with_color(text::GRAY));
            }
        }
        if self.mods.restart_at.is_some_and(|t| Instant::now() >= t) {
            self.mods.restart_at = None;
            for name in self.mods.mods.restart_stopped(vanilla_command) {
                self.system_message(Text::literal(format!("Mod {name} restarted")).with_color(text::GRAY));
            }
            self.list_mods();
            self.sync_mod_commands();
        }
        if !self.mods.mods.is_running() {
            return;
        }
        // (which of the pass and the warp a mod gave are built by now: `render.post-ready`, `render.warp-ready`)
        if let Some(r) = self.renderer.as_ref() {
            let (post, warp) = self.mods.mods.render_asked();
            let post = post.filter(|&(version, atlas, history)| r.mod_post_ready(version, atlas, history));
            let warp = warp.filter(|&version| r.mod_warp_ready(version));
            self.mods.mods.set_render_built(post.map(|(version, ..)| version), warp);
        }
        let cursor = (self.screen == Screen::Mod).then(|| {
            let size = self
                .renderer
                .as_ref()
                .map_or([1, 1], |r| [r.config.width, r.config.height]);
            let b = HudBatch::new(size);
            (
                self.cursor.0 - b.width / 2.0,
                self.cursor.1 - b.height / 2.0,
            )
        });
        self.mods.mods.set_cursor(cursor);
        self.sync_mod_gui();
        self.sync_mod_view();
        self.mods_follow_dimension();
        self.mods.mods.frame(elapsed.as_secs_f32());
        self.show_mod_output();
    }
    /// `/command` typed in chat: true when a mod owns it.
    pub(super) fn mod_command(&mut self, command: &str) -> bool {
        if !self.mods.mods.is_running() {
            return false;
        }
        // The command may follow a teleport in the same tick.
        let snapshot = self.mod_snapshot();
        self.mods.mods.set_snapshot(snapshot);
        if !self.mods.mods.command(command) {
            return false;
        }
        self.show_mod_output();
        true
    }
    /// A chat line the player received.
    pub(super) fn mods_chat(&mut self, line: &str) {
        self.mods.mods.chat(line);
        self.show_mod_output();
    }
    /// Chat lines, command feedback and stopped mods, into the chat; the
    /// screens, commands and sounds mods asked for.
    fn show_mod_output(&mut self) {
        for output in self.mods.mods.drain() {
            let line = match output {
                Output::Screen { id, open: true } => {
                    self.open_mod_screen(id);
                    continue;
                }
                Output::Screen { id, open: false } => {
                    if self.mods.screen.as_deref() == Some(id.as_str()) {
                        self.mods.screen = None;
                        if self.screen == Screen::Mod {
                            self.screen = Screen::Playing;
                            self.capture(true);
                        }
                    }
                    continue;
                }
                Output::Keys => {
                    self.sync_mod_keys();
                    continue;
                }
                Output::Commands { id, commands } => {
                    self.run_mod_commands(&id, commands);
                    continue;
                }
                Output::Edit { id, edit } => {
                    self.run_mod_edit(&id, edit);
                    continue;
                }
                Output::Surface {
                    id,
                    tag,
                    columns,
                    heightmap,
                } => {
                    self.run_mod_surface(id, tag, columns, heightmap);
                    continue;
                }
                Output::Columns {
                    id,
                    tag,
                    columns,
                    heightmap,
                    below,
                    above,
                    states,
                } => {
                    self.run_mod_columns(id, tag, columns, heightmap, (below, above), states);
                    continue;
                }
                Output::Sound {
                    event,
                    at,
                    volume,
                    pitch,
                } => {
                    self.audio.play(&event, at, volume, pitch);
                    continue;
                }
                Output::Shake { strength, seconds } => {
                    let now = self.ticks as f64 / 20.0;
                    self.camera_shake.add(now, strength, seconds);
                    continue;
                }
                // (the window's player moves itself, as vanilla's client does: an explosion's knockback is added
                // to its motion here too)
                // (a carry: the player's move this tick, made in the player's own tick: `Game::tick`)
                Output::Carry { delta, turn } => {
                    self.mods.carry = Some((delta, turn));
                    continue;
                }
                // (a shift: at once, before the next frame is drawn)
                Output::Shift { delta } => {
                    self.shift_local_player(delta);
                    continue;
                }
                // (a push while a carry holds them is its throw: what they are let go with, `carry_step`)
                Output::Push { velocity: [x, y, z] } if self.mods.carry_state.holding() => {
                    self.mods.carry_state.push(horizon_core::geometry::Vec3::new(f64::from(x), f64::from(y), f64::from(z)));
                    continue;
                }
                Output::Push { velocity: [x, y, z] } => {
                    if let Some(p) = self.player.as_mut()
                        && !p.spectator
                    {
                        p.velocity = horizon_core::geometry::Vec3::new(p.velocity.x + f64::from(x), p.velocity.y + f64::from(y), p.velocity.z + f64::from(z));
                        if y > 0.0 {
                            p.ground.on_ground = false;
                        }
                    }
                    continue;
                }
                Output::Chat { name, text } => {
                    let mut line = Text::literal(format!("[{name}] ")).with_color(text::GRAY);
                    line.push(Text::literal(text));
                    line
                }
                Output::Feedback { text, error: false } => Text::literal(text),
                Output::Feedback { text, error: true } => Text::literal(text).with_color(text::RED),
                Output::Stopped { name, reason } => {
                    self.list_mods();
                    self.sync_mod_commands();
                    self.mods.restart_at = Some(Instant::now() + Duration::from_secs(1));
                    Text::literal(format!("Mod {name} stopped: {reason}. Restarting it.")).with_color(text::RED)
                }
            };
            // Not through system_message: a mod must not hear its own lines.
            let focused = self.screen == Screen::Chat;
            self.ui
                .chat
                .add(&self.gui.atlas, line, None, self.ticks, focused);
        }
    }
    /// The mods' HUD panels, stacked with the extras in their corners.
    pub(super) fn draw_mod_panels(&self, batch: &mut HudBatch, corners: &mut Corners) {
        for panel in self.mods.mods.panels() {
            let corner = match panel.corner {
                horizon_mods::Corner::TopLeft => Corner::TopLeft,
                horizon_mods::Corner::TopRight => Corner::TopRight,
                horizon_mods::Corner::BottomLeft => Corner::BottomLeft,
                horizon_mods::Corner::BottomRight => Corner::BottomRight,
            };
            // F3 takes the top left, as it does from the extras.
            if self.debug && corner == Corner::TopLeft {
                continue;
            }
            let lines: Vec<(&str, u32)> = panel
                .lines
                .iter()
                .map(|l| (l.text.as_str(), l.color))
                .collect();
            extras_hud::draw_lines(batch, &self.gui.atlas, corners, corner, &lines);
        }
    }
}

#[cfg(feature = "mods")]
impl Game<'_> {
    // ---- capability `input` ------------------------------------------------

    /// `use_hand`: a right-click with an item a mod claims starts its use for
    /// that mod and nothing else happens. True when a mod took it.
    pub(super) fn mod_use_start(&mut self) -> bool {
        if !self.mods.mods.is_running() || self.guest_use.is_some() || self.using.is_some() {
            return false;
        }
        let slot = self.held_slot();
        let Some(item) = self.mod_held(slot) else {
            return false;
        };
        let Some(id) = self.mods.mods.claimant(&item.id).map(str::to_owned) else {
            return false;
        };
        self.using = Some((slot, 0));
        self.mods
            .mods
            .push_event(&id, InputEvent::UseStart(ItemUse { item, ticks: 0 }));
        self.mods.using = Some(id);
        true
    }
    /// `tick_used_item` for a claimed item: counts the ticks held and ends
    /// the use when the button comes up. True when the item in use is one.
    pub(super) fn mod_use_tick(&mut self, slot: usize, ticks: u32, released: bool) -> bool {
        let Some(id) = self.mods.using.clone() else {
            return false;
        };
        let still_claimed = self
            .stack_in(slot)
            .is_some_and(|s| self.mods.mods.claimant(&s.item) == Some(id.as_str()));
        if released || !still_claimed {
            if let Some(item) = self.mod_held(slot) {
                self.mods
                    .mods
                    .push_event(&id, InputEvent::UseStop(ItemUse { item, ticks }));
            }
            self.mods.using = None;
            self.using = None;
        } else {
            self.using = Some((slot, ticks + 1));
        }
        true
    }
    /// The running mods' keybinds into Controls (`key.<mod id>.<name>`).
    fn sync_mod_keys(&mut self) {
        for k in self.mods.mods.keys() {
            let name = format!("key.{}.{}", k.mod_id, k.name);
            self.settings
                .keys
                .register_mod_key(&name, &k.label, &k.mod_name, &k.key);
        }
    }
    /// A key went down or up: the mods' binds on it (as the player bound
    /// them in Controls), while playing.
    pub(super) fn mods_key(&mut self, key: KeyCode, pressed: bool, repeat: bool) {
        if repeat
            || !self.mods.mods.is_running()
            || self.screen != Screen::Playing
            || self.title.is_some()
        {
            return;
        }
        let Some(pressed_name) = keybinds::key_name(key) else {
            return;
        };
        for k in self.mods.mods.keys() {
            let name = format!("key.{}.{}", k.mod_id, k.name);
            if self.settings.keys.get(&name) != pressed_name {
                continue;
            }
            let event = if pressed {
                InputEvent::KeyDown(k.name)
            } else {
                InputEvent::KeyUp(k.name)
            };
            self.mods.mods.push_event(&k.mod_id, event);
        }
    }

    // ---- capability `ui` ---------------------------------------------------

    fn open_mod_screen(&mut self, id: String) {
        if self.screen != Screen::Playing && self.screen != Screen::Mod {
            // Another screen is up: the mod's opens later, if it asks again.
            self.mods.mods.screen_closed(&id);
            return;
        }
        if self.screen == Screen::Mod
            && let Some(other) = self.mods.screen.replace(id.clone())
            && other != id
        {
            self.mods.mods.screen_closed(&other);
        }
        self.mods.screen = Some(id);
        if self.screen != Screen::Mod {
            self.screen = Screen::Mod;
            self.keys.clear();
            self.left = false;
            self.right = false;
            self.mining = None;
            self.capture(false);
        }
    }
    /// Escape on a mod's screen.
    pub(super) fn close_mod_screen(&mut self) {
        if let Some(id) = self.mods.screen.take() {
            self.mods.mods.screen_closed(&id);
        }
        self.screen = Screen::Playing;
        self.capture(true);
    }
    pub(super) fn mod_screen_click(&mut self, button: MouseButton) {
        let Some(id) = self.mods.screen.clone() else {
            return;
        };
        let size = self
            .renderer
            .as_ref()
            .map_or([1, 1], |r| [r.config.width, r.config.height]);
        let b = HudBatch::new(size);
        let button = match button {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
            _ => return,
        };
        let click = Click {
            x: self.cursor.0 - b.width / 2.0,
            y: self.cursor.1 - b.height / 2.0,
            button,
        };
        self.mods
            .mods
            .push_event(&id, InputEvent::ScreenClick(click));
    }
    /// A key pressed on a mod's screen (repeats too): the characters it types, or its name when it types none
    /// (`input.poll-typed`). Escape stays the game's: it closes the screen. A press that is no repeat is also the
    /// mod's own keybinds on that key, as the player bound them in Controls (`input.poll-screen-keys`): while its
    /// screen is open the mod gets no `key-down`.
    pub(super) fn mod_screen_key(&mut self, key: KeyCode, text: Option<&str>, repeat: bool) {
        if self.screen != Screen::Mod || key == KeyCode::Escape {
            return;
        }
        let Some(id) = self.mods.screen.clone() else {
            return;
        };
        if !repeat && let Some(pressed) = keybinds::key_name(key) {
            for k in self.mods.mods.keys() {
                if k.mod_id == id
                    && self.settings.keys.get(&format!("key.{}.{}", k.mod_id, k.name)) == pressed
                {
                    self.mods.mods.push_screen_key(&id, &k.name);
                }
            }
        }
        // Backspace, Enter and Tab type control characters: those are keys.
        let text: String = text
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let typed = if !text.is_empty() {
            Typed::Text(text)
        } else if let Some(name) = keybinds::key_name(key) {
            Typed::Key(name.to_owned())
        } else {
            return;
        };
        self.mods.mods.push_typed(&id, typed);
    }
    /// `horizon-ctl type` on a mod's screen: the text as typed.
    pub(super) fn mod_screen_type(&mut self, text: &str) {
        if let Some(id) = self.mods.screen.clone()
            && !text.is_empty()
        {
            self.mods.mods.push_typed(&id, Typed::Text(text.to_owned()));
        }
    }
    pub(super) fn draw_mod_screen(&self, batch: &mut HudBatch) {
        let Some(id) = self.mods.screen.as_deref() else {
            return;
        };
        let Some(shapes) = self.mods.mods.screen(id) else {
            return;
        };
        // `ui.backdrop`: the world darkened under the screen, over its blur (`Game::menu_blur`).
        let (_blur, dim) = self.mods.mods.backdrop(id);
        if dim > 0.0 {
            let a = (dim * 255.0).round() as u8;
            batch.fill(&self.gui.atlas, 0.0, 0.0, batch.width, batch.height, rgba(0, 0, 0, a));
        }
        self.draw_mod_shapes(batch, shapes);
    }
    /// How much of the menu blur the open mod screen's backdrop asks for (`ui.backdrop`), 0 to 1.
    pub(super) fn mod_backdrop_blur(&self) -> f32 {
        self.mods.screen.as_deref().map_or(0.0, |id| self.mods.mods.backdrop(id).0)
    }
    /// How much of the menu blur the mods' lingering screens ask for while playing (`ui.linger`), 0 to 1: the most
    /// any asks. 0 with none, which is nearly always.
    pub(super) fn mod_linger_blur(&self) -> f32 {
        self.mods.mods.lingers().map(|(_, _, blur, _)| blur).fold(0.0, f32::max)
    }
    /// The mods' lingering screens (`ui.linger`), drawn while playing where a screen is: over the world and the HUD
    /// (blurred by `Game::menu_blur`), each over its own dim.
    pub(super) fn draw_mod_lingers(&self, batch: &mut HudBatch) {
        for (_, shapes, _, dim) in self.mods.mods.lingers() {
            if dim > 0.0 {
                let a = (dim * 255.0).round() as u8;
                batch.fill(&self.gui.atlas, 0.0, 0.0, batch.width, batch.height, rgba(0, 0, 0, a));
            }
            self.draw_mod_shapes(batch, shapes);
        }
    }
    /// The mods' overlays (`ui.overlay`), drawn with the HUD while playing.
    pub(super) fn draw_mod_overlays(&self, batch: &mut HudBatch) {
        for (_, shapes) in self.mods.mods.overlays() {
            self.draw_mod_shapes(batch, shapes);
        }
    }
    fn draw_mod_shapes(&self, batch: &mut HudBatch, shapes: &[horizon_mods::Shape]) {
        let (cx, cy) = (batch.width / 2.0, batch.height / 2.0);
        shapes::draw(batch, &self.gui.atlas, shapes, cx, cy, |batch, item, model, x, y, scale| {
            let mut stack = ItemStack::new(item, 1);
            if !model.is_empty() {
                let mut data = horizon_client::item_data::StackData::default();
                data.set_other(
                    "minecraft:item_model",
                    Some(horizon_world::nbt::Tag::String(model.into())),
                );
                stack.extra = Some(Box::new(data));
            }
            let start = batch.vertices.len();
            self.draw_item_model(batch, &stack, x, y);
            if (scale - 1.0).abs() > 1e-3 {
                batch.scale_since(start, x, y, scale, scale);
            }
        });
    }
    /// The scroll wheel on a mod's screen (`input.poll-scroll`), notches away from the player.
    pub(super) fn mod_screen_scroll(&mut self, notches: f32) {
        if let Some(id) = self.mods.screen.clone() {
            self.mods.mods.push_scroll(&id, notches);
        }
    }
    /// What `ui.metrics` and `ui.text-width` answer from: the GUI's size and scale, and the font's advances (the
    /// printable ASCII and Latin-1 at once, any other character a mod measured after it asked).
    fn sync_mod_gui(&mut self) {
        let size = self
            .renderer
            .as_ref()
            .map_or([1, 1], |r| [r.config.width, r.config.height]);
        let b = HudBatch::new(size);
        self.mods.mods.set_gui_metrics(b.width, b.height, b.scale);
        let font = self.mods.mods.gui_font();
        let atlas_font = &self.gui.atlas.font;
        if !self.mods.font_filled {
            self.mods.font_filled = true;
            for c in (' '..='~').chain('\u{a0}'..='\u{ff}') {
                font.set(c, atlas_font.glyph(c).advance);
            }
        }
        for c in font.wanted() {
            font.set(c, atlas_font.glyph(c).advance);
        }
    }
    /// What `render.distances` answers from: the render distance as this world is drawn (a server that sends
    /// less included), and the far terrain's distance when this world has far terrain (0 otherwise). Nothing while
    /// no world is drawn.
    fn sync_mod_view(&mut self) {
        let (near, far) = match &self.player {
            Some(_) => (
                self.streaming.radius.max(0) as u32,
                if self.lod.is_some() { self.lod_distance() } else { 0 },
            ),
            None => (0, 0),
        };
        self.mods.mods.set_view_distances(near, far);
    }

    // ---- capability `world` ------------------------------------------------

    /// `world.run-commands`: at operator level, silently, in order.
    fn run_mod_commands(&mut self, id: &str, commands: Vec<String>) {
        // Single player's world is its server thread's: they run there, as the world's owner, in order, while the
        // window goes on drawing (waiting for them would hold up the frame for as long as the server works).
        if let Some(server) = &self.integrated {
            server.execute(move |g| g.owner_commands_silently(&commands));
            return;
        }
        if self.remote.is_some() {
            log::warn!("[mod {id}] run-commands ignored: the world is on a remote server");
            return;
        }
        self.run_commands_silently(&commands);
    }
    /// `world.edit-blocks`: made where the commands run, in order with them.
    fn run_mod_edit(&mut self, id: &str, edit: horizon_mods::BlockEdit) {
        if let Some(server) = &self.integrated {
            let id = id.to_owned();
            server.execute(move |g| g.owner_edit_blocks(&id, &edit));
            return;
        }
        if self.remote.is_some() {
            log::warn!("[mod {id}] edit-blocks ignored: the world is on a remote server");
            return;
        }
        self.edit_blocks_logged(id, &edit);
    }
    /// `world.surface-height`: read where the edits are made, in order with them, the answer queued for the mod's
    /// next tick.
    fn run_mod_surface(
        &mut self,
        id: String,
        tag: u32,
        columns: Vec<(i32, i32)>,
        heightmap: horizon_mods::Heightmap,
    ) {
        let answers = self.mods.surface.clone();
        let answer = move |heights: Vec<Option<i32>>| {
            if let Ok(mut a) = answers.lock() {
                a.push((id, horizon_mods::SurfaceHeights { tag, heights }));
            }
        };
        if let Some(server) = &self.integrated {
            server.execute(move |g| {
                let heights = g.in_owner_level(|g| g.surface_heights_timed(&columns, heightmap));
                answer(heights);
            });
            return;
        }
        if self.remote.is_some() {
            answer(vec![None; columns.len()]);
            return;
        }
        answer(self.surface_heights_timed(&columns, heightmap));
    }
    /// `world.read-columns`: read where the edits are made, in order with them, the answer queued for the mod's next
    /// tick.
    fn run_mod_columns(
        &mut self,
        id: String,
        tag: u32,
        columns: Vec<(i32, i32)>,
        heightmap: horizon_mods::Heightmap,
        span: (u32, u32),
        states: Vec<String>,
    ) {
        let answers = self.mods.columns.clone();
        let answer = move |mut blocks: horizon_mods::ColumnBlocks| {
            blocks.tag = tag;
            if let Ok(mut a) = answers.lock() {
                a.push((id, blocks));
            }
        };
        if let Some(server) = &self.integrated {
            server.execute(move |g| {
                let blocks =
                    g.in_owner_level(|g| g.read_columns_timed(&columns, heightmap, span, &states));
                answer(blocks);
            });
            return;
        }
        if self.remote.is_some() {
            answer(horizon_mods::ColumnBlocks {
                tag,
                palette: Vec::new(),
                bases: vec![None; columns.len()],
                blocks: vec![0; columns.len() * (span.0 + span.1) as usize],
                tints: vec![0; columns.len() * 3],
            });
            return;
        }
        answer(self.read_columns_timed(&columns, heightmap, span, &states));
    }
    /// A mod's column read, its time logged with `HORIZON_SPIKES` as an edit's is.
    pub(super) fn read_columns_timed(
        &self,
        columns: &[(i32, i32)],
        heightmap: horizon_mods::Heightmap,
        (below, above): (u32, u32),
        states: &[String],
    ) -> horizon_mods::ColumnBlocks {
        let started = std::time::Instant::now();
        let out = horizon_client::spans::time("mod_read_columns", || {
            self.read_columns(columns, heightmap, below, above, states)
        });
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        if self.options.spikes.is_some_and(|threshold| ms > threshold) {
            log::info!(
                "Horizon: slow mod column read {ms:.1} ms ({} columns)",
                columns.len()
            );
        }
        out
    }
    /// A mod's height query, its time logged with `HORIZON_SPIKES` as an edit's is.
    pub(super) fn surface_heights_timed(
        &self,
        columns: &[(i32, i32)],
        heightmap: horizon_mods::Heightmap,
    ) -> Vec<Option<i32>> {
        let started = std::time::Instant::now();
        let out = horizon_client::spans::time("mod_surface_height", || {
            self.surface_heights(columns, heightmap)
        });
        let ms = started.elapsed().as_secs_f32() * 1000.0;
        if self.options.spikes.is_some_and(|threshold| ms > threshold) {
            log::info!(
                "Horizon: slow mod height query {ms:.1} ms ({} columns)",
                columns.len()
            );
        }
        out
    }
    /// An edit, its time logged with `HORIZON_SPIKES` as the commands' is, its errors as the mod's.
    pub(super) fn edit_blocks_logged(&mut self, id: &str, edit: &horizon_mods::BlockEdit) {
        let started = std::time::Instant::now();
        match horizon_client::spans::time("mod_edit_blocks", || self.edit_blocks(edit)) {
            Ok(changed) => {
                let ms = started.elapsed().as_secs_f32() * 1000.0;
                if self.options.spikes.is_some_and(|threshold| ms > threshold) {
                    log::info!(
                        "Horizon: slow mod block edit {ms:.1} ms ({} runs, {changed} blocks)",
                        edit.runs.len()
                    );
                }
            }
            Err(e) => log::warn!("[mod {id}] edit-blocks left out: {e}"),
        }
    }
    pub(super) fn run_commands_silently(&mut self, commands: &[String]) {
        // Its own command budget: a mod's batch is not the tick's functions.
        let saved = std::mem::take(&mut self.exec);
        self.as_console(|g| {
            for line in commands {
                let source = super::commands::execute::Source {
                    silent: true,
                    ..g.player_source()
                };
                g.exec = Default::default();
                let result = horizon_client::spans::time(command_span(line), || {
                    g.execute_line(line.trim_start_matches('/'), source)
                });
                if let Err(e) = result {
                    log::debug!("mod command {line:?} failed: {e:?}");
                }
            }
        });
        self.exec = saved;
    }
}

/// The span a mod's command is timed under (`HORIZON_SPIKES`): what it runs, through any `execute ... run`.
#[cfg(feature = "mods")]
fn command_span(line: &str) -> &'static str {
    let run = line
        .rsplit(" run ")
        .next()
        .unwrap_or(line)
        .trim_start_matches('/');
    match run.split_whitespace().next().unwrap_or("") {
        "fill" => "mod_fill",
        "setblock" => "mod_setblock",
        "summon" => "mod_summon",
        "particle" => "mod_particle",
        "playsound" => "mod_playsound",
        "kill" => "mod_kill",
        _ => "mod_other",
    }
}

/// Capability `atlas`'s answers, from the game's resources (`horizon_client::block_sprites`).
#[cfg(feature = "mods")]
mod atlas {
    use horizon_client::{
        block_sprites::{self, Lookup, SpriteRef},
        mesher::TintSource,
        streaming::WorkerContext,
    };
    use horizon_mods::{BlockFaces, Sprite, SpriteFace, Tint};
    use std::sync::Arc;

    pub(super) struct GameAtlas {
        pub context: Arc<WorkerContext>,
        pub version: u64,
    }

    fn sprite(s: SpriteRef) -> Sprite {
        Sprite {
            array: s.array,
            layer: s.layer,
            animated: s.animated,
            cutout: s.cutout,
        }
    }

    /// As the WIT gives it (`atlas.block-faces`).
    pub(super) fn faces(b: block_sprites::BlockSprites) -> BlockFaces {
        BlockFaces {
            sides: b
                .sides
                .into_iter()
                .map(|side| {
                    side.into_iter()
                        .map(|f| SpriteFace {
                            sprite: sprite(f.sprite),
                            rect: f.rect.into(),
                            inset: f.inset,
                            uv: f.uv.into(),
                            tint: match f.tint {
                                None => Tint::None,
                                Some(TintSource::Grass) => Tint::Grass,
                                Some(TintSource::Foliage) => Tint::Foliage,
                                Some(TintSource::DryFoliage) => Tint::DryFoliage,
                                Some(TintSource::Water) => Tint::Water,
                                Some(TintSource::Fixed(c)) => Tint::Fixed(c),
                            },
                            translucent: f.translucent,
                        })
                        .collect()
                })
                .collect(),
            particle: b.particle.map(sprite),
            cube: b.cube,
        }
    }

    impl horizon_mods::AtlasLookup for GameAtlas {
        fn block(&self, name: &str) -> Option<BlockFaces> {
            Lookup::of(&self.context).block(name).map(faces)
        }
        fn texture(&self, name: &str) -> Option<Sprite> {
            Lookup::of(&self.context).texture(name).map(sprite)
        }
        fn version(&self) -> u64 {
            self.version
        }
    }
}

#[cfg(test)]
mod carry_tests {
    use super::ModsState;
    use horizon_client::{
        assets::Assets,
        motion::{MotionResources, MotionWorld, PlayerMotion},
        sprint::Keys,
        world::World,
    };
    use horizon_core::geometry::{Aabb, Vec3};

    /// The player's tick both the game's own tick and a connected one (single player's: `tick_remote_level`) make:
    /// a mod's carry moves them, answers held, turns the view while it holds; held sneak breaks free; none asked lets
    /// go gently and their own motion runs again.
    #[test]
    fn the_players_tick_takes_a_mods_carry_on_either_path() {
        let root = std::env::var_os("HORIZON_TEST_RESOURCES")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../.local/horizon-client")
                    .join(horizon_core::VANILLA_VERSION)
            });
        if !root.join("movement-properties.nbt").exists() {
            eprintln!("skipped the carry: prepared resources unavailable");
            return;
        }
        let assets = Assets::load(&root).unwrap();
        let render = assets.reload(&root).unwrap();
        let binding = horizon_client::collisions::load(&root, assets.registry).unwrap();
        let resources = MotionResources::load(&root, &assets).unwrap();
        let mut scene = World::test_scene(&assets, &render, 1).unwrap();
        let entities: [Aabb; 0] = [];
        let mut player = PlayerMotion::new(&resources, Vec3::new(12.0, 120.0, 12.0)).unwrap();
        player.may_fly = true;
        player.flying = true;
        let mut mods = ModsState::default();
        let mut tick = |mods: &mut ModsState, player: &mut PlayerMotion, keys: Keys| {
            let mut motion = MotionWorld {
                entities: &entities,
                player,
                scene: &mut scene,
                assets: &assets,
                collision_binding: &binding,
                resources: &resources,
            };
            mods.player_tick(&mut motion, keys).unwrap();
        };
        for n in 0..10 {
            mods.carry = Some(([1.0, 0.5, 0.0], 1.5));
            tick(&mut mods, &mut player, Keys::default());
            assert!(mods.carry.is_none() && !mods.carry_refused && mods.carry_turn == 1.5, "tick {n}");
            assert!(!player.flying);
        }
        assert!((player.position.x - 22.0).abs() < 1e-6 && (player.position.y - 125.0).abs() < 1e-6);
        // (no carry asked: let go gently, back into creative flight, their own motion: the view no longer turned)
        tick(&mut mods, &mut player, Keys::default());
        assert!(!mods.carry_refused && mods.carry_turn == 0.0 && player.flying);
        assert!(player.velocity.x.abs() < 0.5, "{:?}", player.velocity);
        // (picked up again; sneak held half a second breaks free: refused, the view left alone)
        let sneak = Keys { shift: true, ..Default::default() };
        for n in 0..10 {
            mods.carry = Some(([1.0, 0.0, 0.0], 1.5));
            tick(&mut mods, &mut player, sneak);
            assert_eq!(mods.carry_refused, n == 9, "tick {n}");
        }
        assert!(mods.carry_turn == 0.0 && player.flying);
        // (thrown: a push while it holds them, then no carry: let go with exactly that, out of flight)
        mods.carry = None;
        tick(&mut mods, &mut player, Keys::default());
        mods.carry = Some(([0.5, 0.5, 0.0], 0.0));
        tick(&mut mods, &mut player, Keys::default());
        assert!(mods.carry_state.holding());
        mods.carry_state.push(Vec3::new(2.5, 1.2, 0.0));
        tick(&mut mods, &mut player, Keys::default());
        assert!(!player.flying && !mods.carry_refused);
        // (their own motion ran from the throw: moved by it, then air drag and gravity)
        assert!(player.velocity.x > 2.0 && player.velocity.y > 1.0 && player.velocity.y < 1.2, "{:?}", player.velocity);
    }
}
