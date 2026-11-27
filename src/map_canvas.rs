//! The one map view used for every file format, modelled on the KEGG map image: white paper,
//! small circles for compounds, coloured boxes for genes / enzymes / proteins / reactions, rounded
//! boxes for linked maps, orthogonal reaction lines with arrow heads (both ends when reversible).
//!
//! Every label can be moved (Shift + drag, or drag a label that sits outside its element) and
//! aligned (right / left / above / below / centre) from the context menu. The settings are stored
//! in the `extra` map of the entity or reaction (`label_at`, `label_dx`, `label_dy`), so they are
//! part of the undo history and of the saved pathway.

use crate::app::{App, PendingEdit, Sel};
use crate::canvas::{draw_legend, kind_color, kind_stroke, node_tooltip, reaction_color, reaction_stroke, sel_from_key, AMBER};
use crate::genes::reaction_genes;
use crate::kegg_set::{Layer, LayerKind};
use crate::layout::{ekey, rkey};
use crate::routing::{self, Hub, Mode};
use crate::palette::{Palette, PaletteExt};
use crate::style::{c32, Gfx, ShapeKind};
use eframe::egui::{self, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Response, Shape, Stroke, StrokeKind, Vec2};
use pathwaykit::{EntityKind, Pathway};
use std::collections::{BTreeMap, HashMap, HashSet};

const INK: Color32 = Color32::from_rgb(20, 20, 24);
const SELECT: Color32 = Color32::from_rgb(30, 100, 230);

// ---------------------------------------------------------------------------------------------
// label settings

pub use pathwaykit::style::LabelAt;

pub fn label_cfg(extra: &BTreeMap<String, String>) -> (LabelAt, Vec2) {
    let (at, o) = pathwaykit::style::label_cfg(extra);
    (at, vec2(o.x, o.y))
}

fn set_cfg(extra: &mut BTreeMap<String, String>, at: Option<LabelAt>, off: Option<Vec2>) {
    pathwaykit::style::set_label_cfg(extra, at, off.map(|o| pathwaykit::geom::Point::new(o.x, o.y)));
}

/// Undoable change of the label position of the node with the given key (`e:<id>` / `r:<id>`).
pub fn label_edit(key: &str, at: Option<LabelAt>, off: Option<Vec2>) -> PendingEdit {
    let key = key.to_string();
    PendingEdit::new(move |p| {
        if let Some(id) = key.strip_prefix("e:") {
            if let Some(e) = p.entity_mut(id) {
                set_cfg(&mut e.extra, at, off);
            }
        } else if let Some(id) = key.strip_prefix("r:") {
            if let Some(r) = p.reaction_mut(id) {
                set_cfg(&mut r.extra, at, off);
            }
        }
        Ok(())
    })
}

/// Reset the label of every element.
pub fn reset_all_labels() -> PendingEdit {
    PendingEdit::new(|p| {
        for e in &mut p.entities {
            set_cfg(&mut e.extra, Some(LabelAt::Auto), Some(Vec2::ZERO));
        }
        for r in &mut p.reactions {
            set_cfg(&mut r.extra, Some(LabelAt::Auto), Some(Vec2::ZERO));
        }
        Ok(())
    })
    .msg("Label positions reset.")
}

/// Align the labels of all compounds (or all elements when `all`).
pub fn align_labels(at: LabelAt, all: bool) -> PendingEdit {
    PendingEdit::new(move |p| {
        for e in &mut p.entities {
            if all || e.kind == EntityKind::Compound {
                set_cfg(&mut e.extra, Some(at), Some(Vec2::ZERO));
            }
        }
        if all {
            for r in &mut p.reactions {
                set_cfg(&mut r.extra, Some(at), Some(Vec2::ZERO));
            }
        }
        Ok(())
    })
    .msg(format!("Labels aligned: {}.", at.name().to_lowercase()))
}

// ---------------------------------------------------------------------------------------------
// geometry helpers

/// Dark text on light fills, white text on dark fills.
fn contrast(fill: Color32) -> Color32 {
    let l = 0.299 * fill.r() as f32 + 0.587 * fill.g() as f32 + 0.114 * fill.b() as f32;
    if l < 110.0 { Color32::WHITE } else { INK }
}

fn layer_fill(kind: LayerKind) -> (Color32, Color32) {
    match kind {
        LayerKind::Enzyme => (kind_color(EntityKind::Enzyme), kind_stroke(EntityKind::Enzyme)),
        LayerKind::Protein => (kind_color(EntityKind::Protein), kind_stroke(EntityKind::Protein)),
        LayerKind::Gene => (kind_color(EntityKind::Gene), kind_stroke(EntityKind::Gene)),
        LayerKind::Reaction => (reaction_color(), reaction_stroke()),
    }
}

