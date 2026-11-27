//! Left panel (model, compartments, entity / reaction lists and "add" forms) and the right-hand
//! inspector for editing the selected entity or reaction.

use crate::app::{App, PendingEdit, Sel};
use crate::canvas::{kind_color, unique_id};
use crate::extras::metadata_editor;
use crate::genes::{delete_gene_with_reactions, dependent_reactions, reaction_genes};
use eframe::egui::{self, Color32, DragValue, Id, RichText, TextEdit, Ui};
use pathwaykit::{Compartment, Entity, EntityKind, Pathway, Reaction, StoichRef};

pub const KINDS: [EntityKind; 9] = [
    EntityKind::Compound,
    EntityKind::Gene,
    EntityKind::Rna,
    EntityKind::Protein,
    EntityKind::Enzyme,
    EntityKind::Complex,
    EntityKind::Group,
    EntityKind::Map,
    EntityKind::Other,
];

/// "Display name (id)": the readable name first, the id last (only once if both are equal).
pub(crate) fn id_suffix(label: &str, id: &str) -> String {
    if label == id || label.is_empty() { id.to_string() } else { format!("{label} ({id})") }
}

/// Display name, name or id of an entity or reaction (in that order of preference), id last in brackets.
pub(crate) fn name_of(p: &Pathway, id: &str) -> String {
    if let Some(e) = p.entity(id) {
        id_suffix(e.label(), id)
    } else if let Some(r) = p.reaction(id) {
        id_suffix(r.label(), id)
    } else {
        id.to_string()
    }
}

/// Like [`name_of`] without the id (for narrow table headers).
pub(crate) fn short_name_of(p: &Pathway, id: &str) -> String {
    p.entity(id).map(|e| e.label().to_string()).or_else(|| p.reaction(id).map(|r| r.label().to_string())).unwrap_or_else(|| id.to_string())
}

fn fmt_coef(c: f64) -> String {
    if (c - 1.0).abs() < 1e-12 {
        String::new()
    } else {
        format!("{c} ")
    }
}

/// Human-readable reaction equation, e.g. `2 PYR ⇌ LAC`.
pub fn equation(p: &Pathway, r: &Reaction) -> String {
    let side = |l: &[StoichRef]| -> String {
        l.iter()
            .map(|s| {
                let name = p.entity(&s.entity).map(|e| e.id.as_str()).unwrap_or(s.entity.as_str());
                format!("{}{}", fmt_coef(s.stoichiometry), name)
            })
            .collect::<Vec<_>>()
            .join(" + ")
    };
    format!("{} {} {}", side(&r.reactants), if r.reversible { "⇌" } else { "→" }, side(&r.products))
}

type Terms = Vec<(String, f64)>;

fn parse_side(s: &str) -> Result<Terms, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(Vec::new());
    }
    s.split(" + ")
        .map(|term| {
            let toks: Vec<&str> = term.split_whitespace().collect();
            match toks.as_slice() {
                [id] => Ok((id.to_string(), 1.0)),
                [c, id] => c.parse::<f64>().map(|c| (id.to_string(), c)).map_err(|_| format!("“{c}” is not a valid stoichiometric coefficient")),
                _ => Err(format!("cannot parse term “{}” (write e.g. “2 A + B”, with spaces around +)", term.trim())),
            }
        })
        .collect()
}

/// Parses `2 A + B => C` / `A <=> B` (also `->` and `<->`). Returns (reactants, products, reversible).
pub fn parse_equation(eq: &str) -> Result<(Terms, Terms, bool), String> {
    for (sep, rev) in [("<=>", true), ("<->", true), ("=>", false), ("->", false)] {
        if let Some(i) = eq.find(sep) {
            let l = parse_side(&eq[..i])?;
            let r = parse_side(&eq[i + sep.len()..])?;
            if l.is_empty() && r.is_empty() {
                return Err("the equation has no participants".into());
            }
            return Ok((l, r, rev));
        }
    }
    Err("missing arrow: use =>, -> or <=> between the two sides".into())
}

