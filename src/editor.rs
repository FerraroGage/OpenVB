//! The Editor panel: record onto tracks, cut, clean up and export.
use crate::engine::*;
use crate::sound::*;
use crate::studio::*;
use crate::theme::{ink_on, th};
use crate::ui::*;
use crate::{shell, sound, voice};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CursorIcon, Key, Mesh, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

const HEADS: f32 = 178.0;
const TALL: f32 = 78.0;
const RULER: f32 = 34.0;
const NAME: f32 = 16.0;
const SIDE: f32 = 218.0;

struct Project {
    dir: PathBuf,
    name: String,
    files: std::collections::BTreeMap<u32, String>,
    bank: Arc<Bank>,
    doc: Doc,
    /// The document as of the last finished edit.
    last: Doc,
    undo: Vec<Doc>,
    redo: Vec<Doc>,
    unsaved: Option<Instant>,
}

#[derive(Clone)]
enum Drag {
    Playhead,
    Range { from: i64, track: usize, moved: bool },
    Move { grab: i64, track: usize, was: Doc },
    Left { id: u32, was: Doc },
    Right { id: u32, was: Doc },
    FadeIn(u32),
    FadeOut(u32),
    Marker(usize),
}

enum Found {
    Imported(PathBuf, String, usize, i64),
    Pauses(Vec<(i64, i64)>),
    Gains(Vec<(u32, f32)>),
    Exported(PathBuf),
}

struct Job {
    name: &'static str,
    how: Arc<Progress>,
    rx: Receiver<Result<Found, String>>,
}

struct Rolling {
    take: Tape,
    at: i64,
    /// Frames at the start that were still on their way through the sound card.
    late: i64,
}

pub struct State {
    open: Option<Project>,
    list: Option<Vec<(PathBuf, String)>>,
    /// Frames per point on screen, and the first frame shown.
    zoom: f64,
    left: f64,
    down: f32,
    fit: bool,
    head: i64,
    sel: Vec<u32>,
    range: Option<(i64, i64, usize, usize)>,
    track: usize,
    drag: Option<Drag>,
    held: Lifted,
    deck: Option<Deck>,
    sent: Option<Arc<Doc>>,
    around: bool,
    rolling: Option<Rolling>,
    job: Option<Job>,
    side: bool,
    focus: bool,
    kind: Kind,
    loud: Option<f32>,
    part: bool,
    apart: bool,
    made: Option<PathBuf>,
    note: String,
    longest: f32,
    template: String,
    /// Files still to be read, with the track they were dropped on.
    line: Vec<(PathBuf, usize)>,
}

impl State {
    fn waiting(&mut self, files: Vec<(PathBuf, usize)>) {
        self.line.extend(files);
    }
    fn queue_next(&mut self) -> Option<(PathBuf, usize)> {
        (!self.line.is_empty()).then(|| self.line.remove(0))
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            open: None,
            list: None,
            zoom: 400.0,
            left: 0.0,
            down: 0.0,
            fit: false,
            head: 0,
            sel: vec![],
            range: None,
            track: 0,
            drag: None,
            held: vec![],
            deck: None,
            sent: None,
            around: false,
            rolling: None,
            job: None,
            side: true,
            focus: false,
            kind: Kind::Mp3,
            loud: Some(-16.0),
            part: false,
            apart: false,
            made: None,
            note: String::new(),
            longest: 0.8,
            template: String::new(),
            line: vec![],
        }
    }
}

fn folder() -> PathBuf {
    crate::extra::recordings().join("Projects")
}

fn safe(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
    let s = s.trim();
    if s.is_empty() {
        "Recording".into()
    } else {
        s.chars().take(60).collect()
    }
}

fn projects() -> Vec<(PathBuf, String)> {
    let mut v: Vec<_> = std::fs::read_dir(folder())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let f = p.join("project.json");
            let when = f.metadata().ok()?.modified().ok()?;
            let s: Saved = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
            Some((when, p, s.name))
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v.into_iter().map(|x| (x.1, x.2)).collect()
}

