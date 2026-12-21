//! The toolbar under the menu: icon buttons for the common commands. The
//! icons are drawn as lines in the theme's text colour, so they suit light
//! and dark themes and stay sharp at any display scale.

use crate::i18n::tr;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, Sense, Stroke, pos2, vec2};

use super::DnpApp;
use super::search::SearchPanel;
use crate::editor;
use crate::shortcuts::Command;
use dnp_core::Document;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Icon {
    New,
    Open,
    Save,
    SaveAll,
    Close,
    CloseAll,
    Cut,
    Copy,
    Paste,
    Undo,
    Redo,
    Find,
    Replace,
    ZoomIn,
    ZoomOut,
}

impl DnpApp {
    pub(super) fn toolbar(&mut self, ui: &mut egui::Ui) {
        let tab = &self.tabs[self.active];
        let modified = tab.doc.is_modified();
        let any_modified = self.tabs.iter().any(|t| t.doc.is_modified());
        let has_sel = tab.view.block.is_some() || !tab.view.selection().is_empty();
        let editable = tab.doc.is_editable();
        let (can_undo, can_redo) = (tab.doc.can_undo(), tab.doc.can_redo());

        let mut clicked = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            let keys = &self.settings.shortcuts;
            let tip = |cmd: Command| keys.hint(cmd.label(), cmd);
            let mut tool = |ui: &mut egui::Ui, icon, tip: &str, enabled| {
                if tool_button(ui, icon, tip, enabled) {
                    clicked = Some(icon);
                }
            };
            tool(ui, Icon::New, &tip(Command::New), true);
            tool(ui, Icon::Open, &tip(Command::Open), true);
            tool(ui, Icon::Save, &tip(Command::Save), modified);
            tool(ui, Icon::SaveAll, &tip(Command::SaveAll), any_modified);
            tool(ui, Icon::Close, &tip(Command::Close), true);
            tool(ui, Icon::CloseAll, &tip(Command::CloseAll), true);
            ui.separator();
            tool(ui, Icon::Cut, tr!("Cut (Ctrl+X)"), has_sel && editable);
            tool(ui, Icon::Copy, tr!("Copy (Ctrl+C)"), has_sel);
            tool(ui, Icon::Paste, tr!("Paste (Ctrl+V)"), editable);
            ui.separator();
            tool(ui, Icon::Undo, &tip(Command::Undo), can_undo);
            tool(ui, Icon::Redo, &tip(Command::Redo), can_redo);
            ui.separator();
            tool(ui, Icon::Find, &tip(Command::Find), true);
            tool(ui, Icon::Replace, &tip(Command::Replace), true);
            ui.separator();
            tool(ui, Icon::ZoomIn, &tip(Command::ZoomIn), true);
            tool(ui, Icon::ZoomOut, &tip(Command::ZoomOut), true);
        });
        if let Some(icon) = clicked {
            self.run_tool(ui, icon);
        }
    }

    fn run_tool(&mut self, ui: &egui::Ui, icon: Icon) {
        match icon {
            Icon::New => self.push_tab(Document::new_empty()),
            Icon::Open => self.open_dialog(),
            Icon::Save => self.save(self.active, false),
            Icon::SaveAll => self.save_all(),
            Icon::Close => self.request_close(self.active),
            Icon::CloseAll => self.close_all(),
            // The clipboard goes through the editor, as the shortcuts do.
            Icon::Cut => self.tab().view.queue_event(egui::Event::Cut),
            Icon::Copy => self.tab().view.queue_event(egui::Event::Copy),
            Icon::Paste => {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                self.tab().view.expect_paste(ui.ctx());
            }
            Icon::Undo => {
                let tab = self.tab();
                editor::undo(&mut tab.doc, &mut tab.view);
            }
            Icon::Redo => {
                let tab = self.tab();
                editor::redo(&mut tab.doc, &mut tab.view);
            }
            Icon::Find => self.open_search(SearchPanel::Find),
            Icon::Replace => self.open_search(SearchPanel::Replace),
            Icon::ZoomIn => self.settings.zoom_by(1),
            Icon::ZoomOut => self.settings.zoom_by(-1),
        }
        if !matches!(icon, Icon::Find | Icon::Replace | Icon::Open) {
            self.tab().view.focus();
        }
    }
}

/// One toolbar button. Returns true when clicked.
fn tool_button(ui: &mut egui::Ui, icon: Icon, tip: &str, enabled: bool) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(28.0, 26.0), sense);
    let v = ui.visuals();
    let hovered = enabled && resp.hovered();
    let bg = if hovered {
        let fill = if resp.is_pointer_button_down_on() {
            v.widgets.active.weak_bg_fill
        } else {
            v.widgets.hovered.weak_bg_fill
        };
        ui.painter().rect_filled(rect, 4.0, fill);
        fill
    } else {
        v.panel_fill
    };
    let color = if enabled {
        v.text_color()
    } else {
        v.weak_text_color().gamma_multiply(0.5)
    };
    let square = Rect::from_center_size(rect.center(), vec2(16.0, 16.0));
    draw(ui.painter(), square, icon, color, bg);
    let clicked = enabled && resp.clicked();
    resp.on_hover_text(tip);
    clicked
}