/// Arrow heads / end markers. `dir` points along the line towards the tip.
fn head(painter: &Painter, tip: Pos2, dir: Vec2, kind: &str, size: f32, color: Color32) {
    let perp = vec2(-dir.y, dir.x);
    let k = kind.to_lowercase();
    if k.contains("inhib") || k.contains("tbar") {
        painter.line_segment([tip - perp * size * 0.55, tip + perp * size * 0.55], Stroke::new(2.0, color));
    } else if k.contains("catal") {
        painter.circle(tip - dir * size * 0.4, size * 0.4, Color32::WHITE, Stroke::new(1.2, color));
    } else if k == "open" {
        let base = tip - dir * size;
        painter.add(Shape::convex_polygon(vec![tip, base + perp * size * 0.4, base - perp * size * 0.4], Color32::WHITE, Stroke::new(1.0, color)));
    } else {
        let base = tip - dir * size;
        painter.add(Shape::convex_polygon(vec![tip, base + perp * size * 0.4, base - perp * size * 0.4], color, Stroke::NONE));
    }
}

#[derive(Clone, Copy)]
enum Shape2 {
    Circle(f32),
    Rect(Vec2),
}

/// Distance from the element centre to its outline in direction `dir` (unit vector).
fn leave(shape: Shape2, dir: Vec2) -> f32 {
    match shape {
        Shape2::Circle(r) => r + 1.0,
        Shape2::Rect(half) => {
            let tx = if dir.x.abs() > 1e-6 { half.x / dir.x.abs() } else { f32::INFINITY };
            let ty = if dir.y.abs() > 1e-6 { half.y / dir.y.abs() } else { f32::INFINITY };
            tx.min(ty) + 1.0
        }
    }
}

fn clip_rect(r: Rect, toward: Pos2) -> Pos2 {
    let d = toward - r.center();
    if d.length() < 1e-3 {
        return r.center();
    }
    r.center() + d.normalized() * leave(Shape2::Rect(r.size() / 2.0), d.normalized()).min(d.length())
}

fn dist_seg(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() < 1e-6 { 0.0 } else { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) };
    (p - (a + ab * t)).length()
}

fn dist_poly(p: Pos2, poly: &[Pos2]) -> f32 {
    poly.windows(2).map(|w| dist_seg(p, w[0], w[1])).fold(f32::MAX, f32::min)
}

/// Substrates ↔ products: all combinations when one side is a single compound, otherwise every
/// compound with its nearest partner on the other side.
fn pairs(s: &[Pos2], p: &[Pos2]) -> Vec<(usize, usize)> {
    if s.is_empty() || p.is_empty() {
        return Vec::new();
    }
    if s.len() == 1 || p.len() == 1 {
        return (0..s.len()).flat_map(|i| (0..p.len()).map(move |j| (i, j))).collect();
    }
    let nearest = |a: Pos2, set: &[Pos2]| set.iter().enumerate().min_by(|x, y| (*x.1 - a).length().total_cmp(&(*y.1 - a).length())).map(|t| t.0).unwrap_or(0);
    let mut out: Vec<(usize, usize)> = (0..s.len()).map(|i| (i, nearest(s[i], p))).collect();
    for j in 0..p.len() {
        if !out.iter().any(|&(_, pj)| pj == j) {
            out.push((nearest(p[j], s), j));
        }
    }
    out
}

fn wrapped(painter: &Painter, text: &str, font: FontId, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(text.to_string(), egui::TextFormat::simple(font, color));
    job.wrap.max_width = width.max(8.0);
    job.halign = egui::Align::Center;
    painter.layout_job(job)
}

