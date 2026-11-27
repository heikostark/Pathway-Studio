//! Automatic layout lives in `pathwaykit::layout`; this wrapper converts to egui positions.

use eframe::egui::Pos2;
use pathwaykit::geom::Point;
pub use pathwaykit::layout::{ekey, rkey};
use pathwaykit::Pathway;
use std::collections::{BTreeMap, HashMap, HashSet};

pub type Layout = HashMap<String, Pos2>;

fn to_pos(p: Point) -> Pos2 {
    Pos2::new(p.x, p.y)
}

fn to_pt(p: Pos2) -> Point {
    Point::new(p.x, p.y)
}

/// Options of the automatic layout.
#[derive(Clone, Copy, Debug)]
pub struct LayoutOpts {
    /// One block per compartment (only if the pathway has two or more).
    pub group_compartments: bool,
    /// Lay out without hub metabolites and put them in a strip beside the map.
    pub hubs_aside: bool,
    pub hub_threshold: usize,
}

impl Default for LayoutOpts {
    fn default() -> Self {
        LayoutOpts { group_compartments: true, hubs_aside: false, hub_threshold: 8 }
    }
}

/// Plain layout of `pathwaykit` (no grouping).
fn kit_layout(p: &Pathway) -> Layout {
    pathwaykit::layout::auto_layout(p).into_iter().map(|(k, v)| (k, to_pos(v))).collect()
}

#[allow(dead_code)]
pub fn auto_layout(p: &Pathway) -> Layout {
    auto_layout_with(p, &LayoutOpts::default())
}

/// Entities that take part in at least `threshold` reactions (ATP, NADH, H₂O, …). Only compounds count.
pub fn hub_ids(p: &Pathway, threshold: usize) -> HashSet<String> {
    let mut n: HashMap<&str, usize> = HashMap::new();
    for r in &p.reactions {
        let mut seen: HashSet<&str> = HashSet::new();
        for s in r.reactants.iter().chain(&r.products) {
            if seen.insert(&s.entity) {
                *n.entry(&s.entity).or_default() += 1;
            }
        }
    }
    p.entities.iter().filter(|e| e.kind == pathwaykit::EntityKind::Compound && n.get(e.id.as_str()).copied().unwrap_or(0) >= threshold).map(|e| e.id.clone()).collect()
}

/// Compartment of every node key (`e:…` / `r:…`); a reaction belongs to the compartment of most of its participants.
pub fn compartments_of(p: &Pathway) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let comp_of: HashMap<&str, &str> = p.entities.iter().filter_map(|e| e.compartment.as_deref().filter(|c| !c.is_empty()).map(|c| (e.id.as_str(), c))).collect();
    for (id, c) in &comp_of {
        out.insert(ekey(id), c.to_string());
    }
    for r in &p.reactions {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for s in r.reactants.iter().chain(&r.products) {
            if let Some(c) = comp_of.get(s.entity.as_str()) {
                *count.entry(c).or_default() += 1;
            }
        }
        if let Some((c, _)) = count.into_iter().max_by_key(|(c, n)| (*n, std::cmp::Reverse(*c))) {
            out.insert(rkey(&r.id), c.to_string());
        }
    }
    // genes / proteins without a compartment follow the reactions they belong to
    let todo: Vec<&pathwaykit::Entity> = p.entities.iter().filter(|e| !out.contains_key(&ekey(&e.id)) && matches!(e.kind, pathwaykit::EntityKind::Gene | pathwaykit::EntityKind::Protein | pathwaykit::EntityKind::Enzyme)).collect();
    for e in todo {
        let mut count: BTreeMap<String, usize> = BTreeMap::new();
        for r in pathwaykit::genes::dependent_reactions(p, &e.id) {
            if let Some(c) = out.get(&rkey(&r)) {
                *count.entry(c.clone()).or_default() += 1;
            }
        }
        if let Some((c, _)) = count.into_iter().max_by_key(|(c, n)| (*n, std::cmp::Reverse(c.clone()))) {
            out.insert(ekey(&e.id), c);
        }
    }
    out
}

