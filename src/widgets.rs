//! Tiles the user picks and arranges.
use crate::engine::{Source, OUTS, STRIPS};
use crate::media::Ask;
use crate::theme::{ink_on, th, PANEL, ROUND};
use crate::ui::*;
use eframe::egui::{self, pos2, text::LayoutJob, vec2, Align, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::sync::atomic::Ordering::Relaxed;

const CELL_W: f32 = 84.0;
const CELL_H: f32 = 76.0;
const GAP: f32 = 8.0;
/// How strong mic noise removal is when a tile turns it on.
const NOISE: f32 = 0.85;
const COLORS: [&str; 4] = ["Accent", "Green", "Yellow", "Red"];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub enum Kind {
    #[default]
    Volume,
    Mute,
    Meter,
    Noise,
    Preset,
    Record,
    Playing,
    Clock,
}

const KINDS: [(Kind, &str); 8] = [
    (Kind::Volume, "Volume"),
    (Kind::Mute, "Mute"),
    (Kind::Meter, "Meter"),
    (Kind::Noise, "Noise removal"),
    (Kind::Preset, "Sound preset"),
    (Kind::Record, "Record"),
    (Kind::Playing, "Now playing"),
    (Kind::Clock, "Clock"),
];

impl Kind {
    fn name(self) -> &'static str {
        KINDS.iter().find(|k| k.0 == self).map_or("", |k| k.1)
    }
    /// Whether it works on a source or output.
    fn aimed(self) -> bool {
        !matches!(self, Kind::Preset | Kind::Playing | Kind::Clock)
    }
    fn size(self) -> (u8, u8) {
        match self {
            Kind::Volume | Kind::Meter | Kind::Preset => (2, 1),
            Kind::Playing => (3, 1),
            _ => (1, 1),
        }
    }
}

/// What a tile works on.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug)]
pub enum Of {
    Source(usize),
    Output(usize),
}

/// A value this version can't read becomes the default, so settings still load.
fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned + Default>(d: D) -> Result<T, D::Error> {
    Ok(serde_json::from_value(serde_json::Value::deserialize(d)?).unwrap_or_default())
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Tile {
    #[serde(deserialize_with = "lenient")]
    pub kind: Kind,
    #[serde(deserialize_with = "lenient")]
    pub target: Option<Of>,
    /// Cells across, 1 to 4.
    #[serde(deserialize_with = "lenient")]
    pub wide: u8,
    /// Cells down, 1 or 2.
    #[serde(deserialize_with = "lenient")]
    pub tall: u8,
    /// Place in `COLORS`. None picks one to suit the kind.
    #[serde(deserialize_with = "lenient")]
    pub color: Option<u8>,
    /// Empty means name it automatically.
    #[serde(deserialize_with = "lenient")]
    pub label: String,
}

impl Default for Tile {
    fn default() -> Self {
        Self { kind: Kind::Volume, target: None, wide: 1, tall: 1, color: None, label: String::new() }
    }
}

impl Tile {
    fn new(kind: Kind, target: Option<Of>) -> Self {
        let (wide, tall) = kind.size();
        Self { kind, target, wide, tall, ..Default::default() }
    }
    fn size(&self) -> (u8, u8) {
        (self.wide.clamp(1, 4), self.tall.clamp(1, 2))
    }
}

#[derive(Default)]
pub struct State {
    edit: bool,
    /// The tile being dragged to a new place.
    drag: Option<usize>,
}

/// Where each tile goes, as (column, row). Tiles keep their order, left to right then down.
pub fn pack(sizes: &[(u8, u8)], cols: usize) -> Vec<(usize, usize)> {
    let cols = cols.max(1);
    let mut used: Vec<Vec<bool>> = Vec::new();
    let mut from = 0;
    sizes
        .iter()
        .map(|&(w, h)| {
            let (w, h) = ((w as usize).clamp(1, cols), (h as usize).max(1));
            loop {
                let (col, row) = (from % cols, from / cols);
                let free = col + w <= cols && (row..row + h).all(|y| used.get(y).is_none_or(|r| !r[col..col + w].contains(&true)));
                if free {
                    if used.len() < row + h {
                        used.resize(row + h, vec![false; cols]);
                    }
                    for r in &mut used[row..row + h] {
                        r[col..col + w].fill(true);
                    }
                    return (col, row);
                }
                from += 1;
            }
        })
        .collect()
}

/// The board's measurements for one frame.
#[derive(Clone, Copy)]
struct Grid {
    cols: usize,
    cell: f32,
    origin: Pos2,
}

impl Grid {
    fn rects(&self, sizes: &[(u8, u8)]) -> Vec<Rect> {
        pack(sizes, self.cols)
            .into_iter()
            .zip(sizes)
            .map(|((c, r), &(w, h))| {
                let (w, h) = ((w as usize).clamp(1, self.cols) as f32, h.max(1) as f32);
                let min = self.origin + vec2(c as f32 * (self.cell + GAP), r as f32 * (CELL_H + GAP));
                Rect::from_min_size(min, vec2(w * (self.cell + GAP) - GAP, h * (CELL_H + GAP) - GAP))
            })
            .collect()
    }

    /// The order if tile `from` were dropped at `at`: the place that puts it closest.
    fn dropped(&self, sizes: &[(u8, u8)], from: usize, at: Pos2) -> Vec<usize> {
        let rest: Vec<usize> = (0..sizes.len()).filter(|&i| i != from).collect();
        let mut best = (f32::MAX, Vec::new());
        for k in 0..sizes.len() {
            let mut order = rest.clone();
            order.insert(k, from);
            let s: Vec<_> = order.iter().map(|&i| sizes[i]).collect();
            let far = self.rects(&s)[k].center().distance(at);
            if far < best.0 {
                best = (far, order);
            }
        }
        best.1
    }
}

/// One line of text, cut short with an ellipsis if it doesn't fit.
fn words(g: &Painter, at: Pos2, anchor: Align2, width: f32, text: &str, font: FontId, color: Color32) {
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(1.0));
    let galley = g.layout_job(job);
    let r = anchor.anchor_size(at, galley.size());
    g.galley(r.min, galley, color);
}