/// Draws `icon` in `r` (16×16 points), in `color` over background `bg`.
pub(super) fn draw(painter: &Painter, r: Rect, icon: Icon, color: Color32, bg: Color32) {
    let s = r.width() / 16.0;
    let p = |x: f32, y: f32| pos2(r.left() + x * s, r.top() + y * s);
    let stroke = Stroke::new(1.3 * s.max(1.0), color);
    let line = |a: Pos2, b: Pos2| painter.line_segment([a, b], stroke);
    let poly = |pts: Vec<Pos2>| painter.add(egui::Shape::closed_line(pts, stroke));
    let boxed = |x0: f32, y0: f32, x1: f32, y1: f32, fill: Color32| {
        painter.rect(
            Rect::from_min_max(p(x0, y0), p(x1, y1)),
            1.0 * s,
            fill,
            stroke,
            egui::StrokeKind::Middle,
        );
    };
    let page = |x0: f32, y0: f32, x1: f32, y1: f32| {
        let f = 3.0;
        painter.add(egui::Shape::convex_polygon(
            vec![
                p(x0, y0),
                p(x1 - f, y0),
                p(x1, y0 + f),
                p(x1, y1),
                p(x0, y1),
            ],
            bg,
            stroke,
        ));
        painter.add(egui::Shape::line(
            vec![p(x1 - f, y0), p(x1 - f, y0 + f), p(x1, y0 + f)],
            stroke,
        ));
    };
    let floppy = |dx: f32, dy: f32, k: f32| {
        let q = |x: f32, y: f32| p(dx + x * k, dy + y * k);
        painter.add(egui::Shape::convex_polygon(
            vec![
                q(2.0, 2.0),
                q(12.0, 2.0),
                q(14.0, 4.0),
                q(14.0, 14.0),
                q(2.0, 14.0),
            ],
            bg,
            stroke,
        ));
        painter.add(egui::Shape::line(
            vec![q(5.0, 2.0), q(5.0, 6.0), q(11.0, 6.0), q(11.0, 2.0)],
            stroke,
        ));
        painter.add(egui::Shape::line(
            vec![q(4.5, 14.0), q(4.5, 9.5), q(11.5, 9.5), q(11.5, 14.0)],
            stroke,
        ));
    };
    let cross = |cx: f32, cy: f32, h: f32| {
        line(p(cx - h, cy - h), p(cx + h, cy + h));
        line(p(cx + h, cy - h), p(cx - h, cy + h));
    };
    let lens = |zoom: Option<bool>| {
        painter.circle_stroke(p(6.5, 6.5), 4.7 * s, stroke);
        painter.line_segment(
            [p(10.0, 10.0), p(14.8, 14.8)],
            Stroke::new(2.4 * s.max(1.0), color),
        );
        if let Some(plus) = zoom {
            line(p(4.3, 6.5), p(8.7, 6.5));
            if plus {
                line(p(6.5, 4.3), p(6.5, 8.7));
            }
        }
    };
    // A curved arrow, like ↶; `mirror` turns it into ↷.
    let turn = |mirror: bool| {
        let x = |x: f32| if mirror { 16.0 - x } else { x };
        let (cx, cy, rad) = (8.5, 9.5, 5.3);
        let arc: Vec<Pos2> = (0..=16)
            .map(|i| {
                let a = (-180.0 + i as f32 * 225.0 / 16.0).to_radians();
                p(x(cx + rad * a.cos()), cy + rad * a.sin())
            })
            .collect();
        painter.add(egui::Shape::line(arc, stroke));
        let tip = p(x(cx - rad), cy + 1.2);
        line(tip, p(x(cx - rad - 2.6), cy - 2.0));
        line(tip, p(x(cx - rad + 2.6), cy - 2.0));
    };
    match icon {
        Icon::New => page(3.0, 1.0, 13.0, 15.0),
        Icon::Open => {
            poly(vec![
                p(1.0, 3.5),
                p(5.5, 3.5),
                p(7.0, 5.5),
                p(13.5, 5.5),
                p(13.5, 14.0),
                p(1.0, 14.0),
            ]);
            painter.add(egui::Shape::convex_polygon(
                vec![p(3.5, 8.0), p(15.5, 8.0), p(13.5, 14.0), p(1.0, 14.0)],
                bg,
                stroke,
            ));
        }
        Icon::Save => floppy(0.0, 0.0, 1.0),
        Icon::SaveAll => {
            floppy(3.5, -1.0, 0.8);
            floppy(-1.0, 3.5, 0.8);
        }
        Icon::Close => cross(8.0, 8.0, 4.5),
        Icon::CloseAll => {
            page(5.0, 0.5, 15.0, 11.0);
            page(1.0, 5.0, 11.0, 15.5);
            cross(5.8, 10.8, 2.4);
        }
        Icon::Cut => {
            painter.circle_stroke(p(4.3, 12.3), 2.4 * s, stroke);
            painter.circle_stroke(p(11.7, 12.3), 2.4 * s, stroke);
            line(p(5.6, 10.3), p(11.5, 1.0));
            line(p(10.4, 10.3), p(4.5, 1.0));
        }
        Icon::Copy => {
            boxed(5.0, 1.0, 14.5, 11.0, Color32::TRANSPARENT);
            boxed(1.5, 5.0, 11.0, 15.0, bg);
        }
        Icon::Paste => {
            boxed(1.5, 2.5, 12.0, 15.0, Color32::TRANSPARENT);
            boxed(4.5, 1.0, 9.0, 4.0, color);
            page(7.0, 7.0, 15.0, 15.5);
        }
        Icon::Undo => turn(false),
        Icon::Redo => turn(true),
        Icon::Find => lens(None),
        Icon::Replace => {
            // Two arrows: replace one thing with another.
            line(p(1.5, 5.0), p(13.5, 5.0));
            line(p(13.5, 5.0), p(10.5, 2.0));
            line(p(13.5, 5.0), p(10.5, 8.0));
            line(p(14.5, 11.5), p(2.5, 11.5));
            line(p(2.5, 11.5), p(5.5, 8.5));
            line(p(2.5, 11.5), p(5.5, 14.5));
        }
        Icon::ZoomIn => lens(Some(true)),
        Icon::ZoomOut => lens(Some(false)),
    }
}
