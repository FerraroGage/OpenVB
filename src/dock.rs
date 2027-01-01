//! Panels inside the window. Drag a tab to move it, drag the gap between panels to resize.
use crate::config::{Config, Look, Part};
use crate::theme::th;
use crate::ui::*;
use eframe::egui::{self, vec2, Color32, CornerRadius, Margin, Stroke, Ui, WidgetText};
use egui_dock::{AllowedSplits, DockArea, DockState, NodeIndex, NodePath, TabViewer};

pub type Panels = DockState<Part>;

/// Ready-made arrangements, by name.
pub const LAYOUTS: [(&str, &str); 6] = [
    ("Studio", "Everything you need, all on one screen"),
    ("Mixer", "Just the faders, as big as they get"),
    ("Voice", "Your mic front and center"),
    ("Streaming", "Mic, music and levels at a glance"),
    ("Recording", "Record and edit, with your mic at hand"),
    ("Wiring", "The wire map with your sources beside it"),
];

pub fn layout(name: &str) -> Panels {
    use Part::*;
    let root = NodeIndex::root();
    let mut d;
    match name {
        "Mixer" => {
            d = DockState::new(vec![Inputs]);
            let t = d.main_surface_mut();
            let [top, _] = t.split_below(root, 0.8, vec![Programs, Playing]);
            let [_, audio] = t.split_right(top, 0.2, vec![Audio]);
            t.split_right(audio, 0.58, vec![Outputs]);
        }
        "Voice" => {
            d = DockState::new(vec![Mic]);
            let t = d.main_surface_mut();
            let [_, right] = t.split_right(root, 0.34, vec![Eq]);
            let [_, low] = t.split_below(right, 0.52, vec![Inputs]);
            let [_, out] = t.split_right(low, 0.4, vec![Outputs]);
            t.split_right(out, 0.6, vec![Tools]);
        }
        "Streaming" => {
            d = DockState::new(vec![Mic, Tools]);
            let t = d.main_surface_mut();
            let [_, right] = t.split_right(root, 0.27, vec![Inputs]);
            let [top, low] = t.split_below(right, 0.6, vec![Playing]);
            t.split_right(low, 0.55, vec![Programs, Eq]);
            let [_, audio] = t.split_right(top, 0.24, vec![Audio]);
            t.split_right(audio, 0.55, vec![Outputs]);
        }
        "Recording" => {
            d = DockState::new(vec![Editor]);
            let t = d.main_surface_mut();
            let [_, low] = t.split_below(root, 0.64, vec![Mic, Tools]);
            let [_, inputs] = t.split_right(low, 0.32, vec![Inputs]);
            t.split_right(inputs, 0.32, vec![Audio, Outputs]);
        }
        "Wiring" => {
            d = DockState::new(vec![Wiring]);
            let t = d.main_surface_mut();
            let [_, low] = t.split_below(root, 0.55, vec![Inputs]);
            let [_, audio] = t.split_right(low, 0.22, vec![Audio]);
            t.split_right(audio, 0.55, vec![Outputs]);
        }
        _ => {
            d = DockState::new(vec![Inputs]);
            let t = d.main_surface_mut();
            let [top, low] = t.split_below(root, 0.54, vec![Mic, Tools]);
            let [_, eq] = t.split_right(low, 0.3, vec![Eq, Scenes, Wiring]);
            t.split_right(eq, 0.62, vec![Playing, Widgets, Programs]);
            let [_, audio] = t.split_right(top, 0.2, vec![Audio]);
            t.split_right(audio, 0.56, vec![Outputs]);
        }
    }
    d
}

/// The arrangement from last time, or the standard one.
pub fn load(c: &Config) -> Panels {
    read(&c.dock).unwrap_or_else(|| layout("Studio"))
}

pub fn read(s: &str) -> Option<Panels> {
    let mut d: Panels = serde_json::from_str(s).ok()?;
    // Fine-tune belongs to a moment, not to a layout.
    d.retain_tabs(|p| *p != Part::Tune);
    (d.iter_all_tabs().count() > 0).then_some(d)
}

