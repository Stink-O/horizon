//! A mod for the runtime's tests: `/spin` loops forever, `/panic` panics,
//! `/grow` asks for a gigabyte, `/hello` chats, `/save` and `/load` exercise
//! capability `storage` on a fixed key, `/save_key <key> <text>` exercises
//! it on an arbitrary key (for the quota and key-count limits), `/fly
//! <speed>|none` sets the flying speed, `/screen` opens an empty screen and
//! `/typed` chats what was typed on it, `/surface <tag>` asks for the heights
//! of columns (1, 2) and (-3, 40), `/heights` chats the answers come back,
//! `/data <n>` gives a post pass the words 0..n, `/columns <tag> <n> <below>
//! <above>` asks for the blocks of n columns, `/blocks` chats the answers, `/sprites <name>...` chats
//! what `atlas.block-sprites` says of each block (and `atlas.resources-version`), `/paint` opens a screen with
//! one of each of `ui.paint`'s shapes and a backdrop, `/overlay [off]` sets (or removes) an overlay of two shapes,
//! `/scroll` chats `input.poll-scroll`, `/measure <size> <text>` chats `ui.text-width` and `ui.metrics`, `/keys`
//! chats `input.poll-screen-keys`, `/close` closes the screen, `/linger [hold|off]` gives `ui.linger` two shapes, a blur and a dim (`hold`: again
//! every frame from then on; `off`: removes it); `tick` and `frame` do nothing else, to measure the cost of a call.
use horizon_mod_sdk::{Mod, Registration, atlas, chat, input, render, storage, ui, world};

struct Guest {
    ticks: u64,
    /// `/linger hold`: `ui.linger` is given again every frame.
    lingering: bool,
}

fn linger() {
    let rect = ui::Rect { x: 0.0, y: 0.0, w: 4.0, h: 4.0 };
    ui::linger(&[ui::Shape::Basic(ui::Draw::Fill((rect, 0xFFFF_FFFF))), ui::Shape::Rounded((rect, 2.0, 0xFF00_0000, None))], 0.5, 0.25);
}

