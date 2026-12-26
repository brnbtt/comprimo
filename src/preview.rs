//! Scripted captures of the real window, only in builds with `--features preview`.
//!
//! Set `COMPRIMO_SCRIPT` to a text file with one step per line, `<ms> <what>`:
//!
//! ```text
//! 500  shot C:\out\everyday.png
//! 600  move 404 69
//! 700  click 404 69
//! 750  glide 200 300 400   (the pointer travels there in 400 ms)
//! 900  key Tab
//! 1000 text 12,5
//! 2000 quit
//! ```
//!
//! The window then stays out of the way (off screen, never focused) and silent. Optional:
//! `COMPRIMO_SCALE=1.25` draws at that display scale, `COMPRIMO_STILL=1` behaves as if Windows'
//! animations were off, and `COMPRIMO_RECORD=<dir>` writes every frame (`frames.rgba`, 60 per
//! second) and the sounds in time with them (`sound.wav`).

use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, Vec2, ViewportCommand};

use crate::sound::{self, Cue};

struct Script {
    steps: Vec<(u64, String)>,
    /// When recording, time advances by exactly one frame each frame.
    record: Option<File>,
    frame: u64,
    now: f64,
    pointer: Pos2,
    /// Where the pointer is heading: from, to, start and seconds.
    glide: Option<(Pos2, Pos2, f64, f64)>,
    cues: Vec<(f64, Cue)>,
    folder: PathBuf,
}

static SCRIPT: Mutex<Option<Script>> = Mutex::new(None);

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn scripted() -> bool {
    var("COMPRIMO_SCRIPT").is_some()
}

pub fn still() -> bool {
    var("COMPRIMO_STILL").is_some()
}

pub fn window(options: &mut eframe::NativeOptions) {
    if scripted() {
        let viewport = std::mem::take(&mut options.viewport);
        options.centered = false;
        let x = var("COMPRIMO_X").and_then(|x| x.parse().ok()).unwrap_or(-4000.0);
        options.viewport = viewport.with_position([x, 60.0]).with_active(false).with_taskbar(false);
        options.glow_options.vsync = var("COMPRIMO_RECORD").is_none();
    }
}

pub fn begin(ctx: &egui::Context, size: Vec2) {
    let Some(path) = var("COMPRIMO_SCRIPT") else { return };
    if let Some(scale) = var("COMPRIMO_SCALE").and_then(|s| s.parse::<f32>().ok()) {
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        ctx.set_zoom_factor(scale / native);
        ctx.send_viewport_cmd(ViewportCommand::InnerSize(size));
    }
    let steps = std::fs::read_to_string(path).unwrap_or_default();
    let steps = steps.lines().filter_map(|l| l.trim().split_once(' ')).filter_map(|(ms, what)| {
        let ms = ms.parse().ok()?;
        Some((ms, what.trim().to_string()))
    });
    let folder = PathBuf::from(var("COMPRIMO_RECORD").unwrap_or_default());
    *SCRIPT.lock().unwrap() = Some(Script {
        steps: steps.collect(),
        record: var("COMPRIMO_RECORD").and_then(|_| File::create(folder.join("frames.rgba")).ok()),
        frame: 0,
        now: 0.0,
        pointer: Pos2::new(-1.0, -1.0),
        glide: None,
        cues: Vec::new(),
        folder,
    });
}

/// Returns true when the cue was only noted down, not to be heard.
pub fn note(cue: Cue) -> bool {
    let mut script = SCRIPT.lock().unwrap();
    if let Some(s) = script.as_mut() {
        s.cues.push((s.now, cue));
    }
    scripted()
}

