//! The settings window, which is also where comprimo installs, updates and removes itself.
//!
//! One flat surface that never changes size. Two sections open and close and make room for each
//! other; everything is placed by hand, in points from the window's top-left corner.

use eframe::egui::{
    self, Align, Align2, Color32, Event, FontFamily, FontId, Id, Key, Margin, Pos2, Rect, Response, Sense, Stroke, Ui,
    Vec2, ViewportCommand, pos2, vec2,
};

use crate::config::{Config, MAX_PRESETS, Preset, clean_mb, fmt_mb};
use crate::encode::JobError;
use crate::motion::{Glide, SETTLE};
use crate::paths::{self, NAME};
use crate::sound::{self, Cue};
use crate::theme::{self, BG, blend, semibold};
use crate::ui::{Chrome, Phase, Task, acquire_queue_lock, native_options};
use crate::{ffmpeg, icon, install, win};

/// What the sound switch is called.
const SOUNDS: &str = "haptics";

// ---------------------------------------------------------------------------------------------
// Measures and colors
// ---------------------------------------------------------------------------------------------

const WIDTH: f32 = 440.0;
const HEIGHT: f32 = 544.0;
/// The strip with the name and the close button; it also moves the window.
const TOP: f32 = 50.0;
const LEFT: f32 = 22.0;
const RIGHT: f32 = WIDTH - LEFT;
/// Space kept free at the bottom.
const BOTTOM: f32 = 14.0;
/// A section's heading.
const HEAD: f32 = 38.0;
/// A size's row: as tall as fits, between these. Below `ROW_TIGHT`, another section closes first.
const ROW_MAX: f32 = 50.0;
const ROW_TIGHT: f32 = 25.0;
const ROW_MIN: f32 = 19.0;
const APP_ROW: f32 = 40.0;
const FOOTER: f32 = 60.0;
const BUTTON: f32 = 42.0;
/// Room for the line of text above the footer: one line, or two for a problem.
const MESSAGE: f32 = 34.0;
const MESSAGE_LONG: f32 = 52.0;

const fn gray(v: u8) -> Color32 {
    Color32::from_gray(v)
}
/// The faintly cool gray of everything secondary.
const QUIET: Color32 = Color32::from_rgb(0xa3, 0xa3, 0xa5);
const WHITE: Color32 = Color32::WHITE;
const HEADING: Color32 = gray(0xee);
const MESSAGE_INK: Color32 = Color32::from_rgb(0xb5, 0xb5, 0xb8);
const MARK: Color32 = Color32::from_rgb(0x8e, 0x8e, 0x91);
const BLOCK_OFF: Color32 = Color32::from_rgb(0x33, 0x33, 0x35);
/// Blocks and switches before comprimo is installed.
const BLOCK_ASLEEP: Color32 = Color32::from_rgb(0x5a, 0x5a, 0x5c);

const GETTING_ENGINE: &str = "Getting the video engine";

const HOVER_SECS: f32 = 0.14;
const FADE_SECS: f64 = 0.24;
/// How long "put it back" stays after removing a size.
const UNDO_SECS: f64 = 7.0;

/// Sizes the − and + buttons step through.
const NICE_SIZES: [f64; 30] = [
    1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0, 12.0, 15.0, 20.0, 25.0, 30.0, 40.0, 50.0, 60.0, 75.0, 100.0, 125.0, 150.0,
    200.0, 250.0, 300.0, 400.0, 500.0, 750.0, 1000.0, 2000.0, 4000.0, 8000.0,
];

fn step_size(mb: f64, up: bool) -> f64 {
    if up {
        NICE_SIZES.iter().copied().find(|&s| s > mb + 0.01).unwrap_or(mb)
    } else {
        NICE_SIZES.iter().rev().copied().find(|&s| s < mb - 0.01).unwrap_or(1.0)
    }
}

/// What someone typed as a size: "25", "12.5" or "12,5".
fn parse_size(text: &str) -> Option<f64> {
    let mb = text.trim().replace(',', ".").parse::<f64>().ok()?;
    (mb.is_finite() && mb > 0.0).then(|| clean_mb(mb))
}

// ---------------------------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section {
    Sizes,
    App,
}

/// Where the sections go. Heights are of the open part, below the heading.
#[derive(Debug, PartialEq)]
struct Plan {
    row: f32,
    sizes: f32,
    app_top: f32,
    app: f32,
}

/// Fits the open sections between the title and whatever is at the bottom. `open` is in the order
/// they were opened; the oldest closes when there isn't room, but never `keep`.
fn plan(open: &mut Vec<Section>, keep: Option<Section>, rows: usize, below: f32) -> Plan {
    let room = HEIGHT - TOP - 2.0 * HEAD - BOTTOM - below;
    let app = 2.0 * APP_ROW;
    let need = |s: &Section| if *s == Section::Sizes { rows as f32 * ROW_TIGHT } else { app };
    while open.len() > 1 && open.iter().map(need).sum::<f32>() > room {
        let i = match keep {
            Some(keep) => open.iter().position(|s| *s != keep).unwrap_or(0),
            None => open.len() - 1,
        };
        open.remove(i);
    }
    let app = if open.contains(&Section::App) { app } else { 0.0 };
    let row = ((room - app) / rows as f32).floor().clamp(ROW_MIN, ROW_MAX);
    let sizes = if open.contains(&Section::Sizes) { rows as f32 * row } else { 0.0 };
    Plan { row, sizes, app_top: HEIGHT - BOTTOM - below - HEAD - app, app }
}

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

/// Why the window was opened.
#[derive(Clone, Copy, PartialEq)]
pub enum Start {
    Settings,
    Install,
    Uninstall,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Not on this PC yet.
    New,
    /// Installing or updating.
    Busy,
    /// Just installed or updated.
    Fresh,
    /// Installed; every day.
    Ready,
    /// Installed, but this is another copy, like a newer download.
    OtherCopy,
    /// "Remove comprimo?"
    Ask,
    Gone,
}

#[derive(Clone, Copy, PartialEq)]
enum Footer {
    None,
    /// One white button.
    Go,
    Blocks,
    Ask,
}

/// What a size's row remembers between frames, next to its preset.
struct Row {
    id: Id,
    /// Position in the list, gliding when rows above it come and go.
    slot: Glide,
    born: f64,
    level: u8,
    /// How lit each block is, and when it last popped.
    lit: [Glide; 4],
    popped: [f64; 4],
}

impl Row {
    fn new(id: usize, slot: usize, level: u8, born: f64) -> Self {
        let lit = std::array::from_fn(|i| Glide::new(if i < level as usize { 1.0 } else { 0.0 }));
        Row { id: Id::unique(("size", id)), slot: Glide::new(slot as f32), born, level, lit, popped: [f64::MIN; 4] }
    }

    fn set_level(&mut self, level: u8, now: f64, still: bool) {
        for i in 0..4 {
            let on = i < level as usize;
            if on && i >= self.level as usize && !still {
                self.popped[i] = now;
            }
            self.lit[i].to(if on { 1.0 } else { 0.0 }, now, if still { 0.0 } else { 0.14 });
        }
        self.level = level;
    }
}

struct Removed {
    preset: Preset,
    index: usize,
    row: Row,
    at: f64,
}

/// Installing or updating, and the blocks that show how far it is.
struct Job {
    task: Task<()>,
    message: &'static str,
    started: f64,
    /// The real progress, 0 to 1, a few frames behind it so blocks land one by one.
    shown: f32,
    landed: Vec<f64>,
}

