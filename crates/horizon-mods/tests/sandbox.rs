//! Loads real mods built with the SDK: the coords-hud example and a guest
//! that misbehaves on command. Needs `rustup target add wasm32-unknown-unknown`.
use horizon_mods::{
    ATLAS_NAMES, AtlasLookup, BlockFaces, COLUMN_BLOCKS, COLUMNS_BLOCKS_MAX, Clock, ColumnBlocks,
    Corner, FLYING_SPEED_MAX, Heightmap, Mods, Output, POST_DATA_WORDS, Package, Player, Snapshot,
    Sprite, SpriteFace, Status, SurfaceHeights, Tint, Typed, manifest::componentize,
};
use horizon_mods::{Align, Draw, Shape, label_size};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Arc, OnceLock},
    time::Instant,
};

const GUEST_MANIFEST: &str = r#"
id = "test_guest"
name = "Test Guest"
version = "0.1.0"
api = "0.1"
capabilities = ["chat", "storage", "input", "ui", "render", "world", "atlas"]
"#;

/// Builds both mods once and writes their `.hmod` files; returns the folder.
fn mods_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let target = root.join("target/mods-test");
        let status = Command::new(env!("CARGO"))
            .current_dir(&root)
            .args(["build", "--release", "--target", "wasm32-unknown-unknown"])
            .args([
                "-p",
                "coords-hud",
                "-p",
                "horizon-mods-test-guest",
                "--target-dir",
            ])
            .arg(&target)
            .status()
            .expect("cargo runs");
        assert!(
            status.success(),
            "building the test mods needs `rustup target add wasm32-unknown-unknown`"
        );
        let built = target.join("wasm32-unknown-unknown/release");
        let dir = target.join("mods");
        std::fs::create_dir_all(&dir).unwrap();
        let example = root.join("crates/horizon-mod-sdk/examples/coords-hud/horizon-mod.toml");
        let mods = [
            ("coords_hud", std::fs::read_to_string(example).unwrap()),
            ("horizon_mods_test_guest", GUEST_MANIFEST.to_string()),
        ];
        for (name, manifest) in mods {
            let core = std::fs::read(built.join(format!("{name}.wasm"))).unwrap();
            let hmod = Package::write(&manifest, &componentize(&core).unwrap()).unwrap();
            std::fs::write(dir.join(format!("{name}.hmod")), hmod).unwrap();
        }
        dir
    })
}

fn load(name: &str) -> Mods {
    Mods::load(&[mods_dir().join(name)], |_| true, |c| c == "give")
}

fn player() -> Snapshot {
    Snapshot {
        player: Some(Player {
            x: 12.5,
            y: 64.0,
            z: -3.25,
            yaw: 180.0,
            pitch: 0.0,
            health: 20.0,
            food: 20,
            dimension: "minecraft:overworld".into(),
        }),
        clock: Some(Clock {
            game_time: 100,
            day_time: 24000 + 6000,
        }),
        ..Default::default()
    }
}

#[test]
fn coords_hud_draws_and_answers() {
    let mut mods = load("coords_hud.hmod");
    assert_eq!(mods.entries()[0].status, Status::Running);
    assert_eq!(mods.commands().collect::<Vec<_>>(), ["where", "coords"]);
    mods.set_snapshot(player());
    mods.tick(1);
    let panel = mods.panels().next().expect("a panel after a tick");
    assert_eq!(panel.corner, Corner::TopLeft);
    let lines: Vec<&str> = panel.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(
        lines,
        [
            "XYZ 12.5 / 64.0 / -3.2",
            "Facing North (-Z)",
            "Day 2, 12:00"
        ]
    );

    assert!(mods.command("where"));
    let chat = Output::Chat {
        name: "Coordinates HUD".into(),
        text: "12, 64, -4 in minecraft:overworld".into(),
    };
    assert_eq!(mods.drain(), [chat]);
    assert!(mods.command("coords"));
    mods.tick(2);
    assert_eq!(mods.panels().count(), 0);
    let hidden = Output::Feedback {
        text: "Coordinates panel hidden".into(),
        error: false,
    };
    assert_eq!(mods.drain(), [hidden]);
    assert!(!mods.command("gamemode creative"));
}

#[test]
fn off_mods_cost_nothing() {
    let mods = Mods::load(&[mods_dir().join("coords_hud.hmod")], |_| false, |_| false);
    assert_eq!(mods.entries()[0].status, Status::Off);
    assert!(!mods.is_running());
    assert_eq!(mods.commands().count(), 0);
}