pub(crate) fn live_text<F>(ui: &mut Ui, salt: &str, sel_key: &str, label: &str, current: &str, edits: &mut Vec<PendingEdit>, apply: F)
where
    F: FnOnce(&mut Pathway, String) + 'static,
{
    ui.horizontal(|ui| {
        ui.label(label);
        let mut v = current.to_owned();
        let r = ui.add(TextEdit::singleline(&mut v).desired_width(f32::INFINITY));
        if r.changed() {
            let key = Id::unique((salt, sel_key));
            edits.push(PendingEdit::keyed(key, move |p| {
                apply(p, v);
                Ok(())
            }));
        }
    });
}

/// Text field whose value is committed with Enter (used for ids, where every keystroke would be an invalid rename).
fn commit_text(ui: &mut Ui, id: Id, label: &str, current: &str) -> Option<String> {
    let mut buf: String = ui.data_mut(|d| d.get_temp::<String>(id)).unwrap_or_else(|| current.to_owned());
    let mut out = None;
    ui.horizontal(|ui| {
        ui.label(label);
        let r = ui.add(TextEdit::singleline(&mut buf).desired_width(f32::INFINITY).hint_text("press Enter to rename"));
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(egui::Key::Enter)) && !buf.trim().is_empty() && buf != current {
                out = Some(buf.trim().to_owned());
            }
            ui.data_mut(|d| d.remove_temp::<String>(id));
        } else {
            let b = buf.clone();
            ui.data_mut(|d| d.insert_temp(id, b));
        }
    });
    out
}

fn opt_bound(ui: &mut Ui, label: &str, cur: Option<f64>, default: f64) -> Option<Option<f64>> {
    let mut set = cur.is_some();
    let mut val = cur.unwrap_or(default);
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.label(label);
        changed |= ui.checkbox(&mut set, "explicit").changed();
        ui.add_enabled_ui(set, |ui| {
            changed |= ui.add(DragValue::new(&mut val).speed(0.5)).changed();
        });
        if !set {
            ui.weak(format!("(default {default})"));
        }
    });
    changed.then(|| set.then_some(val))
}

fn entity_combo(ui: &mut Ui, salt: impl std::hash::Hash + std::fmt::Debug, p: &Pathway, value: &mut String) {
    let shown = if value.is_empty() { "choose entity…".to_string() } else { value.clone() };
    egui::ComboBox::from_id_salt(salt).selected_text(shown).width(150.0).show_ui(ui, |ui| {
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for e in &p.entities {
                ui.selectable_value(value, e.id.clone(), id_suffix(e.label(), &e.id));
            }
        });
    });
}

#[derive(Clone, Default)]
struct AddPart {
    entity: String,
    coef: f64,
    product: bool,
    modifier: String,
}

impl App {
    // =================================================================== left panel