impl Job {
    fn land(&mut self, shown: f32, now: f64) {
        self.shown = shown;
        let blocks = (shown * BLOCKS as f32).round() as usize;
        self.landed.truncate(blocks);
        let first = self.landed.len();
        self.landed.resize(blocks, now);
        // One tap per frame at most, for the last column that filled up.
        if let Some(column) = (first..blocks).rev().find(|i| i % BLOCK_ROWS == BLOCK_ROWS - 1).map(|i| i / BLOCK_ROWS)
            && shown < 1.0
        {
            let x = column as f32 / (BLOCK_COLUMNS - 1) as f32 * 2.0 - 1.0;
            sound::play(Cue::Block(column as u8 % sound::BLOCK_VARIANTS, sound::pan_bucket(x)));
        }
    }
}

pub fn run(start: Start) -> Result<(), String> {
    let cfg = Config::load();
    sound::init(cfg.sounds);
    let mut options = native_options(NAME, [WIDTH, HEIGHT]);
    options.viewport = options.viewport.with_minimize_button(false).with_decorations(false);
    #[cfg(feature = "preview")]
    crate::preview::window(&mut options);
    eframe::run_native(
        NAME,
        options,
        Box::new(move |cc| {
            theme::install(&cc.egui_ctx);
            // The window can't grow with its contents, so Ctrl and + would only cut them off.
            cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
            #[cfg(feature = "preview")]
            crate::preview::begin(&cc.egui_ctx, vec2(WIDTH, HEIGHT));
            Ok(Box::new(SettingsApp::new(cfg, start)))
        }),
    )
    .map_err(|e| e.to_string())
}

struct SettingsApp {
    cfg: Config,
    saved: Config,
    step: Step,
    /// Where "keep it" goes back to.
    before_ask: Step,
    start: Start,
    /// The first row is the default size; the rest match `cfg.presets`.
    rows: Vec<Row>,
    next_id: usize,
    removed: Option<Removed>,
    open: Vec<Section>,
    job: Option<Job>,
    last_job: Option<Job>,
    just_updated: bool,
    /// Something went wrong installing or saving: one sentence.
    problem: Option<String>,

    /// The number being typed, by its field's id.
    typing: Option<(Id, String)>,
    /// The name being typed.
    naming: Option<Id>,
    /// A text field to select completely as soon as the mouse is released.
    select: Option<Id>,
    focus: Option<Id>,
    /// The keyboard moved the focus last, so show where it is.
    keys: bool,

    row_height: Glide,
    sizes_height: Glide,
    app_top: Glide,
    app_height: Glide,
    awake: Glide,
    marks: [Glide; 2],
    sums: [Glide; 2],
    switch_popped: f64,
    /// The text above the footer: now, before, and when it changed.
    message: (String, String, f64),
    footer: (Footer, Footer, f64),
    step_at: f64,
    placed: bool,

    still: bool,
    chrome: Chrome,
    logo: Option<(u32, egui::TextureHandle)>,
    changed_at: Option<f64>,
}

impl SettingsApp {
    fn new(cfg: Config, start: Start) -> Self {
        let installed = install::is_installed();
        let step = match (start, installed, paths::running_from_install_dir()) {
            (Start::Uninstall, ..) => Step::Ask,
            (_, false, _) => Step::New,
            (_, true, true) => Step::Ready,
            (_, true, false) => Step::OtherCopy,
        };
        let rows: Vec<Row> = cfg.size_levels().iter().enumerate().map(|(i, &l)| Row::new(i, i, l, f64::MIN)).collect();
        SettingsApp {
            saved: cfg.clone(),
            step,
            before_ask: step,
            start,
            next_id: rows.len(),
            rows,
            removed: None,
            open: vec![Section::Sizes, Section::App],
            job: None,
            last_job: None,
            just_updated: false,
            problem: None,
            typing: None,
            naming: None,
            select: None,
            focus: None,
            keys: false,
            row_height: Glide::new(ROW_MAX),
            sizes_height: Glide::new(0.0),
            app_top: Glide::new(0.0),
            app_height: Glide::new(0.0),
            awake: Glide::new(1.0),
            marks: [Glide::new(1.0), Glide::new(1.0)],
            sums: [Glide::new(0.0), Glide::new(0.0)],
            switch_popped: f64::MIN,
            message: (String::new(), String::new(), f64::MIN),
            footer: (Footer::None, Footer::None, f64::MIN),
            step_at: f64::MIN,
            placed: false,
            still: !win::animations_enabled(),
            chrome: Chrome::default(),
            logo: None,
            changed_at: None,
            cfg,
        }
    }

    fn go(&mut self, step: Step, now: f64) {
        self.step = step;
        self.step_at = now;
    }

    // ---- installing ----

    fn start_install(&mut self, ctx: &egui::Context, now: f64) {
        self.cfg = self.cfg.clone().normalized();
        let cfg = self.cfg.clone();
        let updating = install::is_installed();
        self.just_updated = updating;
        self.problem = None;
        let message = match (ffmpeg::find_local().is_none(), updating) {
            (true, _) => GETTING_ENGINE,
            (false, true) => "Updating",
            (false, false) => "Installing",
        };
        let task = Task::spawn(ctx, move |report, cancel| {
            install::install(&cfg).map_err(|e| JobError::Failed(install::plain_words(&e)))?;
            if ffmpeg::find_local().is_none() {
                let _lock = acquire_queue_lock(report)?;
                ffmpeg::download(report, cancel).map_err(|e| match e {
                    JobError::Offline(_) => {
                        JobError::Failed(format!("No internet. {NAME} needs it once, to get its video engine."))
                    }
                    JobError::Stalled(_) => {
                        JobError::Failed("The download stopped. Check your internet, then try again.".into())
                    }
                    JobError::Failed(_) => {
                        JobError::Failed("The video engine didn’t arrive in one piece. Try again in a minute.".into())
                    }
                    JobError::Cancelled => JobError::Cancelled,
                })?;
            }
            Ok(())
        });
        self.job = Some(Job { task, message, started: now, shown: 0.0, landed: Vec::new() });
        sound::play(Cue::Start);
        self.go(Step::Busy, now);
    }

    /// Lands the blocks for what's done so far, and moves on the moment the work ends: nothing here
    /// waits for an animation.
    fn advance_job(&mut self, now: f64, dt: f32) {
        let Some(job) = &mut self.job else { return };
        let snapshot = job.task.snapshot();
        let failure = match snapshot.phase {
            Phase::Running => {
                // Behind by a tenth of a second at most. Straight back when the next source starts over.
                match snapshot.status.as_str() {
                    ffmpeg::DOWNLOADING => job.message = GETTING_ENGINE,
                    ffmpeg::RETRYING => job.message = "The download stopped. Trying again",
                    ffmpeg::SETTING_UP => job.message = "Setting up the video engine",
                    _ => {}
                }
                let real = snapshot.progress;
                let shown = if real < job.shown { real } else { job.shown + (real - job.shown) * (dt * 25.0).min(1.0) };
                job.land(shown, now);
                return;
            }
            Phase::Done(()) => None,
            Phase::Failed(e) => Some(e),
            Phase::Cancelled => Some(String::new()),
        };
        if let Some(e) = failure {
            // Failing in an instant would look like the button did nothing.
            if now < job.started + 0.35 {
                return;
            }
            sound::play(Cue::Error);
            self.problem = Some(e);
            self.go(if self.just_updated { Step::OtherCopy } else { Step::New }, now);
        } else {
            job.land(1.0, now);
            self.saved = self.cfg.clone();
            sound::play(Cue::Installed);
            self.go(Step::Fresh, now);
        }
        // Its blocks are still there while they fade.
        self.last_job = self.job.take();
    }