pub fn write(d: &Panels) -> String {
    let mut v = serde_json::to_value(d).unwrap_or_default();
    whole(&mut v);
    v.to_string()
}

/// A panel that hasn't been drawn yet has endless edges, which JSON can only write as "null"
/// and then can't read back. The real size is worked out again anyway.
fn whole(v: &mut serde_json::Value) {
    match v {
        serde_json::Value::Object(m) => {
            for (k, v) in m {
                if v.is_null() && (k == "x" || k == "y") {
                    *v = 0.0.into();
                } else {
                    whole(v);
                }
            }
        }
        serde_json::Value::Array(l) => l.iter_mut().for_each(whole),
        _ => {}
    }
}

/// Add a panel to one group of tabs, taking it from wherever it was.
fn put(d: &mut Panels, p: Part, at: NodePath) {
    let old = d.find_tab(&p);
    if old.is_some_and(|o| o.node_path() == at) {
        return;
    }
    let Ok(leaf) = d.leaf_mut(at) else { return };
    leaf.append_tab(p);
    // Taken out last, because an emptied panel closes and renumbers the rest.
    if let Some(o) = old {
        d.remove_tab(o);
    }
}

struct View<'a>(&'a mut Window);

impl TabViewer for View<'_> {
    type Tab = Part;

    fn id(&mut self, p: &mut Part) -> egui::Id {
        egui::Id::unique(("panel", *p))
    }
    fn title(&mut self, p: &mut Part) -> WidgetText {
        let name = match (*p, self.0.tune) {
            (Part::Tune, Some(i)) => format!("Fine-tune {}", self.0.chan_name(i)),
            _ => p.name().into(),
        };
        egui::RichText::new(name).font(bold(13.5)).into()
    }
    fn ui(&mut self, ui: &mut Ui, p: &mut Part) {
        self.0.part(ui, *p);
    }
    fn context_menu(&mut self, ui: &mut Ui, p: &mut Part, _: NodePath) {
        let w = &mut *self.0;
        ui.set_min_width(190.0);
        if let Some(k) = p.group() {
            ui.label(egui::RichText::new("Show channels as").color(th().dim).size(13.0));
            for l in [None, Some(Look::Console), Some(Look::Channels), Some(Look::Slim), Some(Look::Compact)] {
                let name = l.map_or("Same as the rest", |l| l.name());
                if ui.selectable_label(w.config.part_looks[k] == l, name).clicked() {
                    w.config.part_looks[k] = l;
                    ui.close();
                }
            }
            ui.separator();
        }
        if ui.button("Float over the others").clicked() {
            w.float = Some(*p);
            ui.close();
        }
    }
    fn add_popup(&mut self, ui: &mut Ui, at: NodePath) {
        self.0.add_menu(ui, at);
    }
    fn scroll_bars(&self, _: &Part) -> [bool; 2] {
        [false, false]
    }
    fn is_closeable(&self, _: &Part) -> bool {
        !self.0.config.locked
    }
}

fn style(ui: &Ui) -> egui_dock::Style {
    let t = th();
    let mut s = egui_dock::Style::from_egui(ui.style());
    let round = |n| CornerRadius { nw: n, ne: n, sw: 0, se: 0 };
    s.separator.width = 6.0;
    s.separator.extra_interact_width = 4.0;
    s.separator.extra = 90.0;
    s.separator.color_idle = t.bg;
    s.separator.color_hovered = t.edge;
    s.separator.color_dragged = t.accent;
    s.tab_bar.bg_fill = t.bg;
    s.tab_bar.height = 28.0;
    s.tab_bar.hline_color = t.bg;
    s.tab_bar.corner_radius = round(8);
    s.tab.spacing = 2.0;
    s.tab.hline_below_active_tab_name = false;
    let tab =
        |fill: Color32, ink: Color32| egui_dock::TabInteractionStyle { outline_color: Color32::TRANSPARENT, corner_radius: round(8), bg_fill: fill, text_color: ink };
    let front = tab(t.panel, t.text);
    s.tab.active = front.clone();
    s.tab.focused = front.clone();
    s.tab.active_with_kb_focus = front.clone();
    s.tab.focused_with_kb_focus = front;
    s.tab.inactive = tab(t.bg, t.dim);
    s.tab.hovered = tab(t.well, t.text);
    s.tab.inactive_with_kb_focus = tab(t.well, t.text);
    s.tab.tab_body.bg_fill = t.panel;
    s.tab.tab_body.stroke = Stroke::NONE;
    s.tab.tab_body.corner_radius = CornerRadius { nw: 0, ne: 8, sw: 8, se: 8 };
    s.tab.tab_body.inner_margin = Margin::same(8);
    s.buttons.add_tab_align = egui_dock::TabAddAlign::Left;
    s.buttons.add_tab_color = t.dim;
    s.buttons.add_tab_active_color = t.text;
    s.buttons.add_tab_bg_fill = t.well;
    s.buttons.add_tab_border_color = Color32::TRANSPARENT;
    s.buttons.close_tab_color = t.dim;
    s.buttons.close_tab_active_color = t.text;
    s.buttons.close_tab_bg_fill = t.edge;
    s.overlay.selection_color = t.accent.gamma_multiply(0.35);
    s.overlay.button_color = t.dim;
    s.overlay.button_border_stroke = Stroke::new(1.0, t.dim);
    s
}