/// A clickable area with a name.
fn hit(ui: &Ui, id: Id, r: Rect, live: bool, name: &str, on: bool) -> Response {
    let resp = ui.interact(r, id, if live { Sense::click() } else { Sense::hover() });
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, live, on, name));
    if live {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A tile that is one big button, filled with `fill` while on.
#[allow(clippy::too_many_arguments)]
fn big(ui: &Ui, id: Id, r: Rect, live: bool, title: &str, state: &str, on: bool, fill: Color32) -> Response {
    let resp = hit(ui, id, r, live, &format!("{title}: {state}"), on);
    let g = ui.painter().with_clip_rect(r);
    let t = th();
    let edge = if live && (resp.hovered() || resp.has_focus()) { t.dim } else { t.edge };
    g.rect(r, PANEL, if on { fill } else { t.well }, Stroke::new(1.0, edge), StrokeKind::Inside);
    let (ink, soft) = if on { (ink_on(fill), ink_on(fill)) } else { (t.text, t.dim) };
    words(&g, pos2(r.center().x, r.top() + 16.0), Align2::CENTER_CENTER, r.width() - 12.0, title, plain(12.0), soft);
    let size = if r.width() < 110.0 { 15.0 } else { 18.0 };
    words(&g, pos2(r.center().x, r.center().y + 10.0), Align2::CENTER_CENTER, r.width() - 12.0, state, bold(size), ink);
    resp
}

fn level(db: f32) -> String {
    if db <= -59.9 {
        "Off".into()
    } else if db.abs() < 0.05 {
        "0 dB".into()
    } else {
        format!("{db:+.1} dB")
    }
}

/// Local hour, minute, weekday (0 is Sunday), day and month (from 1).
#[cfg(windows)]
fn local_time() -> Option<[u32; 5]> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetLocalTime(t: *mut [u16; 8]);
    }
    let mut t = [0u16; 8];
    // SAFETY: SYSTEMTIME is eight 16-bit numbers and the call only writes them.
    unsafe { GetLocalTime(&mut t) };
    let [_, month, wday, day, hour, min, _, _] = t.map(u32::from);
    Some([hour, min, wday, day, month])
}