#[test]
fn undeclared_capabilities_are_refused() {
    let dir = mods_dir().join("undeclared");
    std::fs::create_dir_all(&dir).unwrap();
    let wasm = Package::read(&mods_dir().join("horizon_mods_test_guest.hmod"))
        .unwrap()
        .wasm
        .expect("the guest has code");
    let manifest = GUEST_MANIFEST.replace("\"chat\", ", "");
    std::fs::write(dir.join("horizon-mod.toml"), manifest).unwrap();
    std::fs::write(dir.join("mod.wasm"), wasm).unwrap();
    let mods = Mods::load(&[dir], |_| true, |_| false);
    let refused = Status::Failed("uses capability chat, missing from horizon-mod.toml".into());
    assert_eq!(mods.entries()[0].status, refused);
}

#[test]
fn flying_speed_is_kept_clamped_and_reset() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert_eq!(mods.flying_speed(), None);
    mods.command("fly 0.5");
    assert_eq!(mods.flying_speed(), Some(0.5));
    // Kept across calls until changed.
    mods.tick(1);
    assert_eq!(mods.flying_speed(), Some(0.5));
    mods.command("fly 9999");
    assert_eq!(mods.flying_speed(), Some(FLYING_SPEED_MAX));
    mods.command("fly -3");
    assert_eq!(mods.flying_speed(), Some(0.0));
    mods.command("fly NaN");
    assert_eq!(mods.flying_speed(), None);
    mods.command("fly 1");
    mods.command("fly none");
    assert_eq!(mods.flying_speed(), None);
    // A stopped mod wants none.
    mods.command("fly 2");
    mods.command("panic");
    assert_eq!(mods.flying_speed(), None);
}

#[test]
fn typing_reaches_only_an_open_screen() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    let typed = |mods: &mut Mods| {
        mods.drain();
        mods.command("typed");
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    // No screen: nothing is kept.
    mods.push_typed(id, Typed::Text("lost".into()));
    assert_eq!(typed(&mut mods).as_deref(), Some(""));
    mods.command("screen");
    mods.push_typed(id, Typed::Text("12".into()));
    mods.push_typed(id, Typed::Key("key.keyboard.enter".into()));
    assert_eq!(
        typed(&mut mods).as_deref(),
        Some("text 12, key key.keyboard.enter")
    );
    // Taken once; what is left when the screen closes is dropped.
    assert_eq!(typed(&mut mods).as_deref(), Some(""));
    mods.push_typed(id, Typed::Text("3".into()));
    mods.screen_closed(id);
    assert_eq!(typed(&mut mods).as_deref(), Some(""));
}

#[test]
fn paint_opens_a_screen_of_shapes_with_a_backdrop() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    mods.drain();
    mods.command("paint");
    assert!(mods.drain().contains(&Output::Screen { id: id.into(), open: true }));
    let shapes = mods.screen(id).expect("open");
    assert_eq!(shapes.len(), 7);
    assert!(matches!(shapes[0], Shape::Basic(Draw::Fill(_))));
    assert!(matches!(&shapes[2], Shape::Line((points, _, true)) if points.len() == 3 && points[1].y == 3.25));
    assert!(matches!(&shapes[6], Shape::Label((text, _, style)) if text == "Uplink" && style.align == Align::Center));
    assert_eq!(mods.backdrop(id), (0.5, 0.25));
    // `show` is kept as basic shapes, and the backdrop stays; closing clears it.
    mods.command("screen");
    assert_eq!(mods.screen(id).map(<[Shape]>::len), Some(0));
    assert_eq!(mods.backdrop(id), (0.5, 0.25));
    mods.screen_closed(id);
    assert_eq!(mods.backdrop(id), (0.0, 0.0));
}

#[test]
fn an_overlay_is_kept_until_replaced() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert_eq!(mods.overlays().count(), 0);
    mods.command("overlay");
    let overlays: Vec<_> = mods.overlays().map(|(id, s)| (id.to_string(), s.len())).collect();
    assert_eq!(overlays, [("test_guest".to_string(), 2)]);
    // No screen opens for it.
    assert!(!mods.drain().iter().any(|o| matches!(o, Output::Screen { .. })));
    mods.command("overlay off");
    assert_eq!(mods.overlays().count(), 0);
}

/// A mod's own keybinds pressed on its screen (`input.poll-screen-keys`): kept only for an open screen, taken once,
/// dropped as the screen closes (by the player or by the mod).
#[test]
fn a_screens_own_keys_reach_only_an_open_screen() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    let keys = |mods: &mut Mods| {
        mods.drain();
        mods.command("keys");
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    mods.push_screen_key(id, "lost");
    assert_eq!(keys(&mut mods).as_deref(), Some(""));
    mods.command("screen");
    mods.push_screen_key(id, "wheel");
    mods.push_screen_key(id, "other");
    assert_eq!(keys(&mut mods).as_deref(), Some("wheel, other"));
    assert_eq!(keys(&mut mods).as_deref(), Some(""));
    mods.push_screen_key(id, "wheel");
    mods.screen_closed(id);
    assert_eq!(keys(&mut mods).as_deref(), Some(""));
    // The mod closing its own screen drops them too.
    mods.command("screen");
    mods.push_screen_key(id, "wheel");
    mods.command("close");
    mods.command("paint");
    mods.push_screen_key(id, "other");
    assert_eq!(keys(&mut mods).as_deref(), Some("other"));
}