/// Sub-pathway of the given entities; reactions keep only the participants inside.
fn restrict(p: &Pathway, ents: &HashSet<String>, reactions: &[String]) -> Pathway {
    let mut q = p.clone();
    q.entities.retain(|e| ents.contains(&e.id));
    q.relations.clear();
    q.reactions.retain(|r| reactions.contains(&r.id));
    for r in q.reactions.iter_mut() {
        r.reactants.retain(|s| ents.contains(&s.entity));
        r.products.retain(|s| ents.contains(&s.entity));
        r.modifiers.retain(|m| ents.contains(m));
    }
    q
}

/// Genes, proteins and enzymes that take no part in the stoichiometry.
fn regulators(p: &Pathway) -> HashSet<String> {
    let used: HashSet<&str> = p.reactions.iter().flat_map(|r| r.reactants.iter().chain(&r.products)).map(|s| s.entity.as_str()).collect();
    p.entities.iter().filter(|e| matches!(e.kind, pathwaykit::EntityKind::Gene | pathwaykit::EntityKind::Protein | pathwaykit::EntityKind::Enzyme) && !used.contains(e.id.as_str())).map(|e| e.id.clone()).collect()
}

/// Layout of one (sub-)pathway. With many genes the kit would stack them above their reactions
/// (very tall); then they are laid out last, around the centre of the reactions they belong to.
fn layout_one(p: &Pathway, o: &LayoutOpts) -> Layout {
    let regs = regulators(p);
    if regs.len() <= 30 {
        return layout_core(p, o);
    }
    let keep: HashSet<String> = p.entities.iter().map(|e| e.id.clone()).filter(|id| !regs.contains(id)).collect();
    let all: Vec<String> = p.reactions.iter().map(|r| r.id.clone()).collect();
    let mut l = layout_core(&restrict(p, &keep, &all), o);
    let mut taken: HashSet<(i32, i32)> = HashSet::new();
    let cell = |q: Pos2| ((q.x / 18.0).round() as i32, (q.y / 16.0).round() as i32);
    for v in l.values() {
        taken.insert(cell(*v));
    }
    let mut ids: Vec<&String> = regs.iter().collect();
    ids.sort();
    for id in ids {
        let rs: Vec<Pos2> = pathwaykit::genes::dependent_reactions(p, id).iter().filter_map(|r| l.get(&rkey(r)).copied()).collect();
        if rs.is_empty() {
            continue;
        }
        let c = rs.iter().fold(Pos2::ZERO, |a, q| a + q.to_vec2()) / rs.len() as f32;
        let (cx, cy) = cell(Pos2::new(c.x, c.y - 34.0));
        // spiral outwards to the nearest free cell
        'find: for ring in 0i32..60 {
            for dx in -ring..=ring {
                for dy in -ring..=ring {
                    if dx.abs().max(dy.abs()) != ring {
                        continue;
                    }
                    let k = (cx + dx, cy + dy);
                    if taken.insert(k) {
                        l.insert(ekey(id), Pos2::new(k.0 as f32 * 18.0, k.1 as f32 * 16.0));
                        break 'find;
                    }
                }
            }
        }
    }
    for id in &regs {
        l.entry(ekey(id)).or_insert(Pos2::ZERO);
    }
    l
}

/// Layout without special handling of regulators; with `hubs_aside` the hub compounds stand in a column to the left.
fn layout_core(p: &Pathway, o: &LayoutOpts) -> Layout {
    if !o.hubs_aside {
        return kit_layout(p);
    }
    let hubs = hub_ids(p, o.hub_threshold);
    if hubs.is_empty() || hubs.len() >= p.entities.len() {
        return kit_layout(p);
    }
    let keep: HashSet<String> = p.entities.iter().map(|e| e.id.clone()).filter(|id| !hubs.contains(id)).collect();
    let all: Vec<String> = p.reactions.iter().map(|r| r.id.clone()).collect();
    let mut l = kit_layout(&restrict(p, &keep, &all));
    let (mut min_x, mut min_y) = (f32::MAX, f32::MAX);
    for v in l.values() {
        min_x = min_x.min(v.x);
        min_y = min_y.min(v.y);
    }
    let mut ids: Vec<&String> = hubs.iter().collect();
    ids.sort();
    for (k, id) in ids.into_iter().enumerate() {
        l.insert(ekey(id), Pos2::new(min_x - 130.0, min_y + k as f32 * 36.0));
    }
    l
}