impl Window {
    pub fn panels(&mut self, ui: &mut Ui) {
        let free = !self.config.locked;
        let mut d = std::mem::replace(&mut self.dock, DockState::new(vec![]));
        self.here = d.iter_all_tabs().map(|(at, p)| (at.node_path(), *p)).collect();
        DockArea::new(&mut d)
            .style(style(ui))
            .show_close_buttons(free)
            .show_add_buttons(free)
            .show_add_popup(true)
            .draggable_tabs(free)
            .allowed_splits(if free { AllowedSplits::All } else { AllowedSplits::None })
            .show_leaf_close_all_buttons(false)
            .show_leaf_collapse_buttons(false)
            .show_inside(ui, &mut View(self));
        self.dock = d;
        if let Some(p) = self.float.take() {
            if let Some(at) = self.dock.find_tab(&p) {
                let r = ui.max_rect();
                self.dock.detach_tab(at, egui::Rect::from_center_size(r.center(), vec2(460.0, 400.0).min(r.size() * 0.8)));
            }
        }
        if let Some((p, at)) = self.put.take() {
            put(&mut self.dock, p, at);
        }
        // A part asked for by a button somewhere, now that the panels can be changed.
        if let Some(p) = self.wanted.take() {
            self.bring(p);
        }
        if self.tune.is_some() && self.dock.find_tab(&Part::Tune).is_none() {
            self.tune = None;
        }
        if self.dock.iter_all_tabs().count() == 0 {
            ui.scope_builder(egui::UiBuilder::new().max_rect(ui.max_rect()), |ui| {
                ui.add_space(60.0);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("No panels are open").font(bold(18.0)));
                    ui.add_space(8.0);
                    if toggle(ui, vec2(170.0, 32.0), "Bring them back", true, th().accent).clicked() {
                        self.dock = layout("Studio");
                    }
                });
            });
        }
    }

    /// What the + beside the tabs offers: panels that are closed, then ones to bring over.
    fn add_menu(&mut self, ui: &mut Ui, at: NodePath) {
        ui.set_width(170.0);
        // Rows touch, so there's no dead strip between them to click on.
        ui.spacing_mut().item_spacing.y = 0.0;
        let here = |p: &Part| self.here.contains(&(at, *p));
        let open = |p: &Part| self.here.iter().any(|h| h.1 == *p);
        let closed: Vec<Part> = Part::ALL.into_iter().filter(|p| !open(p)).collect();
        let away: Vec<Part> = Part::ALL.into_iter().filter(|p| open(p) && !here(p)).collect();
        let mut pick = None;
        for (title, list) in [("Add a tab", closed), ("Move here", away)] {
            if list.is_empty() {
                continue;
            }
            ui.label(egui::RichText::new(title).color(th().dim).size(13.0));
            for p in list {
                if ui.selectable_label(false, p.name()).clicked() {
                    pick = Some(p);
                }
            }
            ui.add_space(4.0);
        }
        if let Some(p) = pick {
            self.put = Some((p, at));
            ui.close();
        }
    }

    /// Swap the whole window over to recording and editing, or back.
    pub fn flip_editor(&mut self, on: bool) {
        self.tune = None;
        self.dock = if on {
            read(&std::mem::take(&mut self.config.dock_before)).unwrap_or_else(|| layout("Studio"))
        } else {
            self.config.dock_before = write(&self.dock);
            layout("Recording")
        };
    }

    pub fn is_open(&self, p: Part) -> bool {
        self.dock.find_tab(&p).is_some()
    }

    /// Is it in front right now, not behind another tab?
    pub fn in_view(&self, p: Part) -> bool {
        !self.set.open && self.dock.iter_leaves().any(|(_, l)| l.tabs().get(l.active.0) == Some(&p))
    }

    /// Show a part on the next frame, wherever it lives.
    pub fn show(&mut self, p: Part) {
        self.wanted = Some(p);
    }

    fn bring(&mut self, p: Part) {
        if let Some(at) = self.dock.find_tab(&p) {
            let _ = self.dock.set_active_tab(at);
            return;
        }
        // New panels join a related one, so nothing important gets covered.
        let friends: &[Part] = match p {
            Part::Tune => &[Part::Eq, Part::Mic, Part::Wiring],
            Part::Tools => &[Part::Mic, Part::Eq],
            Part::Editor => &[Part::Eq, Part::Wiring, Part::Mic],
            Part::Eq | Part::Wiring => &[Part::Wiring, Part::Eq, Part::Playing, Part::Mic],
            Part::Playing | Part::Programs => &[Part::Programs, Part::Playing, Part::Eq],
            Part::Mic => &[Part::Tools, Part::Eq],
            _ => &[Part::Inputs, Part::Audio, Part::Outputs],
        };
        let empty = self.dock.iter_all_tabs().count() == 0;
        let home = friends.iter().find_map(|f| self.dock.find_tab(f)).map(|h| h.node_path());
        if let Some(leaf) = home.and_then(|h| self.dock.leaf_mut(h).ok()) {
            leaf.append_tab(p);
        } else if empty {
            self.dock = DockState::new(vec![p]);
        } else {
            self.dock.main_surface_mut().split_below(NodeIndex::root(), 0.6, vec![p]);
        }
    }

    fn close_part(&mut self, p: Part) {
        if let Some(at) = self.dock.find_tab(&p) {
            self.dock.remove_tab(at);
        }
    }

    pub fn open_eq(&mut self, chan: usize) {
        self.eq.chan = chan;
        self.show(Part::Eq);
    }

    pub fn open_tune(&mut self, i: usize) {
        self.tune = Some(i);
        // Opened now, so it isn't mistaken for having been closed.
        self.bring(Part::Tune);
        self.show(Part::Tune);
    }

    fn part(&mut self, ui: &mut Ui, p: Part) {
        let look = |w: &Self| p.group().and_then(|k| w.config.part_looks[k]).unwrap_or(w.config.look);
        match p {
            Part::Inputs | Part::Audio | Part::Outputs => {
                // The small looks have no room for knobs.
                let adv = self.config.advanced;
                let l = look(self);
                let l = if adv && l.small() { Look::Console } else { l };
                self.mixer(ui, p, l, adv)
            }
            Part::Programs => self.programs(ui),
            Part::Playing => self.playing_page(ui),
            Part::Eq => self.eq_page(ui),
            Part::Wiring => {
                let r = ui.available_rect_before_wrap();
                self.wiring_page(ui, r, false)
            }
            Part::Mic => self.mic_page(ui),
            Part::Tools => self.tools_page(ui),
            Part::Editor => self.editor_page(ui),
            Part::Scenes => self.scenes_page(ui),
            Part::Widgets => self.widgets_page(ui),
            Part::Tune => self.tune_page(ui),
        }
    }

    /// Arrangements, and which panels are open.
    pub fn layout_menu(&mut self, ui: &mut Ui) {
        let r = toggle(ui, vec2(76.0, 26.0), "Layout", false, th().accent);
        egui::Popup::menu(&r).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            ui.set_width(300.0);
            let title = |ui: &mut Ui, t: &str| {
                ui.label(egui::RichText::new(t).font(bold(14.0)));
            };
            title(ui, "Arrange for");
            ui.horizontal_wrapped(|ui| {
                for (name, about) in LAYOUTS {
                    if toggle(ui, vec2(95.0, 28.0), name, false, th().accent).on_hover_text(about).clicked() {
                        self.dock = layout(name);
                        self.tune = None;
                    }
                }
            });
            let mut drop = None;
            if !self.config.layouts.is_empty() {
                ui.add_space(4.0);
                title(ui, "Yours");
                ui.horizontal_wrapped(|ui| {
                    for (k, (name, saved)) in self.config.layouts.iter().enumerate() {
                        let r = toggle(ui, vec2(95.0, 28.0), name, false, th().accent).on_hover_text("Right-click to delete it");
                        if r.clicked() {
                            if let Some(d) = read(saved) {
                                self.dock = d;
                            }
                        }
                        r.context_menu(|ui| {
                            if ui.button(format!("Delete {name}")).clicked() {
                                drop = Some(k);
                                ui.close();
                            }
                        });
                    }
                });
            }
            if let Some(k) = drop {
                self.config.layouts.remove(k);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.layout_name).hint_text("Name this layout").char_limit(16).desired_width(190.0));
                let name = self.layout_name.trim().to_string();
                if ui.add_enabled(!name.is_empty(), egui::Button::new("Save")).clicked() {
                    self.config.layouts.retain(|l| l.0 != name);
                    self.config.layouts.push((name, write(&self.dock)));
                    self.layout_name.clear();
                }
            });
            ui.add_space(6.0);
            title(ui, "Panels");
            ui.horizontal_wrapped(|ui| {
                for p in Part::ALL {
                    let on = self.is_open(p);
                    if toggle(ui, vec2(95.0, 26.0), p.name(), on, th().accent).clicked() {
                        if on {
                            self.close_part(p);
                        } else {
                            self.show(p);
                        }
                    }
                }
            });
            ui.add_space(6.0);
            crate::settings::switch_line(ui, &mut self.config.locked, "Lock panels in place");
            ui.label(egui::RichText::new("Drag a tab to move a panel, or the gap between two to resize. Right-click a tab for more.").color(th().dim).size(13.0));
        });
    }
}