    pub fn left_panel(&mut self, ui: &mut Ui) {
        let mut edits: Vec<PendingEdit> = Vec::new();
        let mut new_sel: Option<Sel> = None;
        let mut errors: Vec<String> = Vec::new();
        let p = &self.pathway;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.heading("Pathway");
            egui::CollapsingHeader::new("Model").default_open(true).show(ui, |ui| {
                let k = "model";
                live_text(ui, "pw_id", k, "Id", &p.id, &mut edits, |p, v| p.id = v);
                live_text(ui, "pw_name", k, "Name", &p.name, &mut edits, |p, v| p.name = v);
                live_text(ui, "pw_title", k, "Title", p.title.as_deref().unwrap_or(""), &mut edits, |p, v| p.title = (!v.is_empty()).then_some(v));
                live_text(ui, "pw_org", k, "Organism", p.organism.as_deref().unwrap_or(""), &mut edits, |p, v| p.organism = (!v.is_empty()).then_some(v));
                ui.weak(format!("Source format: {:?}", p.source));
            });

            egui::CollapsingHeader::new("Metadata").show(ui, |ui| {
                metadata_editor(ui, p, &mut edits);
            });

            egui::CollapsingHeader::new(format!("Compartments ({})", p.compartments.len())).show(ui, |ui| {
                for c in &p.compartments {
                    ui.label(id_suffix(if c.name.is_empty() { &c.id } else { &c.name }, &c.id));
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.forms.comp_id).hint_text("id").desired_width(60.0));
                    ui.add(TextEdit::singleline(&mut self.forms.comp_name).hint_text("name").desired_width(100.0));
                    if ui.add_enabled(!self.forms.comp_id.trim().is_empty(), egui::Button::new("Add")).clicked() {
                        let id = self.forms.comp_id.trim().to_string();
                        let name = if self.forms.comp_name.trim().is_empty() { id.clone() } else { self.forms.comp_name.trim().to_string() };
                        edits.push(PendingEdit::new(move |p| p.add_compartment(Compartment { id, name, size: None })));
                        self.forms.comp_id.clear();
                        self.forms.comp_name.clear();
                    }
                });
            });

            // ---------------- entities
            egui::CollapsingHeader::new(format!("Entities ({})", p.entities.len())).default_open(true).show(ui, |ui| {
                ui.add(TextEdit::singleline(&mut self.filter_e).hint_text("🔍 filter by id / name").desired_width(f32::INFINITY));
                let f = self.filter_e.to_lowercase();
                let rows: Vec<&Entity> = p
                    .entities
                    .iter()
                    .filter(|e| f.is_empty() || e.id.to_lowercase().contains(&f) || e.name.to_lowercase().contains(&f) || e.label().to_lowercase().contains(&f))
                    .collect();
                let rh = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                egui::ScrollArea::vertical().id_salt("ent_list").max_height(230.0).show_rows(ui, rh, rows.len(), |ui, range| {
                    for e in &rows[range] {
                        let selected = self.sel == Sel::Entity(e.id.clone());
                        let text = RichText::new(format!("■ {}", id_suffix(e.label(), &e.id))).color(if selected { ui.visuals().text_color() } else { kind_color(e.kind).gamma_multiply(0.95) });
                        let text = if selected { RichText::new(id_suffix(e.label(), &e.id)) } else { text };
                        if ui.selectable_label(selected, text).clicked() {
                            new_sel = Some(Sel::Entity(e.id.clone()));
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("New entity").strong());
                ui.horizontal(|ui| {
                    ui.add(TextEdit::singleline(&mut self.forms.ent_id).hint_text("id").desired_width(70.0));
                    ui.add(TextEdit::singleline(&mut self.forms.ent_name).hint_text("name (optional)").desired_width(f32::INFINITY));
                });
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("new_ent_kind").selected_text(format!("{:?}", self.forms.ent_kind)).show_ui(ui, |ui| {
                        for k in KINDS {
                            ui.selectable_value(&mut self.forms.ent_kind, k, format!("{k:?}"));
                        }
                    });
                    let comp_text = self.forms.ent_comp.clone().unwrap_or_else(|| "no compartment".into());
                    egui::ComboBox::from_id_salt("new_ent_comp").selected_text(comp_text).show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.forms.ent_comp, None, "no compartment");
                        for c in &p.compartments {
                            ui.selectable_value(&mut self.forms.ent_comp, Some(c.id.clone()), id_suffix(if c.name.is_empty() { &c.id } else { &c.name }, &c.id));
                        }
                    });
                });
                if ui.add_enabled(!self.forms.ent_id.trim().is_empty(), egui::Button::new("➕ Add entity")).clicked() {
                    let id = self.forms.ent_id.trim().to_string();
                    let name = if self.forms.ent_name.trim().is_empty() { id.clone() } else { self.forms.ent_name.trim().to_string() };
                    let mut e = Entity::new(id.clone(), name, self.forms.ent_kind);
                    e.compartment = self.forms.ent_comp.clone();
                    edits.push(PendingEdit::new(move |p| p.add_entity(e)).select(Sel::Entity(id)));
                    self.forms.ent_id.clear();
                    self.forms.ent_name.clear();
                }
            });

            // ---------------- reactions
            egui::CollapsingHeader::new(format!("Reactions ({})", p.reactions.len())).default_open(true).show(ui, |ui| {
                ui.add(TextEdit::singleline(&mut self.filter_r).hint_text("🔍 filter by id / name").desired_width(f32::INFINITY));
                let f = self.filter_r.to_lowercase();
                let rows: Vec<&Reaction> = p
                    .reactions
                    .iter()
                    .filter(|r| f.is_empty() || r.id.to_lowercase().contains(&f) || r.name.to_lowercase().contains(&f) || r.label().to_lowercase().contains(&f))
                    .collect();
                let rh = ui.text_style_height(&egui::TextStyle::Body) + 4.0;
                egui::ScrollArea::vertical().id_salt("rxn_list").max_height(230.0).show_rows(ui, rh, rows.len(), |ui, range| {
                    for r in &rows[range] {
                        let selected = self.sel == Sel::Reaction(r.id.clone());
                        let mark = if r.objective != 0.0 { "★ " } else { "" };
                        if ui.selectable_label(selected, format!("{mark}{}", id_suffix(r.label(), &r.id))).on_hover_text(equation(p, r)).clicked() {
                            new_sel = Some(Sel::Reaction(r.id.clone()));
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("New reaction").strong());
                ui.add(TextEdit::singleline(&mut self.forms.rxn_id).hint_text("id (e.g. R10)").desired_width(f32::INFINITY));
                ui.add(TextEdit::singleline(&mut self.forms.rxn_eq).hint_text("2 A + B => C     (<=> reversible; empty side = exchange)").desired_width(f32::INFINITY));
                ui.checkbox(&mut self.forms.rxn_autocreate, "create unknown entities as compounds");
                if ui.add_enabled(!self.forms.rxn_eq.trim().is_empty(), egui::Button::new("➕ Add reaction")).clicked() {
                    match parse_equation(&self.forms.rxn_eq) {
                        Err(e) => errors.push(format!("Equation: {e}")),
                        Ok((l, r, rev)) => {
                            let id = if self.forms.rxn_id.trim().is_empty() { unique_id(p, "R") } else { self.forms.rxn_id.trim().to_string() };
                            let mut missing: Vec<String> = l.iter().chain(&r).map(|(e, _)| e.clone()).filter(|e| p.entity(e).is_none()).collect();
                            missing.sort();
                            missing.dedup();
                            if !missing.is_empty() && !self.forms.rxn_autocreate {
                                errors.push(format!("Unknown entities: {} (enable “create unknown entities” or add them first)", missing.join(", ")));
                            } else {
                                let mut rx = Reaction::new(id.clone(), rev);
                                rx.reactants = l.iter().map(|(e, c)| StoichRef::new(e.clone(), *c)).collect();
                                rx.products = r.iter().map(|(e, c)| StoichRef::new(e.clone(), *c)).collect();
                                edits.push(
                                    PendingEdit::new(move |p| {
                                        for m in missing {
                                            p.add_entity(Entity::new(m.clone(), m, EntityKind::Compound))?;
                                        }
                                        p.add_reaction(rx)
                                    })
                                    .select(Sel::Reaction(id)),
                                );
                                self.forms.rxn_id.clear();
                                self.forms.rxn_eq.clear();
                            }
                        }
                    }
                }
            });
        });

        if let Some(s) = new_sel {
            self.sel = s;
        }
        if let Some(e) = errors.into_iter().next() {
            self.error(e);
        }
        self.pending.extend(edits);
    }

    // =================================================================== inspector

    pub fn right_panel(&mut self, ui: &mut Ui) {
        let mut edits: Vec<PendingEdit> = Vec::new();
        let mut new_sel: Option<Sel> = None;
        let sel = self.sel.clone();
        let p = &self.pathway;

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            match &sel {
                Sel::None => {
                    ui.heading("Inspector");
                    ui.label("Select an entity or reaction on the map or in the lists to edit it here.");
                    ui.add_space(8.0);
                    ui.label(RichText::new("Quick tips").strong());
                    ui.label("• Right-click on the map to add nodes or open actions");
                    ui.label("• Drag nodes to rearrange the layout");
                    ui.label("• Analysis tab: FBA, FVA, knock-out scans, path and network analyses");
                    ui.label("• Ctrl+Z / Ctrl+Y undo and redo every model change");
                }
                Sel::Entity(id) => match p.entity(id) {
                    None => {
                        ui.label("Entity no longer exists.");
                    }
                    Some(e) => entity_inspector(ui, p, e, &mut edits, &mut new_sel),
                },
                Sel::Reaction(id) => match p.reaction(id) {
                    None => {
                        ui.label("Reaction no longer exists.");
                    }
                    Some(r) => reaction_inspector(ui, p, r, &mut edits, &mut new_sel),
                },
            }
        });

        if let Some(s) = new_sel {
            self.sel = s;
        }
        self.pending.extend(edits);
    }
}