/// `ui.linger`: a closed screen's leaving over the game needs no screen, and ends by itself: dropped once the mod has
/// not given it for `LINGER_SECS` of frames (a mod that gives it every frame keeps it through any frame, however
/// long), by an empty one, as the mod's screen opens, and with a mod that stops.
#[test]
fn a_lingering_screen_ends_by_itself() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    let lingers = |mods: &Mods| -> Vec<(String, usize, f32, f32)> {
        mods.lingers().map(|(id, s, blur, dim)| (id.to_string(), s.len(), blur, dim)).collect()
    };
    let one = vec![(id.to_string(), 2, 0.5, 0.25)];
    assert!(lingers(&mods).is_empty());
    mods.drain();
    mods.command("linger");
    assert_eq!(lingers(&mods), one);
    assert!(!mods.drain().iter().any(|o| matches!(o, Output::Screen { .. })), "no screen opens for it");
    // Not given again: it lasts a quarter of a second of frames, no longer.
    mods.frame(0.1);
    mods.frame(0.1);
    assert_eq!(lingers(&mods), one);
    mods.frame(0.1);
    assert!(lingers(&mods).is_empty(), "left up by a mod that stopped giving it");
    // Given every frame: kept, through a frame longer than that too.
    mods.command("linger hold");
    for seconds in [0.016, 1.0, 0.3, f32::NAN, 0.016] {
        mods.frame(seconds);
        assert_eq!(lingers(&mods), one);
    }
    mods.command("linger off");
    assert!(lingers(&mods).is_empty(), "an empty one removes it");
    // The mod's screen opening drops it at once.
    mods.command("linger");
    mods.command("screen");
    assert!(lingers(&mods).is_empty(), "left under the open screen");
    mods.screen_closed(id);
    // So does the mod stopping: nothing is left over the game.
    mods.command("linger hold");
    assert_eq!(lingers(&mods), one);
    mods.command("panic");
    assert!(lingers(&mods).is_empty(), "left up by a mod that stopped");
}

#[test]
fn scrolling_reaches_only_an_open_screen() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    let scroll = |mods: &mut Mods| {
        mods.drain();
        mods.command("scroll");
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    mods.push_scroll(id, 1.0);
    assert_eq!(scroll(&mut mods).as_deref(), Some("0"));
    mods.command("screen");
    mods.push_scroll(id, 1.0);
    mods.push_scroll(id, 0.5);
    mods.push_scroll(id, f32::NAN);
    assert_eq!(scroll(&mut mods).as_deref(), Some("1.5"));
    assert_eq!(scroll(&mut mods).as_deref(), Some("0"));
    mods.push_scroll(id, -2.0);
    mods.screen_closed(id);
    assert_eq!(scroll(&mut mods).as_deref(), Some("0"));
}

#[test]
fn text_width_answers_for_the_size_drawn() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let measure = |mods: &mut Mods, args: &str| {
        mods.drain();
        mods.command(&format!("measure {args}"));
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    let font = mods.gui_font();
    font.set('a', 6.0);
    font.set('i', 2.0);
    mods.set_gui_metrics(640.0, 360.0, 3.0);
    // 1.5 GUI pixels a font pixel at scale 3 is 4.5 screen pixels: drawn at 5, 5/3 GUI pixels.
    assert_eq!(measure(&mut mods, "1.5 aai").as_deref(), Some(&*format!("{} 640 360 3", 14.0f32 * (5.0f32 / 3.0))));
    assert_eq!(measure(&mut mods, "1 §lai").as_deref(), Some("10 640 360 3"));
    // Never under a screen pixel a font pixel.
    assert_eq!(measure(&mut mods, "0.01 i").as_deref(), Some(&*format!("{} 640 360 3", 2.0f32 * (1.0f32 / 3.0))));
    // A character the game has not given counts as a guess, and is asked for.
    assert_eq!(measure(&mut mods, "1 z").as_deref(), Some("6 640 360 3"));
    assert_eq!(font.wanted(), ['z']);
    assert_eq!(label_size(2.2, 2.0), 2.0);
}