    // ---- removing ----

    fn ask(&mut self, now: f64) {
        self.before_ask = self.step;
        self.go(Step::Ask, now);
        self.focus = Some(keep_id());
    }

    fn keep(&mut self, ctx: &egui::Context, now: f64) {
        if self.start == Start::Uninstall {
            // Only opened to ask, from Windows Settings.
            ctx.send_viewport_cmd(ViewportCommand::Close);
        } else {
            self.go(self.before_ask, now);
        }
    }

    // ---- sizes ----

    fn mb(&mut self, row: usize) -> &mut f64 {
        if row == 0 { &mut self.cfg.default_mb } else { &mut self.cfg.presets[row - 1].mb }
    }

    fn row_of(&self, field: Id) -> Option<usize> {
        self.rows.iter().position(|r| r.id.with("mb") == field || r.id.with("name") == field)
    }

    /// The list including "add a size", which goes away when the list is full.
    fn list_rows(&self) -> usize {
        self.rows.len() + (self.cfg.presets.len() < MAX_PRESETS) as usize
    }

    fn insert(&mut self, preset: Preset, index: usize, now: f64) -> Id {
        self.cfg.presets.insert(index, preset);
        let row = Row::new(self.next_id, index + 1, self.cfg.size_levels()[index + 1], now);
        self.next_id += 1;
        let id = row.id;
        self.rows.insert(index + 1, row);
        self.make_room(Some(Section::Sizes));
        id
    }

    fn add(&mut self, now: f64) {
        self.removed = None;
        let mb = self.cfg.presets.last().map_or(10.0, |p| p.mb * 2.0).min(1000.0);
        let preset = Preset { name: self.cfg.next_preset_name(), mb };
        let id = self.insert(preset, self.cfg.presets.len(), now);
        self.focus = Some(id.with("name"));
        self.select = Some(id.with("name"));
    }

    fn remove(&mut self, index: usize, now: f64) {
        let preset = self.cfg.presets.remove(index);
        let row = self.rows.remove(index + 1);
        self.removed = Some(Removed { preset, index, row, at: now });
        if self.keys {
            self.focus = Some(Id::unique("put back"));
        }
    }

    fn put_back(&mut self, now: f64) {
        if let Some(r) = self.removed.take() {
            let id = self.insert(r.preset, r.index, now);
            if self.keys {
                self.focus = Some(id.with("mb"));
            }
        }
    }

    /// Text fields take effect when you leave them.
    fn finish_typing(&mut self, ctx: &egui::Context) {
        let focused = ctx.memory(|m| m.focused());
        if let Some((field, text)) = self.typing.take_if(|(field, _)| Some(*field) != focused)
            && !ctx.input(|i| i.key_pressed(Key::Escape))
        {
            self.commit(field, &text);
        }
        if let Some(field) = self.naming.take_if(|field| Some(*field) != focused) {
            self.finish_name(field);
        }
    }

    fn commit(&mut self, field: Id, text: &str) {
        if let (Some(row), Some(mb)) = (self.row_of(field), parse_size(text)) {
            *self.mb(row) = mb;
        }
    }

    fn finish_name(&mut self, field: Id) {
        if let Some(row) = self.row_of(field).filter(|&row| self.cfg.presets[row - 1].name.trim().is_empty()) {
            self.cfg.presets[row - 1].name = self.cfg.next_preset_name();
        }
    }

    // ---- saving ----