fn entity_inspector(ui: &mut Ui, p: &Pathway, e: &Entity, edits: &mut Vec<PendingEdit>, new_sel: &mut Option<Sel>) {
    let id = e.id.clone();
    ui.horizontal(|ui| {
        ui.heading("Entity");
        let (r, g, b, _) = kind_color(e.kind).to_tuple();
        ui.label(RichText::new(format!("{:?}", e.kind)).background_color(Color32::from_rgb(r, g, b)).color(Color32::BLACK));
    });
    ui.separator();

    let a = id.clone();
    live_text(ui, "ent_disp", &id, "Display name", e.display_name.as_deref().unwrap_or(""), edits, move |p, v| {
        if let Some(x) = p.entity_mut(&a) {
            x.display_name = (!v.is_empty()).then_some(v);
        }
    });
    let a = id.clone();
    live_text(ui, "ent_name", &id, "Name", &e.name, edits, move |p, v| {
        if let Some(x) = p.entity_mut(&a) {
            x.name = v;
        }
    });
    if let Some(new_id) = commit_text(ui, ui.make_persistent_id(("ent_rename", &id)), "Id", &id) {
        let (old, new) = (id.clone(), new_id.clone());
        edits.push(PendingEdit::new(move |p| p.rename_entity(&old, &new)).select(Sel::Entity(new_id)));
    }

    crate::style::editor(ui, &format!("e:{id}"), &e.extra, false, (kind_color(e.kind), crate::canvas::kind_stroke(e.kind)), edits);
    let a = id.clone();
    live_text(ui, "ent_syn", &id, "Synonyms", &e.synonyms.join("; "), edits, move |p, v| {
        if let Some(x) = p.entity_mut(&a) {
            x.synonyms = v.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
    });
    ui.horizontal(|ui| {
        ui.label("Kind");
        let mut kind = e.kind;
        egui::ComboBox::from_id_salt(("ent_kind", &id)).selected_text(format!("{kind:?}")).show_ui(ui, |ui| {
            for k in KINDS {
                ui.selectable_value(&mut kind, k, format!("{k:?}"));
            }
        });
        if kind != e.kind {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| {
                if let Some(x) = p.entity_mut(&a) {
                    x.kind = kind;
                }
                Ok(())
            }));
        }
    });

    ui.horizontal(|ui| {
        ui.label("Compartment");
        let mut comp = e.compartment.clone();
        egui::ComboBox::from_id_salt(("ent_comp", &id)).selected_text(comp.clone().unwrap_or_else(|| "—".into())).show_ui(ui, |ui| {
            ui.selectable_value(&mut comp, None, "—");
            for c in &p.compartments {
                ui.selectable_value(&mut comp, Some(c.id.clone()), id_suffix(if c.name.is_empty() { &c.id } else { &c.name }, &c.id));
            }
        });
        if comp != e.compartment {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.set_compartment(&a, comp.as_deref())));
        }
    });

    let mut boundary = e.boundary;
    if ui.checkbox(&mut boundary, "Boundary species (excluded from mass balance)").changed() {
        let a = id.clone();
        edits.push(PendingEdit::new(move |p| {
            if let Some(x) = p.entity_mut(&a) {
                x.boundary = boundary;
            }
            Ok(())
        }));
    }
    let a = id.clone();
    live_text(ui, "ent_formula", &id, "Formula", e.formula.as_deref().unwrap_or(""), edits, move |p, v| {
        if let Some(x) = p.entity_mut(&a) {
            x.formula = (!v.is_empty()).then_some(v);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Mass");
        let mut has = e.mass.is_some();
        let mut val = e.mass.unwrap_or(0.0);
        let c1 = ui.checkbox(&mut has, "").changed();
        let c2 = ui.add_enabled(has, DragValue::new(&mut val).speed(0.01)).changed();
        if c1 || c2 {
            let a = id.clone();
            edits.push(PendingEdit::keyed(Id::unique(("ent_mass", &id)), move |p| {
                if let Some(x) = p.entity_mut(&a) {
                    x.mass = has.then_some(val);
                }
                Ok(())
            }));
        }
    });
    ui.horizontal(|ui| {
        ui.label("Initial amount");
        let mut has = e.initial_amount.is_some();
        let mut val = e.initial_amount.unwrap_or(0.0);
        let c1 = ui.checkbox(&mut has, "").changed();
        let c2 = ui.add_enabled(has, DragValue::new(&mut val).speed(0.1)).changed();
        if c1 || c2 {
            let a = id.clone();
            edits.push(PendingEdit::keyed(Id::unique(("ent_amt", &id)), move |p| {
                if let Some(x) = p.entity_mut(&a) {
                    x.initial_amount = has.then_some(val);
                }
                Ok(())
            }));
        }
    });

    if !e.xrefs.is_empty() {
        egui::CollapsingHeader::new(format!("Cross references ({})", e.xrefs.len())).show(ui, |ui| {
            for x in &e.xrefs {
                ui.monospace(format!("{}: {}", x.db, x.id));
            }
        });
    }
    if let Some(s) = &e.sequence {
        let gc = pathwaykit::seq::gc_content(s);
        ui.weak(format!("Sequence: {} residues, GC {:.1} %", s.len(), gc * 100.0));
    }
    if !e.extra.is_empty() {
        egui::CollapsingHeader::new(format!("Format-specific data ({})", e.extra.len())).show(ui, |ui| {
            for (k, v) in &e.extra {
                ui.monospace(format!("{k} = {v}"));
            }
        });
    }

    ui.separator();
    ui.label(RichText::new("Participates in").strong());
    let mut any = false;
    for r in &p.reactions {
        let role = if r.reactants.iter().any(|s| s.entity == id) {
            Some("substrate")
        } else if r.products.iter().any(|s| s.entity == id) {
            Some("product")
        } else if r.modifiers.contains(&id) {
            Some("modifier")
        } else if reaction_genes(p, r).contains(&id) {
            Some("gene rule")
        } else {
            None
        };
        if let Some(role) = role {
            any = true;
            if ui.link(format!("{}  [{role}]", id_suffix(r.label(), &r.id))).clicked() {
                *new_sel = Some(Sel::Reaction(r.id.clone()));
            }
        }
    }
    if !any {
        ui.weak("no reactions");
    }
    let related: Vec<(&str, &str)> = p
        .relations
        .iter()
        .filter_map(|rel| if rel.from == id { Some((rel.to.as_str(), rel.kind.as_str())) } else if rel.to == id { Some((rel.from.as_str(), rel.kind.as_str())) } else { None })
        .collect();
    if !related.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new("Related entities").strong());
        for (other, kind) in related {
            if ui.link(format!("{other}  ({kind})")).clicked() {
                *new_sel = Some(Sel::Entity(other.to_string()));
            }
        }
    }

    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if e.kind == EntityKind::Gene && ui.button("Knock out gene").on_hover_text("Blocks every reaction that depends on this gene").clicked() {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.knockout_gene(&a).map(|_| ())).msg(format!("Gene {id} knocked out.")));
        }
        if e.kind == EntityKind::Gene {
            let n = dependent_reactions(p, &id).len();
            if ui.button(format!("🗑 Delete gene + {n} linked reaction(s)")).on_hover_text("Removes the gene and every reaction that uses it as modifier or in its gene rule").clicked() {
                let a = id.clone();
                edits.push(PendingEdit::new(move |p| delete_gene_with_reactions(p, &a)).select(Sel::None));
            }
            if ui.button("🗑 Delete gene only").on_hover_text("Keeps the reactions; gene rules still mention the id").clicked() {
                let a = id.clone();
                edits.push(PendingEdit::new(move |p| p.remove_entity(&a, false).map(|_| ())).select(Sel::None));
            }
        } else {
            if ui.button("🗑 Delete").on_hover_text("Fails if reactions still use this entity").clicked() {
                let a = id.clone();
                edits.push(PendingEdit::new(move |p| p.remove_entity(&a, false).map(|_| ())).select(Sel::None));
            }
            if ui.button("🗑 Delete with reactions").clicked() {
                let a = id.clone();
                edits.push(PendingEdit::new(move |p| p.remove_entity(&a, true).map(|_| ())).select(Sel::None));
            }
        }
    });
}