#[test]
fn surface_heights_are_asked_and_answered() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    let chat = |mods: &mut Mods| {
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    // The query goes out in order with the mod's other world calls, its columns as given.
    mods.drain();
    mods.command("surface 7");
    let asked: Vec<Output> = mods.drain();
    assert_eq!(
        asked,
        [Output::Surface {
            id: id.into(),
            tag: 7,
            columns: vec![(1, 2), (-3, 40)],
            heightmap: Heightmap::MotionBlockingNoLeaves,
        }]
    );
    // Nothing comes back until the game answers; then the answer, once, with its tag.
    mods.command("heights");
    assert_eq!(chat(&mut mods).as_deref(), Some(""));
    mods.push_surface(
        id,
        SurfaceHeights {
            tag: 7,
            heights: vec![Some(64), None],
        },
    );
    mods.push_surface(
        id,
        SurfaceHeights {
            tag: 8,
            heights: vec![Some(-60), Some(320)],
        },
    );
    mods.command("heights");
    assert_eq!(chat(&mut mods).as_deref(), Some("7: 64 none, 8: -60 320"));
    mods.command("heights");
    assert_eq!(chat(&mut mods).as_deref(), Some(""));
    // A mod that has stopped is given none.
    mods.command("panic");
    mods.push_surface(
        id,
        SurfaceHeights {
            tag: 9,
            heights: vec![],
        },
    );
}

#[test]
fn columns_are_asked_answered_and_capped() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let id = "test_guest";
    let chat = |mods: &mut Mods| {
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    mods.drain();
    // The query goes out as asked, in order with the mod's other world calls.
    mods.command("columns 3 2 1 2");
    assert_eq!(
        mods.drain(),
        [Output::Columns {
            id: id.into(),
            tag: 3,
            columns: vec![(0, 0), (1, -1)],
            heightmap: Heightmap::MotionBlockingNoLeaves,
            below: 1,
            above: 2,
            states: Vec::new(),
        }]
    );
    // Nothing comes back until the game answers; then the answer, once, its blocks indexing its names.
    mods.command("blocks");
    assert_eq!(chat(&mut mods).as_deref(), Some(""));
    mods.push_columns(
        id,
        ColumnBlocks {
            tag: 3,
            palette: vec![
                "minecraft:stone".into(),
                "minecraft:air".into(),
                "minecraft:snow".into(),
            ],
            bases: vec![Some(70), None],
            blocks: vec![0, 2, 1, 1, 1, 1],
            tints: vec![0x91BD59, 0x77AB2F, 0x3F76E4, 0, 0, 0],
        },
    );
    mods.command("blocks");
    assert_eq!(
        chat(&mut mods).as_deref(),
        Some(
            "3: 70 none | minecraft:stone minecraft:snow minecraft:air minecraft:air minecraft:air minecraft:air | 91bd59 77ab2f 3f76e4 000000 000000 000000"
        )
    );
    mods.command("blocks");
    assert_eq!(chat(&mut mods).as_deref(), Some(""));
    // Over the caps (blocks a column, blocks in all): left out.
    mods.command(&format!("columns 4 1 {} 1", COLUMN_BLOCKS));
    assert!(
        mods.drain()
            .iter()
            .all(|o| !matches!(o, Output::Columns { .. }))
    );
    let n = COLUMNS_BLOCKS_MAX / 32 + 1;
    mods.command(&format!("columns 5 {n} 16 16"));
    assert!(
        mods.drain()
            .iter()
            .all(|o| !matches!(o, Output::Columns { .. }))
    );
    // At the caps: asked.
    mods.command(&format!("columns 6 {} 16 16", COLUMNS_BLOCKS_MAX / 32));
    assert!(
        mods.drain()
            .iter()
            .any(|o| matches!(o, Output::Columns { tag: 6, .. }))
    );
}

#[test]
fn post_data_is_kept_versioned_and_capped() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    mods.command("data 3");
    let (words, v1) = mods.post().unwrap().data.unwrap();
    assert_eq!(&words[..], &[0, 1, 2]);
    // The same words again: the same version (nothing to upload).
    mods.command("data 3");
    assert_eq!(mods.post().unwrap().data.unwrap().1, v1);
    mods.command("data 5");
    let (words, v2) = mods.post().unwrap().data.unwrap();
    assert_eq!(words.len(), 5);
    assert_ne!(v1, v2);
    // Over the cap: ignored, the last kept.
    mods.command(&format!("data {}", POST_DATA_WORDS + 1));
    assert_eq!(mods.post().unwrap().data.unwrap().1, v2);
    mods.command(&format!("data {POST_DATA_WORDS}"));
    assert_eq!(mods.post().unwrap().data.unwrap().0.len(), POST_DATA_WORDS);
}

#[test]
fn a_world_warp_is_held_while_on_with_its_copies_capped() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert!(mods.warp().is_none());
    mods.command("warp fn world_warp");
    let w = mods.warp().expect("the warp");
    assert_eq!((&*w.source, w.anchor, w.copies, w.radius), ("fn world_warp", [1.0, 2.0, 3.0], horizon_mods::MAX_WARP_COPIES, 50.0));
    mods.command("warp");
    assert!(mods.warp().is_none());
}