/// The heading over a group of channels.
pub fn group_head(ui: &Ui, r: egui::Rect, name: &str) {
    let g = ui.painter();
    let t = g.text(r.left_center() + vec2(2.0, 0.0), egui::Align2::LEFT_CENTER, name, bold(14.0), th().dim);
    if t.right() + 8.0 < r.right() {
        g.hline(t.right() + 8.0..=r.right(), r.center().y, Stroke::new(1.0, th().edge));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plus_adds_and_moves_tabs() {
        for (name, _) in LAYOUTS {
            for p in Part::ALL {
                for q in Part::ALL {
                    let mut d = layout(name);
                    let Some(at) = d.find_tab(&q) else { continue };
                    put(&mut d, p, at.node_path());
                    assert_eq!(d.iter_all_tabs().filter(|t| *t.1 == p).count(), 1, "{name} {p:?} {q:?}");
                    assert_eq!(d.find_tab(&p).unwrap().node_path(), d.find_tab(&q).unwrap().node_path());
                }
            }
        }
    }

    #[test]
    fn layouts_hold_each_panel_once_and_survive_saving() {
        for (name, _) in LAYOUTS {
            let d = layout(name);
            let mut tabs: Vec<Part> = d.iter_all_tabs().map(|t| *t.1).collect();
            let n = tabs.len();
            tabs.sort();
            tabs.dedup();
            assert!(n == tabs.len() && n >= 4, "{name}");
            assert!([Part::Inputs, Part::Audio, Part::Outputs].iter().filter(|p| tabs.contains(p)).count() >= 2, "{name}");
            assert_eq!(read(&write(&d)).unwrap().iter_all_tabs().count(), n);
        }
        assert!(read("").is_none() && read("{}").is_none() && read("[1,2]").is_none());
    }
}