fn reaction_inspector(ui: &mut Ui, p: &Pathway, r: &Reaction, edits: &mut Vec<PendingEdit>, new_sel: &mut Option<Sel>) {
    let id = r.id.clone();
    ui.heading("Reaction");
    ui.separator();

    let a = id.clone();
    live_text(ui, "rxn_disp", &id, "Display name", r.display_name.as_deref().unwrap_or(""), edits, move |p, v| {
        if let Some(x) = p.reaction_mut(&a) {
            x.display_name = (!v.is_empty()).then_some(v);
        }
    });
    let a = id.clone();
    live_text(ui, "rxn_name", &id, "Name", &r.name, edits, move |p, v| {
        if let Some(x) = p.reaction_mut(&a) {
            x.name = v;
        }
    });
    if let Some(new_id) = commit_text(ui, ui.make_persistent_id(("rxn_rename", &id)), "Id", &id) {
        let (old, new) = (id.clone(), new_id.clone());
        edits.push(PendingEdit::new(move |p| p.rename_reaction(&old, &new)).select(Sel::Reaction(new_id)));
    }
    let a = id.clone();
    live_text(ui, "rxn_syn", &id, "Synonyms", &r.synonyms.join("; "), edits, move |p, v| {
        if let Some(x) = p.reaction_mut(&a) {
            x.synonyms = v.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        }
    });
    ui.monospace(equation(p, r));
    if !r.xrefs.is_empty() {
        egui::CollapsingHeader::new(format!("Cross references ({})", r.xrefs.len())).show(ui, |ui| {
            for x in &r.xrefs {
                ui.monospace(format!("{}: {}", x.db, x.id));
            }
        });
    }

    let mut rev = r.reversible;
    if ui.checkbox(&mut rev, "Reversible").changed() {
        let a = id.clone();
        edits.push(PendingEdit::new(move |p| p.set_reversible(&a, rev)));
    }

    crate::style::editor(ui, &format!("r:{id}"), &r.extra, true, (crate::canvas::reaction_color(), crate::canvas::reaction_stroke()), edits);
    ui.label(RichText::new("Flux bounds").strong());
    let lb_default = if r.reversible { -1000.0 } else { 0.0 };
    let lb = opt_bound(ui, "Lower", r.lower_bound, lb_default);
    let ub = opt_bound(ui, "Upper", r.upper_bound, 1000.0);
    if lb.is_some() || ub.is_some() {
        let (nl, nu) = (lb.unwrap_or(r.lower_bound), ub.unwrap_or(r.upper_bound));
        let a = id.clone();
        edits.push(PendingEdit::keyed(Id::unique(("rxn_bounds", &id)), move |p| p.set_bounds(&a, nl, nu)));
    }

    ui.horizontal(|ui| {
        ui.label("Objective coefficient");
        let mut obj = r.objective;
        if ui.add(DragValue::new(&mut obj).speed(0.1)).changed() {
            let a = id.clone();
            edits.push(PendingEdit::keyed(Id::unique(("rxn_obj", &id)), move |p| {
                if let Some(x) = p.reaction_mut(&a) {
                    x.objective = obj;
                }
                Ok(())
            }));
        }
        if ui.small_button("Only objective").on_hover_text("Make this the single objective reaction").clicked() {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.set_objective(&a)));
        }
    });

    let a = id.clone();
    live_text(ui, "rxn_gpr", &id, "Gene rule", r.gene_rule.as_deref().unwrap_or(""), edits, move |p, v| {
        if let Some(x) = p.reaction_mut(&a) {
            x.gene_rule = (!v.is_empty()).then_some(v);
        }
    });
    ui.weak("e.g. (g1 and g2) or g3");
    let rg = reaction_genes(p, r);
    if !rg.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label("Genes:");
            for g in rg {
                if ui.link(&g).clicked() {
                    *new_sel = Some(Sel::Entity(g));
                }
            }
        });
    }

    // ---- stoichiometry
    ui.separator();
    for (title, list, is_product) in [("Reactants", &r.reactants, false), ("Products", &r.products, true)] {
        ui.label(RichText::new(title).strong());
        if list.is_empty() {
            ui.weak("none (exchange reaction)");
        }
        for s in list.iter() {
            ui.horizontal(|ui| {
                if ui.link(&s.entity).clicked() {
                    *new_sel = Some(Sel::Entity(s.entity.clone()));
                }
                let mut c = s.stoichiometry;
                if ui.add(DragValue::new(&mut c).speed(0.1).range(0.0..=f64::MAX)).changed() {
                    let (a, e) = (id.clone(), s.entity.clone());
                    edits.push(PendingEdit::keyed(Id::unique(("rxn_st", &id, &s.entity, is_product)), move |p| p.set_stoichiometry(&a, &e, c, is_product)));
                }
                if ui.small_button("✕").on_hover_text("Remove participant").clicked() {
                    let (a, e) = (id.clone(), s.entity.clone());
                    edits.push(PendingEdit::new(move |p| p.set_stoichiometry(&a, &e, 0.0, is_product)));
                }
            });
        }
    }

    let st_id = ui.make_persistent_id(("add_part", &id));
    let mut st: AddPart = ui.data_mut(|d| d.get_temp::<AddPart>(st_id)).unwrap_or(AddPart { coef: 1.0, ..Default::default() });
    ui.horizontal(|ui| {
        entity_combo(ui, ("add_part_ent", &id), p, &mut st.entity);
        ui.add(DragValue::new(&mut st.coef).speed(0.1).range(0.0..=f64::MAX));
        ui.selectable_value(&mut st.product, false, "reactant");
        ui.selectable_value(&mut st.product, true, "product");
    });
    if ui.add_enabled(!st.entity.is_empty() && st.coef > 0.0, egui::Button::new("➕ Add participant")).clicked() {
        let (a, e, c, pr) = (id.clone(), st.entity.clone(), st.coef, st.product);
        edits.push(PendingEdit::new(move |p| p.set_stoichiometry(&a, &e, c, pr)));
    }

    // ---- modifiers
    ui.separator();
    ui.label(RichText::new("Modifiers (enzymes / regulators)").strong());
    for m in &r.modifiers {
        ui.horizontal(|ui| {
            if ui.link(m).clicked() {
                *new_sel = Some(Sel::Entity(m.clone()));
            }
            if ui.small_button("✕").clicked() {
                let (a, e) = (id.clone(), m.clone());
                edits.push(PendingEdit::new(move |p| p.remove_modifier(&a, &e)));
            }
        });
    }
    ui.horizontal(|ui| {
        entity_combo(ui, ("add_mod_ent", &id), p, &mut st.modifier);
        if ui.add_enabled(!st.modifier.is_empty(), egui::Button::new("Add modifier")).clicked() {
            let (a, e) = (id.clone(), st.modifier.clone());
            edits.push(PendingEdit::new(move |p| p.add_modifier(&a, &e)));
        }
    });
    ui.data_mut(|d| d.insert_temp(st_id, st));

    // ---- actions
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        if ui.button("⇄ Reverse").on_hover_text("Swap substrates and products").clicked() {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.reverse_reaction(&a)));
        }
        if ui.add_enabled(r.reversible, egui::Button::new("Split into fwd/rev")).clicked() {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.split_reversible(&a).map(|_| ())).select(Sel::None).msg(format!("Split {id} into {id}_fwd and {id}_rev.")));
        }
        if ui.button("⛔ Knock out").on_hover_text("Force both flux bounds to zero").clicked() {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.knockout_reaction(&a)));
        }
        if ui.button("🗑 Delete").clicked() {
            let a = id.clone();
            edits.push(PendingEdit::new(move |p| p.remove_reaction(&a).map(|_| ())).select(Sel::None));
        }
    });
}