#[test]
fn a_hold_on_the_world_ends_with_the_mod_and_its_pass() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert!(!mods.world_hold());
    mods.command("hold on");
    assert!(mods.world_hold());
    mods.command("hold off");
    assert!(!mods.world_hold());
    mods.command("hold on");
    mods.command("clear");
    assert!(!mods.world_hold(), "clear-post ends it");
    mods.command("hold on");
    assert!(mods.world_hold());
    mods.command("panic");
    assert!(!mods.world_hold(), "a mod that stopped holds nothing");
}

#[test]
fn warp_data_is_kept_capped_and_gone_with_the_mod() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert_eq!(mods.warp_data().as_deref(), Some(&[][..]), "zeros until set");
    mods.command("warpdata 1 2.5 x");
    assert_eq!(mods.warp_data().as_deref(), Some(&[1.0, 2.5, 0.0][..]), "not a number: 0");
    mods.command("warp fn world_warp(pos: vec3<f32>, copy: u32) -> Warped { return Warped(pos, vec3<f32>(1.0)); }");
    assert_eq!(&*mods.warp().expect("the warp").data, &[1.0, 2.5, 0.0], "the warp carries it");
    mods.command("warpdata many");
    let d = mods.warp_data().expect("the data");
    assert_eq!(d.len(), horizon_mods::WARP_DATA, "the rest left out");
    assert_eq!(d[255], 255.0);
    mods.clear_warp_data();
    assert_eq!(mods.warp_data().as_deref(), Some(&[][..]), "leaving the world clears it");
    mods.command("warpdata 3");
    mods.command("panic");
    assert!(mods.warp_data().is_none(), "a mod that stopped has none");
}

#[test]
fn a_hand_tint_is_kept_clamped_and_gone_with_the_mod() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert_eq!(mods.hand_tint(), None);
    mods.command("tint 0.2 0.15 0.1");
    assert_eq!(mods.hand_tint(), Some([0.2, 0.15, 0.1]));
    mods.command("tint -1 99 x");
    assert_eq!(mods.hand_tint(), Some([0.0, horizon_mods::MAX_HAND_TINT, 1.0]));
    mods.command("tint 1 1 1");
    assert_eq!(mods.hand_tint(), None, "1, 1, 1 is none");
    mods.command("tint 0.5 0.5 0.5");
    mods.clear_hand_tints();
    assert_eq!(mods.hand_tint(), None, "leaving the world clears it");
    mods.command("tint 0.5 0.5 0.5");
    mods.command("panic");
    assert_eq!(mods.hand_tint(), None, "a mod that stopped tints nothing");
}

#[test]
fn a_view_offset_is_kept_clamped_and_cleared() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    assert_eq!(mods.view_offset(), None);
    mods.command("offset 1.5 -38 0.25");
    assert_eq!(mods.view_offset(), Some([1.5, -38.0, 0.25]));
    mods.command("offset 2 x 3");
    assert_eq!(mods.view_offset(), Some([1.5, -38.0, 0.25]), "a value that is not a number leaves it as it was");
    mods.command("offset -9999 9999 4");
    let max = horizon_mods::MAX_VIEW_OFFSET;
    assert_eq!(mods.view_offset(), Some([-max, max, 4.0]));
    mods.command("offset 0 0 0");
    assert_eq!(mods.view_offset(), None, "0, 0, 0 is none");
    mods.command("offset 0 5 0");
    mods.command("clear");
    assert_eq!(mods.view_offset(), None, "clear-post clears it");
    mods.command("offset 0 5 0");
    mods.clear_view_offsets();
    assert_eq!(mods.view_offset(), None, "leaving the world or another dimension clears it");
    mods.command("offset 0 5 0");
    mods.command("panic");
    assert_eq!(mods.view_offset(), None, "a mod that stopped moves nothing");
}

#[test]
fn a_shift_moves_a_player_that_can_be_moved() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let said = |out: Vec<Output>| -> Vec<String> {
        out.into_iter().filter_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        }).collect()
    };
    mods.drain();
    // No player that can be moved (none, a spectator, a rider): nothing asked, false.
    mods.command("shift 0 3 0");
    assert_eq!(said(mods.drain()), ["shifted false"]);
    mods.set_snapshot(Snapshot { shiftable: true, ..player() });
    mods.command("shift 1 nan 0");
    let out = mods.drain();
    assert!(out.iter().all(|o| !matches!(o, Output::Shift { .. })));
    assert_eq!(said(out), ["shifted false"]);
    mods.command("shift 2 -9999 0.5");
    let out = mods.drain();
    let max = horizon_mods::MAX_VIEW_OFFSET;
    assert!(out.contains(&Output::Shift { delta: [2.0, -max, 0.5] }));
    assert_eq!(said(out), ["shifted true"]);
}