fn own_templates() -> Vec<(String, Doc)> {
    std::fs::read(folder().join("templates.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn keep_templates(t: &[(String, Doc)]) -> Result<(), String> {
    std::fs::create_dir_all(folder()).map_err(|e| e.to_string())?;
    std::fs::write(folder().join("templates.json"), serde_json::to_vec_pretty(t).unwrap_or_default()).map_err(|e| e.to_string())
}

/// What was being recorded, in case OpenVB never gets to finish it.
#[derive(serde::Serialize, serde::Deserialize)]
struct Unfinished {
    at: i64,
    lanes: Vec<(u32, String)>,
}

impl Project {
    fn create(name: &str, doc: Doc) -> Result<Self, String> {
        let base = safe(name);
        let taken: Vec<String> = projects().into_iter().map(|p| p.1).collect();
        let (dir, name) = (1..)
            .map(|n| if n == 1 { base.clone() } else { format!("{base} {n}") })
            .map(|n| (folder().join(&n), n))
            .find(|(d, n)| !d.exists() && !taken.contains(n))
            .unwrap();
        std::fs::create_dir_all(dir.join("audio")).map_err(|e| format!("Can't make the project folder: {e}"))?;
        let p = Self { dir, name, files: Default::default(), bank: Default::default(), last: doc.clone(), doc, undo: vec![], redo: vec![], unsaved: None };
        p.save()?;
        Ok(p)
    }

    fn load(dir: &Path) -> Result<(Self, String), String> {
        let bytes = std::fs::read(dir.join("project.json")).map_err(|_| "That project is gone".to_string())?;
        let s: Saved = serde_json::from_slice(&bytes).map_err(|_| "That project file is damaged".to_string())?;
        let mut note = String::new();
        let mut bank = Bank::new();
        for (id, f) in &s.files {
            match Sound::open(&dir.join("audio").join(f)) {
                Ok(s) => drop(bank.insert(*id, s)),
                Err(_) => note = format!("{f} is missing from the project's audio folder"),
            }
        }
        let mut p = Self { dir: dir.into(), name: s.name, files: s.files, bank: Arc::new(bank), last: s.doc.clone(), doc: s.doc, undo: vec![], redo: vec![], unsaved: None };
        let left = dir.join("unfinished.json");
        if let Some(u) = std::fs::read(&left).ok().and_then(|b| serde_json::from_slice::<Unfinished>(&b).ok()) {
            for (track, file) in u.lanes {
                if let Some(t) = p.doc.tracks.iter().position(|t| t.id == track) {
                    if p.adopt(&file, t, u.at, 0).is_ok() {
                        note = "Got back a recording from before OpenVB closed".into();
                    }
                }
            }
            p.last = p.doc.clone();
            p.save()?;
            let _ = std::fs::remove_file(left);
        }
        Ok((p, note))
    }

    fn save(&self) -> Result<(), String> {
        let s = Saved { name: self.name.clone(), files: self.files.clone(), doc: self.doc.clone() };
        let (tmp, to) = (self.dir.join("project.tmp"), self.dir.join("project.json"));
        std::fs::write(&tmp, serde_json::to_vec(&s).unwrap_or_default()).and_then(|_| std::fs::rename(tmp, to)).map_err(|e| format!("Couldn't save the project: {e}"))
    }

    fn new_file(&self, name: &str) -> (PathBuf, String) {
        let base = safe(name);
        (1..).map(|n| format!("{base} {n}.wav")).map(|f| (self.dir.join("audio").join(&f), f)).find(|p| !p.0.exists()).unwrap()
    }

    /// Bring in a finished sound file from the audio folder, and return its number.
    fn know(&mut self, file: &str) -> Result<u32, String> {
        let s = Sound::open(&self.dir.join("audio").join(file))?;
        if s.frames < 480 {
            return Err("That was too short to keep".into());
        }
        let id = self.files.keys().max().copied().unwrap_or(0) + 1;
        Arc::make_mut(&mut self.bank).insert(id, s);
        self.files.insert(id, file.into());
        Ok(id)
    }

    /// Put a sound on a track, skipping its first `late` frames.
    fn adopt(&mut self, file: &str, t: usize, at: i64, late: i64) -> Result<u32, String> {
        let sound = self.know(file)?;
        let len = self.bank[&sound].frames as i64 - late;
        if len < 480 {
            return Err("That was too short to keep".into());
        }
        let id = self.doc.id();
        let c = Clip { id, sound, name: file.trim_end_matches(".wav").into(), at, from: late, len, gain: 0.0, fade_in: 0, fade_out: 0 };
        let next = &mut self.doc.next;
        self.doc.tracks[t].place(c, next);
        Ok(id)
    }

    /// Sound files no longer used by the project or by undo.
    fn spare(&self) -> Vec<PathBuf> {
        let used = |id: &u32| self.undo.iter().chain(&self.redo).chain([&self.doc]).any(|d| d.tracks.iter().flat_map(|t| &t.clips).any(|c| c.sound == *id));
        self.files.iter().filter(|(id, _)| !used(id)).map(|(_, f)| self.dir.join("audio").join(f)).collect()
    }
}

/// "1:05.2", with as many decimals as the zoom can show.
fn stamp(f: i64, digits: usize) -> String {
    let s = f.max(0) as f64 / RATE as f64;
    let (m, r) = ((s / 60.0) as i64, s % 60.0);
    let w = if digits > 0 { 3 + digits } else { 2 };
    if m >= 60 {
        format!("{}:{:02}:{r:0w$.digits$}", m / 60, m % 60)
    } else {
        format!("{m}:{r:0w$.digits$}")
    }
}

/// Quiet sound drawn a bit taller than it is, so talking is easy to see.
fn tall_wave(w: f32) -> f32 {
    w.signum() * w.abs().min(1.0).powf(0.65)
}

/// `bar`, for a plain number.
fn slide(ui: &mut Ui, name: &str, v: &mut f32, lo: f32, hi: f32, unit: Unit) {
    let a = AtomicF32::default();
    a.set(*v);
    bar(ui, name, &a, lo, hi, 0.0, unit);
    *v = a.get();
}

fn small(s: &str) -> egui::RichText {
    egui::RichText::new(s).color(th().dim).size(13.0)
}

/// A button that says why it's grey.
fn act(ui: &mut Ui, name: &str, tip: &str, can: bool) -> bool {
    let w = name.chars().count() as f32 * 7.0 + 18.0;
    ui.add_enabled_ui(can, |ui| toggle(ui, vec2(w, 26.0), name, false, th().accent).on_hover_text(tip).on_disabled_hover_text(tip).clicked()).inner
}

fn round(ui: &mut Ui, name: &str, on: bool, fill: Color32, draw: impl FnOnce(&egui::Painter, Pos2, Color32)) -> bool {
    let (r, resp) = ui.allocate_exact_size(vec2(32.0, 30.0), Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let hot = resp.hovered() || resp.has_focus();
    ui.painter().rect(r, crate::theme::ROUND, if on { fill } else { th().well }, Stroke::new(1.0, if hot { th().dim } else { th().edge }), StrokeKind::Inside);
    draw(ui.painter(), r.center(), if on { ink_on(fill) } else { th().text });
    resp.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand).clicked()
}

impl Window {
    /// Runs every frame, even while the panel is out of sight.
    pub fn editor_tick(&mut self, ctx: &egui::Context) {
        self.poll_job();
        let sh = self.engine.shared.clone();
        if self.edit.rolling.as_ref().is_some_and(|r| r.take.failed()) {
            self.stop_all();
        }
        if let Some(d) = &self.edit.deck {
            if self.edit.drag.is_none() || !matches!(self.edit.drag, Some(Drag::Playhead)) {
                self.edit.head = d.at().max(0);
            }
            if d.done.load(Relaxed) && self.edit.rolling.is_none() {
                self.stop_all();
            }
            if sh.visible.load(Relaxed) {
                ctx.request_repaint();
            }
        } else if self.edit.job.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        // An edit is finished once the mouse and keyboard are let go. That's one step to undo.
        let busy = ctx.input(|i| i.pointer.any_down()) || ctx.egui_wants_keyboard_input();
        if !busy && p.doc != p.last {
            p.undo.push(std::mem::replace(&mut p.last, p.doc.clone()));
            if p.undo.len() > 200 {
                p.undo.remove(0);
            }
            p.redo.clear();
            p.unsaved.get_or_insert_with(Instant::now);
        }
        if p.unsaved.is_some_and(|t| t.elapsed() > Duration::from_millis(600)) {
            p.unsaved = None;
            if let Err(why) = p.save() {
                *sh.message.lock().unwrap() = why;
            }
        } else if p.unsaved.is_some() {
            ctx.request_repaint_after(Duration::from_millis(700));
        }
        if let Some(d) = &e.deck {
            if e.sent.as_ref().is_none_or(|s| **s != p.doc) {
                let doc = Arc::new(p.doc.clone());
                d.update(doc.clone(), p.bank.clone());
                e.sent = Some(doc);
            }
        }
    }

    /// Finish what's running and save. Called before OpenVB closes too.
    pub fn close_editor(&mut self) {
        self.stop_all();
        if let Some(j) = &self.edit.job {
            j.how.stop.store(true, Relaxed);
        }
        if let Some(p) = &self.edit.open {
            let _ = p.save();
        }
    }

    fn tell(&self, s: impl Into<String>) {
        *self.engine.shared.message.lock().unwrap() = s.into();
    }

    fn open_project(&mut self, r: Result<(Project, String), String>) {
        self.close_editor();
        match r {
            Ok((p, note)) => {
                let (side, kind, loud) = (self.edit.side, self.edit.kind, self.edit.loud);
                self.edit = State { side, kind, loud, open: Some(p), fit: true, focus: true, ..Default::default() };
                if !note.is_empty() {
                    self.tell(note);
                }
            }
            Err(e) => {
                self.edit.list = None;
                self.tell(e);
            }
        }
    }

    /// The first source that suits a track.
    fn suits(&self, w: Want) -> Tap {
        let sh = &self.engine.shared;
        let find = |f: &dyn Fn(&Source) -> bool| self.sources().into_iter().find(|&i| f(&sh.in_slots[i].get())).map_or(Tap::None, Tap::Source);
        let chat = |s: &Source| matches!(s, Source::App(e) if ["discord", "teams", "zoom", "skype", "telegram", "slack"].iter().any(|n| e.to_lowercase().contains(n)));
        let tunes = |s: &Source| matches!(s, Source::App(e) if ["spotify", "chrome", "firefox", "msedge", "itunes", "music"].iter().any(|n| e.to_lowercase().contains(n)));
        match w {
            Want::Mic => find(&|s| matches!(s, Source::DefaultMic | Source::Mic { .. })),
            Want::Chat => find(&chat),
            Want::Game => find(&|s| matches!(s, Source::App(_)) && !chat(s) && !tunes(s)),
            Want::Nothing => Tap::None,
        }
    }

    pub fn editor_page(&mut self, ui: &mut Ui) {
        if self.edit.open.is_none() {
            return self.pick_project(ui);
        }
        let area = ui.available_rect_before_wrap();
        if ui.input(|i| i.pointer.any_pressed()) {
            self.edit.focus = ui.input(|i| i.pointer.interact_pos()).is_some_and(|p| area.contains(p)) && ui.ctx().rect_contains_pointer(ui.layer_id(), area);
        }
        self.dropped(ui, area);
        if self.edit.focus && !ui.ctx().egui_wants_keyboard_input() {
            self.keys(ui);
        }
        self.top_row(ui);
        if self.edit.open.is_none() {
            return;
        }
        self.tool_row(ui);
        ui.add_space(2.0);
        let r = ui.available_rect_before_wrap();
        let side = self.edit.side && r.width() > 620.0;
        let main = if side { r.with_max_x(r.right() - SIDE - 8.0) } else { r };
        self.timeline(ui, main);
        if side {
            let s = r.with_min_x(r.right() - SIDE);
            ui.painter().rect_filled(s, 8.0, th().bg);
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("details").max_rect(s.shrink(9.0)));
            ui.set_clip_rect(s.intersect(ui.clip_rect()));
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut ui, |ui| {
                // Room for the scroll bar.
                ui.set_max_width(ui.available_width() - 7.0);
                self.details(ui)
            });
        }
    }

    // Starting and choosing projects

    fn pick_project(&mut self, ui: &mut Ui) {
        if self.edit.list.is_none() {
            self.edit.list = Some(projects());
        }
        let area = ui.available_rect_before_wrap();
        let files: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !files.is_empty() && ui.input(|i| i.pointer.latest_pos()).is_none_or(|p| area.contains(p)) {
            self.start_with(files);
            return;
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let wide = ui.available_width();
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Start something new").font(bold(17.0)));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if act(ui, "Edit a sound file", "Open any recording or song and start cutting", true) {
                        let f = shell::open_sounds();
                        if !f.is_empty() {
                            self.start_with(f);
                        }
                    }
                });
            });
            ui.add_space(4.0);
            let across = ((wide + 8.0) / 236.0).floor().max(1.0);
            let w = (wide + 8.0) / across - 8.0;
            let own = own_templates();
            let mut go = None;
            let mut drop_it = None;
            let all: Vec<(String, String, bool)> = TEMPLATES
                .iter()
                .map(|t| (t.name.to_string(), t.about.to_string(), false))
                .chain(own.iter().map(|(n, d)| (n.clone(), format!("Your template. {} track{}.", d.tracks.len(), if d.tracks.len() == 1 { "" } else { "s" }), true)))
                .collect();
            for (row, tiles) in all.chunks(across as usize).enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for (k, (name, about, mine)) in tiles.iter().enumerate() {
                        let k = row * across as usize + k;
                        let (r, resp) = ui.allocate_exact_size(vec2(w, 74.0), Sense::click());
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                        let hot = resp.hovered() || resp.has_focus();
                        ui.painter().rect(r, 8.0, th().bg, Stroke::new(1.0, if hot { th().accent } else { th().edge }), StrokeKind::Inside);
                        ui.painter().text(r.min + vec2(12.0, 11.0), Align2::LEFT_TOP, name, bold(14.5), th().text);
                        let g = ui.painter().layout(about.clone(), plain(13.0), th().dim, w - 24.0);
                        ui.painter().with_clip_rect(r).galley(r.min + vec2(12.0, 32.0), g, th().dim);
                        if resp.clone().on_hover_cursor(CursorIcon::PointingHand).clicked() {
                            go = Some(k);
                        }
                        if *mine {
                            resp.context_menu(|ui| {
                                if ui.button(format!("Delete {name}")).clicked() {
                                    drop_it = Some(k - TEMPLATES.len());
                                    ui.close();
                                }
                            });
                        }
                    }
                });
                ui.add_space(3.0);
            }
            if let Some(k) = drop_it {
                let mut own = own.clone();
                own.remove(k);
                if let Err(e) = keep_templates(&own) {
                    self.tell(e);
                }
            }
            if let Some(k) = go {
                let made = match TEMPLATES.get(k) {
                    Some(t) => Project::create(t.name, t.doc(|w| self.suits(w))),
                    None => Project::create(&own[k - TEMPLATES.len()].0, own[k - TEMPLATES.len()].1.clone()),
                };
                self.open_project(made.map(|p| (p, String::new())));
                return;
            }
            let list = self.edit.list.clone().unwrap_or_default();
            if list.is_empty() {
                return;
            }
            ui.add_space(10.0);
            ui.label(egui::RichText::new("Your projects").font(bold(17.0)));
            for (dir, name) in list.iter().take(40) {
                let (r, resp) = ui.allocate_exact_size(vec2(wide.min(560.0), 28.0), Sense::click());
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
                if resp.hovered() || resp.has_focus() {
                    ui.painter().rect_filled(r, 6.0, th().bg);
                }
                ui.painter().text(r.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, name, plain(14.0), th().text);
                if resp.clone().on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    self.open_project(Project::load(dir));
                    return;
                }
                resp.context_menu(|ui| {
                    if ui.button("Show its folder").clicked() {
                        shell::open_folder(dir);
                        ui.close();
                    }
                });
            }
        });
    }

    /// A new project around some sound files.
    fn start_with(&mut self, files: Vec<PathBuf>) {
        let name = files[0].file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let mut d = Doc::default();
        d.add_track("Track 1", false);
        self.open_project(Project::create(&name, d).map(|p| (p, String::new())));
        self.import_all(files, 0, 0);
    }

    fn dropped(&mut self, ui: &Ui, area: Rect) {
        let files: Vec<PathBuf> = ui.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if !files.is_empty() && ui.input(|i| i.pointer.latest_pos()).is_none_or(|p| area.contains(p)) {
            self.import_all(files, self.edit.track, self.edit.head);
        }
    }

    // Playing and recording

    fn lag(&self) -> i64 {
        frames(self.engine.shared.delay_ms.get() / 1000.0).clamp(0, RATE / 2)
    }

    fn play(&mut self, recording: bool) {
        let sh = self.engine.shared.clone();
        let go = self.engine.deck();
        let e = &mut self.edit;
        let Some(p) = &e.open else { return };
        if let Some(d) = e.deck.take() {
            d.stop();
        }
        let end = p.doc.end();
        let around = match e.range {
            Some((a, b, ..)) if e.around && !recording => Some((a, b)),
            _ => None,
        };
        let at = around.map_or(if !recording && e.head >= end { 0 } else { e.head }, |r| r.0);
        let until = if recording { i64::MAX } else { end + RATE / 5 };
        let doc = Arc::new(p.doc.clone());
        sh.deck_on.store(true, Relaxed);
        e.sent = Some(doc.clone());
        e.deck = Some(Deck::play(sh, Start { doc, bank: p.bank.clone(), at, around, until }, move |c| go(Some(c))));
    }

    fn record(&mut self) {
        let sh = self.engine.shared.clone();
        let lag = self.lag();
        let e = &mut self.edit;
        let Some(p) = &e.open else { return };
        let armed: Vec<usize> = (0..p.doc.tracks.len()).filter(|&t| p.doc.tracks[t].arm && p.doc.tracks[t].input.index().is_some()).collect();
        if armed.is_empty() {
            return self.tell("Pick what to record on a track, then press its red dot");
        }
        // Two tracks can record one source, so each source is only tapped once and then shared.
        let mut points: Vec<usize> = armed.iter().filter_map(|&t| p.doc.tracks[t].input.index()).collect();
        points.sort();
        points.dedup();
        if points.len() < armed.len() {
            return self.tell("Two tracks are set to record the same thing. Pick another source for one of them");
        }
        let mut lanes = vec![];
        let mut left = Unfinished { at: e.head, lanes: vec![] };
        for &t in &armed {
            let k = &p.doc.tracks[t];
            let (path, file) = p.new_file(&k.name);
            left.lanes.push((k.id, file));
            let mono = matches!(k.input, Tap::Source(i) if matches!(sh.in_slots[i].get(), Source::DefaultMic | Source::Mic { .. }) && sh.strips[i].pan.get() == 0.0 && sh.strips[i].reverb.get() == 0.0);
            lanes.push(Lane { track: k.id, path, mono, frames: Default::default(), wave: Default::default() });
        }
        let _ = std::fs::write(p.dir.join("unfinished.json"), serde_json::to_vec(&left).unwrap_or_default());
        let taps: Vec<usize> = armed.iter().filter_map(|&t| p.doc.tracks[t].input.index()).collect();
        let at = e.head;
        let rate = sh.rate.load(Relaxed);
        // Recording starts with the first frame that plays, so the two line up.
        let (tx, rx) = channel();
        let deck = self.engine.deck();
        let engine_tx = self.engine.tapper();
        self.play_then(at, move |c| {
            let _ = tx.send(engine_tx(&taps));
            deck(Some(c));
        });
        let Ok(rx) = rx.recv_timeout(Duration::from_secs(3)) else {
            self.stop_all();
            return self.tell("The sound engine didn't answer. Try again");
        };
        match Tape::start(rate, lanes.into_iter().zip(rx).collect()) {
            Ok(take) => self.edit.rolling = Some(Rolling { take, at, late: lag }),
            Err(why) => {
                self.stop_all();
                self.tell(why);
            }
        }
    }

    fn play_then(&mut self, at: i64, go: impl FnOnce(rtrb::Consumer<[f32; 2]>) + Send + 'static) {
        let sh = self.engine.shared.clone();
        let e = &mut self.edit;
        let Some(p) = &e.open else { return };
        if let Some(d) = e.deck.take() {
            d.stop();
        }
        // A track doesn't play what it's about to record over.
        let mut doc = p.doc.clone();
        doc.tracks.iter_mut().filter(|t| t.arm && t.input != Tap::None).for_each(|t| t.clips.retain(|c| c.end() <= at));
        let doc = Arc::new(doc);
        sh.deck_on.store(true, Relaxed);
        e.sent = Some(Arc::new(p.doc.clone()));
        e.deck = Some(Deck::play(sh, Start { doc, bank: p.bank.clone(), at, around: None, until: i64::MAX }, go));
    }

    fn stop_all(&mut self) {
        let sh = self.engine.shared.clone();
        if let Some(d) = self.edit.deck.take() {
            sh.deck_on.store(false, Relaxed);
            d.stop();
        }
        let Some(r) = self.edit.rolling.take() else { return };
        let (lanes, how) = r.take.finish();
        self.engine.hush();
        if let Err(why) = how {
            self.tell(why);
        }
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        e.sel.clear();
        let mut why = None;
        for l in lanes {
            let file = l.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            let Some(t) = p.doc.tracks.iter().position(|t| t.id == l.track) else { continue };
            match p.adopt(&file, t, r.at, r.late) {
                Ok(id) => e.sel.push(id),
                Err(e) => why = Some(e),
            }
        }
        // Safe on disk before the note about it goes.
        match p.save() {
            Ok(()) => drop(std::fs::remove_file(p.dir.join("unfinished.json"))),
            Err(e) => why = Some(e),
        }
        if let Some(w) = why {
            self.tell(w);
        }
    }

    fn toggle_play(&mut self) {
        if self.edit.deck.is_some() {
            self.stop_all();
        } else {
            self.play(false);
        }
    }

    // Long jobs

    fn job(&mut self, name: &'static str, f: impl FnOnce(&Progress) -> Result<Found, String> + Send + 'static) {
        if self.edit.job.is_some() {
            return self.tell("Still busy with the last job. Wait a moment");
        }
        let (tx, rx) = channel();
        let how = Arc::new(Progress::default());
        let h = how.clone();
        std::thread::spawn(move || drop(tx.send(f(&h))));
        self.edit.job = Some(Job { name, how, rx });
    }

    fn import_all(&mut self, files: Vec<PathBuf>, track: usize, at: i64) {
        // One after the other: the rest wait in line on following tracks' ends.
        let mut files = files.into_iter();
        let Some(f) = files.next() else { return };
        self.edit.waiting(files.map(|f| (f, track)).collect());
        let Some(p) = &self.edit.open else { return };
        let name = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (path, file) = p.new_file(&name);
        self.job("Reading the file", move |how| match sound::import(&f, &path, how) {
            Ok(()) => Ok(Found::Imported(path, file, track, at)),
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                Err(e)
            }
        });
    }

    fn poll_job(&mut self) {
        let Some(j) = &self.edit.job else { return };
        let r = match j.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => Err("Something went wrong with that".into()),
        };
        self.edit.job = None;
        let sh = self.engine.shared.clone();
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        let mut say = String::new();
        match r {
            Err(why) => say = why,
            Ok(Found::Imported(path, file, track, at)) => {
                if path.parent() != Some(&p.dir.join("audio")) {
                    return;
                }
                let empty = p.doc.end() == 0;
                // Never on top of something: use the next free spot below, or a new track.
                let long = Sound::open(&path).map_or(0, |s| s.frames as i64);
                let free = |t: &Track| t.clips.iter().all(|c| c.end() <= at || c.at >= at + long);
                let t = (track..p.doc.tracks.len()).find(|&t| free(&p.doc.tracks[t])).unwrap_or_else(|| p.doc.add_track("Added", true));
                match p.adopt(&file, t, at, 0) {
                    Ok(id) => (e.sel, e.track, e.fit) = (vec![id], t, e.fit || empty),
                    Err(why) => say = why,
                }
                if let Some((f, t)) = e.queue_next() {
                    return self.import_all(vec![f], t, at);
                }
            }
            Ok(Found::Pauses(cuts)) => {
                let voices = p.doc.voices();
                let total: i64 = cuts.iter().map(|c| c.1 - c.0).sum();
                for (a, b) in cuts.iter().rev() {
                    p.doc.cut_out(&voices, *a, *b);
                }
                e.range = None;
                say = match cuts.len() {
                    0 => "No long pauses found".into(),
                    n => format!("Shortened {n} pause{}, {:.1} seconds saved. Undo brings them back", if n == 1 { "" } else { "s" }, secs(total)),
                };
            }
            Ok(Found::Gains(g)) => {
                for (id, db) in &g {
                    if let Some(c) = p.doc.clip_mut(*id) {
                        c.gain = *db;
                    }
                }
                say = if g.is_empty() { "Too quiet to measure".into() } else { "Matched the loudness".into() };
            }
            Ok(Found::Exported(path)) => {
                say = format!("Saved {}", path.display());
                e.made = Some(path);
            }
        }
        if !say.is_empty() {
            *sh.message.lock().unwrap() = say.clone();
            self.edit.note = say;
        }
    }

    // Edits

    /// Tracks an edit covers: the selected stretch, or the current track.
    fn delete(&mut self, close: bool) {
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        if let Some((a, b, lo, hi)) = e.range.take() {
            let hi = hi.min(p.doc.tracks.len().saturating_sub(1));
            if close {
                p.doc.cut_out(&(lo..=hi).collect::<Vec<_>>(), a, b);
                e.head = a;
            } else {
                p.doc.clear(lo..=hi, a, b);
            }
        } else if close {
            let mut spans: Vec<(usize, i64, i64)> = e.sel.iter().filter_map(|id| p.doc.find(*id)).map(|(t, c)| (t, c.at, c.end())).collect();
            spans.sort_by_key(|s| std::cmp::Reverse(s.1));
            for (t, a, b) in spans {
                p.doc.cut_out(&[t], a, b);
            }
        } else {
            p.doc.remove(&e.sel);
        }
        e.sel.clear();
    }

    fn split(&mut self) {
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        match e.range {
            // Cut a stretch loose, ready to move.
            Some((a, b, lo, hi)) => {
                for t in lo..=hi.min(p.doc.tracks.len().saturating_sub(1)) {
                    p.doc.split(t, a);
                    p.doc.split(t, b);
                }
            }
            None => {
                let tracks: Vec<usize> = e.sel.iter().filter_map(|id| p.doc.find(*id)).filter(|(_, c)| c.at < e.head && e.head < c.end()).map(|c| c.0).collect();
                let tracks = if tracks.is_empty() { (0..p.doc.tracks.len()).collect() } else { tracks };
                tracks.into_iter().for_each(|t| p.doc.split(t, e.head));
            }
        }
    }

    fn copy(&mut self) -> bool {
        let e = &mut self.edit;
        let Some(p) = &e.open else { return false };
        let l = p.doc.lift(&e.sel, e.range);
        if l.is_empty() {
            return false;
        }
        e.held = l;
        true
    }
    fn paste(&mut self) {
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        e.sel = p.doc.paste(&e.held, e.track, e.head);
        e.range = None;
    }

    fn undo(&mut self, back: bool) {
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        let (from, to) = if back { (&mut p.undo, &mut p.redo) } else { (&mut p.redo, &mut p.undo) };
        if let Some(d) = from.pop() {
            to.push(std::mem::replace(&mut p.doc, d));
            p.last = p.doc.clone();
            p.unsaved = Some(Instant::now());
            e.sel.retain(|id| p.doc.find(*id).is_some());
            e.track = e.track.min(p.doc.tracks.len().saturating_sub(1));
            e.range = None;
        }
    }

    fn bleep(&mut self) {
        let e = &mut self.edit;
        let (Some(p), Some((a, b, lo, hi))) = (&mut e.open, e.range) else { return };
        // One long tone does for every beep in the project.
        let have = p.files.iter().find(|(id, f)| f.starts_with("Bleep") && p.bank.get(id).is_some_and(|s| s.frames as i64 >= b - a)).map(|f| *f.0);
        let sound = match have {
            Some(s) => Ok(s),
            None => {
                let (path, file) = p.new_file("Bleep");
                sound::beep(&path, secs(b - a).max(10.0) + 0.1).and_then(|_| p.know(&file))
            }
        };
        match sound {
            Ok(sound) => {
                let hi = hi.min(p.doc.tracks.len().saturating_sub(1));
                p.doc.clear(lo..=hi, a, b);
                let id = p.doc.id();
                let next = &mut p.doc.next;
                p.doc.tracks[lo].place(Clip { id, sound, name: "Bleep".into(), at: a, from: 0, len: b - a, gain: 0.0, fade_in: 0, fade_out: 0 }, next);
                (e.range, e.sel) = (None, vec![id]);
            }
            Err(why) => self.tell(why),
        }
    }

    fn mark(&mut self) {
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        let n = p.doc.markers.len() + 1;
        p.doc.markers.push(Marker { at: e.head, name: format!("Marker {n}") });
        p.doc.markers.sort_by_key(|m| m.at);
    }

    fn fade(&mut self, into: bool) {
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        let (range, head) = (e.range, e.head);
        for id in e.sel.clone() {
            let Some(c) = p.doc.clip_mut(id) else { continue };
            // A selected stretch or the playhead says how long. Otherwise one second.
            let inside = |x: i64| (c.at < x && x < c.end()).then_some(x);
            let mark = if into { range.map(|r| r.1).and_then(inside).or(inside(head)).map(|x| x - c.at) } else { range.map(|r| r.0).and_then(inside).or(inside(head)).map(|x| c.end() - x) };
            let long = mark.unwrap_or(RATE).min(c.len);
            if into {
                c.fade_in = if c.fade_in == long { 0 } else { long };
                c.fade_out = c.fade_out.min(c.len - c.fade_in);
            } else {
                c.fade_out = if c.fade_out == long { 0 } else { long };
                c.fade_in = c.fade_in.min(c.len - c.fade_out);
            }
        }
    }

    fn shorten(&mut self) {
        let e = &self.edit;
        let Some(p) = &e.open else { return };
        let (doc, bank, longest) = (Arc::new(p.doc.clone()), p.bank.clone(), e.longest);
        self.job("Looking for pauses", move |how| Ok(Found::Pauses(sound::pauses(doc, bank, longest, (longest * 0.5).max(0.2), how))));
    }

    fn even_out(&mut self) {
        let e = &self.edit;
        let Some(p) = &e.open else { return };
        let voices = p.doc.voices();
        let clips: Vec<Clip> = if e.sel.is_empty() {
            voices.iter().flat_map(|&t| p.doc.tracks[t].clips.iter().cloned()).collect()
        } else {
            e.sel.iter().filter_map(|id| p.doc.find(*id)).map(|c| c.1.clone()).collect()
        };
        let bank = p.bank.clone();
        self.job("Measuring", move |how| Ok(Found::Gains(sound::match_loudness(&clips, &bank, -18.0, how))));
    }

    fn keys(&mut self, ui: &Ui) {
        let ctrl = egui::Modifiers::COMMAND;
        let hit = |m: egui::Modifiers, k: Key| ui.input_mut(|i| i.consume_key(m, k));
        let none = egui::Modifiers::NONE;
        let (undo, redo) = (hit(ctrl, Key::Z), hit(ctrl, Key::Y) || hit(ctrl | egui::Modifiers::SHIFT, Key::Z));
        let (cut_gap, delete) = (hit(egui::Modifiers::SHIFT, Key::Delete), hit(none, Key::Delete) || hit(none, Key::Backspace));
        let (space, rec, split, mark, home, end) = (hit(none, Key::Space), hit(none, Key::R), hit(none, Key::S), hit(none, Key::M), hit(none, Key::Home), hit(none, Key::End));
        let all = hit(ctrl, Key::A);
        let esc = hit(none, Key::Escape);
        // The window hands copy and paste over as events, not keys.
        let (mut copy, mut cut, mut paste) = (false, false, false);
        ui.input(|i| {
            for e in &i.events {
                match e {
                    egui::Event::Copy => copy = true,
                    egui::Event::Cut => cut = true,
                    egui::Event::Paste(_) => paste = true,
                    egui::Event::Key { key: Key::V, pressed: true, modifiers, .. } if modifiers.command => paste = true,
                    _ => {}
                }
            }
        });
        if space {
            self.toggle_play();
        }
        if rec {
            if self.edit.rolling.is_some() {
                self.stop_all()
            } else {
                self.record()
            }
        }
        // Nothing below should change the project while it's being recorded into.
        if self.edit.rolling.is_some() {
            if mark {
                self.mark();
            }
            return;
        }
        if undo {
            self.undo(true);
        }
        if redo {
            self.undo(false);
        }
        if copy || cut {
            let got = self.copy();
            if cut && got {
                self.delete(false);
            }
        }
        if paste {
            self.paste();
        }
        if cut_gap || delete {
            self.delete(cut_gap);
        }
        if split {
            self.split();
        }
        if mark {
            self.mark();
        }
        let e = &mut self.edit;
        if esc {
            (e.range, e.sel) = (None, vec![]);
        }
        let Some(p) = &e.open else { return };
        if all {
            e.sel = p.doc.tracks.iter().flat_map(|t| &t.clips).map(|c| c.id).collect();
            e.range = None;
        }
        if home || end {
            e.head = if home { 0 } else { p.doc.end() };
            e.left = 0f64.max(e.head as f64 - e.zoom * 200.0);
            if e.deck.is_some() {
                self.play(false);
            }
        }
    }

    // Drawing

    fn top_row(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let e = &mut self.edit;
            let rolling = e.rolling.is_some();
            let Some(p) = &mut e.open else { return };
            let w = (p.name.chars().count() as f32 * 7.5 + 34.0).clamp(80.0, 190.0);
            let r = toggle(ui, vec2(w, 30.0), &p.name, false, th().accent).on_hover_text("Project menu");
            self.project_menu(&r);
            if self.edit.open.is_none() {
                return;
            }
            ui.add_space(4.0);
            if round(ui, "Back to the start (Home)", false, th().accent, |g, c, ink| {
                g.rect_filled(Rect::from_center_size(c - vec2(6.0, 0.0), vec2(2.0, 11.0)), 0.0, ink);
                g.add(Shape::convex_polygon(vec![c + vec2(-4.0, 0.0), c + vec2(5.0, -6.0), c + vec2(5.0, 6.0)], ink, Stroke::NONE));
            }) && !rolling
            {
                (self.edit.head, self.edit.left) = (0, 0.0);
                if self.edit.deck.is_some() {
                    self.play(false);
                }
            }
            let on = self.edit.deck.is_some();
            if round(ui, if on { "Stop (Space)" } else { "Play (Space)" }, on && !rolling, th().accent, |g, c, ink| {
                if on {
                    g.rect_filled(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.0, ink);
                } else {
                    g.add(Shape::convex_polygon(vec![c + vec2(-4.0, -6.5), c + vec2(7.0, 0.0), c + vec2(-4.0, 6.5)], ink, Stroke::NONE));
                }
            }) {
                self.toggle_play();
            }
            if round(ui, if rolling { "Stop recording (R)" } else { "Record on every track with a red dot (R)" }, rolling, th().hot, |g, c, ink| {
                if rolling {
                    g.rect_filled(Rect::from_center_size(c, vec2(10.0, 10.0)), 1.0, ink);
                } else {
                    g.circle_filled(c, 6.0, th().hot);
                }
            }) {
                if rolling {
                    self.stop_all();
                } else {
                    self.record();
                }
            }
            if toggle(ui, vec2(48.0, 30.0), "Loop", self.edit.around, th().accent).on_hover_text("Play the selected stretch over and over. Drag across a wave to select").clicked() {
                self.edit.around = !self.edit.around;
                if self.edit.deck.is_some() && !rolling {
                    self.play(false);
                }
            }
            ui.add_space(4.0);
            let (r, _) = ui.allocate_exact_size(vec2(92.0, 30.0), Sense::hover());
            ui.painter().text(r.left_center(), Align2::LEFT_CENTER, stamp(self.edit.head, 1), bold(20.0), if rolling { th().hot } else { th().text });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.export_button(ui);
                let e = &mut self.edit;
                if toggle(ui, vec2(62.0, 30.0), "Details", e.side, th().accent).on_hover_text("Volume, fades and effects for what's selected").clicked() {
                    e.side = !e.side;
                }
                if let Some(j) = &e.job {
                    if toggle(ui, vec2(56.0, 30.0), "Cancel", false, th().accent).clicked() {
                        j.how.stop.store(true, Relaxed);
                    }
                    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().clamp(20.0, 170.0), 30.0), Sense::hover());
                    let g = ui.painter().with_clip_rect(r);
                    g.rect_filled(r, crate::theme::ROUND, th().well);
                    g.rect_filled(r.with_max_x(r.left() + r.width() * j.how.at.get().clamp(0.0, 1.0)), crate::theme::ROUND, th().accent.gamma_multiply(0.45));
                    g.text(r.center(), Align2::CENTER_CENTER, j.name, plain(13.0), th().text);
                }
            });
        });
    }

    fn project_menu(&mut self, at: &egui::Response) {
        let mut go: Option<Option<PathBuf>> = None;
        egui::Popup::menu(at).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(250.0);
            let e = &mut self.edit;
            let Some(p) = &mut e.open else { return };
            ui.label(small("Project name"));
            if ui.add(egui::TextEdit::singleline(&mut p.name).char_limit(60).desired_width(240.0)).changed() {
                p.unsaved = Some(Instant::now());
            }
            ui.add_space(4.0);
            if ui.button("New or open another").clicked() {
                go = Some(None);
                ui.close();
            }
            if ui.button("Show the project's folder").clicked() {
                shell::open_folder(&p.dir);
                ui.close();
            }
            let spare = p.spare();
            if !spare.is_empty() {
                let mb = spare.iter().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum::<u64>() as f32 / 1e6;
                ui.menu_button(format!("Delete unused recordings ({mb:.0} MB)"), |ui| {
                    ui.label(small("These aren't on any track, and undo doesn't need them. This can't be undone."));
                    if ui.button("Delete them for good").clicked() {
                        let bank = Arc::make_mut(&mut p.bank);
                        let gone: Vec<u32> = p.files.iter().filter(|(_, f)| spare.iter().any(|s| s.ends_with(f.as_str()))).map(|f| *f.0).collect();
                        for id in gone {
                            bank.remove(&id);
                            if let Some(f) = p.files.remove(&id) {
                                let _ = std::fs::remove_file(p.dir.join("audio").join(f));
                            }
                        }
                        p.unsaved = Some(Instant::now());
                        ui.close();
                    }
                });
            }
            ui.separator();
            ui.label(small("Save these tracks as a template"));
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut e.template).hint_text("Template name").char_limit(28).desired_width(170.0));
                if ui.add_enabled(!e.template.trim().is_empty(), egui::Button::new("Save")).clicked() {
                    let mut d = p.doc.clone();
                    d.tracks.iter_mut().for_each(|t| t.clips.clear());
                    d.markers.retain(|m| m.at == 0);
                    let mut own = own_templates();
                    own.retain(|t| t.0 != e.template.trim());
                    own.push((e.template.trim().into(), d));
                    *self.engine.shared.message.lock().unwrap() = match keep_templates(&own) {
                        Ok(()) => format!("Saved the template {}", e.template.trim()),
                        Err(why) => why,
                    };
                    e.template.clear();
                }
            });
        });
        if go.is_some() {
            self.close_editor();
            let (side, kind, loud) = (self.edit.side, self.edit.kind, self.edit.loud);
            self.edit = State { side, kind, loud, ..Default::default() };
        }
    }

    fn export_button(&mut self, ui: &mut Ui) {
        let r = toggle(ui, vec2(66.0, 30.0), "Export", true, th().accent).on_hover_text("Save as MP3 or WAV");
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(262.0);
            let e = &mut self.edit;
            let Some(p) = &e.open else { return };
            ui.label(small("File"));
            ui.horizontal(|ui| {
                for (k, n, tip) in [(Kind::Mp3, "MP3", "Small, plays everywhere"), (Kind::Wav, "WAV", "Full quality, for video editors")] {
                    if toggle(ui, vec2(127.0, 28.0), n, e.kind == k, th().accent).on_hover_text(tip).clicked() {
                        e.kind = k;
                    }
                }
            });
            ui.label(small("Loudness"));
            ui.horizontal(|ui| {
                for (v, n, tip) in [
                    (Some(-16.0), "Podcast", "-16 LUFS, what podcast apps ask for"),
                    (Some(-14.0), "YouTube", "-14 LUFS, for YouTube and Spotify"),
                    (None, "As it is", "Leave the volume alone"),
                ] {
                    if toggle(ui, vec2(82.6, 28.0), n, e.loud == v, th().accent).on_hover_text(tip).clicked() {
                        e.loud = v;
                    }
                }
            });
            ui.add_space(4.0);
            ui.add_enabled_ui(e.range.is_some(), |ui| crate::settings::switch_line(ui, &mut e.part, "Only the selected part"));
            crate::settings::switch_line(ui, &mut e.apart, "A separate file for each track");
            ui.add_space(4.0);
            let end = p.doc.end();
            let (from, to) = match e.range {
                Some((a, b, ..)) if e.part => (a, b.min(end)),
                _ => (0, end),
            };
            if to <= from {
                ui.label(small("There's nothing to export yet."));
                return;
            }
            if toggle(ui, vec2(260.0, 32.0), &format!("Save {}", stamp(to - from, 0)), true, th().accent).clicked() {
                ui.close();
                self.export(from, to);
                return;
            }
            if let Some(m) = &e.made {
                if ui.button("Show the last one in its folder").clicked() {
                    shell::open_folder(m.parent().unwrap_or(m));
                    ui.close();
                }
            }
            if p.doc.markers.len() > 1 && ui.button("Copy chapter times for YouTube").clicked() {
                let mut t: Vec<String> = p.doc.markers.iter().map(|m| format!("{} {}", stamp(m.at, 0), m.name)).collect();
                if p.doc.markers[0].at >= RATE {
                    t.insert(0, "0:00 Start".into());
                }
                ui.ctx().copy_text(t.join("\n"));
                ui.close();
            }
        });
    }

    fn export(&mut self, from: i64, to: i64) {
        let e = &self.edit;
        let Some(p) = &e.open else { return };
        let ext = if e.kind == Kind::Mp3 { "mp3" } else { "wav" };
        let Some(path) = shell::save_sound(&safe(&p.name), ext) else { return };
        let path = path.with_extension(ext);
        let (doc, bank, apart, title) = (Arc::new(p.doc.clone()), p.bank.clone(), e.apart, p.name.clone());
        let job = Export { kind: e.kind, loud: e.loud, from, to, only: Only::All, title };
        self.job("Exporting", move |how| {
            if !apart {
                return sound::export(doc, bank, &job, &path, how).map(|_| Found::Exported(path));
            }
            let mut last = None;
            for t in (0..doc.tracks.len()).filter(|&t| !doc.tracks[t].clips.is_empty() && !doc.tracks[t].mute) {
                let stem = path.file_stem().unwrap_or_default().to_string_lossy();
                let to = path.with_file_name(format!("{stem} - {} {}.{ext}", t + 1, safe(&doc.tracks[t].name)));
                // Tracks keep their balance, so only the whole mix gets a loudness.
                let one = Export { only: Only::Track(t), loud: None, ..job.clone() };
                sound::export(doc.clone(), bank.clone(), &one, &to, how)?;
                last = Some(to);
            }
            last.map(Found::Exported).ok_or("Every track is empty or muted".into())
        });
    }

    fn tool_row(&mut self, ui: &mut Ui) {
        let e = &self.edit;
        let Some(p) = &e.open else { return };
        let idle = e.rolling.is_none();
        let (some, range) = (idle && (!e.sel.is_empty() || e.range.is_some()), idle && e.range.is_some());
        let (clips, any, voices) = (idle && !e.sel.is_empty(), idle && p.doc.end() > 0, idle && p.doc.voices().iter().any(|&t| !p.doc.tracks[t].clips.is_empty()));
        let (back, again, held) = (idle && !p.undo.is_empty(), idle && !p.redo.is_empty(), idle && !e.held.is_empty());
        let longest = e.longest;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
            let gap = |ui: &mut Ui| {
                ui.add_space(8.0);
            };
            if act(ui, "Undo", "Undo (Ctrl+Z)", back) {
                self.undo(true);
            }
            if act(ui, "Redo", "Redo (Ctrl+Y)", again) {
                self.undo(false);
            }
            gap(ui);
            if act(ui, "Split", "Cut in two at the playhead, or around the selected stretch (S)", any) {
                self.split();
            }
            if act(ui, "Delete", "Remove what's selected and leave a gap (Delete)", some) {
                self.delete(false);
            }
            if act(ui, "Cut out", "Remove what's selected and close the gap (Shift+Delete)", some) {
                self.delete(true);
            }
            if act(ui, "Copy", "Copy what's selected (Ctrl+C)", some) {
                self.copy();
            }
            if act(ui, "Paste", "Paste at the playhead, on the current track (Ctrl+V)", held) {
                self.paste();
            }
            gap(ui);
            if act(ui, "Fade in", "Fade the selected clips in, up to the playhead", clips) {
                self.fade(true);
            }
            if act(ui, "Fade out", "Fade the selected clips out, from the playhead", clips) {
                self.fade(false);
            }
            if act(ui, "Bleep", "Cover the selected stretch with a beep. Drag across the word first", range) {
                self.bleep();
            }
            gap(ui);
            if act(ui, "Shorten pauses", &format!("Find silences longer than {longest:.1} seconds on the voice tracks and trim them. Change the length in Details"), voices) {
                self.shorten();
            }
            if act(ui, "Match loudness", "Bring the selected clips, or every voice clip, to the same volume", clips || voices) {
                self.even_out();
            }
            gap(ui);
            if act(ui, "Marker", "Drop a marker at the playhead (M)", true) {
                self.mark();
            }
            if act(ui, "Add sound", "Put a music or sound file on the current track. You can also drop files here", idle) {
                let f = shell::open_sounds();
                self.import_all(f, self.edit.track, self.edit.head);
            }
            if act(ui, "Add track", "A new empty track", idle) {
                if let Some(p) = &mut self.edit.open {
                    let n = p.doc.tracks.len() + 1;
                    self.edit.track = p.doc.add_track(&format!("Track {n}"), false);
                }
            }
            if act(ui, "Show all", "Zoom to fit the whole project. Ctrl and scroll zooms, Shift and scroll moves", any) {
                self.edit.fit = true;
            }
        });
    }

    fn timeline(&mut self, ui: &mut Ui, r: Rect) {
        let t = th();
        let lanes = Rect::from_min_max(pos2(r.left() + HEADS, r.top() + RULER), pos2(r.right(), r.bottom() - 12.0));
        if lanes.width() < 60.0 || lanes.height() < 30.0 {
            return;
        }
        let ruler = Rect::from_min_max(pos2(lanes.left(), r.top()), pos2(lanes.right(), lanes.top()));
        let ctx = ui.ctx().clone();
        let meters = self.strip_meter;
        let taps = self.tap_names();
        let playing = self.edit.deck.is_some();
        let e = &mut self.edit;
        let Some(p) = &mut e.open else { return };
        let live = e.rolling.as_ref().map(|r| r.take.lanes.iter().map(|l| l.frames.load(Relaxed)).max().unwrap_or(0) + r.at).unwrap_or(0);
        let end = p.doc.end().max(live);
        if e.fit {
            e.fit = false;
            e.zoom = (end as f64 * 1.04 / lanes.width() as f64).clamp(1.0, 60_000.0);
            if end == 0 {
                e.zoom = 800.0;
            }
            e.left = 0.0;
        }

        // Scrolling and zooming
        let over = ui.input(|i| i.pointer.hover_pos()).filter(|m| r.contains(*m) && ctx.rect_contains_pointer(ui.layer_id(), r));
        let tall = p.doc.tracks.len() as f32 * TALL;
        let deepest = (tall - lanes.height()).max(0.0);
        if let Some(m) = over.filter(|m| m.x > lanes.left()) {
            let (z, d, shift) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta, i.modifiers.shift));
            if z != 1.0 {
                let under = e.left + (m.x - lanes.left()) as f64 * e.zoom;
                e.zoom = (e.zoom / z as f64).clamp(0.05, 60_000.0);
                e.left = under - (m.x - lanes.left()) as f64 * e.zoom;
            } else if d.x != 0.0 || shift || deepest == 0.0 {
                e.left -= (d.x + d.y) as f64 * e.zoom;
            } else {
                e.down -= d.y;
            }
        }
        e.down = e.down.clamp(0.0, deepest);
        // Turn the page when the playhead walks off.
        if playing && !matches!(e.drag, Some(Drag::Playhead)) {
            let x = (e.head as f64 - e.left) / e.zoom;
            if x > lanes.width() as f64 * 0.97 || x < 0.0 {
                e.left = e.head as f64 - lanes.width() as f64 * 0.05 * e.zoom;
            }
        }
        let far = (end as f64 + 4.0 * RATE as f64).max(lanes.width() as f64 * e.zoom * 0.5);
        e.left = e.left.clamp(0.0, far);
        let (left, zoom, down) = (e.left, e.zoom, e.down);
        let x = move |f: i64| lanes.left() + ((f as f64 - left) / zoom).clamp(-1e5, 1e5) as f32;
        let when = move |x: f32| ((x - lanes.left()) as f64 * zoom + left) as i64;
        let row = move |k: usize| Rect::from_min_size(pos2(lanes.left(), lanes.top() + k as f32 * TALL - down), vec2(lanes.width(), TALL - 4.0));
        let on_track = {
            let n = p.doc.tracks.len();
            move |y: f32| (((y - lanes.top() + down) / TALL).max(0.0) as usize).min(n.saturating_sub(1))
        };

        // The ruler
        let g = ui.painter().with_clip_rect(ruler);
        g.rect_filled(ruler, 0.0, t.panel);
        let per = 78.0 * zoom / RATE as f64;
        let step = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0].into_iter().find(|s| *s >= per).unwrap_or(7200.0);
        let digits = if step < 0.01 { 3 } else if step < 0.1 { 2 } else if step < 1.0 { 1 } else { 0 };
        let step = (step * RATE as f64) as i64;
        let grid = ui.painter().with_clip_rect(lanes);
        let mut f = when(ruler.left()).div_euclid(step) * step;
        while x(f) < ruler.right() {
            g.vline(x(f), ruler.bottom() - 7.0..=ruler.bottom(), Stroke::new(1.0, t.edge));
            g.text(pos2(x(f) + 4.0, ruler.bottom() - 4.0), Align2::LEFT_BOTTOM, stamp(f, digits), plain(12.0), t.dim);
            f += step;
        }

        // Tracks and clips
        let rolling: Vec<Arc<Lane>> = e.rolling.as_ref().map(|r| r.take.lanes.clone()).unwrap_or_default();
        let mut waiting = false;
        for (k, tr) in p.doc.tracks.iter().enumerate() {
            let r = row(k);
            if !r.intersects(lanes) {
                continue;
            }
            grid.rect_filled(r, 0.0, if k == e.track { t.well } else { t.bg });
            let quiet = tr.mute || (!tr.solo && p.doc.tracks.iter().any(|t| t.solo));
            let ink = if quiet { t.dim } else if tr.music { t.flow } else { t.accent };
            let line = ink.lerp_to_gamma(t.text, 0.4);
            for (n, c) in tr.clips.iter().enumerate() {
                let b = Rect::from_min_max(pos2(x(c.at), r.top() + 1.0), pos2(x(c.end()).max(x(c.at) + 2.0), r.bottom() - 1.0));
                if !b.intersects(lanes) {
                    continue;
                }
                let picked = e.sel.contains(&c.id);
                let cg = grid.with_clip_rect(b.intersect(lanes));
                cg.rect_filled(b, 4.0, ink.gamma_multiply(if picked { 0.34 } else { 0.2 }));
                cg.rect_filled(b.with_max_y(b.top() + NAME), 4.0, ink.gamma_multiply(if picked { 0.85 } else { 0.5 }));
                if b.width() > 26.0 {
                    let label = if c.gain.abs() > 0.05 { format!("{}  {:+.1} dB", c.name, c.gain) } else { c.name.clone() };
                    let tx = b.left().max(lanes.left()) + 6.0;
                    cg.text(pos2(tx, b.top() + NAME / 2.0), Align2::LEFT_CENTER, label, plain(12.0), if picked { ink_on(ink) } else { t.text });
                }
                let body = b.with_min_y(b.top() + NAME + 2.0).shrink2(vec2(0.0, 2.0));
                if let Some(s) = p.bank.get(&c.sound) {
                    waiting |= !s.drawn();
                    let gain = crate::dsp::db(c.gain);
                    let mut m = Mesh::default();
                    let (x0, x1) = (body.left().max(lanes.left()).floor(), body.right().min(lanes.right()));
                    let mut px = x0;
                    while px < x1 {
                        let a = when(px).max(c.at);
                        let z = when(px + 1.0).max(a + 1).min(c.end());
                        if a < z {
                            let mut w = s.wave(c.from + a - c.at, c.from + z - c.at);
                            let mut v = gain;
                            if a - c.at < c.fade_in {
                                v *= sound::ease((a - c.at) as f32 / c.fade_in as f32);
                            }
                            if c.end() - a < c.fade_out {
                                v *= sound::ease((c.end() - a) as f32 / c.fade_out as f32);
                            }
                            w = w.map(|w| tall_wave(w * v));
                            let half = body.height() / 2.0;
                            let y = |w: f32| body.center().y - w * half;
                            m.add_colored_rect(Rect::from_min_max(pos2(px, y(w[1]) - 0.5), pos2(px + 1.0, y(w[0]) + 0.5)), line);
                        }
                        px += 1.0;
                    }
                    cg.add(m);
                } else {
                    cg.text(body.center(), Align2::CENTER_CENTER, "Recording missing", plain(12.0), t.dim);
                }
                for (fade, from, dir) in [(c.fade_in, b.left(), 1.0), (c.fade_out, b.right(), -1.0)] {
                    let w = (fade as f64 / zoom) as f32;
                    if w > 1.0 {
                        let line: Vec<Pos2> = (0..=16).map(|i| i as f32 / 16.0).map(|k| pos2(from + dir * w * k, body.bottom() - sound::ease(k) * body.height())).collect();
                        cg.add(Shape::line(line, Stroke::new(1.5, t.text)));
                    }
                    if (picked || w > 1.0) && b.width() > 40.0 {
                        cg.rect_filled(Rect::from_center_size(pos2(from + dir * w.max(5.0), body.top() + 4.0), vec2(8.0, 8.0)), 2.0, t.text);
                    }
                }
                let joined = tr.clips.get(n + 1).is_some_and(|o| c.runs_into(o));
                cg.rect_stroke(b, 4.0, Stroke::new(1.0, if picked { t.text } else { ink.gamma_multiply(if joined { 0.6 } else { 0.9 }) }), StrokeKind::Inside);
            }
            if let Some(l) = rolling.iter().find(|l| l.track == tr.id) {
                let at = e.rolling.as_ref().map_or(0, |r| r.at);
                let b = Rect::from_min_max(pos2(x(at), r.top() + 1.0), pos2(x(at + l.frames.load(Relaxed)), r.bottom() - 1.0));
                let cg = grid.with_clip_rect(b.intersect(lanes));
                cg.rect_filled(b, 4.0, t.bg);
                cg.rect_filled(b, 4.0, t.hot.gamma_multiply(0.22));
                let wave = l.wave.lock().unwrap();
                let mut m = Mesh::default();
                let mut px = b.left().max(lanes.left()).floor();
                while px < b.right().min(lanes.right()) {
                    let (a, z) = ((when(px) - at).max(0) as usize / NEAR, (when(px + 1.0) - at).max(0) as usize / NEAR);
                    if a < wave.len() {
                        let w = wave[a..(z.max(a + 1)).min(wave.len())].iter().fold([0f32; 2], |e, p| [e[0].min(p[0]), e[1].max(p[1])]);
                        let half = b.height() / 2.0 - 2.0;
                        m.add_colored_rect(Rect::from_min_max(pos2(px, b.center().y - tall_wave(w[1]) * half - 0.5), pos2(px + 1.0, b.center().y - tall_wave(w[0]) * half + 0.5)), t.hot);
                    }
                    px += 1.0;
                }
                cg.add(m);
            }
        }
        if waiting {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
        if end == 0 {
            let say = if p.doc.tracks.iter().any(|t| t.arm && t.input != Tap::None) {
                "Press the red button to record, or drop a sound file here."
            } else {
                "Pick what to record on the left, or drop a sound file here."
            };
            grid.text(pos2(lanes.center().x, (lanes.top() + tall.min(lanes.height()) / 2.0).max(lanes.top() + 20.0)), Align2::CENTER_CENTER, say, plain(15.0), t.dim);
        }
        if let Some((a, b, lo, hi)) = e.range {
            let sel = Rect::from_min_max(pos2(x(a), row(lo).top()), pos2(x(b).max(x(a) + 1.0), row(hi).bottom()));
            grid.rect(sel, 0.0, t.text.gamma_multiply(0.16), Stroke::new(1.0, t.text), StrokeKind::Inside);
            g.rect_filled(Rect::from_min_max(pos2(x(a), ruler.top()), pos2(x(b), ruler.top() + 3.0)), 0.0, t.text);
        }
        for m in &p.doc.markers {
            let mx = x(m.at);
            grid.vline(mx, lanes.y_range(), Stroke::new(1.0, t.warm.gamma_multiply(0.7)));
            let tag = g.layout_no_wrap(m.name.clone(), plain(11.5), t.warm);
            g.rect_filled(Rect::from_min_size(pos2(mx, ruler.top() + 1.0), vec2(tag.size().x + 8.0, 13.0)), 2.0, t.panel);
            g.galley(pos2(mx + 4.0, ruler.top()), tag, t.warm);
            g.vline(mx, ruler.top()..=ruler.bottom(), Stroke::new(1.0, t.warm));
        }
        let hx = x(e.head);
        let hc = if e.rolling.is_some() { t.hot } else { t.text };
        grid.vline(hx, lanes.y_range(), Stroke::new(1.5, hc));
        g.add(Shape::convex_polygon(vec![pos2(hx - 5.0, ruler.bottom() - 9.0), pos2(hx + 5.0, ruler.bottom() - 9.0), pos2(hx, ruler.bottom())], hc, Stroke::NONE));

        // The scroll bar
        let track = Rect::from_min_max(pos2(lanes.left(), lanes.bottom() + 4.0), pos2(lanes.right(), lanes.bottom() + 11.0));
        let shown = lanes.width() as f64 * zoom;
        let whole = (left + shown).max(end as f64);
        ui.painter().rect_filled(track, 3.5, t.well);
        let part = |f: f64| track.left() + (f / whole) as f32 * track.width();
        ui.painter().rect_filled(Rect::from_min_max(pos2(part(left), track.top()), pos2(part(left + shown).max(part(left) + 12.0), track.bottom())), 3.5, t.edge);
        let sb = ui.interact(track, ui.scope_id().with("across"), Sense::drag());
        if sb.dragged() {
            e.left += sb.drag_delta().x as f64 / track.width() as f64 * whole;
        }

        // The mouse
        let busy = e.rolling.is_some();
        let rr = ui.interact(ruler, ui.scope_id().with("ruler"), Sense::click_and_drag());
        let lr = ui.interact(lanes, ui.scope_id().with("lanes"), Sense::click_and_drag());
        let (ctrl, free) = ui.input(|i| (i.modifiers.command, i.modifiers.alt));
        let near = |f: i64, skip: &[u32], doc: &Doc| -> i64 {
            if free {
                return f;
            }
            let reach = (8.0 * zoom) as i64;
            let edges = doc.tracks.iter().flat_map(|t| &t.clips).filter(|c| !skip.contains(&c.id)).flat_map(|c| [c.at, c.end()]);
            edges.chain(doc.markers.iter().map(|m| m.at)).chain([0, e.head]).filter(|o| (o - f).abs() <= reach).min_by_key(|o| (o - f).abs()).unwrap_or(f)
        };
        // What's under a point.
        let hit = |m: Pos2, sel: &[u32], doc: &Doc| -> Option<(usize, u32, char)> {
            let k = on_track(m.y);
            let r = row(k);
            if !r.contains(m) {
                return None;
            }
            let c = doc.tracks.get(k)?.clips.iter().rev().find(|c| x(c.at) - 3.0 <= m.x && m.x <= x(c.end()) + 3.0)?;
            let (a, b) = (x(c.at), x(c.end()));
            let (y, wide) = (m.y - r.top(), b - a > 40.0);
            let knob = |f: i64| (f as f64 / zoom) as f32;
            let marks = wide && (NAME..NAME + 14.0).contains(&y);
            let what = if marks && (sel.contains(&c.id) || c.fade_in > 0) && (m.x - a - knob(c.fade_in).max(5.0)).abs() < 7.0 {
                'i'
            } else if marks && (sel.contains(&c.id) || c.fade_out > 0) && (b - knob(c.fade_out).max(5.0) - m.x).abs() < 7.0 {
                'o'
            } else if (m.x - a).abs() < 5.0 && b - a > 12.0 {
                'l'
            } else if (m.x - b).abs() < 5.0 && b - a > 12.0 {
                'r'
            } else if y < NAME {
                'm'
            } else {
                'b'
            };
            Some((k, c.id, what))
        };
        if let Some(m) = over.filter(|m| lanes.contains(*m) && e.drag.is_none() && !busy) {
            match hit(m, &e.sel, &p.doc).map(|h| h.2) {
                Some('l' | 'r') => ctx.set_cursor_icon(CursorIcon::ResizeHorizontal),
                Some('m') => ctx.set_cursor_icon(CursorIcon::Grab),
                Some('i' | 'o') => ctx.set_cursor_icon(CursorIcon::PointingHand),
                _ => ctx.set_cursor_icon(CursorIcon::Text),
            }
        }
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let mouse = ui.input(|i| i.pointer.interact_pos());
        let mut jump = false;
        if let (true, Some(m)) = (pressed, mouse) {
            if rr.is_pointer_button_down_on() && !busy {
                let k = p.doc.markers.iter().position(|k| (x(k.at) - 2.0..x(k.at) + 9.0).contains(&m.x) && m.y < ruler.top() + 14.0);
                e.drag = Some(k.map_or(Drag::Playhead, Drag::Marker));
            } else if lr.is_pointer_button_down_on() && !busy && !p.doc.tracks.is_empty() {
                let k = on_track(m.y);
                e.track = k;
                match hit(m, &e.sel, &p.doc) {
                    Some((_, id, what)) if what != 'b' => {
                        if ctrl {
                            if !e.sel.contains(&id) {
                                e.sel.push(id);
                            } else if what == 'm' {
                                e.sel.retain(|s| *s != id);
                            }
                        } else if !e.sel.contains(&id) {
                            e.sel = vec![id];
                        }
                        e.range = None;
                        let was = p.doc.clone();
                        e.drag = Some(match what {
                            'l' => Drag::Left { id, was },
                            'r' => Drag::Right { id, was },
                            'i' => Drag::FadeIn(id),
                            'o' => Drag::FadeOut(id),
                            _ => Drag::Move { grab: when(m.x), track: k, was },
                        });
                    }
                    h => {
                        if !ctrl {
                            e.sel = h.map(|h| h.1).into_iter().collect();
                        }
                        e.range = None;
                        e.drag = Some(Drag::Range { from: near(when(m.x).max(0), &[], &p.doc), track: k, moved: false });
                    }
                }
            }
        }
        if let (Some(d), Some(m)) = (e.drag.clone(), mouse) {
            let f = when(m.x).max(0);
            // Keep going when the mouse leaves the side.
            if m.x > lanes.right() - 4.0 || m.x < lanes.left() + 2.0 && e.left > 0.0 {
                e.left += if m.x > lanes.center().x { 12.0 } else { -12.0 } * zoom;
                ctx.request_repaint();
            }
            match d {
                Drag::Playhead => {
                    e.head = near(f, &[], &p.doc);
                    jump = true;
                }
                Drag::Marker(k) => {
                    if let Some(mk) = p.doc.markers.get_mut(k) {
                        mk.at = f;
                    }
                }
                Drag::Range { from, track, moved } => {
                    let moved = moved || (x(from) - m.x).abs() > 4.0;
                    if moved {
                        let to = near(f, &[], &p.doc);
                        let k = on_track(m.y);
                        e.range = (from != to).then_some((from.min(to), from.max(to), track.min(k), track.max(k)));
                    }
                    e.drag = Some(Drag::Range { from, track, moved });
                }
                Drag::Move { grab, track, was } => {
                    let by = when(m.x) - grab;
                    let down = on_track(m.y) as isize - track as isize;
                    let far = (by as f64 / zoom).abs() > 3.0;
                    p.doc = was.clone();
                    if far || down != 0 {
                        // Snap whichever end is closest to something.
                        let snap = |f: i64| near(f, &e.sel, &was) - f;
                        let ends = e.sel.iter().filter_map(|id| was.find(*id)).flat_map(|(_, c)| [snap(c.at + by), snap(c.end() + by)]);
                        let nudge = ends.filter(|n| *n != 0).min_by_key(|n| n.abs()).unwrap_or(0);
                        p.doc.shift(&e.sel, if far { by + nudge } else { 0 }, down);
                        e.track = on_track(m.y);
                    }
                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                }
                Drag::Left { id, ref was } | Drag::Right { id, ref was } => {
                    let left = matches!(d, Drag::Left { .. });
                    if let Some((k, c)) = was.find(id) {
                        let (mut c, tr) = (c.clone(), &was.tracks[k]);
                        let long = p.bank.get(&c.sound).map_or(c.from + c.len, |s| s.frames as i64);
                        let n = tr.clips.iter().position(|o| o.id == id).unwrap_or(0);
                        let f = near(f, &[id], was);
                        if left {
                            let least = (c.at - c.from).max(n.checked_sub(1).map_or(0, |n| tr.clips[n].end())).max(0);
                            let by = f.clamp(least, c.end() - 480) - c.at;
                            (c.at, c.from, c.len) = (c.at + by, c.from + by, c.len - by);
                        } else {
                            let most = (c.at + long - c.from).min(tr.clips.get(n + 1).map_or(i64::MAX, |o| o.at));
                            c.len = f.clamp(c.at + 480, most) - c.at;
                        }
                        c.fade_in = c.fade_in.min(c.len);
                        c.fade_out = c.fade_out.min(c.len - c.fade_in);
                        p.doc = was.clone();
                        if let Some(o) = p.doc.clip_mut(id) {
                            *o = c;
                        }
                    }
                    ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
                }
                Drag::FadeIn(id) | Drag::FadeOut(id) => {
                    if let Some(c) = p.doc.clip_mut(id) {
                        let tiny = (6.0 * zoom) as i64;
                        let fix = |v: i64, most: i64| if v < tiny { 0 } else { v.clamp(0, most) };
                        if matches!(d, Drag::FadeIn(_)) {
                            c.fade_in = fix(when(m.x) - c.at, c.len - c.fade_out);
                        } else {
                            c.fade_out = fix(c.end() - when(m.x), c.len - c.fade_in);
                        }
                    }
                }
            }
        }
        if e.drag.is_some() && !ui.input(|i| i.pointer.primary_down()) {
            match e.drag.take() {
                // A plain click moves the playhead.
                Some(Drag::Range { from, moved: false, .. }) => {
                    e.head = from;
                    jump = true;
                }
                Some(Drag::Range { .. }) => {
                    if let Some(r) = e.range {
                        e.head = r.0;
                        jump = !playing;
                    }
                }
                Some(Drag::Playhead) => jump = true,
                Some(Drag::Marker(_)) => p.doc.markers.sort_by_key(|m| m.at),
                _ => {}
            }
            if jump && playing {
                self.play(false);
            }
        }
        lr.context_menu(|ui| {
            for (name, key, go) in [
                ("Split here", "S", Window::split as fn(&mut Window)),
                ("Cut out and close the gap", "Shift+Del", |w| w.delete(true)),
                ("Delete", "Del", |w| w.delete(false)),
                ("Paste", "Ctrl+V", |w| w.paste()),
            ] {
                if ui.add_enabled(!busy, egui::Button::new(name).shortcut_text(key)).clicked() {
                    go(self);
                    ui.close();
                }
            }
        });

        self.heads(ui, Rect::from_min_max(pos2(r.left(), lanes.top()), pos2(lanes.left() - 6.0, lanes.bottom())), &meters, &taps);
    }

    /// Everything a track can record, by name.
    fn tap_names(&self) -> Vec<(Tap, String)> {
        let sh = &self.engine.shared;
        let s = self.sources().into_iter().filter(|&i| sh.in_slots[i].get() != Source::None).map(|i| (Tap::Source(i), self.chan_name(i)));
        s.chain(self.outputs().into_iter().map(|o| (Tap::Output(o), format!("Everything on {}", self.config.outs[o].name)))).collect()
    }

    fn heads(&mut self, ui: &mut Ui, area: Rect, meters: &[Meter; STRIPS], taps: &[(Tap, String)]) {
        let e = &mut self.edit;
        let busy = e.rolling.is_some();
        let Some(p) = &mut e.open else { return };
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt("heads").max_rect(area));
        ui.set_clip_rect(area.intersect(ui.clip_rect()));
        for (k, t) in p.doc.tracks.iter_mut().enumerate() {
            let r = Rect::from_min_size(area.min + vec2(0.0, k as f32 * TALL - e.down), vec2(area.width(), TALL - 4.0));
            if !r.intersects(area) {
                continue;
            }
            let bgr = ui.interact(r, ui.scope_id().with(("head", t.id)), Sense::click());
            if bgr.clicked() {
                e.track = k;
            }
            ui.painter().rect_filled(r, 6.0, if k == e.track { th().pressed } else { th().bg });
            ui.painter().rect_filled(r.with_max_x(r.left() + 4.0), 2.0, if t.music { th().flow } else { th().accent });
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(t.id).max_rect(Rect::from_min_max(r.min + vec2(10.0, 4.0), r.max - vec2(6.0, 3.0))));
            ui.spacing_mut().item_spacing = vec2(4.0, 2.0);
            ui.horizontal(|ui| {
                let w = ui.available_width() - 78.0;
                let name = ui.add_sized(vec2(w, 20.0), egui::TextEdit::singleline(&mut t.name).font(bold(13.5)).frame(egui::Frame::NONE).margin(vec2(2.0, 1.0)).char_limit(24));
                if name.gained_focus() {
                    e.track = k;
                }
                let can = t.input != Tap::None && !busy;
                let (d, resp) = ui.allocate_exact_size(vec2(22.0, 20.0), if can { Sense::click() } else { Sense::hover() });
                resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, can, t.arm, "Record on this track"));
                let c = if t.input == Tap::None { th().dim } else { th().hot };
                if t.arm && t.input != Tap::None {
                    ui.painter().circle_filled(d.center(), 6.0, c);
                } else {
                    ui.painter().circle_stroke(d.center(), 5.5, Stroke::new(1.5, c));
                }
                if resp.on_hover_text(if can { "Record on this track" } else { "Pick what to record below first" }).clicked() {
                    t.arm = !t.arm;
                }
                if toggle(ui, vec2(22.0, 20.0), "M", t.mute, th().hot).on_hover_text("Mute").clicked() {
                    t.mute = !t.mute;
                }
                if toggle(ui, vec2(22.0, 20.0), "S", t.solo, th().warm).on_hover_text("Hear only this").clicked() {
                    t.solo = !t.solo;
                }
            });
            slide(&mut ui, "Volume", &mut t.gain, -40.0, 12.0, Unit::Db);
            let now = taps.iter().find(|x| x.0 == t.input).map_or("Pick what to record", |x| x.1.as_str());
            ui.add_enabled_ui(!busy, |ui| {
                ui.spacing_mut().interact_size.y = 20.0;
                ui.spacing_mut().button_padding.y = 1.0;
                egui::ComboBox::from_id_salt(("tap", t.id)).width(ui.available_width()).truncate().selected_text(egui::RichText::new(now).size(13.0)).show_ui(ui, |ui| {
                    ui.set_min_width(210.0);
                    if ui.selectable_label(t.input == Tap::None, "Nothing").clicked() {
                        (t.input, t.arm) = (Tap::None, false);
                    }
                    for (tap, name) in taps {
                        if ui.selectable_label(t.input == *tap, name).clicked() {
                            (t.input, t.arm) = (*tap, true);
                        }
                    }
                });
            });
            // A thin line shows sound arriving, so you know it works before you record.
            if let (Tap::Source(i), true) = (t.input, t.arm) {
                let v = height(meters[i].show[0].max(meters[i].show[1])).clamp(0.0, 1.0);
                let line = Rect::from_min_size(pos2(r.left() + 10.0, r.bottom() - 3.0), vec2((r.width() - 16.0) * v, 2.0));
                ui.painter().rect_filled(line, 0.0, th().flow);
            }
        }
    }

    fn details(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 6.0;
        let e = &mut self.edit;
        let busy = e.rolling.is_some();
        let Some(p) = &mut e.open else { return };
        let title = |ui: &mut Ui, s: &str| {
            ui.label(egui::RichText::new(s).font(bold(14.5)));
        };
        if !e.sel.is_empty() && !busy {
            let n = e.sel.len();
            let first = p.doc.find(e.sel[0]).map(|c| c.1.clone());
            if let Some(c) = first {
                title(ui, &if n == 1 { c.name.clone() } else { format!("{n} clips") });
                let mut g = c.gain;
                slide(ui, "Volume", &mut g, -24.0, 24.0, Unit::Db);
                let (mut fi, mut fo) = (secs(c.fade_in), secs(c.fade_out));
                let most = secs(c.len);
                ui.horizontal(|ui| {
                    ui.label(small("Fade in"));
                    ui.add(egui::DragValue::new(&mut fi).range(0.0..=most).speed(0.02).max_decimals(2).suffix(" s"));
                    ui.label(small("Out"));
                    ui.add(egui::DragValue::new(&mut fo).range(0.0..=most).speed(0.02).max_decimals(2).suffix(" s"));
                });
                for id in &e.sel {
                    if let Some(k) = p.doc.clip_mut(*id) {
                        if g != c.gain {
                            k.gain = (k.gain + g - c.gain).clamp(-24.0, 24.0);
                        }
                        if fi != secs(c.fade_in) {
                            k.fade_in = frames(fi).min(k.len - k.fade_out);
                        }
                        if fo != secs(c.fade_out) {
                            k.fade_out = frames(fo).min(k.len - k.fade_in);
                        }
                    }
                }
                ui.label(small(&format!("Starts at {}, lasts {}", stamp(c.at, 1), stamp(c.len, 1))));
                ui.add_space(4.0);
                ui.separator();
            }
        }
        let count = p.doc.tracks.len();
        let mut gone = false;
        let mut step = 0isize;
        if let Some(t) = p.doc.tracks.get_mut(e.track) {
            title(ui, &format!("Track: {}", t.name));
            let w = (ui.available_width() - 4.0) / 2.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if toggle(ui, vec2(w, 24.0), "Voice", !t.music, th().accent).on_hover_text("Talking or singing").clicked() {
                    t.music = false;
                }
                if toggle(ui, vec2(w, 24.0), "Music", t.music, th().flow).on_hover_text("Gets quieter while someone talks").clicked() {
                    t.music = true;
                }
            });
            if !t.music {
                ui.label(small("Sound"));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
                    let w = (ui.available_width() - 9.0) / 3.0;
                    let of = |s: &voice::Sound, old: &Fx| Fx { noise: s.noise, even: s.even, level: s.level, deess: s.deess, warm: s.warm, eq: s.eq, low: 0.0, mid: 0.0, high: 0.0, ..*old };
                    for s in &voice::SOUNDS {
                        let want = of(s, &t.fx);
                        if toggle(ui, vec2(w, 24.0), s.name, t.fx == want, th().accent).on_hover_text(s.about).clicked() {
                            t.fx = want;
                        }
                    }
                    if toggle(ui, vec2(w, 24.0), "Off", t.fx == Fx::default(), th().accent).on_hover_text("No effects").clicked() {
                        t.fx = Fx::default();
                    }
                });
            }
            let f = &mut t.fx;
            if !t.music {
                slide(ui, "Noise removal", &mut f.noise, 0.0, 1.0, Unit::Amount);
                slide(ui, "Auto level", &mut f.level, 0.0, 1.0, Unit::Amount);
                slide(ui, "Softer S sounds", &mut f.deess, 0.0, 1.0, Unit::Amount);
            }
            slide(ui, "Even volume", &mut f.even, 0.0, 1.0, Unit::Amount);
            slide(ui, "Warmth", &mut f.warm, 0.0, 1.0, Unit::Amount);
            slide(ui, "Reverb", &mut f.reverb, 0.0, 1.0, Unit::Amount);
            slide(ui, "Low", &mut f.low, -12.0, 12.0, Unit::Db);
            slide(ui, "Mid", &mut f.mid, -12.0, 12.0, Unit::Db);
            slide(ui, "High", &mut f.high, -12.0, 12.0, Unit::Db);
            slide(ui, "Pan", &mut f.pan, -1.0, 1.0, Unit::Pan);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let w = (ui.available_width() - 8.0) / 3.0;
                ui.add_enabled_ui(!busy, |ui| {
                    if toggle(ui, vec2(w, 24.0), "Up", false, th().accent).clicked() {
                        step = -1;
                    }
                    if toggle(ui, vec2(w, 24.0), "Down", false, th().accent).clicked() {
                        step = 1;
                    }
                    if toggle(ui, vec2(w, 24.0), "Remove", false, th().accent).on_hover_text("Delete this track. Undo brings it back").clicked() {
                        gone = true;
                    }
                });
            });
        }
        let to = e.track as isize + step;
        if step != 0 && (0..count as isize).contains(&to) {
            p.doc.tracks.swap(e.track, to as usize);
            e.track = to as usize;
        }
        if gone {
            p.doc.tracks.remove(e.track);
            e.track = e.track.min(p.doc.tracks.len().saturating_sub(1));
            (e.sel, e.range) = (vec![], None);
        }
        ui.add_space(4.0);
        ui.separator();
        title(ui, "Whole project");
        slide(ui, "Lower music under voices", &mut p.doc.duck, 0.0, 1.0, Unit::Amount);
        ui.horizontal(|ui| {
            ui.label(small("Pauses longer than"));
            ui.add(egui::DragValue::new(&mut e.longest).range(0.3..=5.0).speed(0.02).max_decimals(1).suffix(" s"));
        });
        if !p.doc.markers.is_empty() {
            ui.add_space(4.0);
            title(ui, "Markers");
            let (mut drop_it, mut go) = (None, None);
            for (k, m) in p.doc.markers.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if toggle(ui, vec2(52.0, 22.0), &stamp(m.at, 0), false, th().accent).on_hover_text("Go there").clicked() {
                        go = Some(m.at);
                    }
                    ui.add(egui::TextEdit::singleline(&mut m.name).char_limit(60).desired_width(ui.available_width() - 34.0));
                    if toggle(ui, vec2(22.0, 22.0), "x", false, th().accent).on_hover_text("Remove").clicked() {
                        drop_it = Some(k);
                    }
                });
            }
            if let Some(k) = drop_it {
                p.doc.markers.remove(k);
            }
            if let (Some(at), false) = (go, busy) {
                e.head = at;
                e.left = 0f64.max(at as f64 - e.zoom * 100.0);
                if e.deck.is_some() {
                    self.play(false);
                }
            }
        }
    }
}