fn short_label(e: &pathwaykit::Entity) -> String {
    match &e.display_name {
        Some(d) if !d.is_empty() => d.clone(),
        _ => {
            let l = e.label();
            if e.kind == EntityKind::Compound {
                l.split_once(':').map(|(_, r)| r.to_string()).unwrap_or_else(|| l.to_string())
            } else {
                l.to_string()
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Circle,
    Box,
    Map,
    Title,
    Reaction,
}

struct Elem {
    key: String,
    kind: Kind,
    rect: Rect,
    fill: Color32,
    outline: Color32,
    text: String,
    font_px: f32,
    at: LabelAt,
    off: Vec2,
    radius: f32,
    ink: Color32,
    lw: f32,
}

fn est_width(text: &str, font_px: f32) -> f32 {
    text.chars().count() as f32 * font_px * 0.58 + 10.0
}

impl App {
    pub(crate) fn draw_map(&mut self, ui: &mut egui::Ui, painter: &Painter, rect: Rect, resp: &Response) {
        let zoom = self.zoom;
        let center = rect.center();
        let off = self.offset;
        let to_screen = |w: Pos2| center + off + w.to_vec2() * zoom;
        if !self.capturing {
            painter.rect_filled(rect, 0.0, Color32::WHITE);
        }

        let p: &Pathway = &self.pathway;
        let kegg = self.kegg.as_ref();
        let visible: Vec<&Layer> = kegg.map(|k| k.layers.iter().filter(|l| l.visible).collect()).unwrap_or_default();
        let slot: HashMap<&str, usize> = visible.iter().enumerate().map(|(i, l)| (l.key.as_str(), i)).collect();
        let reaction_slot = visible.iter().position(|l| l.kind == LayerKind::Reaction);
        let labels_on = zoom >= 0.3;
        let line_w = (1.1 * zoom.sqrt()).clamp(0.8, 2.4);
        let head_size = (7.0 * zoom).clamp(4.5, 11.0);
        let live = self.label_live.clone();

        let cfg = |key: &str, extra: &BTreeMap<String, String>| -> (LabelAt, Vec2) {
            let (at, o) = label_cfg(extra);
            match &live {
                Some((k, lo)) if k == key => (at, *lo),
                _ => (at, o),
            }
        };

        // hub metabolites (ATP, NADH, …) can be hidden to make large maps readable
        let hubs: HashSet<String> = if self.prefs.hide_hubs { crate::layout::hub_ids(p, self.prefs.hub_threshold) } else { HashSet::new() };
        // ---- elements
        let mut elems: Vec<Elem> = Vec::new();
        let mut shape_of: HashMap<String, (Pos2, Shape2)> = HashMap::new(); // entity id -> centre, outline
        for e in &p.entities {
            let Some(pos) = self.layout.get(&ekey(&e.id)) else { continue };
            let key = ekey(&e.id);
            let g = e.graphics.as_ref();
            let (gw, gh) = g.map(|g| (g.width as f32, g.height as f32)).unwrap_or((0.0, 0.0));
            let (at, o) = cfg(&key, &e.extra);
            let mut c = to_screen(*pos);
            let ktype = e.extra.get("kgml_type").map(String::as_str).unwrap_or("");
            let is_title = g.and_then(|g| g.label.as_deref()).is_some_and(|l| l.starts_with("TITLE:"));
            let layer = e.extra.get("kegg_layer");
            let gf = Gfx::from_extra(&e.extra);
            if gf.hidden || hubs.contains(&e.id) || (layer.is_none() && self.hidden.contains(&format!("{:?}", e.kind))) {
                continue;
            }
            let mut text = short_label(e);
            let (kind, fill, outline, w, h, font_px) = if e.kind == EntityKind::Compound {
                let r = if (4.0..=14.0).contains(&gw) { gw / 2.0 } else { 4.0 };
                (Kind::Circle, kind_color(e.kind), kind_stroke(e.kind), 2.0 * r, 2.0 * r, 10.0)
            } else if is_title {
                text = text.to_uppercase();
                (Kind::Title, Color32::WHITE, INK, gw.max(80.0), gh.max(20.0), 12.0)
            } else if e.kind == EntityKind::Map {
                let w = if gw > 0.0 { gw } else { est_width(&text, 10.5).max(70.0) };
                (Kind::Map, Color32::WHITE, INK, w, if gh > 0.0 { gh } else { 30.0 }, 10.5)
            } else {
                let (mut f, mut s) = (kind_color(e.kind), kind_stroke(e.kind));
                if let Some(l) = layer.and_then(|l| visible.iter().find(|v| &v.key == l)) {
                    (f, s) = layer_fill(l.kind);
                }
                let _ = ktype;
                let w = if gw > 0.0 { gw } else { est_width(&text, 9.0).max(30.0) };
                (Kind::Box, f, s, w, if gh > 0.0 { gh } else { 17.0 }, 9.0)
            };
            let (mut kind, mut fill, mut outline, mut w, mut h, mut font_px) = (kind, fill, outline, w, h, font_px);
            if let Some(sk) = gf.shape {
                let nk = match sk {
                    ShapeKind::Circle => Kind::Circle,
                    ShapeKind::Box => Kind::Box,
                    ShapeKind::Rounded => Kind::Map,
                };
                if nk != kind {
                    kind = nk;
                    (w, h) = match nk {
                        Kind::Circle => (8.0, 8.0),
                        Kind::Map => (est_width(&text, font_px).max(70.0), 30.0),
                        _ => (est_width(&text, font_px).max(30.0), 17.0),
                    };
                }
            }
            if let Some(v) = gf.w {
                w = v;
                if kind == Kind::Circle {
                    h = v;
                }
            }
            if let Some(v) = gf.h {
                if kind != Kind::Circle {
                    h = v;
                }
            }
            fill = gf.fill.map(c32).unwrap_or(fill);
            outline = gf.line.map(c32).unwrap_or(outline);
            font_px = gf.font.unwrap_or(font_px);
            if let Some(l) = layer {
                match slot.get(l.as_str()) {
                    Some(i) => c.y += h * zoom * *i as f32,
                    None => continue, // layer switched off
                }
            }
            let size = vec2(w, h) * zoom;
            let rc = Rect::from_center_size(c, size.max(Vec2::splat(4.0)));
            let radius = if kind == Kind::Circle { (w / 2.0 * zoom).max(2.5) } else { 0.0 };
            let rc = if kind == Kind::Circle { Rect::from_center_size(c, Vec2::splat(radius * 2.0)) } else { rc };
            shape_of.insert(e.id.clone(), (c, if kind == Kind::Circle { Shape2::Circle(radius) } else { Shape2::Rect(rc.size() / 2.0) }));
            elems.push(Elem { key, kind, rect: rc, fill, outline, text, font_px, at, off: o, radius, ink: gf.text.map(c32).unwrap_or(if kind == Kind::Circle || kind == Kind::Title { INK } else { contrast(fill) }), lw: gf.lw.unwrap_or(if kind == Kind::Title { 1.6 } else { 1.0 }) });
        }
        // reaction anchors (always) and boxes (when shown)
        let mut anchor: HashMap<&str, Pos2> = HashMap::new();
        for r in &p.reactions {
            let Some(pos) = self.layout.get(&rkey(&r.id)) else { continue };
            let c = to_screen(*pos);
            anchor.insert(r.id.as_str(), c);
            let key = rkey(&r.id);
            let (at, o) = cfg(&key, &r.extra);
            let in_kegg = r.extra.contains_key("kegg_box");
            let gf = Gfx::from_extra(&r.extra);
            let show_box = !gf.hidden && (in_kegg || !self.hidden.contains("Reaction"));
            // reactions without a name of their own (ids such as "id7bac8f23") get no label
            let text = if in_kegg || r.label() != r.id || r.display_name.is_some() { r.label().to_string() } else { String::new() };
            if !show_box {
                continue;
            }
            let (rc, outline, fill) = if in_kegg {
                let Some(i) = reaction_slot else { continue };
                let (w, h) = (gf.w.unwrap_or(46.0) * zoom, gf.h.unwrap_or(17.0) * zoom);
                (Rect::from_center_size(Pos2::new(c.x, c.y + h * i as f32), vec2(w, h)), reaction_stroke(), reaction_color())
            } else {
                let side = gf.w.unwrap_or(9.0) * zoom;
                (Rect::from_center_size(c, vec2(side, gf.h.map(|v| v * zoom).unwrap_or(side)).max(Vec2::splat(5.0))), reaction_stroke(), reaction_color())
            };
            let (outline, fill) = (gf.line.map(c32).unwrap_or(outline), gf.fill.map(c32).unwrap_or(fill));
            let blocked = r.lower_bound == Some(0.0) && r.upper_bound == Some(0.0);
            let fill = if blocked && gf.fill.is_none() { Color32::from_rgb(205, 205, 205) } else { fill };
            elems.push(Elem { key, kind: Kind::Reaction, rect: rc, fill, outline, text, font_px: gf.font.unwrap_or(8.5), at, off: o, radius: if in_kegg { 0.0 } else { 1.0 }, ink: gf.text.map(c32).unwrap_or(if in_kegg { contrast(fill) } else { INK }), lw: gf.lw.unwrap_or(1.0) });
            if let Some(e) = elems.last() {
                shape_of.insert(format!("\u{1}{}", r.id), (e.rect.center(), Shape2::Rect(e.rect.size() / 2.0)));
            }
        }

        let node_stroke = |key: &str, base: Color32, width: f32| -> Stroke {
            if self.highlight.contains(key) {
                Stroke::new(2.5, AMBER)
            } else if self.sel != Sel::None && self.sel == sel_from_key(key) {
                Stroke::new(2.5, SELECT)
            } else {
                Stroke::new(width, base)
            }
        };

        // ---- compartment frames
        if self.prefs.compartment_frames && self.prefs.group_compartments && !self.hidden.contains("Compartments") {
            let comp = crate::layout::compartments_of(p);
            let mut boxes: BTreeMap<&str, Rect> = BTreeMap::new();
            for e in &elems {
                if let Some(c) = comp.get(&e.key) {
                    boxes.entry(c.as_str()).and_modify(|r| *r = r.union(e.rect)).or_insert(e.rect);
                }
            }
            if boxes.len() >= 2 {
                let tint = |i: usize| {
                    const T: [[u8; 3]; 6] = [[225, 238, 252], [252, 240, 220], [228, 245, 228], [248, 228, 240], [238, 232, 250], [240, 240, 220]];
                    let t = T[i % T.len()];
                    Color32::from_rgb(t[0], t[1], t[2])
                };
                for (i, (c, r)) in boxes.iter().enumerate() {
                    let r = r.expand(18.0 * zoom.max(0.4));
                    painter.rect_filled(r, 10.0 * zoom.max(0.4), tint(i).gamma_multiply(0.7));
                    painter.rect_stroke(r, 10.0 * zoom.max(0.4), Stroke::new(1.0, Color32::from_gray(150)), egui::StrokeKind::Inside);
                    if labels_on {
                        let name = p.compartment(c).map(|k| if k.name.is_empty() { c.to_string() } else { k.name.clone() }).unwrap_or_else(|| c.to_string());
                        painter.text(r.left_top() + Vec2::new(8.0, 4.0), egui::Align2::LEFT_TOP, name, egui::FontId::proportional((11.0 * zoom).clamp(9.0, 16.0)), Color32::from_gray(90));
                    }
                }
            }
        }
        // ---- dashed links from compounds to linked maps (KEGG maplink relations)
        let mut links: HashSet<(String, String)> = HashSet::new();
        for rel in &p.relations {
            if rel.kind != "maplink" {
                continue;
            }
            let Some(c) = rel.subtypes.iter().find(|(n, _)| n == "compound").map(|(_, v)| v.clone()) else { continue };
            if let Some(m) = [&rel.from, &rel.to].into_iter().find(|id| p.entity(id).is_some_and(|e| e.kind == EntityKind::Map)) {
                links.insert((c, m.clone()));
            }
        }
        let grey = Color32::from_gray(110);
        for (c, m) in links.iter().filter(|_| !self.hidden.contains("Relations")) {
            let (Some((cp, _)), Some((mp, Shape2::Rect(half)))) = (shape_of.get(c), shape_of.get(m)) else { continue };
            let mr = Rect::from_center_size(*mp, *half * 2.0);
            let end = clip_rect(mr, *cp);
            let d = end - *cp;
            if d.length() < 2.0 {
                continue;
            }
            painter.extend(Shape::dashed_line(&[*cp, end], Stroke::new(line_w, grey), 5.0 * zoom.max(0.7), 3.0 * zoom.max(0.7)));
            head(painter, end, d.normalized(), "open", head_size, grey);
        }
        // ---- other relations (regulation, binding, ...)
        for rel in &p.relations {
            if matches!(rel.kind.as_str(), "maplink" | "ECrel") || self.hidden.contains("Relations") {
                continue;
            }
            let (Some((a, sa)), Some((b, sb))) = (shape_of.get(&rel.from), shape_of.get(&rel.to)) else { continue };
            let d = *b - *a;
            if d.length() < 4.0 {
                continue;
            }
            let dir = d.normalized();
            let (s, e) = (*a + dir * leave(*sa, dir), *b - dir * leave(*sb, dir));
            let col = Color32::from_rgb(120, 90, 170);
            painter.line_segment([s, e], Stroke::new(line_w * 0.9, col));
            head(painter, e, dir, &rel.kind, head_size, col);
        }

        // ---- reaction lines
        let overlay = self.show_flux.then(|| self.flux.as_ref()).flatten();
        let max_flux = overlay.map(|f| f.values().fold(0.0f64, |m, v| m.max(v.abs()))).unwrap_or(0.0).max(1e-9);
        let obstacles: Vec<Rect> = if self.routing.mode == Mode::Smart || p.reactions.iter().any(|r| r.extra.get("route").is_some_and(|m| m == "smart")) { elems.iter().map(|e| e.rect).collect() } else { Vec::new() };
        let mut lines: Vec<(String, Vec<Pos2>)> = Vec::new();
        let mut line_pts: HashMap<&str, Vec<Vec<Pos2>>> = HashMap::new();
        for r in &p.reactions {
            let Some(&anc) = anchor.get(r.id.as_str()) else { continue };
            let key = rkey(&r.id);
            let sub: Vec<&(Pos2, Shape2)> = r.reactants.iter().filter_map(|s| shape_of.get(&s.entity)).collect();
            let prod: Vec<&(Pos2, Shape2)> = r.products.iter().filter_map(|s| shape_of.get(&s.entity)).collect();
            if sub.is_empty() && prod.is_empty() {
                continue;
            }
            let mut color = INK;
            let mut width = line_w;
            if let Some(v) = overlay.and_then(|f| f.get(&r.id)).copied() {
                width = 1.0 + 6.0 * (v.abs() / max_flux) as f32;
                color = if v.abs() < 1e-9 { Color32::from_gray(170) } else if v > 0.0 { Color32::from_rgb(40, 120, 225) } else { Color32::from_rgb(235, 125, 30) };
            }
            if self.highlight.contains(&key) {
                color = AMBER;
                width = width.max(3.0);
            }
            if self.sel == Sel::Reaction(r.id.clone()) {
                color = SELECT;
                width = width.max(2.5);
            }
            let in_kegg = r.extra.contains_key("kegg_box");
            let opts = self.routing;
            let mode = r.extra.get("route").and_then(|m| Mode::parse(m)).unwrap_or(opts.mode);
            let direct = match opts.hub {
                Hub::Auto => in_kegg,
                Hub::Always => false,
                Hub::Never => true,
            };
            let boxshape = shape_of.get(&format!("\u{1}{}", r.id)).map(|b| b.1);
            let mut polys: Vec<(Vec<Pos2>, Shape2, Shape2, bool, bool)> = Vec::new(); // poly, start shape, end shape, head at start, head at end
            if direct {
                let sp: Vec<Pos2> = sub.iter().map(|s| s.0).collect();
                let pp: Vec<Pos2> = prod.iter().map(|s| s.0).collect();
                for (i, j) in pairs(&sp, &pp) {
                    polys.push((routing::route(mode, sp[i], pp[j], Some(anc), &obstacles), sub[i].1, prod[j].1, r.reversible, true));
                }
            } else {
                for s in &sub {
                    polys.push((routing::route(if mode == Mode::Auto { Mode::Straight } else { mode }, s.0, anc, None, &obstacles), s.1, boxshape.unwrap_or(Shape2::Circle(0.0)), r.reversible, false));
                }
                for q in &prod {
                    polys.push((routing::route(if mode == Mode::Auto { Mode::Straight } else { mode }, anc, q.0, None, &obstacles), boxshape.unwrap_or(Shape2::Circle(0.0)), q.1, false, true));
                }
            }
            for (mut poly, s0, s1, h0, h1) in polys {
                let n = poly.len();
                if (poly[n - 1] - poly[0]).length() < 3.0 {
                    continue;
                }
                let d0 = (poly[1] - poly[0]).normalized();
                let d1 = (poly[n - 1] - poly[n - 2]).normalized();
                lines.push((key.clone(), poly.clone()));
                line_pts.entry(r.id.as_str()).or_default().push(poly.clone());
                poly[0] += d0 * leave(s0, d0);
                poly[n - 1] -= d1 * leave(s1, -d1);
                painter.add(Shape::line(poly.clone(), Stroke::new(width, color)));
                if h1 {
                    head(painter, poly[n - 1], d1, "arrow", head_size, color);
                }
                if h0 {
                    head(painter, poly[0], -d0, "arrow", head_size, color);
                }
            }
            // catalysts that do not sit on the line: dotted connector with a catalysis circle
            if !in_kegg {
                let mut cats: Vec<&String> = r.modifiers.iter().collect();
                let gl = reaction_genes(p, r);
                cats.extend(gl.iter().filter(|g| !r.modifiers.contains(g)));
                for m in cats {
                    let Some((mc, ms)) = shape_of.get(m.as_str()) else { continue };
                    let near = line_pts.get(r.id.as_str()).map(|ls| ls.iter().map(|l| dist_poly(*mc, l)).fold(f32::MAX, f32::min)).unwrap_or(f32::MAX);
                    let reach = match ms {
                        Shape2::Circle(rr) => *rr,
                        Shape2::Rect(h) => h.x.min(h.y),
                    };
                    if near < reach + 3.0 {
                        continue;
                    }
                    let target = boxshape.map(|_| anc).unwrap_or(anc);
                    let dir = (target - *mc).normalized();
                    let start = *mc + dir * leave(*ms, dir);
                    let end = target - dir * boxshape.map(|b| leave(b, -dir)).unwrap_or(0.0);
                    painter.extend(Shape::dashed_line(&[start, end], Stroke::new(line_w * 0.8, grey), 3.0 * zoom.max(0.7), 3.0 * zoom.max(0.7)));
                    head(painter, end, dir, "catalysis", head_size * 1.1, grey);
                }
            }
        }

        // ---- elements: circles, boxes, maps
        for e in &elems {
            if !e.rect.intersects(rect.expand(30.0)) {
                continue;
            }
            let stroke = node_stroke(&e.key, e.outline, e.lw);
            match e.kind {
                Kind::Circle => {
                    painter.circle(e.rect.center(), e.radius, e.fill, stroke);
                }
                Kind::Title => {
                    painter.rect(e.rect, 0.0, e.fill, stroke, StrokeKind::Inside);
                }
                Kind::Map => {
                    painter.rect(e.rect, (10.0 * zoom).clamp(3.0, 16.0), e.fill, stroke, StrokeKind::Inside);
                }
                Kind::Box | Kind::Reaction => {
                    painter.rect(e.rect, 1.5, e.fill, stroke, StrokeKind::Inside);
                }
            }
        }

        // ---- labels
        let mut occupied: Vec<Rect> = elems.iter().filter(|e| e.kind != Kind::Circle).map(|e| e.rect).collect();
        for e in elems.iter().filter(|e| e.kind == Kind::Circle) {
            occupied.push(e.rect);
        }
        let mut label_rects: HashMap<String, (Rect, bool)> = HashMap::new();
        if labels_on {
            for e in &elems {
                if e.text.is_empty() || !e.rect.expand(400.0).intersects(rect) {
                    continue;
                }
                let font = FontId::proportional((e.font_px * zoom).clamp(4.0, 30.0));
                let compact = e.kind == Kind::Reaction && e.radius > 0.0; // small square: label sits beside it
                let inside = matches!(e.at, LabelAt::Center) || (e.at == LabelAt::Auto && e.kind != Kind::Circle && !compact);
                let shift = e.off * zoom;
                if inside {
                    let galley = if matches!(e.kind, Kind::Map | Kind::Title) {
                        wrapped(painter, &e.text, font.clone(), e.ink, e.rect.width() - 8.0)
                    } else {
                        let mut g = painter.layout_no_wrap(e.text.clone(), font.clone(), e.ink);
                        if g.size().x > e.rect.width() - 2.0 && e.kind != Kind::Circle {
                            g = painter.layout_no_wrap(e.text.clone(), FontId::proportional((font.size * (e.rect.width() - 2.0) / g.size().x).max(3.0)), e.ink);
                        }
                        g
                    };
                    let pos = if matches!(e.kind, Kind::Map | Kind::Title) {
                        Pos2::new(e.rect.center().x, e.rect.center().y - galley.size().y / 2.0) + shift
                    } else {
                        e.rect.center() - galley.size() / 2.0 + shift
                    };
                    let size = galley.size();
                    let lr = if matches!(e.kind, Kind::Map | Kind::Title) { Rect::from_min_size(pos - vec2(size.x / 2.0, 0.0), size) } else { Rect::from_min_size(pos, size) };
                    painter.galley(pos, galley, e.ink);
                    label_rects.insert(e.key.clone(), (lr, shift.length() > 0.5));
                    continue;
                }
                let g = painter.layout_no_wrap(e.text.clone(), font, e.ink);
                let sz = g.size();
                let c = e.rect.center();
                let (hw, hh) = (e.rect.width() / 2.0, e.rect.height() / 2.0);
                let right = Pos2::new(c.x + hw + 3.0, c.y - sz.y / 2.0);
                let left = Pos2::new(c.x - hw - 3.0 - sz.x, c.y - sz.y / 2.0);
                let below = Pos2::new(c.x - sz.x / 2.0, c.y + hh + 2.0);
                let above = Pos2::new(c.x - sz.x / 2.0, c.y - hh - 2.0 - sz.y);
                let cands = [right, left, below, above];
                let base = match e.at {
                    LabelAt::Right => right,
                    LabelAt::Left => left,
                    LabelAt::Above => above,
                    LabelAt::Below => below,
                    _ => {
                        let free = |pos: Pos2| {
                            let r = Rect::from_min_size(pos, sz).expand(1.0);
                            !occupied.iter().any(|o| *o != e.rect && o.intersects(r)) && !lines.iter().any(|(_, poly)| poly.windows(2).any(|w| Rect::from_two_pos(w[0], w[1]).expand(0.5).intersects(r)))
                        };
                        cands.iter().copied().find(|c| free(*c)).unwrap_or(right)
                    }
                };
                let pos = base + shift;
                let lr = Rect::from_min_size(pos, sz);
                painter.rect_filled(lr.expand(1.0), 2.0, Color32::from_white_alpha(200));
                painter.galley(pos, g, e.ink);
                if self.label_live.as_ref().is_some_and(|(k, _)| *k == e.key) {
                    painter.rect_stroke(lr.expand(2.0), 2.0, Stroke::new(1.0, SELECT), StrokeKind::Outside);
                }
                if e.at == LabelAt::Auto {
                    occupied.push(lr);
                }
                label_rects.insert(e.key.clone(), (lr, true));
            }
        }
        self.last_labels = label_rects;

        // ---- flux values
        if let Some(f) = overlay {
            if zoom > 0.5 {
                for r in &p.reactions {
                    if let (Some(a), Some(v)) = (anchor.get(r.id.as_str()), f.get(&r.id)) {
                        if v.abs() > 1e-9 {
                            painter.text(*a + vec2(0.0, 12.0 * zoom), Align2::CENTER_CENTER, format!("{v:.2}"), FontId::monospace((10.0 * zoom).clamp(7.0, 14.0)), if *v > 0.0 { Color32::from_rgb(40, 120, 225) } else { Color32::from_rgb(235, 125, 30) });
                        }
                    }
                }
            }
        }

        // ---- legend, hints
        if elems.is_empty() {
            painter.text(rect.center(), Align2::CENTER_CENTER, "Empty pathway — right-click to add a node,\nor load a file via File → Open.", FontId::proportional(16.0), Color32::from_gray(110));
        }
        if !self.capturing {
            draw_legend(painter, Pos2::new(rect.left() + 10.0, rect.bottom() - 10.0), p, true, INK, Color32::from_white_alpha(225));
        }
        if self.shot.is_none() && !self.capturing {
            painter.text(Pos2::new(rect.left() + 10.0, rect.top() + 8.0), Align2::LEFT_TOP, "wheel: zoom · drag background: pan · drag node: move · Shift+drag: move label · right-click: actions", FontId::proportional(10.5), Color32::from_gray(120));
        }

        self.last_rects = elems.iter().map(|e| (e.key.clone(), e.rect)).collect();
        self.last_lines = lines;
        self.geo_reactions = HashSet::new();

        // ---- layers and routing panel (all maps; hidden while the map is saved as an image)
        if self.shot.is_some() || self.capturing {
            return;
        }
        let mut changes: Vec<(usize, bool)> = Vec::new();
        let mut toggles: Vec<(String, bool)> = Vec::new();
        let mut new_routing = self.routing;
        let mut new_palette = Palette::current();
        let layers: Vec<(String, bool, LayerKind, String)> = kegg.map(|k| k.layers.iter().map(|l| (l.title.clone(), l.visible, l.kind, l.file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())).collect()).unwrap_or_default();
        let map_title = kegg.map(|k| format!("{} — {}", k.number, k.title)).unwrap_or_default();
        // element kinds that can be switched: everything that is not a KEGG layer
        let mut kinds: Vec<(String, Color32, Color32, usize)> = Vec::new();
        for e in p.entities.iter().filter(|e| !e.extra.contains_key("kegg_layer")) {
            let name = format!("{:?}", e.kind);
            match kinds.iter_mut().find(|k| k.0 == name) {
                Some(k) => k.3 += 1,
                None => kinds.push((name, kind_color(e.kind), kind_stroke(e.kind), 1)),
            }
        }
        if kegg.is_none() && !p.reactions.is_empty() {
            kinds.push(("Reaction".into(), reaction_color(), reaction_stroke(), p.reactions.len()));
        }
        if !p.relations.is_empty() {
            kinds.push(("Relations".into(), Color32::from_gray(150), Color32::from_gray(90), p.relations.len()));
        }
        let hidden_now = self.hidden.clone();
        egui::Area::new(egui::Id::unique("map_layers")).order(egui::Order::Foreground).fixed_pos(Pos2::new(rect.right() - 224.0, rect.top() + 28.0)).show(ui.ctx(), |ui| {
            egui::Frame::window(ui.style()).show(ui, |ui| {
                ui.set_width(196.0);
                egui::CollapsingHeader::new(egui::RichText::new(if kegg.is_some() { "Layers on the boxes" } else { "Layers" }).strong()).id_salt("layers_hdr").default_open(true).show(ui, |ui| {
                    for (i, (title, vis, kind, file)) in layers.iter().enumerate() {
                        let mut v = *vis;
                        let (fill, stroke) = layer_fill(*kind);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
                            ui.painter().rect(r, 2.0, fill, Stroke::new(1.0, stroke), StrokeKind::Inside);
                            if ui.checkbox(&mut v, title).on_hover_text(file).on_hover_text(&map_title).changed() {
                                changes.push((i, v));
                            }
                        });
                    }
                    if !layers.is_empty() && !kinds.is_empty() {
                        ui.separator();
                    }
                    for (name, fill, stroke, n) in &kinds {
                        let mut v = !hidden_now.contains(name);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), egui::Sense::hover());
                            ui.painter().rect(r, 2.0, *fill, Stroke::new(1.0, *stroke), StrokeKind::Inside);
                            if ui.checkbox(&mut v, format!("{name} ({n})")).changed() {
                                toggles.push((name.clone(), v));
                            }
                        });
                    }
                    ui.weak("Single elements: Inspector → Appearance");
                });
                egui::CollapsingHeader::new(egui::RichText::new("Colour palette").strong()).id_salt("palette_hdr").default_open(false).show(ui, |ui| {
                    egui::ComboBox::from_id_salt("palette_combo").width(176.0).selected_text(new_palette.name()).show_ui(ui, |ui| {
                        for pl in crate::palette::Palette::ALL {
                            ui.selectable_value(&mut new_palette, pl, pl.name());
                        }
                    });
                });
                egui::CollapsingHeader::new(egui::RichText::new("Line routing").strong()).id_salt("routing_hdr").default_open(true).show(ui, |ui| {
                    egui::ComboBox::from_id_salt("route_mode").width(176.0).selected_text(new_routing.mode.name()).show_ui(ui, |ui| {
                        for m in Mode::ALL {
                            ui.selectable_value(&mut new_routing.mode, m, m.name());
                        }
                    });
                    egui::ComboBox::from_id_salt("route_hub").width(176.0).selected_text(new_routing.hub.name()).show_ui(ui, |ui| {
                        for h in Hub::ALL {
                            ui.selectable_value(&mut new_routing.hub, h, h.name());
                        }
                    });
                });
            });
        });
        if let Some(k) = self.kegg.as_mut() {
            for (i, v) in changes {
                k.layers[i].visible = v;
            }
        }
        for (name, v) in toggles {
            if v {
                self.hidden.remove(&name);
            } else {
                self.hidden.insert(name);
            }
        }
        self.routing = new_routing;
        new_palette.set_current();
        let _ = (resp, node_tooltip);
    }
}