#[test]
fn a_history_is_asked_for_and_ended_with_the_pass() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    mods.command("history off");
    assert!(!mods.post().unwrap().history);
    mods.command("history on");
    assert!(mods.post().unwrap().history);
    mods.command("clear");
    mods.command("history off");
    assert!(!mods.post().unwrap().history);
}

/// `render.post-ready` and `render.warp-ready` answer what the game last said it has built, for the pass and the warp
/// the mod last gave: through `clear-post`, and not for another source.
#[test]
fn a_mod_is_told_when_its_pass_and_its_warp_are_built() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let ready = |mods: &mut Mods| {
        mods.drain();
        mods.command("ready");
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    assert_eq!(mods.render_asked(), (None, None));
    assert_eq!(ready(&mut mods).as_deref(), Some("post false warp false"));
    mods.command("history off");
    mods.command("warp fn world_warp() {}");
    let (Some((post, true, false)), Some(warp)) = mods.render_asked() else {
        panic!("{:?}", mods.render_asked());
    };
    assert_eq!(ready(&mut mods).as_deref(), Some("post false warp false"), "asked for, not built yet");
    mods.set_render_built(Some(post), None);
    assert_eq!(ready(&mut mods).as_deref(), Some("post true warp false"));
    mods.set_render_built(Some(post), Some(warp));
    assert_eq!(ready(&mut mods).as_deref(), Some("post true warp true"));
    // (the pass cleared: its build goes on, and it is still the one asked about)
    mods.command("clear");
    assert_eq!(mods.render_asked().0, Some((post, true, false)));
    assert_eq!(ready(&mut mods).as_deref(), Some("post true warp true"));
    // another pass (the same source with a history) and another warp are not the ones built
    mods.command("history on");
    mods.command("warp fn world_warp() { }");
    assert_eq!(mods.render_asked().0, Some((post, true, true)));
    assert_ne!(mods.render_asked().1, Some(warp));
    mods.set_render_built(None, Some(warp));
    assert_eq!(ready(&mut mods).as_deref(), Some("post false warp false"));
}

/// `render.distances` answers what the game last gave: nothing before a world is drawn, then the render
/// distance and the far terrain's, 0 with the far terrain off.
#[test]
fn a_mod_reads_how_far_the_world_is_drawn() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let view = |mods: &mut Mods| {
        mods.drain();
        mods.command("view");
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    assert_eq!(view(&mut mods).as_deref(), Some("render 0 far 0"), "no world drawn yet");
    mods.set_view_distances(12, 0);
    assert_eq!(view(&mut mods).as_deref(), Some("render 12 far 0"), "the far terrain off");
    mods.set_view_distances(16, 256);
    assert_eq!(view(&mut mods).as_deref(), Some("render 16 far 256"));
}

/// The game's stand-in for the atlas: a grass block (its top tinted, its sides overlaid) and nothing else.
struct GrassOnly(u64);
impl AtlasLookup for GrassOnly {
    fn block(&self, name: &str) -> Option<BlockFaces> {
        if name != "minecraft:grass_block" {
            return None;
        }
        let face = |layer, tint| SpriteFace {
            sprite: Sprite {
                array: 0,
                layer,
                animated: false,
                cutout: layer == 3,
            },
            rect: (0.0, 0.0, 1.0, 1.0),
            inset: 0.0,
            uv: (0.0, 0.0, 1.0, 0.0, 0.0, 1.0),
            tint,
            translucent: false,
        };
        let side = vec![face(2, Tint::None), face(3, Tint::Grass)];
        Some(BlockFaces {
            sides: vec![
                vec![face(0, Tint::None)],
                vec![face(1, Tint::Grass)],
                side.clone(),
                side.clone(),
                side.clone(),
                side,
            ],
            particle: None,
            cube: true,
        })
    }
    fn texture(&self, _name: &str) -> Option<Sprite> {
        None
    }
    fn version(&self) -> u64 {
        self.0
    }
}

#[test]
fn block_sprites_are_answered_from_the_games_atlas() {
    let mut mods = load("horizon_mods_test_guest.hmod");
    let chat = |mods: &mut Mods| {
        mods.drain().into_iter().find_map(|o| match o {
            Output::Chat { text, .. } => Some(text),
            _ => None,
        })
    };
    // none given yet: every answer none, version 0
    mods.command("sprites minecraft:grass_block");
    assert_eq!(chat(&mut mods).as_deref(), Some("0 | none"));
    mods.set_atlas(Some(Arc::new(GrassOnly(3))));
    mods.command("sprites minecraft:grass_block minecraft:nope");
    assert_eq!(
        chat(&mut mods).as_deref(),
        Some(
            "3 | 0.0:- 0.1:grass 0.2:-+0.3:grass 0.2:-+0.3:grass 0.2:-+0.3:grass 0.2:-+0.3:grass cube, none"
        )
    );
    // past the names a call may ask about: none
    let many = vec!["minecraft:grass_block"; ATLAS_NAMES + 1].join(" ");
    mods.command(&format!("sprites {many}"));
    assert_eq!(
        chat(&mut mods),
        Some(format!("{ATLAS_NAMES} of {}", ATLAS_NAMES + 1))
    );
    // a mod with capability atlas has the arrays in its pass
    mods.command("data 1");
    assert!(mods.post().unwrap().atlas);
    // and a mod loaded with the atlas has it from init on
    let loaded = Mods::load_with_atlas(
        &[mods_dir().join("horizon_mods_test_guest.hmod")],
        |_| true,
        |c| c == "give",
        Some(Arc::new(GrassOnly(9))),
    );
    let mut loaded = loaded;
    loaded.command("sprites minecraft:nope");
    assert_eq!(chat(&mut loaded).as_deref(), Some("9 | none"));
}

