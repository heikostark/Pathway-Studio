//! The interactive pathway map: bipartite entity/reaction graph with pan, zoom, drag, selection,
//! context menu and an optional flux overlay.

use crate::app::{App, PendingEdit, Sel};
use crate::layout::{ekey, rkey};
use crate::palette::{Palette, PaletteExt};
use crate::map_canvas::{align_labels, label_edit, reset_all_labels, LabelAt};
use crate::genes::delete_gene_with_reactions;
use crate::panels::equation;
use eframe::egui::{self, Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, vec2};
use pathwaykit::{Entity, EntityKind, Pathway};
use std::collections::HashMap;

pub(crate) const AMBER: Color32 = Color32::from_rgb(250, 190, 30);

/// Fill colours of the entity kinds: strongly different hues (colour-blind friendly) so that
/// compounds, genes, enzymes, proteins and reactions can be told apart at a glance.
pub fn kind_color(kind: EntityKind) -> Color32 {
    Palette::current().colors(kind).0
}

/// Outline colour matching [`kind_color`].
pub fn kind_stroke(kind: EntityKind) -> Color32 {
    Palette::current().colors(kind).1
}

pub fn reaction_color() -> Color32 {
    Palette::current().reaction_colors().0
}

pub fn reaction_stroke() -> Color32 {
    Palette::current().reaction_colors().1
}

/// Colour key of the entity kinds (and reactions) shown on the map.
pub fn draw_legend(painter: &Painter, anchor: Pos2, p: &Pathway, bottom: bool, text: Color32, bg: Color32) {
    let mut items: Vec<(&str, Color32, Color32, bool)> = vec![
        ("Compound", kind_color(EntityKind::Compound), kind_stroke(EntityKind::Compound), true),
        ("Gene", kind_color(EntityKind::Gene), kind_stroke(EntityKind::Gene), false),
        ("Enzyme", kind_color(EntityKind::Enzyme), kind_stroke(EntityKind::Enzyme), false),
        ("Protein", kind_color(EntityKind::Protein), kind_stroke(EntityKind::Protein), false),
        ("Reaction", reaction_color(), reaction_stroke(), false),
    ];
    for (name, k) in [("RNA", EntityKind::Rna), ("Complex", EntityKind::Complex), ("Group", EntityKind::Group)] {
        if p.entities.iter().any(|e| e.kind == k) {
            items.push((name, kind_color(k), kind_stroke(k), false));
        }
    }
    let row = 16.0;
    let h = row * items.len() as f32 + 10.0;
    let top = if bottom { anchor.y - h } else { anchor.y };
    let bgr = Rect::from_min_size(Pos2::new(anchor.x, top), vec2(104.0, h));
    painter.rect_filled(bgr, 4.0, bg);
    for (i, (name, fill, stroke, circle)) in items.iter().enumerate() {
        let c = Pos2::new(bgr.left() + 14.0, bgr.top() + 5.0 + row * (i as f32 + 0.5));
        if *circle {
            painter.circle(c, 5.0, *fill, Stroke::new(1.0, *stroke));
        } else {
            painter.rect(Rect::from_center_size(c, vec2(14.0, 10.0)), 2.0, *fill, Stroke::new(1.0, *stroke), StrokeKind::Inside);
        }
        painter.text(Pos2::new(c.x + 14.0, c.y), Align2::LEFT_CENTER, name, FontId::proportional(11.0), text);
    }
}

pub fn unique_id(p: &Pathway, prefix: &str) -> String {
    let used = |id: &str| p.entity(id).is_some() || p.reaction(id).is_some() || p.compartment(id).is_some();
    (1..)
        .map(|i| format!("{prefix}{i}"))
        .find(|id| !used(id))
        .unwrap_or_else(|| prefix.to_string())
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() < 1e-6 { 0.0 } else { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) };
    (p - (a + ab * t)).length()
}

fn smallest_hit(rects: &HashMap<String, Rect>, p: Pos2) -> Option<String> {
    rects
        .iter()
        .filter(|(_, r)| r.expand(3.0).contains(p))
        .min_by(|a, b| (a.1.width() * a.1.height()).total_cmp(&(b.1.width() * b.1.height())))
        .map(|(k, _)| k.clone())
}