    /// Saves a moment after the last change, once comprimo is installed.
    fn autosave(&mut self, ctx: &egui::Context, now: f64) {
        let saves = matches!(self.step, Step::Fresh | Step::Ready | Step::OtherCopy);
        let naming = self.cfg.presets.iter().any(|p| p.name.trim().is_empty());
        if !saves || naming || self.cfg == self.saved {
            self.changed_at = None;
            return;
        }
        let since = *self.changed_at.get_or_insert(now);
        if now - since > 0.6 && !ctx.egui_is_using_pointer() {
            self.changed_at = None;
            let result = self.store();
            sound::play(if result.is_ok() { Cue::Save } else { Cue::Error });
            self.problem = result.err().map(|e| install::plain_words(&e));
            // Don't try again until something else changes.
            self.saved = self.cfg.clone();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
    }

    fn store(&self) -> std::io::Result<()> {
        let cfg = self.cfg.clone().normalized();
        cfg.save()?;
        install::register_menu(&paths::installed_exe(), &cfg)
    }

    // ---- layout ----

    fn asking(&self) -> bool {
        matches!(self.step, Step::Ask | Step::Gone)
    }

    fn make_room(&mut self, keep: Option<Section>) {
        if !self.asking() {
            let (rows, below) = (self.list_rows(), self.below());
            plan(&mut self.open, keep, rows, below);
        }
    }

    /// Height of the message and the footer.
    fn below(&self) -> f32 {
        let footer = if self.footer_kind() == Footer::None { 0.0 } else { FOOTER };
        let message = match (&self.problem, self.words().is_empty()) {
            (Some(_), _) => MESSAGE_LONG,
            (None, false) => MESSAGE,
            (None, true) => 0.0,
        };
        footer + message
    }

    fn footer_kind(&self) -> Footer {
        match self.step {
            Step::New | Step::OtherCopy => Footer::Go,
            Step::Busy => Footer::Blocks,
            Step::Ask => Footer::Ask,
            Step::Fresh | Step::Ready | Step::Gone => Footer::None,
        }
    }

    fn words(&self) -> String {
        if let Some(problem) = self.problem.as_ref().filter(|_| !self.asking()) {
            return problem.clone();
        }
        match self.step {
            Step::New => "Adds itself to the right-click menu of your videos".into(),
            Step::Busy => self.job.as_ref().map_or("", |j| j.message).into(),
            Step::Fresh if self.just_updated => "Updated".into(),
            Step::Fresh if install::needs_more_options() => "Now right-click a video, then “Show more options”".into(),
            Step::Fresh => "Now right-click a video".into(),
            Step::OtherCopy => update_words(env!("CARGO_PKG_VERSION"), install::installed_version().as_deref()).0,
            Step::Ask => format!("Remove {NAME}? Your videos stay as they are."),
            Step::Ready | Step::Gone => String::new(),
        }
    }

    /// Sends everything towards where it belongs now.
    fn arrange(&mut self, now: f64) {
        let below = self.below();
        let rows = self.list_rows();
        let asking = self.asking();
        let (plan, open) = if asking {
            let closed = Plan { row: ROW_TIGHT, sizes: 0.0, app_top: TOP + HEAD, app: 0.0 };
            (closed, [false; 2])
        } else {
            let plan = plan(&mut self.open, None, rows, below);
            (plan, [Section::Sizes, Section::App].map(|s| self.open.contains(&s)))
        };
        let glide = if self.still || !self.placed { 0.0 } else { 0.32 };
        self.row_height.ease(if open[0] { plan.row } else { ROW_TIGHT }, now, glide, SETTLE);
        self.sizes_height.ease(plan.sizes, now, glide, SETTLE);
        self.app_top.ease(plan.app_top, now, glide, SETTLE);
        self.app_height.ease(plan.app, now, glide, SETTLE);
        for (i, open) in open.into_iter().enumerate() {
            self.marks[i].ease(if open { 1.0 } else { 0.0 }, now, glide * 0.875, SETTLE);
            self.sums[i].to(if open { 0.0 } else { 1.0 }, now, glide * 0.625);
        }
        let asleep = matches!(self.step, Step::New | Step::Busy);
        self.awake.to(if asleep { 0.0 } else { 1.0 }, now, glide);
        for (i, (row, level)) in self.rows.iter_mut().zip(self.cfg.size_levels()).enumerate() {
            row.slot.ease(i as f32, now, glide, SETTLE);
            if row.level != level {
                row.set_level(level, now, self.still);
            }
        }

        let words = self.words();
        if words != self.message.0 {
            self.message = (words, std::mem::take(&mut self.message.0), if self.placed { now } else { f64::MIN });
        }
        let footer = self.footer_kind();
        if footer != self.footer.0 {
            self.footer = (footer, self.footer.0, if self.placed { now } else { f64::MIN });
        }
        self.placed = true;
    }

    fn moving(&self, now: f64) -> bool {
        let glides = [&self.row_height, &self.sizes_height, &self.app_top, &self.app_height, &self.awake];
        let recent = |at: f64| now - at < 0.6;
        glides.into_iter().chain(&self.marks).chain(&self.sums).any(|g| g.moving(now))
            || self.rows.iter().any(|r| {
                r.slot.moving(now)
                    || recent(r.born)
                    || r.lit.iter().any(|g| g.moving(now))
                    || r.popped.iter().any(|&t| recent(t))
            })
            || [self.switch_popped, self.message.2, self.footer.2, self.step_at].into_iter().any(recent)
            || self.removed.as_ref().is_some_and(|r| recent(r.at) || now - r.at > UNDO_SECS - 0.1)
    }

    /// 0 to 1 over `secs` from `since`, or 1 at once with animations off.
    fn ramp(&self, since: f64, secs: f64, now: f64) -> f32 {
        if self.still { 1.0 } else { ((now - since) / secs).clamp(0.0, 1.0) as f32 }
    }

    /// A landing block's extra size: it starts bigger and settles.
    fn pop(&self, since: f64, now: f64) -> f32 {
        1.0 + 0.32 * (1.0 - self.ramp(since, 0.16, now)).powi(2)
    }

    // ---- drawing ----

    fn top(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let bar = Rect::from_min_max(Pos2::ZERO, pos2(WIDTH, TOP));
        if ui.interact(bar, Id::unique("move window"), Sense::DRAG).drag_started_by(egui::PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        // The app icon, drawn for exactly the pixels it covers.
        let size = 22.0;
        let px = (size * ctx.pixels_per_point()).round() as u32;
        if self.logo.as_ref().is_none_or(|(at, _)| *at != px) {
            let image = egui::ColorImage::from_rgba_unmultiplied([px as usize; 2], &icon::rgba(px));
            self.logo = Some((px, ctx.load_texture("logo", image, egui::TextureOptions::NEAREST)));
        }
        if let Some((px, logo)) = &self.logo {
            let min = snap(ui, pos2(LEFT, 14.0));
            let rect = Rect::from_min_size(min, Vec2::splat(*px as f32 / ctx.pixels_per_point()));
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            ui.painter().image(logo.id(), rect, uv, WHITE);
        }
        text(ui, 55.0, 25.0, Align::Min, NAME, &font(18.0, true), HEADING);

        let rect = Rect::from_min_size(pos2(394.0, 0.0), vec2(46.0, 34.0));
        let close = press(ui, rect, Id::unique("close"), true);
        let hot = self.warmth(ui, &close);
        ui.painter().rect_filled(rect, 0, Color32::from_rgb(0xc4, 0x2b, 0x1c).gamma_multiply(hot));
        cross(ui, rect.center(), 1.1, blend(gray(0xb5), WHITE, hot));
        self.ring(ui, &close, rect.shrink(3.0));
        if close.clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn heading(&mut self, ui: &mut Ui, section: Section, top: f32, now: f64) {
        let i = section as usize;
        let rect = Rect::from_min_size(pos2(0.0, top), vec2(WIDTH, HEAD));
        let r = press(ui, rect, Id::unique(("section", i)), !self.asking() && self.step != Step::Busy);
        let hot = self.warmth(ui, &r);
        let title = ["sizes", "app"][i];
        let y = rect.center().y;
        let title = text(ui, LEFT, y, Align::Min, title, &font(15.0, true), HEADING);

        let shown = self.sums[i].at(now);
        if shown > 0.0 {
            let (sum, count) = match section {
                Section::Sizes => {
                    let all = self.rows.len();
                    let sizes = std::iter::once(self.cfg.default_mb).chain(self.cfg.presets.iter().map(|p| p.mb));
                    let list = sizes.map(fmt_mb).collect::<Vec<_>>().join(", ");
                    (if all > 7 { format!("{all} sizes") } else { format!("{list} MB") }, format!("{all} sizes"))
                }
                Section::App => {
                    let sum = format!("{SOUNDS} {}", if self.cfg.sounds { "on" } else { "off" });
                    (sum.clone(), sum)
                }
            };
            let fits = width(ui, &sum, &font(14.0, false)) <= 392.0 - title.right() - 12.0;
            let color = blend(QUIET, Color32::from_rgb(0xd6, 0xd6, 0xd8), hot).gamma_multiply(shown);
            text(ui, 392.0, y + 1.0, Align::Max, if fits { &sum } else { &count }, &font(14.0, false), color);
        }

        // Three blocks that point down when open and right when closed.
        let t = self.marks[i].at(now);
        let color = blend(MARK, WHITE, hot);
        for (open, closed) in [((0.0, 3.0), (2.0, 0.0)), ((5.0, 8.0), (7.0, 5.0)), ((10.0, 3.0), (2.0, 10.0))] {
            let at = pos2(404.0, y - 7.0) + vec2(egui::lerp(closed.0..=open.0, t), egui::lerp(closed.1..=open.1, t));
            block(ui, at, 4.0, 1.0, 0.0, color);
        }
        self.ring(ui, &r, rect.shrink(3.0));
        if r.clicked() {
            match self.open.iter().position(|s| *s == section) {
                Some(i) => {
                    self.open.remove(i);
                }
                None => self.open.push(section),
            }
            self.make_room(Some(section));
        }
    }

    fn sizes(&mut self, ui: &mut Ui, enabled: bool, now: f64) {
        let top = TOP + HEAD;
        let height = self.row_height.at(now);
        let mut remove = None;
        for i in 0..self.rows.len() {
            let y = top + (self.rows[i].slot.at(now) + 0.5) * height;
            let t = self.ramp(self.rows[i].born, 0.22, now);
            let settle = 1.0 - (1.0 - t).powi(4);
            ui.scope(|ui| {
                ui.multiply_opacity(settle);
                if self.size_row(ui, i, y - 10.0 * (1.0 - settle), enabled, now) {
                    remove = Some(i - 1);
                }
            });
        }

        // A removed size fades where it was.
        if let Some(r) = &self.removed {
            let t = self.ramp(r.at, 0.14, now);
            if t < 1.0 {
                let y = top + (r.row.slot.at(r.at) + 0.5) * height;
                ui.scope(|ui| {
                    ui.multiply_opacity(1.0 - t);
                    self.meter(ui, &r.row, y, false, 0.0, now);
                    let name = elide(ui, &r.preset.name, &font(14.0, false), 202.0);
                    text(ui, 52.0, y, Align::Min, &name, &font(14.0, false), gray(0xd8));
                    number(ui, y, &fmt_mb(r.preset.mb));
                    step_sign(ui, 264.0, y, false, QUIET);
                    step_sign(ui, 396.0, y, true, QUIET);
                });
            }
        }

        if self.cfg.presets.len() < MAX_PRESETS {
            let slot = self.rows.last().map_or(0.0, |r| r.slot.at(now)) + 1.5;
            self.add_row(ui, top + slot * height, enabled, now);
        }
        if let Some(i) = remove {
            self.remove(i, now);
        }
    }

    /// One size. Returns true when its remove button was pressed.
    fn size_row(&mut self, ui: &mut Ui, i: usize, y: f32, enabled: bool, now: f64) -> bool {
        let id = self.rows[i].id;
        let half = (self.row_height.at(now) / 2.0).min(14.0);
        let mut removed = false;

        // The blocks turn into a remove button.
        let mut hot = 0.0;
        if i > 0 {
            let rect = Rect::from_center_size(pos2(LEFT + 10.0, y), vec2(20.0, 20.0f32.min(half * 2.0)));
            let r = press(ui, rect, id.with("remove"), enabled);
            hot = self.warmth(ui, &r).max(if self.keys && r.has_focus() { 1.0 } else { 0.0 });
            removed = r.clicked();
            self.ring(ui, &r, rect.expand(2.0));
        }
        self.meter(ui, &self.rows[i], y, i == 0, hot, now);
        if hot > 0.0 {
            cross(ui, pos2(LEFT + 10.0, y), 1.1, WHITE.gamma_multiply(hot));
        }

        if i == 0 {
            text(ui, 52.0, y, Align::Min, "default", &font(14.0, true), WHITE);
        } else {
            self.name(ui, i, y, enabled);
        }

        let field = id.with("mb");
        let focused = ui.memory(|m| m.has_focus(field));
        if focused {
            let (up, down) = ui.input_mut(|input| {
                let none = egui::Modifiers::NONE;
                (input.consume_key(none, Key::ArrowUp), input.consume_key(none, Key::ArrowDown))
            });
            if up || down {
                let from = self.typing.take().and_then(|(_, text)| parse_size(&text)).unwrap_or(*self.mb(i));
                *self.mb(i) = step_size(from, up);
                self.select = Some(field);
            }
        }
        for (up, x) in [(false, 264.0), (true, 396.0)] {
            let rect = Rect::from_min_max(pos2(x, y - half), pos2(x + 28.0, y + half));
            let r = press(ui, rect, id.with(("step", up)), enabled);
            let hot = self.warmth(ui, &r);
            let fill = if r.is_pointer_button_down_on() {
                Color32::from_rgb(0x33, 0x33, 0x36)
            } else {
                Color32::from_rgb(0x23, 0x23, 0x25).gamma_multiply(hot)
            };
            ui.painter().rect_filled(rect, 4, fill);
            let ink = blend(QUIET, WHITE, hot);
            step_sign(ui, x, y, up, ink);
            self.ring(ui, &r, rect);
            if r.clicked() {
                *self.mb(i) = step_size(*self.mb(i), up);
            }
            if !up {
                self.number_field(ui, i, y, enabled);
            }
        }
        removed
    }

    fn name(&mut self, ui: &mut Ui, i: usize, y: f32, enabled: bool) {
        let id = self.rows[i].id.with("name");
        let font = font(14.0, false);
        let focused = ui.memory(|m| m.has_focus(id));
        let area = Rect::from_min_max(pos2(52.0, y - 12.0), pos2(254.0, y + 12.0));
        let preset = &mut self.cfg.presets[i - 1];
        let shown = if focused { None } else { Some(elide(ui, &preset.name, &font, area.width())) };
        // Until it's edited, a name that's too long ends in "…", which a text field can't do.
        let ink = if focused { WHITE } else { Color32::TRANSPARENT };
        let r = field(ui, id, &mut preset.name, area, y, &font, ink, Align::Min, enabled);
        if let Some(shown) = shown {
            text(ui, area.left(), y, Align::Min, &shown, &font, gray(0xd8));
            if shown != preset.name && enabled {
                r.on_hover_text(&preset.name);
            }
        }
        if focused {
            self.naming = Some(id);
            underline_field(ui, area);
            self.select_all(ui, id);
        }
    }

    fn number_field(&mut self, ui: &mut Ui, i: usize, y: f32, enabled: bool) {
        let id = self.rows[i].id.with("mb");
        let area = Rect::from_min_max(pos2(302.0, y - 12.0), pos2(356.0, y + 12.0));
        let value = fmt_mb(*self.mb(i));
        let focused = ui.memory(|m| m.has_focus(id));
        if focused && self.typing.as_ref().is_none_or(|(f, _)| *f != id) {
            self.typing = Some((id, value.clone()));
            self.select = Some(id);
        }
        // Clicking "MB" edits the number too.
        let unit = Rect::from_min_max(area.right_top(), pos2(386.0, area.bottom()));
        if enabled && ui.interact(unit, id.with("unit"), Sense::CLICK).clicked() {
            self.focus = Some(id);
        }
        let mut idle = value;
        let buffer = match &mut self.typing {
            Some((f, text)) if *f == id => text,
            _ => &mut idle,
        };
        field(ui, id, buffer, area, y, &font(14.0, false), WHITE, Align::Max, enabled);
        unit_label(ui, y);
        if focused {
            underline_field(ui, area);
            self.select_all(ui, id);
        }
    }

    fn select_all(&mut self, ui: &Ui, id: Id) {
        if self.select != Some(id) || ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
            return;
        }
        self.select = None;
        let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        let text = match (&self.typing, self.row_of(id)) {
            (Some((f, text)), _) if *f == id => text.clone(),
            (_, Some(row)) if row > 0 => self.cfg.presets[row - 1].name.clone(),
            _ => return,
        };
        state.cursor.set_char_range(Some(egui::text::CCursorRange::select_all_str(&text)));
        state.store(ui.ctx(), id);
        ui.ctx().request_repaint();
    }

    fn meter(&self, ui: &Ui, row: &Row, y: f32, default: bool, hidden: f32, now: f64) {
        let on = blend(BLOCK_ASLEEP, if default { WHITE } else { gray(0xcf) }, self.awake.at(now));
        // A little smaller when the rows are packed, so one size's blocks don't touch the next one's.
        let cell = 7.0 + ((self.row_height.at(now) - 20.0) / 5.0).clamp(0.0, 1.0);
        // Filled like the right-click menu's blocks: right to left, bottom to top.
        for (i, (column, line)) in [(1, 1), (0, 1), (1, 0), (0, 0)].into_iter().enumerate() {
            let at = pos2(
                LEFT + 10.0 - cell - 1.0 + column as f32 * (cell + 2.0),
                y - cell - 1.0 + line as f32 * (cell + 2.0),
            );
            let color = blend(BLOCK_OFF, on, row.lit[i].at(now));
            block(ui, at, cell, self.pop(row.popped[i], now), 1.0, color.gamma_multiply(1.0 - hidden));
        }
    }

    fn add_row(&mut self, ui: &mut Ui, y: f32, enabled: bool, now: f64) {
        let font = font(14.0, false);
        let label = "add a size";
        let half = (self.row_height.at(now) / 2.0).min(13.0);
        let rect = Rect::from_min_max(pos2(LEFT, y - half), pos2(52.0 + width(ui, label, &font), y + half));
        let r = press(ui, rect, Id::unique("add"), enabled);
        let ink = blend(QUIET, WHITE, self.warmth(ui, &r));
        bar(ui, pos2(LEFT + 10.0, y), vec2(12.0, 2.0), ink);
        bar(ui, pos2(LEFT + 10.0, y), vec2(2.0, 12.0), ink);
        text(ui, 52.0, y, Align::Min, label, &font, ink);
        self.ring(ui, &r, rect.expand(2.0));

        let mut back = false;
        if let Some(removed) = &self.removed {
            let age = now - removed.at;
            let alpha = self.ramp(removed.at, FADE_SECS, now)
                * if self.still { 1.0 } else { ((UNDO_SECS - age) / FADE_SECS).clamp(0.0, 1.0) as f32 };
            let room = RIGHT - rect.right() - 24.0 - width(ui, "put  back", &font);
            let label = format!("put {} back", elide(ui, &removed.preset.name, &font, room));
            back = self.link(
                ui,
                Id::unique("put back"),
                RIGHT,
                y,
                Align::Max,
                &label,
                WHITE.gamma_multiply(alpha),
                enabled,
            );
            ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((UNDO_SECS - age - 0.2).max(0.02)));
            if age > UNDO_SECS && !ui.memory(|m| m.has_focus(Id::unique("put back"))) {
                self.removed = None;
            }
        }
        if back {
            self.put_back(now);
        } else if r.clicked() {
            self.add(now);
        }
    }

    fn app(&mut self, ui: &mut Ui, top: f32, enabled: bool, now: f64) {
        let rect = Rect::from_min_size(pos2(LEFT, top), vec2(RIGHT - LEFT, APP_ROW));
        let y = rect.center().y;
        let r = press(ui, rect, Id::unique("sounds"), enabled);
        let hot = self.warmth(ui, &r);
        let time = if self.still { 0.0 } else { HOVER_SECS };
        let on = ui.ctx().animate_bool_with_time(Id::unique("sounds on"), self.cfg.sounds, time);
        let ink = blend(Color32::from_rgb(0x97, 0x97, 0x9a), HEADING, on);
        text(ui, LEFT, y, Align::Min, SOUNDS, &font(14.0, false), blend(ink, WHITE, hot));
        let fill = blend(Color32::from_rgb(0x2a, 0x2a, 0x2c), gray(0xe2), on);
        block(ui, pos2(400.0, y - 9.0), 18.0, self.pop(self.switch_popped, now), 2.0, fill);
        self.ring(ui, &r, rect.expand2(vec2(4.0, -2.0)));
        if r.clicked() {
            self.cfg.sounds = !self.cfg.sounds;
            if self.cfg.sounds {
                self.switch_popped = now;
                sound::set_enabled(true);
                sound::play(Cue::ToggleOn);
            } else {
                sound::play(Cue::ToggleOff);
                sound::set_enabled(false);
            }
        }

        let y = y + APP_ROW;
        text(ui, RIGHT, y, Align::Max, env!("CARGO_PKG_VERSION"), &font(14.0, false), MARK);
        let awake = self.awake.at(now);
        if awake > 0.0 {
            let ink = QUIET.gamma_multiply(awake);
            let enabled = enabled && awake >= 1.0;
            if self.link(ui, Id::unique("uninstall"), LEFT, y, Align::Min, "uninstall", ink, enabled) {
                self.ask(now);
            }
        }
    }

    /// Quiet text that underlines when pointed at.
    #[expect(clippy::too_many_arguments)]
    fn link(&self, ui: &Ui, id: Id, x: f32, y: f32, side: Align, label: &str, ink: Color32, enabled: bool) -> bool {
        let font = font(14.0, false);
        let w = width(ui, label, &font);
        let left = if side == Align::Min { x } else { x - w };
        let rect = Rect::from_min_size(pos2(left, y - 13.0), vec2(w, 26.0));
        let r = press(ui, rect, id, enabled);
        let hot = self.warmth(ui, &r);
        let color = blend(ink, WHITE.gamma_multiply(ink.a() as f32 / 255.0), hot);
        text(ui, x, y, side, label, &font, color);
        let line = pos2(rect.center().x, y + 9.0);
        bar(ui, line, vec2(w, 1.0), color.gamma_multiply(hot));
        self.ring(ui, &r, rect.expand2(vec2(5.0, 1.0)));
        r.clicked()
    }

    fn bottom(&mut self, ui: &mut Ui, now: f64) {
        // The line of text: one fades out, then the next fades in.
        let t = self.ramp(self.message.2, FADE_SECS, now);
        let (new, old) = (self.message.0.clone(), self.message.1.clone());
        for (words, alpha, footer) in [(old, 1.0 - 2.0 * t, self.footer.1), (new, 2.0 * t - 1.0, self.footer.0)] {
            if alpha <= 0.0 || words.is_empty() {
                continue;
            }
            if words.starts_with("Remove ") {
                let ink = HEADING.gamma_multiply(alpha);
                text(ui, LEFT, TOP + 2.0 * HEAD + 46.5, Align::Min, &words, &font(17.0, false), ink);
                continue;
            }
            let below = if footer == Footer::None { 0.0 } else { FOOTER };
            let lines = wrap(ui, &words, &font(14.0, false), RIGHT - LEFT);
            for (i, line) in lines.iter().rev().enumerate() {
                let y = HEIGHT - BOTTOM - below - 17.0 - 20.0 * i as f32;
                let ink = MESSAGE_INK.gamma_multiply(alpha);
                text(ui, WIDTH / 2.0, y, Align::Center, line, &font(14.0, false), ink);
            }
        }

        let t = self.ramp(self.footer.2, FADE_SECS, now);
        let (new, old) = (self.footer.0, self.footer.1);
        if t < 0.5 {
            self.draw_footer(ui, old, 1.0 - 2.0 * t, false, now);
        }
        // Not visible yet at first, but there for the keyboard.
        self.draw_footer(ui, new, (2.0 * t - 1.0).max(0.0), true, now);
    }

    fn draw_footer(&mut self, ui: &mut Ui, kind: Footer, alpha: f32, enabled: bool, now: f64) {
        let ctx = ui.ctx().clone();
        let row = Rect::from_min_size(pos2(LEFT, HEIGHT - 18.0 - BUTTON), vec2(RIGHT - LEFT, BUTTON));
        ui.scope(|ui| {
            ui.multiply_opacity(alpha);
            match kind {
                Footer::None => {}
                Footer::Go => {
                    let label = match self.step {
                        _ if self.problem.is_some() => "try again".into(),
                        Step::OtherCopy => {
                            update_words(env!("CARGO_PKG_VERSION"), install::installed_version().as_deref()).1
                        }
                        _ => "install".into(),
                    };
                    if self.button(ui, row, Id::unique("go"), &label, true, enabled) && self.job.is_none() {
                        self.start_install(&ctx, now);
                    }
                }
                Footer::Ask => {
                    let half = (row.width() - 10.0) / 2.0;
                    let (keep, remove) = (row.with_max_x(row.left() + half), row.with_min_x(row.right() - half));
                    if self.button(ui, keep, keep_id(), "keep it", false, enabled) {
                        self.keep(&ctx, now);
                    }
                    if self.button(ui, remove, Id::unique("remove"), "remove", true, enabled) {
                        install::uninstall();
                        self.go(Step::Gone, now);
                        self.focus = Some(Id::unique("done"));
                    }
                }
                Footer::Blocks => self.blocks(ui, row.center().y, now),
            }
        });
    }

    fn blocks(&self, ui: &Ui, y: f32, now: f64) {
        let none = Vec::new();
        let (landed, shown) =
            self.job.as_ref().or(self.last_job.as_ref()).map_or((&none, 0.0), |j| (&j.landed, j.shown));
        for i in 0..BLOCKS {
            let (column, line) = (i / BLOCK_ROWS, BLOCK_ROWS - 1 - i % BLOCK_ROWS);
            let at = pos2(LEFT + column as f32 * 12.0, y - 16.5 + line as f32 * 12.0);
            match landed.get(i) {
                Some(&t) => block(ui, at, 9.0, self.pop(t, now), 2.0, gray(214)),
                None => block(ui, at, 9.0, 1.0, 2.0, gray(32)),
            }
        }
        let percent = format!("{:.0}%", shown * 100.0);
        text(ui, RIGHT, y, Align::Max, &percent, &font(14.0, false), gray(0xcf));
    }

    fn button(&self, ui: &Ui, rect: Rect, id: Id, label: &str, white: bool, enabled: bool) -> bool {
        let r = press(ui, rect, id, enabled);
        let hot = self.warmth(ui, &r);
        let (rest, over, ink) = if white {
            (gray(0xf1), WHITE, gray(0x11))
        } else {
            (Color32::from_rgb(0x29, 0x29, 0x2b), Color32::from_rgb(0x39, 0x39, 0x3c), HEADING)
        };
        ui.painter().rect_filled(rect, 4, blend(rest, over, hot));
        text(ui, rect.center().x, rect.center().y, Align::Center, label, &font(14.0, true), ink);
        self.ring(ui, &r, rect.expand(2.0));
        r.clicked()
    }

    fn gone(&mut self, ui: &mut Ui, now: f64) {
        let t = self.ramp(self.step_at + 0.2, 0.3, now);
        ui.scope(|ui| {
            ui.multiply_opacity(t);
            text(ui, WIDTH / 2.0, 268.0, Align::Center, &format!("{NAME} is gone"), &font(20.0, true), HEADING);
            let rect = Rect::from_min_size(pos2(145.0, 298.0), vec2(150.0, BUTTON));
            if self.button(ui, rect, Id::unique("done"), "close", false, true) {
                ui.ctx().send_viewport_cmd(ViewportCommand::Close);
            }
        });
    }

    /// How far into its hover color something is.
    fn warmth(&self, ui: &Ui, r: &Response) -> f32 {
        let secs = if self.still { 0.0 } else { HOVER_SECS };
        ui.ctx().animate_bool_with_time(r.id.with("hot"), r.hovered(), secs)
    }

    /// Shows where the keyboard is.
    fn ring(&self, ui: &Ui, r: &Response, rect: Rect) {
        if self.keys && r.has_focus() {
            // Drawn above the section's edge, so it's never cut off.
            let painter = ui.painter().with_clip_rect(ui.ctx().content_rect());
            painter.rect_stroke(rect, 4, Stroke::new(2.0, WHITE), egui::StrokeKind::Outside);
        }
    }
}

fn keep_id() -> Id {
    Id::unique("keep")
}

const BLOCK_COLUMNS: usize = 27;
const BLOCK_ROWS: usize = 3;
const BLOCKS: usize = BLOCK_COLUMNS * BLOCK_ROWS;

/// What to say, and what the button says, when this copy isn't the installed one.
fn update_words(mine: &str, installed: Option<&str>) -> (String, String) {
    let parts = |v: &str| v.split('.').map(|p| p.parse().unwrap_or(0)).collect::<Vec<u32>>();
    let Some(installed) = installed else {
        return (format!("{NAME} is already installed. Your sizes stay."), "update".into());
    };
    match parts(mine).cmp(&parts(installed)) {
        std::cmp::Ordering::Greater => {
            (format!("You have {installed}. Your sizes stay as they are."), format!("update to {mine}"))
        }
        std::cmp::Ordering::Equal => ("This version is already installed".into(), "install again".into()),
        std::cmp::Ordering::Less => {
            (format!("You already have a newer one, {installed}"), format!("go back to {mine}"))
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Drawing by hand
// ---------------------------------------------------------------------------------------------

fn font(size: f32, bold: bool) -> FontId {
    FontId::new(size, if bold { semibold() } else { FontFamily::Proportional })
}

fn snap(ui: &Ui, p: Pos2) -> Pos2 {
    let ppp = ui.ctx().pixels_per_point();
    pos2((p.x * ppp).round() / ppp, (p.y * ppp).round() / ppp)
}

/// Where the baseline goes for text of this size centered on `y`, on a whole pixel. Capitals and
/// digits end up level with the middle of the blocks, switches and buttons next to them.
fn baseline(ui: &Ui, y: f32, size: f32) -> f32 {
    let ppp = ui.ctx().pixels_per_point();
    let below = match size as u32 {
        ..=14 => 5.0,
        15 | 18 => 6.0,
        17 => 6.6,
        _ => 7.8,
    };
    ((y + below) * ppp).round() / ppp
}

/// How far a font's baseline is below the top of its line.
fn ascent(ui: &Ui, font: &FontId) -> f32 {
    let galley = ui.painter().layout_no_wrap("0".into(), font.clone(), WHITE);
    galley.rows[0].pos.y + galley.rows[0].glyphs[0].pos.y
}

fn width(ui: &Ui, s: &str, font: &FontId) -> f32 {
    ui.painter().layout_no_wrap(s.into(), font.clone(), WHITE).size().x
}

/// One line, centered on `y`; `x` is its left edge, middle or right edge.
fn text(ui: &Ui, x: f32, y: f32, side: Align, s: &str, font: &FontId, color: Color32) -> Rect {
    let top = baseline(ui, y, font.size) - ascent(ui, font);
    let galley = ui.painter().layout_no_wrap(s.into(), font.clone(), color);
    let rect = Align2([side, Align::Min]).anchor_size(pos2(x, top), galley.size());
    ui.painter().galley(rect.min, galley, color);
    rect
}

/// `s`, or as much of it as fits followed by "…".
fn elide(ui: &Ui, s: &str, font: &FontId, max: f32) -> String {
    if width(ui, s, font) <= max {
        return s.into();
    }
    let mut chars: Vec<char> = s.chars().collect();
    while chars.pop().is_some() {
        let short = chars.iter().collect::<String>().trim_end().to_string() + "…";
        if width(ui, &short, font) <= max {
            return short;
        }
    }
    "…".into()
}

fn wrap(ui: &Ui, s: &str, font: &FontId, max: f32) -> Vec<String> {
    let galley = ui.painter().layout(s.into(), font.clone(), WHITE, max);
    galley.rows.iter().map(|r| r.glyphs.iter().map(|g| g.chr).collect::<String>().trim().to_string()).collect()
}

fn number(ui: &Ui, y: f32, value: &str) {
    text(ui, 356.0, y, Align::Max, value, &font(14.0, false), WHITE);
    unit_label(ui, y);
}

/// "MB", smaller but on the number's line.
fn unit_label(ui: &Ui, y: f32) {
    let small = font(12.0, false);
    let galley = ui.painter().layout_no_wrap("MB".into(), small.clone(), QUIET);
    ui.painter().galley(pos2(360.0, baseline(ui, y, 14.0) - ascent(ui, &small)), galley, QUIET);
}

/// A square block, `pop` times its size around its middle.
fn block(ui: &Ui, min: Pos2, size: f32, pop: f32, radius: f32, color: Color32) {
    let rect = Rect::from_min_size(snap(ui, min), Vec2::splat(size));
    let rect = if pop > 1.0 { Rect::from_center_size(rect.center(), rect.size() * pop) } else { rect };
    ui.painter().rect_filled(rect, radius, color);
}

/// A line that fills whole pixels.
fn bar(ui: &Ui, center: Pos2, size: Vec2, color: Color32) {
    let ppp = ui.ctx().pixels_per_point();
    let whole = |v: f32| (v * ppp).round().max(1.0) / ppp;
    let size = vec2(whole(size.x), whole(size.y));
    ui.painter().rect_filled(Rect::from_min_size(snap(ui, center - size / 2.0), size), 0, color);
}

/// The − or + of a 28-point button whose left edge is `x`.
fn step_sign(ui: &Ui, x: f32, y: f32, up: bool, color: Color32) {
    let center = pos2(x + 14.0, y);
    bar(ui, center, vec2(10.0, 1.5), color);
    if up {
        bar(ui, center, vec2(1.5, 10.0), color);
    }
}

fn cross(ui: &Ui, c: Pos2, width: f32, color: Color32) {
    let d = 4.5;
    for (a, b) in [((-d, -d), (d, d)), ((-d, d), (d, -d))] {
        ui.painter().line_segment([c + a.into(), c + b.into()], Stroke::new(width, color));
    }
}

fn underline_field(ui: &Ui, area: Rect) {
    let line = Rect::from_min_size(area.left_bottom(), vec2(area.width(), 2.0));
    ui.painter().rect_filled(line, 0, WHITE);
}

fn press(ui: &Ui, rect: Rect, id: Id, enabled: bool) -> Response {
    if !enabled {
        // Nowhere, so it doesn't light up under the pointer either.
        return ui.interact(Rect::NOTHING, id.with("off"), Sense::hover());
    }
    ui.interact(rect, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A bare text field whose text sits exactly where [`text`] would draw it.
#[expect(clippy::too_many_arguments)]
fn field(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    area: Rect,
    y: f32,
    font: &FontId,
    ink: Color32,
    side: Align,
    enabled: bool,
) -> Response {
    // The whole height of the row's text area is clickable, not just the letters.
    if enabled && ui.interact(area, id.with("area"), Sense::CLICK).clicked() {
        ui.memory_mut(|m| m.request_focus(id));
    }
    let top = baseline(ui, y, font.size) - ascent(ui, font);
    let edit = egui::TextEdit::singleline(value)
        .id(id)
        .frame(egui::Frame::NONE)
        .margin(Margin::ZERO)
        .font(font.clone())
        .text_color(ink)
        .align(Align2([side, Align::Min]))
        .char_limit(40)
        .interactive(enabled)
        .desired_width(area.width());
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(area.left(), top), area.max)));
    child.add(edit)
}

impl eframe::App for SettingsApp {
    #[cfg(feature = "preview")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        crate::preview::hook(ctx, raw);
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.chrome.update(&ctx, frame, None);
        let (now, dt) = ctx.input(|i| (i.time, i.stable_dt.min(0.05)));
        ctx.input(|i| {
            for event in &i.events {
                match event {
                    Event::Key { key, pressed: true, .. } if *key != Key::Escape => self.keys = true,
                    Event::PointerButton { pressed: true, .. } => self.keys = false,
                    _ => {}
                }
            }
        });
        ui.painter().rect_filled(ctx.content_rect(), 0, BG);

        if self.start == Start::Install && self.step_at == f64::MIN && self.job.is_none() {
            self.start_install(&ctx, now);
        }
        self.finish_typing(&ctx);
        self.advance_job(now, dt);
        self.autosave(&ctx, now);
        if self.step == Step::Ask && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.keep(&ctx, now);
        }
        self.arrange(now);

        let enabled = !self.asking() && self.step != Step::Busy;
        let fade = if self.step == Step::Gone { 1.0 - self.ramp(self.step_at, 0.25, now) } else { 1.0 };
        if fade > 0.0 {
            ui.scope(|ui| {
                ui.multiply_opacity(fade);
                let (sizes, app_top, app) = (self.sizes_height.at(now), self.app_top.at(now), self.app_height.at(now));
                self.heading(ui, Section::Sizes, TOP, now);
                if sizes > 0.0 {
                    let enabled = enabled && self.open.contains(&Section::Sizes);
                    let body = Rect::from_min_size(pos2(0.0, TOP + HEAD), vec2(WIDTH, sizes));
                    ui.scope(|ui| {
                        ui.shrink_clip_rect(body);
                        self.sizes(ui, enabled, now);
                    });
                }
                self.heading(ui, Section::App, app_top, now);
                if app > 0.0 {
                    let enabled = enabled && self.open.contains(&Section::App);
                    let body = Rect::from_min_size(pos2(0.0, app_top + HEAD), vec2(WIDTH, app));
                    ui.scope(|ui| {
                        ui.shrink_clip_rect(body);
                        self.app(ui, body.top(), enabled, now);
                    });
                }
            });
        }
        self.bottom(ui, now);
        if self.step == Step::Gone {
            self.gone(ui, now);
        }
        // Last, so the keyboard gets to the settings before the close button.
        self.top(ui);
        #[cfg(feature = "preview")]
        crate::preview::pointer(&ctx);

        if let Some(id) = self.focus.take() {
            ctx.memory_mut(|m| m.request_focus(id));
            ctx.request_repaint();
        }
        if self.job.is_some() || self.moving(now) {
            ctx.request_repaint();
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.step == Step::Gone {
            install::finish_uninstall();
            return;
        }
        // Closing the window while installing stops it.
        if let Some(job) = &self.job {
            job.task.stop();
        }
        // Closed before the last change was saved.
        if let Some((field, text)) = self.typing.take() {
            self.commit(field, &text);
        }
        if matches!(self.step, Step::Fresh | Step::Ready | Step::OtherCopy) && self.cfg != self.saved {
            let _ = self.store();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [Section; 2] = [Section::Sizes, Section::App];

    #[test]
    fn every_day_everything_is_open() {
        let mut open = BOTH.to_vec();
        let p = plan(&mut open, None, 5, 0.0);
        assert_eq!(open, BOTH);
        assert_eq!(p, Plan { row: 50.0, sizes: 250.0, app_top: 412.0, app: 80.0 });
    }

    #[test]
    fn all_fifteen_sizes_fit_without_scrolling() {
        // Every day, then with a button, then with a problem above it.
        for below in [0.0, FOOTER + MESSAGE, FOOTER + MESSAGE_LONG] {
            let mut open = BOTH.to_vec();
            let p = plan(&mut open, None, 15, below);
            assert_eq!(open, [Section::Sizes]);
            assert!(TOP + HEAD + p.sizes <= p.app_top, "{p:?}");
        }
    }

    #[test]
    fn opening_one_section_closes_the_other_when_both_do_not_fit() {
        let mut open = vec![Section::Sizes, Section::App];
        plan(&mut open, Some(Section::App), 15, 0.0);
        assert_eq!(open, [Section::App]);
    }

    #[test]
    fn typed_sizes() {
        assert_eq!(parse_size(" 12,5 "), Some(12.5));
        assert_eq!(parse_size("0.2"), Some(1.0));
        assert_eq!(parse_size("9999999"), Some(100_000.0));
        for bad in ["", "abc", "-4", "0", "nan", "inf"] {
            assert_eq!(parse_size(bad), None, "{bad}");
        }
    }

    #[test]
    fn update_button_says_which_way_it_goes() {
        assert_eq!(update_words("0.2.0", Some("0.1.9")).1, "update to 0.2.0");
        assert_eq!(update_words("0.1.0", Some("0.1.0")).1, "install again");
        assert_eq!(update_words("0.9.0", Some("0.10.0")).1, "go back to 0.9.0");
    }
}