#[test]
fn vanilla_commands_win() {
    let mods = Mods::load(
        &[mods_dir().join("coords_hud.hmod")],
        |_| true,
        |c| c == "where",
    );
    assert_eq!(mods.commands().collect::<Vec<_>>(), ["coords"]);
}

#[test]
fn a_misbehaving_mod_is_stopped_alone() {
    for (command, reason) in [
        ("spin", "it took too long (an endless loop?)"),
        ("panic", "it crashed (a panic)"),
        ("grow", "it crashed (a panic)"),
    ] {
        let paths = [
            mods_dir().join("coords_hud.hmod"),
            mods_dir().join("horizon_mods_test_guest.hmod"),
        ];
        let mut mods = Mods::load(&paths, |_| true, |_| false);
        let started = Instant::now();
        assert!(mods.command(command));
        assert!(started.elapsed().as_secs() < 5, "/{command} was cut short");
        let stopped = Output::Stopped {
            name: "Test Guest".into(),
            reason: reason.into(),
        };
        assert_eq!(mods.drain(), [stopped], "/{command}");
        assert_eq!(mods.entries()[1].status, Status::Failed(reason.into()));
        // The other mod runs on, and the stopped one's command is gone.
        assert!(mods.is_running());
        assert!(!mods.command("hello"));
        mods.set_snapshot(player());
        mods.tick(1);
        assert_eq!(mods.panels().count(), 1);
    }
}

#[test]
fn hot_reload_restarts_a_changed_mod() {
    let dir = mods_dir().join("reload");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("guest.hmod");
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &path).unwrap();
    let mut mods = Mods::load(std::slice::from_ref(&path), |_| true, |_| false);
    mods.tick(1);
    assert!(!mods.reload_changed(|_| false));
    // A rebuild: same bytes, newer file.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(mods.reload_changed(|_| false));
    assert!(mods.command("hello world"));
    let chat = Output::Chat {
        name: "Test Guest".into(),
        text: "hello world after 0 ticks".into(),
    };
    assert_eq!(mods.drain(), [chat]);
}

#[test]
fn storage_persists_across_reload() {
    let dir = mods_dir().join("storage_reload");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("guest.hmod");
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &path).unwrap();
    let mut mods = Mods::load(std::slice::from_ref(&path), |_| true, |_| false);
    assert!(mods.command("save remembered"));
    let saved = Output::Feedback {
        text: "saved".into(),
        error: false,
    };
    assert_eq!(mods.drain(), [saved]);

    // A rebuild (hot_reload_restarts_a_changed_mod's pattern): a fresh Store,
    // but the same on-disk data directory.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(later)
        .unwrap();
    assert!(mods.reload_changed(|_| false));

    assert!(mods.command("load"));
    let chat = Output::Chat {
        name: "Test Guest".into(),
        text: "remembered".into(),
    };
    assert_eq!(mods.drain(), [chat]);
}

#[test]
fn storage_write_budget_limits_one_call() {
    let dir = mods_dir().join("storage_budget");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("guest.hmod");
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &path).unwrap();
    let mut mods = Mods::load(std::slice::from_ref(&path), |_| true, |_| false);
    // Under the 4 MiB on-disk quota, but over the 1 MiB a single call may
    // write: a loop replacing one key can never bypass the quota by
    // writing a lot in one call, only across many.
    let over_budget = "a".repeat((1 << 20) + 1024);
    assert!(mods.command(&format!("save {over_budget}")));
    let refused = Output::Feedback {
        text: "too much storage traffic in one call".into(),
        error: true,
    };
    assert_eq!(mods.drain(), [refused]);
}