/// Local hour, minute, weekday (0 is Sunday), day and month (from 1).
#[cfg(unix)]
fn local_time() -> Option<[u32; 5]> {
    #[repr(C)]
    struct Tm {
        n: [i32; 9],
        offset: std::ffi::c_long,
        zone: *const u8,
    }
    extern "C" {
        fn localtime_r(time: *const std::ffi::c_long, out: *mut Tm) -> *mut Tm;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as std::ffi::c_long;
    let mut t = Tm { n: [0; 9], offset: 0, zone: std::ptr::null() };
    // SAFETY: both pointers are to live values laid out as C expects.
    if unsafe { localtime_r(&now, &mut t) }.is_null() {
        return None;
    }
    let [_, min, hour, day, month, _, wday, _, _] = t.n.map(|v| v as u32);
    Some([hour, min, wday, day, month + 1])
}

impl Window {
    fn exists(&self, of: Of) -> bool {
        match of {
            Of::Source(i) => i < STRIPS && self.engine.shared.in_slots[i].get() != Source::None,
            Of::Output(o) => o < OUTS && self.config.outs[o].shown,
        }
    }

    fn name_of(&self, of: Of) -> String {
        match of {
            Of::Source(i) => self.chan_name(i),
            Of::Output(o) => self.config.outs[o].name.clone(),
        }
    }

    /// Everything a tile of this kind can work on.
    fn targets(&self, kind: Kind) -> Vec<Of> {
        let sources = self.sources().into_iter().map(Of::Source);
        let all: Vec<Of> = match kind {
            Kind::Noise => sources.collect(),
            k if k.aimed() => sources.chain(self.outputs().into_iter().map(Of::Output)).collect(),
            _ => vec![],
        };
        all.into_iter().filter(|&of| self.exists(of)).collect()
    }

    fn first_mic(&self) -> Option<Of> {
        let sh = &self.engine.shared;
        self.sources().into_iter().find(|&i| matches!(sh.in_slots[i].get(), Source::DefaultMic | Source::Mic { .. })).map(Of::Source)
    }

    fn first_out(&self) -> Option<Of> {
        self.outputs().first().map(|&o| Of::Output(o))
    }

    /// What a newly added tile starts on.
    fn pick_for(&self, kind: Kind) -> Option<Of> {
        let mic = matches!(kind, Kind::Mute | Kind::Noise).then(|| self.first_mic()).flatten();
        let all = self.targets(kind);
        mic.or_else(|| self.first_out().filter(|of| all.contains(of))).or_else(|| all.first().copied())
    }

    fn starter_tiles(&self) -> Vec<Tile> {
        let (mic, out) = (self.first_mic(), self.first_out());
        [(Kind::Volume, out), (Kind::Mute, mic), (Kind::Preset, None), (Kind::Noise, mic), (Kind::Meter, out), (Kind::Record, mic), (Kind::Playing, None)]
            .into_iter()
            .filter(|(kind, of)| !kind.aimed() || of.is_some())
            .map(|(kind, of)| Tile::new(kind, of))
            .collect()
    }

    pub fn widgets_page(&mut self, ui: &mut Ui) {
        let mut list = self.config.tiles.clone().unwrap_or_else(|| self.starter_tiles());
        let before = list.clone();
        let mut start_over = false;
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 26.0), egui::Layout::right_to_left(Align::Center), |ui| {
            if toggle(ui, vec2(48.0, 26.0), "Edit", self.tiles.edit, th().accent).clicked() {
                self.tiles.edit = !self.tiles.edit;
                self.tiles.drag = None;
            }
            ui.with_layout(egui::Layout::left_to_right(Align::Center), |ui| {
                if !self.tiles.edit {
                    return;
                }
                let add = toggle(ui, vec2(88.0, 26.0), "Add widget", false, th().accent);
                egui::Popup::menu(&add).show(|ui| {
                    for (kind, name) in KINDS {
                        if ui.button(name).clicked() {
                            list.push(Tile::new(kind, self.pick_for(kind)));
                        }
                    }
                });
                start_over = toggle(ui, vec2(76.0, 26.0), "Start over", false, th().accent).on_hover_text("Go back to the starter widgets").clicked();
            });
        });
        ui.add_space(GAP);
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| self.board(ui, &mut list));
        if start_over {
            self.config.tiles = None;
        } else if list != before {
            self.config.tiles = Some(list);
        }
    }

    fn board(&mut self, ui: &mut Ui, list: &mut Vec<Tile>) {
        // Leave room for the scroll bar.
        let width = (ui.available_width() - 10.0).max(2.0 * 40.0 + GAP);
        let cols = (((width + GAP) / (CELL_W + GAP)) as usize).max(2);
        let cell = (width - GAP * (cols - 1) as f32) / cols as f32;
        let grid = Grid { cols, cell, origin: ui.cursor().min };
        if list.is_empty() {
            let hint = if self.tiles.edit { "Use Add widget to put something here." } else { "No widgets. Press Edit to add some." };
            ui.label(egui::RichText::new(hint).color(th().dim));
            return;
        }
        let sizes: Vec<_> = list.iter().map(Tile::size).collect();
        let height = grid.rects(&sizes).iter().fold(0.0f32, |h, r| h.max(r.bottom() - grid.origin.y));
        ui.allocate_exact_size(vec2(width, height), Sense::hover());

        let pointer = ui.ctx().pointer_interact_pos();
        let drag = self.tiles.drag.filter(|&i| i < list.len() && self.tiles.edit);
        let order = match (drag, pointer) {
            (Some(from), Some(at)) => grid.dropped(&sizes, from, at),
            _ => (0..list.len()).collect(),
        };
        let placed = grid.rects(&order.iter().map(|&i| sizes[i]).collect::<Vec<_>>());
        let mut remove = None;
        let mut finished = false;
        for (&i, &r) in order.iter().zip(&placed) {
            let id = ui.scope_id().with(("tile", i));
            let live = !self.tiles.edit;
            self.tile(ui, id, r, &list[i], live);
            if live {
                continue;
            }
            let resp = ui.interact(r, id.with("edit"), Sense::click_and_drag());
            let what = list[i].kind.name();
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("Edit {what} widget")));
            let line = if resp.hovered() || resp.has_focus() { th().text } else { th().dim };
            ui.painter().rect_stroke(r, PANEL, Stroke::new(1.0, line), StrokeKind::Inside);
            if resp.drag_started() {
                self.tiles.drag = Some(i);
                egui::Popup::close_all(ui.ctx());
            }
            finished |= resp.drag_stopped();
            if drag == Some(i) {
                ui.painter().rect(r, PANEL, th().well, Stroke::new(2.0, th().accent), StrokeKind::Inside);
                if let Some(at) = pointer {
                    let g = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, id.with("ghost")));
                    let ghost = Rect::from_center_size(at, r.size());
                    g.rect(ghost, PANEL, th().bg, Stroke::new(1.0, th().accent), StrokeKind::Inside);
                    words(&g, ghost.center(), Align2::CENTER_CENTER, ghost.width() - 12.0, what, bold(14.0), th().text);
                }
            }
            let resp = resp.on_hover_cursor(CursorIcon::Grab);
            egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                if self.settings_of(ui, &mut list[i]) {
                    remove = Some(i);
                    ui.close();
                }
            });
        }
        if finished || (drag.is_some() && !ui.input(|i| i.pointer.any_down())) {
            self.tiles.drag = None;
            *list = order.iter().map(|&i| list[i].clone()).collect();
        }
        if let Some(i) = remove.filter(|&i| i < list.len()) {
            list.remove(i);
        }
    }

    /// The popup for one tile. True means remove it.
    fn settings_of(&self, ui: &mut Ui, tile: &mut Tile) -> bool {
        ui.set_width(250.0);
        let chip = |ui: &mut Ui, text: &str, w: f32, on: bool| toggle(ui, vec2(w, 24.0), text, on, th().accent).clicked();
        let head = |ui: &mut Ui, text: &str| {
            ui.label(egui::RichText::new(text).font(bold(13.0)));
        };
        let mut remove = false;
        let room = (ui.ctx().content_rect().height() - 60.0).max(120.0);
        egui::ScrollArea::vertical().max_height(room).min_scrolled_height(room).show(ui, |ui| {
            head(ui, "Kind");
            ui.horizontal_wrapped(|ui| {
                for (kind, name) in KINDS {
                    if chip(ui, name, 78.0, tile.kind == kind) && tile.kind != kind {
                        tile.kind = kind;
                        if !tile.target.is_some_and(|t| self.targets(kind).contains(&t)) {
                            tile.target = self.pick_for(kind);
                        }
                    }
                }
            });
            if tile.kind.aimed() {
                head(ui, "Controls");
                ui.horizontal_wrapped(|ui| {
                    for of in self.targets(tile.kind) {
                        if chip(ui, &self.name_of(of), 120.0, tile.target == Some(of)) {
                            tile.target = Some(of);
                        }
                    }
                });
            }
            for (title, max, value) in [("Width", 4u8, &mut tile.wide), ("Height", 2, &mut tile.tall)] {
                head(ui, title);
                ui.horizontal(|ui| {
                    for n in 1..=max {
                        if chip(ui, &n.to_string(), 36.0, *value == n) {
                            *value = n;
                        }
                    }
                });
            }
            head(ui, "Color");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if chip(ui, "Auto", 42.0, tile.color.is_none()) {
                    tile.color = None;
                }
                for (n, name) in COLORS.iter().enumerate() {
                    let n = n as u8;
                    if toggle(ui, vec2(48.0, 24.0), name, tile.color == Some(n), color(n)).clicked() {
                        tile.color = Some(n);
                    }
                }
            });
            head(ui, "Label");
            ui.add(egui::TextEdit::singleline(&mut tile.label).hint_text("Automatic").char_limit(40).desired_width(f32::INFINITY));
            ui.add_space(4.0);
            remove = chip(ui, "Remove", 80.0, false);
        });
        remove
    }

    /// Draw one tile. Its controls only work when `live`.
    fn tile(&mut self, ui: &mut Ui, id: Id, r: Rect, tile: &Tile, live: bool) {
        let sh = self.engine.shared.clone();
        let t = th();
        let g = ui.painter().with_clip_rect(r);
        let chosen = tile.color.map(color);
        let of = tile.target.filter(|&of| tile.kind.aimed() && self.exists(of) && (tile.kind != Kind::Noise || matches!(of, Of::Source(_))));
        let own = (!tile.label.is_empty()).then(|| tile.label.clone());
        let title = own.clone().unwrap_or_else(|| of.map_or_else(|| tile.kind.name().to_owned(), |of| self.name_of(of)));
        let card = || {
            g.rect_filled(r, PANEL, t.bg);
        };
        if tile.kind.aimed() && of.is_none() {
            card();
            words(&g, r.center() - vec2(0.0, 9.0), Align2::CENTER_CENTER, r.width() - 12.0, &title, plain(12.0), t.dim);
            words(&g, r.center() + vec2(0.0, 9.0), Align2::CENTER_CENTER, r.width() - 12.0, "Not set up", bold(14.0), t.dim);
            return;
        }
        match (tile.kind, of) {
            (Kind::Volume, Some(of)) => {
                card();
                let gain = match of {
                    Of::Source(i) => &sh.strips[i].gain_db,
                    Of::Output(o) => &sh.outs[o].gain_db,
                };
                let upright = r.height() > r.width();
                let area = r.shrink(8.0);
                let track = if upright {
                    Rect::from_min_max(pos2(area.left(), area.top() + 18.0), pos2(area.right(), area.bottom() - 18.0))
                } else {
                    Rect::from_min_max(pos2(area.left(), area.top() + 20.0), area.max)
                };
                let resp = ui.interact(track, id.with("fader"), if live { Sense::click_and_drag() } else { Sense::hover() });
                let length = (if upright { track.height() } else { track.width() }) - 10.0;
                let mut db = gain.get();
                if live && resp.dragged() {
                    let d = resp.drag_delta();
                    let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
                    db = unheight(height(db) + if upright { -d.y } else { d.x } / length.max(1.0) * fine).clamp(-60.0, 12.0);
                }
                if live && resp.double_clicked() {
                    db = 0.0;
                }
                if db != gain.get() {
                    gain.set(db);
                }
                resp.widget_info(|| egui::WidgetInfo::slider(live, db as f64, format!("{title} volume")));
                let k = height(db).clamp(0.0, 1.0);
                let fill = chosen.unwrap_or(t.accent);
                let cap = if live && (resp.hovered() || resp.dragged()) { t.text } else { t.dim };
                g.rect_filled(track, ROUND, t.well);
                let value = level(db);
                if upright {
                    let y = track.bottom() - 5.0 - k * length;
                    g.rect_filled(track.with_min_y(y), ROUND, fill);
                    g.rect_filled(Rect::from_center_size(pos2(track.center().x, y), vec2(track.width(), 10.0)), 3.0, cap);
                    words(&g, pos2(r.center().x, r.top() + 16.0), Align2::CENTER_CENTER, area.width(), &title, plain(12.0), t.dim);
                    words(&g, pos2(r.center().x, r.bottom() - 16.0), Align2::CENTER_CENTER, area.width(), &value, bold(12.0), t.text);
                } else {
                    let x = track.left() + 5.0 + k * length;
                    g.rect_filled(track.with_max_x(x), ROUND, fill);
                    g.rect_filled(Rect::from_center_size(pos2(x, track.center().y), vec2(10.0, track.height())), 3.0, cap);
                    // A narrow tile has room for the number only.
                    if area.width() > 110.0 {
                        words(&g, area.left_top() + vec2(0.0, 7.0), Align2::LEFT_CENTER, area.width() - 66.0, &title, plain(12.0), t.dim);
                        words(&g, pos2(area.right(), area.top() + 7.0), Align2::RIGHT_CENTER, 64.0, &value, bold(13.0), t.text);
                    } else {
                        words(&g, pos2(r.center().x, area.top() + 7.0), Align2::CENTER_CENTER, area.width(), &value, bold(13.0), t.text);
                    }
                }
            }
            (Kind::Mute, Some(of)) => {
                let mute = match of {
                    Of::Source(i) => &sh.strips[i].mute,
                    Of::Output(o) => &sh.outs[o].mute,
                };
                let on = mute.load(Relaxed);
                if big(ui, id, r, live, &title, if on { "Muted" } else { "Mute" }, on, chosen.unwrap_or(t.hot)).clicked() && live {
                    mute.fetch_xor(true, Relaxed);
                }
            }
            (Kind::Meter, Some(of)) => {
                card();
                let m = match of {
                    Of::Source(i) => &self.strip_meter[i],
                    Of::Output(o) => &self.out_meter[o],
                };
                let (show, hold) = (m.show, m.hold);
                ui.interact(r, id, Sense::hover()).widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, format!("{title} level")));
                let area = r.shrink(8.0);
                let upright = r.height() > r.width();
                words(&g, pos2(r.center().x, area.top() + 7.0), Align2::CENTER_CENTER, area.width(), &title, plain(12.0), t.dim);
                let bars = area.with_min_y(area.top() + 20.0);
                for (ch, lv) in show.into_iter().enumerate() {
                    let half = if upright { bars.width() } else { bars.height() } / 2.0;
                    let off = ch as f32 * half + 1.0;
                    let lane = if upright {
                        Rect::from_min_size(bars.min + vec2(off, 0.0), vec2(half - 2.0, bars.height()))
                    } else {
                        Rect::from_min_size(bars.min + vec2(0.0, off), vec2(bars.width(), half - 2.0))
                    };
                    g.rect_filled(lane, 2.0, t.well);
                    // The same scale as the faders.
                    let part = |a: f32, b: f32, c: Color32| {
                        let (a, b) = (height(a).clamp(0.0, 1.0), height(b).clamp(0.0, 1.0));
                        let s = if upright {
                            let at = |v: f32| lane.bottom() - v * lane.height();
                            Rect::from_min_max(pos2(lane.left(), at(b)), pos2(lane.right(), at(a)))
                        } else {
                            let at = |v: f32| lane.left() + v * lane.width();
                            Rect::from_min_max(pos2(at(a), lane.top()), pos2(at(b), lane.bottom()))
                        };
                        g.rect_filled(s, 0.0, c);
                    };
                    for (lo, hi, c) in [(-60.0_f32, -9.0, t.flow), (-9.0, -1.0, t.warm), (-1.0, 12.0, t.hot)] {
                        if lv > lo.max(-59.5) {
                            part(lo, lv.min(hi), chosen.unwrap_or(c));
                        }
                    }
                    if hold > -59.0 {
                        part(hold - 0.8, hold, t.dim);
                    }
                }
            }
            (Kind::Noise, Some(Of::Source(i))) => {
                let v = &sh.strips[i].denoise;
                let on = v.get() > 0.0;
                let title = own.unwrap_or_else(|| "Noise removal".into());
                if big(ui, id, r, live, &title, if on { "On" } else { "Off" }, on, chosen.unwrap_or(t.accent)).clicked() && live {
                    v.set(if on { 0.0 } else { NOISE });
                }
            }
            (Kind::Record, Some(of)) => {
                let (k, name) = match of {
                    Of::Source(i) => (OUTS + i, short_source(&sh.in_slots[i].get())),
                    Of::Output(o) => (o, self.config.outs[o].name.clone()),
                };
                let on = sh.recording[k].load(Relaxed);
                if big(ui, id, r, live, &title, if on { "Stop" } else { "Record" }, on, chosen.unwrap_or(t.hot)).clicked() && live {
                    self.engine.record(k, &name);
                }
            }
            (Kind::Preset, _) => {
                let names = self.scene_names();
                let now = self.scene_on();
                let state = if names.is_empty() { "No presets yet".to_owned() } else { now.clone().unwrap_or_else(|| "Choose".into()) };
                let title = own.unwrap_or_else(|| "Sound preset".into());
                // Only fill it when a color was asked for, so it isn't always lit.
                let on = now.is_some() && chosen.is_some();
                let resp = big(ui, id, r, live, &title, &state, on, chosen.unwrap_or(t.accent));
                if live && !names.is_empty() {
                    let mut pick = None;
                    egui::Popup::menu(&resp).show(|ui| {
                        for n in &names {
                            if ui.selectable_label(now.as_ref() == Some(n), n).clicked() {
                                pick = Some(n.clone());
                            }
                        }
                    });
                    if let Some(n) = pick {
                        self.use_scene(&n);
                    }
                }
            }
            (Kind::Playing, _) => {
                card();
                let media = sh.media.lock().unwrap().iter().min_by_key(|m| (!m.playing, m.id.clone())).cloned();
                let area = r.shrink(8.0);
                let Some(m) = media else {
                    words(&g, r.center(), Align2::CENTER_CENTER, area.width(), "Nothing playing", plain(13.0), t.dim);
                    return;
                };
                let name = if m.title.is_empty() { "Untitled" } else { &m.title };
                let name = own.unwrap_or_else(|| name.to_owned());
                words(&g, pos2(r.center().x, area.top() + 7.0), Align2::CENTER_CENTER, area.width(), &name, bold(13.0), t.text);
                if r.height() > CELL_H {
                    words(&g, pos2(r.center().x, area.top() + 28.0), Align2::CENTER_CENTER, area.width(), &m.artist, plain(12.0), t.dim);
                }
                let w = ((area.width() - 8.0) / 3.0).min(40.0);
                let y = area.bottom() - 19.0;
                let play = if m.playing { "Pause" } else { "Play" };
                for (n, (label, can)) in [("Previous", m.can_back), (play, true), ("Next", m.can_next)].into_iter().enumerate() {
                    let b = Rect::from_center_size(pos2(r.center().x + (n as f32 - 1.0) * (w + 4.0), y), vec2(w, 30.0));
                    let on = live && can;
                    let resp = hit(ui, id.with(n), b, on, label, false);
                    let line = if on && (resp.hovered() || resp.has_focus()) { t.dim } else { t.edge };
                    g.rect(b, ROUND, t.well, Stroke::new(1.0, line), StrokeKind::Inside);
                    let ink = if can { t.text } else { t.edge };
                    let c = b.center();
                    let arrow = |x: f32, dir: f32| {
                        let c = c + vec2(x, 0.0);
                        g.add(egui::Shape::convex_polygon(vec![c + vec2(-4.0 * dir, -6.0), c + vec2(5.0 * dir, 0.0), c + vec2(-4.0 * dir, 6.0)], ink, Stroke::NONE));
                    };
                    let stick = |x: f32, w: f32| {
                        g.rect_filled(Rect::from_center_size(c + vec2(x, 0.0), vec2(w, 12.0)), 0.0, ink);
                    };
                    match n {
                        0 => {
                            arrow(1.0, -1.0);
                            stick(-5.0, 2.0);
                        }
                        2 => {
                            arrow(-1.0, 1.0);
                            stick(5.0, 2.0);
                        }
                        _ if m.playing => {
                            stick(-3.5, 3.0);
                            stick(3.5, 3.0);
                        }
                        _ => arrow(0.0, 1.0),
                    }
                    if on && resp.clicked() {
                        let ask = match n {
                            0 => Ask::Back(m.id.clone()),
                            1 => Ask::Toggle(m.id.clone()),
                            _ => Ask::Next(m.id.clone()),
                        };
                        sh.media_asks.lock().unwrap().push(ask);
                    }
                }
            }
            (Kind::Clock, _) => {
                card();
                let Some([hour, min, wday, day, month]) = local_time() else {
                    words(&g, r.center(), Align2::CENTER_CENTER, r.width() - 12.0, "No clock here", plain(13.0), t.dim);
                    return;
                };
                let days = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
                let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
                let date = own.unwrap_or_else(|| format!("{} {day} {}", days[wday as usize % 7], months[(month as usize).saturating_sub(1) % 12]));
                let size = if r.width() < 110.0 { 24.0 } else { 30.0 };
                words(&g, r.center() - vec2(0.0, 8.0), Align2::CENTER_CENTER, r.width() - 8.0, &format!("{hour:02}:{min:02}"), bold(size), chosen.unwrap_or(t.text));
                words(&g, r.center() + vec2(0.0, 19.0), Align2::CENTER_CENTER, r.width() - 8.0, &date, plain(12.0), t.dim);
                ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
            }
            _ => {}
        }
    }
}