pub fn auto_layout_with(p: &Pathway, o: &LayoutOpts) -> Layout {
    let comp = compartments_of(p);
    let names: HashSet<&String> = comp.values().collect();
    if !o.group_compartments || names.len() < 2 {
        return layout_one(p, o);
    }
    // one sub-layout per compartment, the largest first
    let mut groups: BTreeMap<String, (HashSet<String>, Vec<String>)> = BTreeMap::new();
    for e in &p.entities {
        let c = comp.get(&ekey(&e.id)).cloned().unwrap_or_default();
        groups.entry(c).or_default().0.insert(e.id.clone());
    }
    for r in &p.reactions {
        let c = comp.get(&rkey(&r.id)).cloned().unwrap_or_default();
        groups.entry(c).or_default().1.push(r.id.clone());
    }
    let mut order: Vec<(String, (HashSet<String>, Vec<String>))> = groups.into_iter().collect();
    order.sort_by_key(|(c, (e, r))| (std::cmp::Reverse(e.len() + r.len()), c.clone()));
    let mut parts: Vec<(Layout, eframe::egui::Rect)> = Vec::new();
    for (_, (ents, rxs)) in &order {
        let l = layout_one(&restrict(p, ents, rxs), o);
        let mut r = eframe::egui::Rect::NOTHING;
        for v in l.values() {
            r.extend_with(*v);
        }
        if !r.is_positive() && l.is_empty() {
            continue;
        }
        parts.push((l, r.expand(45.0)));
    }
    // shelf packing: rows no wider than about 1.6 × the side of the total area
    let area: f32 = parts.iter().map(|(_, r)| r.width() * r.height()).sum();
    let row_w = (area.sqrt() * 1.6).max(parts.iter().map(|(_, r)| r.width()).fold(0.0, f32::max));
    let mut out = Layout::new();
    let (mut x, mut y, mut row_h) = (0.0f32, 0.0f32, 0.0f32);
    for (l, r) in parts {
        if x > 0.0 && x + r.width() > row_w {
            x = 0.0;
            y += row_h + 40.0;
            row_h = 0.0;
        }
        let d = Pos2::new(x, y) - r.min;
        for (k, v) in l {
            out.insert(k, v + d);
        }
        x += r.width() + 40.0;
        row_h = row_h.max(r.height());
    }
    // anything that did not get a place (empty groups)
    for e in &p.entities {
        out.entry(ekey(&e.id)).or_insert(Pos2::ZERO);
    }
    for r in &p.reactions {
        out.entry(rkey(&r.id)).or_insert(Pos2::ZERO);
    }
    out
}

/// Drop stale keys and give new nodes a sensible position (next to their neighbours).
pub fn place_missing(p: &Pathway, layout: &mut Layout, spawn: &HashMap<String, Pos2>, fallback: Pos2) {
    let mut kl: pathwaykit::layout::Layout = layout.iter().map(|(k, v)| (k.clone(), to_pt(*v))).collect();
    let ks: pathwaykit::layout::Layout = spawn.iter().map(|(k, v)| (k.clone(), to_pt(*v))).collect();
    pathwaykit::layout::place_missing(p, &mut kl, &ks, to_pt(fallback));
    *layout = kl.into_iter().map(|(k, v)| (k, to_pos(v))).collect();
}

/// Rotate the layout so that the flow runs vertically / horizontally; `false` if it already did.
pub fn align(p: &Pathway, layout: &mut Layout, vertical: bool) -> bool {
    let mut kl: pathwaykit::layout::Layout = layout.iter().map(|(k, v)| (k.clone(), to_pt(*v))).collect();
    let changed = pathwaykit::layout::align(p, &mut kl, vertical);
    if changed {
        *layout = kl.into_iter().map(|(k, v)| (k, to_pos(v))).collect();
    }
    changed
}