#[test]
fn storage_quota_is_enforced() {
    let dir = mods_dir().join("storage_quota");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("guest.hmod");
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &path).unwrap();
    let mut mods = Mods::load(std::slice::from_ref(&path), |_| true, |_| false);
    // Each call is under the per-call write budget; distinct keys so the
    // quota (not the fixed "note" key being overwritten) is what's tested.
    let chunk = "a".repeat(900 << 10);
    for i in 0..4 {
        assert!(mods.command(&format!("save_key k{i} {chunk}")));
        assert_eq!(
            mods.drain(),
            [Output::Feedback {
                text: "saved".into(),
                error: false,
            }]
        );
    }
    assert!(mods.command(&format!("save_key k4 {chunk}")));
    let refused = Output::Feedback {
        text: "would use over 4 MiB of storage".into(),
        error: true,
    };
    assert_eq!(mods.drain(), [refused]);
}

#[test]
fn storage_key_count_is_bounded() {
    let dir = mods_dir().join("storage_keys");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("guest.hmod");
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &path).unwrap();
    let mut mods = Mods::load(std::slice::from_ref(&path), |_| true, |_| false);
    for i in 0..64 {
        assert!(mods.command(&format!("save_key k{i} x")));
        assert_eq!(
            mods.drain(),
            [Output::Feedback {
                text: "saved".into(),
                error: false,
            }],
            "key {i}"
        );
    }
    assert!(mods.command("save_key k64 x"));
    let refused = Output::Feedback {
        text: "would hold over 64 keys".into(),
        error: true,
    };
    assert_eq!(mods.drain(), [refused]);
}

#[test]
fn duplicate_mod_ids_are_refused() {
    let dir = mods_dir().join("duplicate_ids");
    std::fs::create_dir_all(&dir).unwrap();
    let first = dir.join("first.hmod");
    let second = dir.join("second.hmod");
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &first).unwrap();
    std::fs::copy(mods_dir().join("horizon_mods_test_guest.hmod"), &second).unwrap();
    // Both declare id "test_guest" (the guest's own manifest): sharing a
    // `data_dir` would let the second read, overwrite or delete the
    // first's storage, so only the first-loaded one may start.
    let mods = Mods::load(&[first, second], |_| true, |_| false);
    assert_eq!(mods.entries()[0].status, Status::Running);
    let refused = Status::Failed("another running mod already uses id test_guest".into());
    assert_eq!(mods.entries()[1].status, refused);
}

/// `cargo test -p horizon-mods --release -- --ignored --nocapture`: the
/// cost of the per-tick and per-frame hooks (docs/mods.md, Performance).
#[test]
#[ignore]
fn hook_overhead() {
    let time = |mods: &mut Mods, frame: bool| {
        let n = 200_000;
        for i in 0..1000 {
            mods.tick(i);
        }
        let started = Instant::now();
        for i in 0..n {
            if frame {
                mods.frame(0.016);
            } else {
                mods.tick(i);
            }
        }
        started.elapsed().as_nanos() as f64 / n as f64
    };
    let mut guest = load("horizon_mods_test_guest.hmod");
    let mut hud = load("coords_hud.hmod");
    hud.set_snapshot(player());
    let mut none = Mods::default();
    println!("no mods, tick:        {:8.1} ns", time(&mut none, false));
    println!("empty tick hook:      {:8.1} ns", time(&mut guest, false));
    println!("empty frame hook:     {:8.1} ns", time(&mut guest, true));
    println!("coords-hud tick hook: {:8.1} ns", time(&mut hud, false));
    let started = Instant::now();
    let _ = load("coords_hud.hmod");
    println!(
        "load coords-hud:      {:8.1} ms",
        started.elapsed().as_secs_f64() * 1000.0
    );
}

#[test]
fn content_only_mods_load_without_an_engine() {
    let manifest = r#"
id = "ruby"
name = "Ruby"
version = "0.1.0"
api = "0.2"
side = "both"
capabilities = ["registries"]
"#;
    let block: &[u8] = br#"{"template": "minecraft:iron_block"}"#;
    let dir = mods_dir().join("content");
    std::fs::create_dir_all(&dir).unwrap();
    let ok = dir.join("ruby.hmod");
    let files: &[(&str, &[u8])] = &[("data/ruby/horizon/block/ruby_block.json", block)];
    std::fs::write(&ok, Package::write_files(manifest, None, files).unwrap()).unwrap();
    let bad = dir.join("bad.hmod");
    let files: &[(&str, &[u8])] = &[("data/minecraft/recipe/stone.json", b"{}")];
    let bad_manifest = manifest.replace("\"ruby\"", "\"bad\"");
    std::fs::write(
        &bad,
        Package::write_files(&bad_manifest, None, files).unwrap(),
    )
    .unwrap();
    let mods = Mods::load(&[ok, bad], |_| true, |_| false);
    assert_eq!(mods.entries()[0].status, Status::Running);
    assert!(matches!(&mods.entries()[1].status, Status::Failed(e) if e.contains("own namespace")));
    // Content has no hooks: the game's per-tick mod work stays skipped.
    assert!(!mods.is_running());
}