pub(crate) fn sel_from_key(key: &str) -> Sel {
    if let Some(id) = key.strip_prefix("e:") {
        Sel::Entity(id.to_string())
    } else if let Some(id) = key.strip_prefix("r:") {
        Sel::Reaction(id.to_string())
    } else {
        Sel::None
    }
}

impl App {
    /// Node (or reaction line) under a screen position.
    pub(crate) fn pick(&self, p: Pos2) -> Option<String> {
        if let Some(k) = smallest_hit(&self.last_rects, p) {
            return Some(k);
        }
        let mut best: Option<(f32, &String)> = None;
        for (k, poly) in &self.last_lines {
            for w in poly.windows(2) {
                let d = dist_to_segment(p, w[0], w[1]);
                if d <= 6.0 && best.is_none_or(|b| d < b.0) {
                    best = Some((d, k));
                }
            }
        }
        best.map(|b| b.1.clone())
    }

    fn fit_view(&mut self, rect: Rect) {
        if self.layout.is_empty() {
            self.offset = Vec2::ZERO;
            self.zoom = 1.0;
            return;
        }
        let mut min = Pos2::new(f32::MAX, f32::MAX);
        let mut max = Pos2::new(f32::MIN, f32::MIN);
        for p in self.layout.values() {
            min = min.min(*p);
            max = max.max(*p);
        }
        let size = (max - min) + vec2(160.0, 100.0);
        let zoom = (rect.width() / size.x).min(rect.height() / size.y).clamp(0.05, 1.6);
        let center = min + (max - min) / 2.0;
        self.zoom = zoom;
        self.offset = -center.to_vec2() * zoom;
    }