impl Mod for Guest {
    fn init() -> Result<(Self, Registration), String> {
        let hooks = [
            "spin", "panic", "grow", "hello", "save", "load", "save_key", "fly", "screen", "typed",
            "surface", "heights", "data", "history", "warp", "warpdata", "hold", "tint", "offset", "shift", "clear", "ready", "view", "columns", "blocks",
            "sprites", "paint", "overlay", "scroll", "measure", "keys", "linger", "close",
        ]
        .into_iter()
        .fold(Registration::new(), Registration::command)
        .on_tick()
        .on_frame();
        Ok((Guest { ticks: 0, lingering: false }, hooks))
    }
    fn tick(&mut self, _tick: u64) {
        self.ticks += 1;
    }
    fn frame(&mut self, _seconds: f32) {
        if self.lingering {
            linger();
        }
    }
    fn command(&mut self, name: &str, args: &str) -> Result<Option<String>, String> {
        match name {
            "spin" => {
                let mut n = 0u64;
                while std::hint::black_box(n) != u64::MAX {
                    n = n.wrapping_add(2);
                }
                Ok(None)
            }
            "panic" => panic!("asked to"),
            "grow" => {
                let big = std::hint::black_box(vec![1u8; 1 << 30]);
                Ok(Some(format!("{}", big.len())))
            }
            "save" => {
                storage::set("note", args.as_bytes())?;
                Ok(Some("saved".into()))
            }
            "load" => {
                let text =
                    storage::get("note").map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
                chat::show(text.as_deref().unwrap_or("(empty)"));
                Ok(None)
            }
            "save_key" => {
                let (key, text) = args
                    .split_once(' ')
                    .ok_or("Usage: /save_key <key> <text>")?;
                storage::set(key, text.as_bytes())?;
                Ok(Some("saved".into()))
            }
            "fly" => {
                world::set_flying_speed(args.parse().ok());
                Ok(None)
            }
            "screen" => {
                ui::show(&[]);
                Ok(None)
            }
            "paint" => {
                let p = |x, y| ui::Point { x, y };
                let rect = ui::Rect { x: -20.0, y: -10.0, w: 40.0, h: 20.0 };
                let stroke = ui::Stroke { width: 1.5, color: 0xFFFF_FFFF, dash_on: 4.0, dash_off: 2.0 };
                let style = ui::LabelStyle { size: 1.5, color: 0xC0FF_FFFF, align: ui::Align::Center, shadow: true };
                let sector = ui::Sector { center: p(0.0, 0.0), inner: 30.0, outer: 60.0, start: 0.0, end: 1.0 };
                ui::paint(&[
                    ui::Shape::Basic(ui::Draw::Fill((rect, 0x8000_0000))),
                    ui::Shape::Sector((sector, 0xFF20_4060, 0xFF40_80C0, Some(stroke))),
                    ui::Shape::Line((vec![p(0.0, 0.0), p(10.5, 3.25), p(20.0, -4.0)], stroke, true)),
                    ui::Shape::Fan((p(0.0, 0.0), vec![p(5.0, 0.0), p(0.0, 5.0), p(-5.0, 0.0)], 0xFFFF_0000, 0x00FF_0000)),
                    ui::Shape::Rounded((rect, 4.0, 0xFF10_1010, None)),
                    ui::Shape::Image(("gui/sprites/hud/heart/full".into(), rect, 0xFFFF_FFFF, 3.0)),
                    ui::Shape::Label(("Uplink".into(), p(0.0, -40.0), style)),
                ]);
                ui::backdrop(0.5, 0.25);
                Ok(None)
            }
            "overlay" => {
                if args == "off" {
                    ui::overlay(&[]);
                } else {
                    let rect = ui::Rect { x: 0.0, y: 0.0, w: 4.0, h: 4.0 };
                    ui::overlay(&[ui::Shape::Basic(ui::Draw::Fill((rect, 0xFFFF_FFFF))), ui::Shape::Rounded((rect, 2.0, 0xFF00_0000, None))]);
                }
                Ok(None)
            }
            "scroll" => {
                chat::show(&format!("{}", input::poll_scroll()));
                Ok(None)
            }
            "keys" => {
                chat::show(&input::poll_screen_keys().join(", "));
                Ok(None)
            }
            "close" => {
                ui::close();
                Ok(None)
            }
            "linger" => {
                self.lingering = args == "hold";
                if args == "off" {
                    ui::linger(&[], 0.0, 0.0);
                } else {
                    linger();
                }
                Ok(None)
            }
            "measure" => {
                let (size, text) = args.split_once(' ').ok_or("Usage: /measure <size> <text>")?;
                let size: f32 = size.parse().map_err(|_| "Usage: /measure <size> <text>")?;
                let m = ui::metrics();
                chat::show(&format!("{} {} {} {}", ui::text_width(text, size), m.width, m.height, m.scale));
                Ok(None)
            }
            "typed" => {
                let typed: Vec<String> = input::poll_typed()
                    .into_iter()
                    .map(|t| match t {
                        input::Typed::Text(s) => format!("text {s}"),
                        input::Typed::Key(k) => format!("key {k}"),
                    })
                    .collect();
                chat::show(&typed.join(", "));
                Ok(None)
            }
            "surface" => {
                let tag = args.parse().map_err(|_| "Usage: /surface <tag>")?;
                world::surface_height(tag, &[(1, 2), (-3, 40)], world::Heightmap::MotionBlockingNoLeaves);
                Ok(None)
            }
            "heights" => {
                let answers: Vec<String> = world::poll_surface_heights()
                    .into_iter()
                    .map(|a| {
                        let hs: Vec<String> = a
                            .heights
                            .iter()
                            .map(|h| h.map_or("none".into(), |y| y.to_string()))
                            .collect();
                        format!("{}: {}", a.tag, hs.join(" "))
                    })
                    .collect();
                chat::show(&answers.join(", "));
                Ok(None)
            }
            "columns" => {
                let n: Vec<u32> = args.split(' ').filter_map(|w| w.parse().ok()).collect();
                let [tag, count, below, above] = n[..] else {
                    return Err("Usage: /columns <tag> <n> <below> <above>".into());
                };
                let cols: Vec<(i32, i32)> = (0..count as i32).map(|i| (i, -i)).collect();
                world::read_columns(tag, &cols, world::Heightmap::MotionBlockingNoLeaves, below, above);
                Ok(None)
            }
            "blocks" => {
                let answers: Vec<String> = world::poll_columns()
                    .into_iter()
                    .map(|a| {
                        let bases: Vec<String> =
                            a.bases.iter().map(|h| h.map_or("none".into(), |y| y.to_string())).collect();
                        let blocks: Vec<&str> = a.blocks.iter().map(|&b| a.palette[b as usize].as_str()).collect();
                        let tints: Vec<String> = a.tints.iter().map(|t| format!("{t:06x}")).collect();
                        format!("{}: {} | {} | {}", a.tag, bases.join(" "), blocks.join(" "), tints.join(" "))
                    })
                    .collect();
                chat::show(&answers.join(", "));
                Ok(None)
            }
            "sprites" => {
                let names: Vec<String> = args.split(' ').map(str::to_owned).collect();
                let all = atlas::block_sprites(&names);
                if all.len() > 8 {
                    let found = all.iter().filter(|b| b.is_some()).count();
                    chat::show(&format!("{found} of {}", all.len()));
                    return Ok(None);
                }
                let answers: Vec<String> = all
                    .into_iter()
                    .map(|b| match b {
                        None => "none".into(),
                        Some(b) => {
                            let sides: Vec<String> = b
                                .sides
                                .iter()
                                .map(|faces| {
                                    let faces: Vec<String> = faces
                                        .iter()
                                        .map(|f| {
                                            let tint = match f.tint {
                                                atlas::Tint::None => "-".to_string(),
                                                atlas::Tint::Grass => "grass".into(),
                                                atlas::Tint::Foliage => "foliage".into(),
                                                atlas::Tint::DryFoliage => "dry".into(),
                                                atlas::Tint::Water => "water".into(),
                                                atlas::Tint::Fixed(c) => format!("{c:06x}"),
                                            };
                                            format!("{}.{}:{tint}", f.sprite.array, f.sprite.layer)
                                        })
                                        .collect();
                                    faces.join("+")
                                })
                                .collect();
                            format!("{}{}", sides.join(" "), if b.cube { " cube" } else { "" })
                        }
                    })
                    .collect();
                chat::show(&format!("{} | {}", atlas::resources_version(), answers.join(", ")));
                Ok(None)
            }
            "warp" => {
                render::set_params(&[0.0; 16]);
                render::set_warp(args);
                render::warp_on(!args.is_empty(), 1.0, 2.0, 3.0, 99, 50.0);
                Ok(None)
            }
            "warpdata" => {
                let d: Vec<f32> = if args == "many" {
                    (0..300).map(|i| i as f32).collect()
                } else {
                    args.split_whitespace().map(|w| w.parse().unwrap_or(f32::NAN)).collect()
                };
                render::set_warp_data(&d);
                Ok(None)
            }
            "tint" => {
                let c: Vec<f32> = args.split_whitespace().map(|w| w.parse().unwrap_or(f32::NAN)).collect();
                render::set_hand_tint(c[0], c[1], c[2]);
                Ok(None)
            }
            "offset" => {
                let c: Vec<f64> = args.split_whitespace().map(|w| w.parse().unwrap_or(f64::NAN)).collect();
                render::set_view_offset(c[0], c[1], c[2]);
                Ok(None)
            }
            "shift" => {
                let c: Vec<f64> = args.split_whitespace().map(|w| w.parse().unwrap_or(f64::NAN)).collect();
                let moved = world::shift_player(c[0], c[1], c[2]);
                chat::show(&format!("shifted {moved}"));
                Ok(None)
            }
            "hold" => {
                render::hold_world(args == "on");
                Ok(None)
            }
            "history" => {
                render::set_post("@fragment fn fs_main(in: StageIn) -> @location(0) vec4<f32> { return vec4<f32>(1.0); }");
                render::set_params(&[0.0; 16]);
                render::set_history(args == "on");
                Ok(None)
            }
            "clear" => {
                render::clear_post();
                Ok(None)
            }
            "ready" => {
                chat::show(&format!("post {} warp {}", render::post_ready(), render::warp_ready()));
                Ok(None)
            }
            "view" => {
                let v = render::distances();
                chat::show(&format!("render {} far {}", v.render, v.far));
                Ok(None)
            }
            "data" => {
                let n: u32 = args.parse().map_err(|_| "Usage: /data <n>")?;
                render::set_post("@fragment fn fs_main(in: StageIn) -> @location(0) vec4<f32> { return vec4<f32>(1.0); }");
                render::set_params(&[0.0; 16]);
                render::set_data(&(0..n).collect::<Vec<u32>>());
                Ok(None)
            }
            _ => {
                chat::show(&format!("hello {args} after {} ticks", self.ticks));
                Ok(None)
            }
        }
    }
}

horizon_mod_sdk::export_mod!(Guest);
