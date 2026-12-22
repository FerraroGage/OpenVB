//! The app's own window frame: logo, window buttons, dragging and resizing.
use crate::theme::th;
use eframe::egui::{self, pos2, vec2, Color32, CursorIcon, Rect, ResizeDirection, Sense, Stroke, Ui, ViewportCommand};

pub fn logo(ctx: &egui::Context) -> egui::TextureHandle {
    let i = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap();
    let img = egui::ColorImage::from_rgba_unmultiplied([i.width as usize, i.height as usize], &i.rgba);
    ctx.load_texture("logo", img, egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR })
}

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized == Some(true))
}

/// The whole bar moves the window. Call this first, so buttons on top still get their clicks.
pub fn drag_area(ui: &mut Ui) {
    let r = ui.max_rect();
    let resp = ui.interact(r, ui.scope_id().with("title bar"), Sense::click_and_drag());
    if resp.double_clicked() {
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!maximized(ui.ctx())));
    } else if resp.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

/// Close, maximize and minimize, drawn from the right.
pub fn buttons(ui: &mut Ui) {
    let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 0.0);
    let big = maximized(ui.ctx());
    for k in 0..3 {
        button(ui, k, big);
    }
    ui.spacing_mut().item_spacing.x = gap;
}

fn button(ui: &mut Ui, k: usize, big: bool) {
    {
        let name = ["Close", if big { "Restore" } else { "Maximize" }, "Minimize"][k];
        let (r, resp) = ui.allocate_exact_size(vec2(46.0, 48.0), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
        let hot = resp.hovered() || resp.has_focus();
        let g = ui.painter();
        if hot {
            g.rect_filled(r, 0.0, if k == 0 { Color32::from_rgb(0xd1, 0x3b, 0x2e) } else { th().panel });
        }
        let s = Stroke::new(1.2, if hot && k == 0 { Color32::WHITE } else { th().text });
        let c = r.center();
        match k {
            0 => {
                g.line_segment([c - vec2(5.0, 5.0), c + vec2(5.0, 5.0)], s);
                g.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], s);
            }
            1 if big => {
                g.rect_stroke(Rect::from_center_size(c + vec2(-1.5, 1.5), vec2(8.0, 8.0)), 1.5, s, egui::StrokeKind::Middle);
                g.line_segment([c + vec2(-3.0, -5.0), c + vec2(5.0, -5.0)], s);
                g.line_segment([c + vec2(5.0, -5.0), c + vec2(5.0, 3.0)], s);
            }
            1 => {
                g.rect_stroke(Rect::from_center_size(c, vec2(10.0, 10.0)), 2.0, s, egui::StrokeKind::Middle);
            }
            _ => {
                g.line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], s);
            }
        }
        if resp.clicked() {
            ui.ctx().send_viewport_cmd(match k {
                0 => ViewportCommand::Close,
                1 => ViewportCommand::Maximized(!big),
                _ => ViewportCommand::Minimized(true),
            });
        }
    }
}

/// Just the close button, for the installer.
pub fn close_button(ui: &mut Ui) {
    button(ui, 0, false);
}

pub fn outline(ctx: &egui::Context) {
    ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("outline"))).rect_stroke(
        ctx.content_rect(),
        8.0,
        Stroke::new(1.0, th().edge),
        egui::StrokeKind::Inside,
    );
}

/// Thin strips along the window's edges and corners that resize it, plus an outline.
pub fn edges(ctx: &egui::Context) {
    if maximized(ctx) {
        return;
    }
    let r = ctx.content_rect();
    outline(ctx);
    const T: f32 = 5.0;
    const C: f32 = 12.0;
    let bar = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(pos2(x0, y0), pos2(x1, y1));
    use ResizeDirection::*;
    let zones = [
        (bar(r.left() + C, r.top(), r.right() - C, r.top() + T), North, CursorIcon::ResizeVertical),
        (bar(r.left() + C, r.bottom() - T, r.right() - C, r.bottom()), South, CursorIcon::ResizeVertical),
        (bar(r.left(), r.top() + C, r.left() + T, r.bottom() - C), West, CursorIcon::ResizeHorizontal),
        (bar(r.right() - T, r.top() + C, r.right(), r.bottom() - C), East, CursorIcon::ResizeHorizontal),
        (bar(r.left(), r.top(), r.left() + C, r.top() + T), NorthWest, CursorIcon::ResizeNwSe),
        (bar(r.right() - C, r.bottom() - C, r.right(), r.bottom()), SouthEast, CursorIcon::ResizeNwSe),
        (bar(r.right() - C, r.top(), r.right(), r.top() + T), NorthEast, CursorIcon::ResizeNeSw),
        (bar(r.left(), r.bottom() - C, r.left() + C, r.bottom()), SouthWest, CursorIcon::ResizeNeSw),
    ];
    for (k, (zone, dir, cursor)) in zones.into_iter().enumerate() {
        egui::Area::new(egui::Id::unique(("edge", k))).order(egui::Order::Foreground).fixed_pos(zone.min).show(ctx, |ui| {
            let (_, resp) = ui.allocate_exact_size(zone.size(), Sense::drag());
            if resp.on_hover_cursor(cursor).drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
            }
        });
    }
}