    pub fn canvas(&mut self, ui: &mut egui::Ui) {
        let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = resp.rect;
        self.canvas_rect = rect;
        let painter = painter.with_clip_rect(rect);
        painter.rect_filled(rect, 0.0, ui.visuals().extreme_bg_color);

        if self.fit_pending && rect.width() > 50.0 {
            self.fit_view(rect);
            self.fit_pending = false;
        }
        self.view_center = (-self.offset / self.zoom).to_pos2();

        // ---- zoom (wheel / pinch), anchored at the cursor
        if resp.hovered() {
            let (zd, wheel, hover) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta.y, i.pointer.hover_pos()));
            let factor = zd * (wheel * 0.0018).exp();
            if (factor - 1.0).abs() > 1e-4 {
                if let Some(h) = hover {
                    let new_zoom = (self.zoom * factor).clamp(0.05, 4.0);
                    let f = new_zoom / self.zoom;
                    let c = h - rect.center();
                    self.offset = c - (c - self.offset) * f;
                    self.zoom = new_zoom;
                }
            }
        }

        // ---- pointer interaction (hit-testing against last frame's rectangles)
        if resp.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin());
            let shift = ui.input(|i| i.modifiers.shift);
            // labels: Shift+drag moves the label of any element, a plain drag moves labels that sit outside
            let label_key = origin.and_then(|o| {
                if shift {
                    self.pick(o).filter(|k| self.last_labels.contains_key(k))
                } else {
                    self.last_labels.iter().filter(|(_, (r, detached))| *detached && r.expand(2.0).contains(o)).map(|(k, _)| k.clone()).next()
                }
            });
            if let Some(k) = label_key {
                let extra = match sel_from_key(&k) {
                    Sel::Entity(id) => self.pathway.entity(&id).map(|e| e.extra.clone()),
                    Sel::Reaction(id) => self.pathway.reaction(&id).map(|r| r.extra.clone()),
                    Sel::None => None,
                };
                let base = extra.map(|x| crate::map_canvas::label_cfg(&x).1).unwrap_or(Vec2::ZERO);
                self.sel = sel_from_key(&k);
                self.label_live = Some((k, base));
            } else {
                self.drag_node = origin.and_then(|p| self.pick(p)).filter(|k| !self.geo_reactions.contains(k));
                if self.drag_node.is_none() {
                    if let Some(k) = origin.and_then(|p| self.pick(p)) {
                        self.sel = sel_from_key(&k);
                    }
                }
                if let Some(k) = &self.drag_node {
                    self.sel = sel_from_key(k);
                }
            }
        }
        if resp.dragged() {
            let d = resp.drag_delta();
            if let Some((_, o)) = self.label_live.as_mut() {
                *o += d / self.zoom;
            } else {
                match self.drag_node.clone() {
                    Some(k) => {
                        if let Some(pos) = self.layout.get_mut(&k) {
                            *pos += d / self.zoom;
                        }
                    }
                    None => self.offset += d,
                }
            }
        }
        if resp.drag_stopped() {
            self.drag_node = None;
            if let Some((k, o)) = self.label_live.take() {
                self.pending.push(crate::map_canvas::label_edit(&k, None, Some(o)));
            }
        }
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                self.sel = self.pick(p).map(|k| sel_from_key(&k)).unwrap_or(Sel::None);
            }
        }
        if resp.secondary_clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let hit = self.pick(p);
                if let Some(k) = &hit {
                    self.sel = sel_from_key(k);
                }
                let world = ((p - rect.center() - self.offset) / self.zoom).to_pos2();
                self.ctx_target = Some((hit, world));
            }
        }

        self.draw_map(ui, &painter, rect, &resp);
        let overlay = self.show_flux.then(|| self.flux.clone()).flatten();

        // ---- tooltip
        if let Some(h) = resp.hover_pos() {
            if self.drag_node.is_none() {
                if let Some(k) = self.pick(h) {
                    let flux = overlay.clone();
                    let p = &self.pathway;
                    resp.clone().on_hover_ui_at_pointer(|ui| node_tooltip(ui, p, &k, flux.as_ref()));
                }
            }
        }

        // ---- context menu
        let target = self.ctx_target.clone();
        let mut edits: Vec<PendingEdit> = Vec::new();
        let mut want_layout = false;
        let mut want_fit = false;
        let mut want_align: Option<bool> = None;
        resp.context_menu(|ui| {
            let Some((hit, world)) = target.clone() else {
                ui.close();
                return;
            };
            match hit.as_deref().map(sel_from_key) {
                Some(Sel::Entity(id)) => {
                    ui.label(format!("Entity {id}"));
                    ui.separator();
                    label_menu(ui, &ekey(&id), &mut edits);
                    let (a, b) = (id.clone(), id.clone());
                    if self.pathway.entity(&id).is_some_and(|e| e.kind == EntityKind::Gene) {
                        if ui.button("Delete gene and its reactions").clicked() {
                            edits.push(PendingEdit::new(move |p| delete_gene_with_reactions(p, &a)).select(Sel::None));
                            ui.close();
                        }
                        if ui.button("Delete gene only").clicked() {
                            edits.push(PendingEdit::new(move |p| p.remove_entity(&b, false).map(|_| ())).select(Sel::None));
                            ui.close();
                        }
                    } else {
                        if ui.button("Delete entity (only if unused)").clicked() {
                            edits.push(PendingEdit::new(move |p| p.remove_entity(&a, false).map(|_| ())).select(Sel::None));
                            ui.close();
                        }
                        if ui.button("Delete entity and its reactions").clicked() {
                            edits.push(PendingEdit::new(move |p| p.remove_entity(&b, true).map(|_| ())).select(Sel::None));
                            ui.close();
                        }
                    }
                    if self.pathway.entity(&id).is_some_and(|e| e.kind == EntityKind::Gene) {
                        let g = id.clone();
                        if ui.button("Knock out this gene").clicked() {
                            edits.push(PendingEdit::new(move |p| p.knockout_gene(&g).map(|_| ())).msg(format!("Gene {id} knocked out: dependent reactions are blocked.")));
                            ui.close();
                        }
                    }
                }
                Some(Sel::Reaction(id)) => {
                    ui.label(format!("Reaction {id}"));
                    ui.separator();
                    label_menu(ui, &rkey(&id), &mut edits);
                    let (a, b, c, d) = (id.clone(), id.clone(), id.clone(), id.clone());
                    if ui.button("Set as objective").clicked() {
                        edits.push(PendingEdit::new(move |p| p.set_objective(&a)));
                        ui.close();
                    }
                    if ui.button("Reverse direction").clicked() {
                        edits.push(PendingEdit::new(move |p| p.reverse_reaction(&b)));
                        ui.close();
                    }
                    if ui.button("Knock out (block flux)").clicked() {
                        edits.push(PendingEdit::new(move |p| p.knockout_reaction(&c)));
                        ui.close();
                    }
                    if ui.button("Delete reaction").clicked() {
                        edits.push(PendingEdit::new(move |p| p.remove_reaction(&d).map(|_| ())).select(Sel::None));
                        ui.close();
                    }
                }
                _ => {
                    for (label, kind, prefix) in [
                        ("Add compound here", EntityKind::Compound, "M"),
                        ("Add gene here", EntityKind::Gene, "g"),
                        ("Add enzyme here", EntityKind::Enzyme, "E"),
                        ("Add protein here", EntityKind::Protein, "P"),
                    ] {
                        if ui.button(label).clicked() {
                            let id = unique_id(&self.pathway, prefix);
                            let mut ent = Entity::new(id.clone(), id.clone(), kind);
                            ent.compartment = self.pathway.compartments.first().map(|c| c.id.clone());
                            self.spawn.insert(ekey(&id), world);
                            edits.push(PendingEdit::new(move |p| p.add_entity(ent)).select(Sel::Entity(id)));
                            ui.close();
                        }
                    }
                    ui.separator();
                    ui.menu_button("Labels of all compounds", |ui| {
                        for a in LabelAt::ALL {
                            if ui.button(a.name()).clicked() {
                                edits.push(align_labels(a, false));
                                ui.close();
                            }
                        }
                    });
                    ui.menu_button("Labels of all elements", |ui| {
                        for a in LabelAt::ALL {
                            if ui.button(a.name()).clicked() {
                                edits.push(align_labels(a, true));
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Reset all label positions").clicked() {
                        edits.push(reset_all_labels());
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Align map vertically").clicked() {
                        want_align = Some(true);
                        ui.close();
                    }
                    if ui.button("Align map horizontally").clicked() {
                        want_align = Some(false);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Fit view").clicked() {
                        want_fit = true;
                        ui.close();
                    }
                    if ui.button("Re-run automatic layout").clicked() {
                        want_layout = true;
                        ui.close();
                    }
                }
            }
        });
        self.pending.extend(edits);
        if want_layout {
            self.auto_layout();
        }
        if want_fit {
            self.fit_pending = true;
        }
        if let Some(v) = want_align {
            self.align_map(v);
        }
    }
}

pub(crate) fn node_tooltip(ui: &mut egui::Ui, p: &Pathway, key: &str, flux: Option<&std::collections::BTreeMap<String, f64>>) {
    if let Some(id) = key.strip_prefix("e:") {
        if let Some(e) = p.entity(id) {
            ui.strong(e.label());
            if !e.name.is_empty() && e.name != e.label() {
                ui.label(format!("name: {}", e.name));
            }
            ui.label(format!("id: {}   kind: {:?}", e.id, e.kind));
            if let Some(c) = &e.compartment {
                ui.label(format!("compartment: {c}"));
            }
            if let Some(f) = &e.formula {
                ui.label(format!("formula: {f}"));
            }
            if e.boundary {
                ui.label("boundary species (not mass-balanced)");
            }
            for x in e.xrefs.iter().take(6) {
                ui.weak(format!("{}: {}", x.db, x.id));
            }
        }
    } else if let Some(id) = key.strip_prefix("r:") {
        if let Some(r) = p.reaction(id) {
            ui.strong(r.label());
            if !r.name.is_empty() && r.name != r.label() {
                ui.label(format!("name: {}", r.name));
            }
            if r.id != r.label() {
                ui.label(format!("id: {}", r.id));
            }
            ui.monospace(equation(p, r));
            let (lb, ub) = r.bounds(1000.0);
            ui.label(format!("bounds: [{lb}, {ub}]"));
            if let Some(g) = &r.gene_rule {
                ui.label(format!("gene rule: {g}"));
            }
            if r.objective != 0.0 {
                ui.label(format!("objective coefficient: {}", r.objective));
            }
            if let Some(v) = flux.and_then(|f| f.get(id)) {
                ui.label(format!("flux: {v:.4}"));
            }
        }
    }
}

/// Context-menu entries to align the label of one element.
fn label_menu(ui: &mut egui::Ui, key: &str, edits: &mut Vec<PendingEdit>) {
    ui.menu_button("Label", |ui| {
        for a in LabelAt::ALL {
            if ui.button(a.name()).clicked() {
                edits.push(label_edit(key, Some(a), Some(Vec2::ZERO)));
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Reset label offset").clicked() {
            edits.push(label_edit(key, None, Some(Vec2::ZERO)));
            ui.close();
        }
        ui.weak("Shift+drag moves a label");
    });
}
