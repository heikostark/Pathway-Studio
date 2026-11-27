//! Inspector editor for the graphical properties of an element (the data model is
//! `pathwaykit::style`; the values live in the `extra` map, so they take part in undo / redo).

use crate::app::PendingEdit;
use eframe::egui::{self, Color32, DragValue, Ui};
pub use pathwaykit::style::{hex, Gfx, ShapeKind};
use std::collections::BTreeMap;

pub fn c32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

fn rgb(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

/// Undoable change of one graphical property (`None` removes it). `key` is `e:<id>` / `r:<id>`.
pub fn prop_edit(key: &str, prop: &'static str, val: Option<String>) -> PendingEdit {
    let k = key.to_string();
    let apply = move |p: &mut pathwaykit::Pathway| {
        let extra = if let Some(id) = k.strip_prefix("e:") {
            p.entity_mut(id).map(|e| &mut e.extra)
        } else if let Some(id) = k.strip_prefix("r:") {
            p.reaction_mut(id).map(|r| &mut r.extra)
        } else {
            None
        };
        if let Some(x) = extra {
            pathwaykit::style::set_prop(x, prop, val.clone());
        }
        Ok(())
    };
    PendingEdit::keyed(egui::Id::unique((prop, key)), apply)
}

/// Remove all graphical properties (and the routing override) of an element.
pub fn reset_edit(key: &str) -> PendingEdit {
    let k = key.to_string();
    PendingEdit::new(move |p| {
        let extra = if let Some(id) = k.strip_prefix("e:") {
            p.entity_mut(id).map(|e| &mut e.extra)
        } else if let Some(id) = k.strip_prefix("r:") {
            p.reaction_mut(id).map(|r| &mut r.extra)
        } else {
            None
        };
        if let Some(x) = extra {
            pathwaykit::style::reset(x);
        }
        Ok(())
    })
    .msg("Appearance reset.")
}

fn color_row(ui: &mut Ui, label: &str, cur: Option<Color32>, default: Color32, key: &str, prop: &'static str, edits: &mut Vec<PendingEdit>) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut c = cur.unwrap_or(default);
        if ui.color_edit_button_srgba(&mut c).changed() {
            edits.push(prop_edit(key, prop, Some(hex(rgb(c)))));
        }
        if cur.is_some() && ui.small_button("↺").on_hover_text("Back to the default colour").clicked() {
            edits.push(prop_edit(key, prop, None));
        }
    });
}

fn size_row(ui: &mut Ui, label: &str, cur: Option<f32>, max: f32, key: &str, prop: &'static str, edits: &mut Vec<PendingEdit>) {
    ui.horizontal(|ui| {
        ui.label(label);
        let mut v = cur.unwrap_or(0.0);
        let r = ui.add(DragValue::new(&mut v).speed(0.4).range(0.0..=max).custom_formatter(|n, _| if n <= 0.0 { "auto".to_string() } else { format!("{n:.1}") }).custom_parser(|s| s.trim().parse::<f64>().ok().or(Some(0.0))));
        if r.changed() {
            edits.push(prop_edit(key, prop, (v > 0.0).then(|| format!("{v:.2}"))));
        }
    });
}

/// "Appearance" section of the inspector.
#[allow(clippy::too_many_arguments)]
pub fn editor(ui: &mut Ui, key: &str, extra: &BTreeMap<String, String>, is_reaction: bool, defaults: (Color32, Color32), edits: &mut Vec<PendingEdit>) {
    let g = Gfx::from_extra(extra);
    egui::CollapsingHeader::new("Appearance").id_salt(("appearance", key)).show(ui, |ui| {
        let mut shown = !g.hidden;
        if ui.checkbox(&mut shown, "Visible on the map").changed() {
            edits.push(prop_edit(key, "g_hide", (!shown).then(|| "1".to_string())));
        }
        color_row(ui, "Fill", g.fill.map(c32), defaults.0, key, "g_fill", edits);
        color_row(ui, "Outline", g.line.map(c32), defaults.1, key, "g_line", edits);
        color_row(ui, "Label", g.text.map(c32), Color32::from_rgb(20, 20, 24), key, "g_text", edits);
        if !is_reaction {
            ui.horizontal(|ui| {
                ui.label("Shape");
                let cur = g.shape.map(|s| s.name()).unwrap_or("Automatic");
                egui::ComboBox::from_id_salt(("shape", key)).selected_text(cur).show_ui(ui, |ui| {
                    if ui.selectable_label(g.shape.is_none(), "Automatic").clicked() {
                        edits.push(prop_edit(key, "g_shape", None));
                    }
                    for s in ShapeKind::ALL {
                        if ui.selectable_label(g.shape == Some(s), s.name()).clicked() {
                            edits.push(prop_edit(key, "g_shape", Some(s.key().to_string())));
                        }
                    }
                });
            });
        }
        let (wl, hl) = if is_reaction { ("Width", "Height") } else if g.shape == Some(ShapeKind::Circle) { ("Diameter", "") } else { ("Width", "Height") };
        size_row(ui, wl, g.w, 600.0, key, "g_w", edits);
        if !hl.is_empty() {
            size_row(ui, hl, g.h, 400.0, key, "g_h", edits);
        }
        size_row(ui, "Label size", g.font, 40.0, key, "g_font", edits);
        size_row(ui, "Outline width", g.lw, 8.0, key, "g_lw", edits);
        if is_reaction {
            ui.horizontal(|ui| {
                ui.label("Line routing");
                let cur = extra.get("route").and_then(|s| crate::routing::Mode::parse(s));
                egui::ComboBox::from_id_salt(("route", key)).width(190.0).selected_text(cur.map(|m| m.name()).unwrap_or("Map default")).show_ui(ui, |ui| {
                    if ui.selectable_label(cur.is_none(), "Map default").clicked() {
                        edits.push(prop_edit(key, "route", None));
                    }
                    for m in crate::routing::Mode::ALL {
                        if ui.selectable_label(cur == Some(m), m.name()).clicked() {
                            edits.push(prop_edit(key, "route", Some(m.key().to_string())));
                        }
                    }
                });
            });
        }
        if ui.small_button("Reset appearance").clicked() {
            edits.push(reset_edit(key));
        }
    });
}