fn color(n: u8) -> Color32 {
    let t = th();
    [t.accent, t.flow, t.warm, t.hot][n as usize % 4]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_tiles_never_overlap_or_stick_out() {
        let mut seed = 7u64;
        let mut next = |n: u64| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (seed >> 33) % n
        };
        for _ in 0..2000 {
            let cols = 1 + next(12) as usize;
            let sizes: Vec<(u8, u8)> = (0..next(20)).map(|_| (next(6) as u8, 1 + next(2) as u8)).collect();
            let spots = pack(&sizes, cols);
            assert_eq!(spots.len(), sizes.len());
            let mut taken = std::collections::HashSet::new();
            let mut last = 0;
            for (&(c, r), &(w, h)) in spots.iter().zip(&sizes) {
                let w = (w as usize).clamp(1, cols);
                assert!(c + w <= cols);
                assert!(r * cols + c >= last, "order kept");
                last = r * cols + c;
                for x in c..c + w {
                    for y in r..r + h as usize {
                        assert!(taken.insert((x, y)), "overlap");
                    }
                }
            }
        }
    }

    #[test]
    fn dropping_a_tile_moves_it() {
        let grid = Grid { cols: 4, cell: CELL_W, origin: Pos2::ZERO };
        let sizes = [(1, 1); 4];
        let spots = grid.rects(&sizes);
        assert_eq!(grid.dropped(&sizes, 0, spots[2].center()), [1, 2, 0, 3]);
        assert_eq!(grid.dropped(&sizes, 3, spots[0].center()), [3, 0, 1, 2]);
    }

    #[test]
    fn tiles_round_trip() {
        let tile = Tile { kind: Kind::Record, target: Some(Of::Output(2)), wide: 3, tall: 2, color: Some(1), label: "Take".into() };
        let text = serde_json::to_string(&tile).unwrap();
        assert_eq!(serde_json::from_str::<Tile>(&text).unwrap(), tile);
    }

    #[test]
    fn odd_tiles_load_with_defaults() {
        assert_eq!(serde_json::from_str::<Tile>("{}").unwrap(), Tile::default());
        let odd = r#"{"kind":"Hologram","target":{"Moon":1},"wide":900,"color":"blue","extra":true,"label":"x"}"#;
        let read: Tile = serde_json::from_str(odd).unwrap();
        assert_eq!(read, Tile { wide: 0, label: "x".into(), ..Default::default() });
        assert_eq!(read.size(), (1, 1));
    }
}