pub fn hook(ctx: &egui::Context, raw: &mut egui::RawInput) {
    let mut lock = SCRIPT.lock().unwrap();
    let Some(s) = lock.as_mut() else { return };
    if s.record.is_some() {
        raw.time = Some(s.frame as f64 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(14));
        ctx.request_screenshot(|image| {
            if let Some(file) = SCRIPT.lock().unwrap().as_mut().and_then(|s| s.record.as_mut()) {
                let _ = file.write_all(image.as_raw());
            }
        });
    }
    s.frame += 1;
    s.now = raw.time.unwrap_or(s.now);
    raw.focused = true;
    raw.events.retain(|e| !matches!(e, Event::PointerMoved(_) | Event::PointerGone | Event::WindowFocused(_)));
    if let Some((from, to, start, secs)) = s.glide {
        let t = ((s.now - start) / secs).clamp(0.0, 1.0) as f32;
        s.pointer = from.lerp(to, t * t * (3.0 - 2.0 * t));
        raw.events.push(Event::PointerMoved(s.pointer));
        if t >= 1.0 {
            s.glide = None;
        }
    }
    let due = s.steps.iter().take_while(|(ms, _)| *ms as f64 / 1000.0 <= s.now).count();
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    // One step per frame, so each has its effect before the next.
    for (_, what) in s.steps.drain(..due.min(1)) {
        let (verb, rest) = what.split_once(' ').unwrap_or((&what, ""));
        let point = || {
            let mut n = rest.split_whitespace().filter_map(|v| v.parse::<f32>().ok());
            Pos2::new(n.next().unwrap_or(-1.0), n.next().unwrap_or(-1.0))
        };
        match verb {
            "move" => {
                s.pointer = point();
                raw.events.push(Event::PointerMoved(s.pointer));
            }
            "glide" => {
                let ms = rest.split_whitespace().nth(2).and_then(|v| v.parse::<f64>().ok()).unwrap_or(300.0);
                s.glide = Some((s.pointer, point(), s.now, ms / 1000.0));
            }
            "down" => raw.events.push(button(s.pointer, true)),
            "up" => raw.events.push(button(s.pointer, false)),
            "click" => {
                s.pointer = point();
                raw.events.extend([Event::PointerMoved(s.pointer), button(s.pointer, true), button(s.pointer, false)]);
            }
            "key" | "shift" => {
                let modifiers = if verb == "shift" { Modifiers::SHIFT } else { Modifiers::NONE };
                if let Some(key) = Key::from_name(rest) {
                    for pressed in [true, false] {
                        raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers });
                    }
                }
            }
            "text" => raw.events.push(Event::Text(rest.into())),
            "shot" => {
                let path = PathBuf::from(rest);
                ctx.request_screenshot(move |image| {
                    let _ = std::fs::write(&path, png(&image));
                });
            }
            "quit" => {
                if s.record.take().is_some() {
                    let _ = std::fs::write(s.folder.join("sound.wav"), sound::mix_down(&s.cues, s.now));
                }
                let heard: String = s.cues.iter().map(|(t, cue)| format!("{:6.0} {cue:?}\n", t * 1000.0)).collect();
                if let Some(path) = var("COMPRIMO_CUES") {
                    let _ = std::fs::write(path, heard);
                }
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            _ => {}
        }
    }
    drop(lock);
    ctx.request_repaint();
}

/// Recordings show where the pointer is.
pub fn pointer(ctx: &egui::Context) {
    let lock = SCRIPT.lock().unwrap();
    let Some(s) = lock.as_ref().filter(|s| s.record.is_some()) else { return };
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("pointer"));
    let arrow = [(0.0, 0.0), (0.0, 16.0), (4.0, 12.3), (6.6, 18.0), (9.0, 17.0), (6.5, 11.4), (11.6, 11.4)];
    let points: Vec<Pos2> = arrow.iter().map(|&(x, y)| s.pointer + Vec2::new(x, y)).collect();
    let painter = ctx.layer_painter(layer);
    // Two convex halves, then the outline.
    let half = |i: [usize; 4]| {
        egui::Shape::convex_polygon(i.map(|i| points[i]).to_vec(), egui::Color32::WHITE, egui::Stroke::NONE)
    };
    painter.add(half([0, 1, 2, 5]));
    painter.add(half([0, 2, 5, 6]));
    painter.add(half([2, 3, 4, 5]));
    painter.add(egui::Shape::closed_line(points, egui::Stroke::new(1.0, egui::Color32::BLACK)));
}

fn png(image: &egui::ColorImage) -> Vec<u8> {
    crate::icon::png(image.width() as u32, image.height() as u32, image.as_raw())
}
