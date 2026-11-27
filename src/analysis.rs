//! Analysis tab: flux balance analysis, flux variability, knock-out scans, graph analyses and
//! stoichiometric matrix properties. Linear programs run on a background thread.

use crate::app::{App, PendingEdit, Sel};
use crate::layout::{ekey, rkey};
use crate::panels::equation;
use eframe::egui::{self, Color32, RichText, Ui};
use pathwaykit::fba::{self, FbaOptions, FbaResult};
use pathwaykit::graph;
use pathwaykit::stoich::StoichMatrix;
use pathwaykit::Pathway;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::mpsc::{channel, Receiver};

const BLUE: Color32 = Color32::from_rgb(70, 140, 235);
const ORANGE: Color32 = Color32::from_rgb(235, 140, 50);
const RED: Color32 = Color32::from_rgb(225, 80, 80);
const GREEN: Color32 = Color32::from_rgb(70, 170, 100);
const MAX_ROWS: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum ATab {
    #[default]
    Fba,
    Fva,
    Knockouts,
    Graph,
    Stoich,
    Modes,
}

pub struct FbaOut {
    pub res: FbaResult,
    /// Largest absolute entry of S·v (mass-balance residual).
    pub residual: f64,
    pub n_nonzero: usize,
}

pub struct KoScan {
    pub wt: f64,
    pub rows: BTreeMap<String, Option<f64>>,
}

pub struct StoichInfo {
    pub shape: (usize, usize),
    pub rank: usize,
    pub null_dim: usize,
    pub cons_dim: usize,
    pub species: Vec<String>,
    pub reactions: Vec<String>,
    pub dense: Option<Vec<Vec<f64>>>,
}

pub enum JobOut {
    Fba(Result<FbaOut, String>),
    Fva(Result<(f64, BTreeMap<String, (f64, f64)>), String>),
    RxnKo(Result<KoScan, String>),
    GeneKo(Result<KoScan, String>),
    Stoich(StoichInfo),
}

pub struct Job {
    pub label: &'static str,
    pub rx: Receiver<JobOut>,
}

#[derive(Clone, Copy, PartialEq)]
enum JobKind {
    Fba,
    Fva(f64),
    RxnKo,
    GeneKo,
    Stoich,
}

type PathResult = Option<Vec<(String, Option<String>)>>;

#[derive(Default)]
pub struct GraphState {
    pub from: String,
    pub to: String,
    pub ignore: String,
    pub seeds: String,
    pub path: Option<PathResult>,
    pub scope: Option<(BTreeSet<String>, BTreeSet<String>)>,
    pub dead: Option<(Vec<String>, Vec<String>)>,
    pub cycles: Option<Vec<Vec<String>>>,
    pub comps: Option<Vec<Vec<String>>>,
}

pub struct AnalysisState {
    pub tab: ATab,
    pub opts: FbaOptions,
    /// 0 = as defined in the model, 1 = maximise, 2 = minimise
    pub sense: usize,
    pub cap_enabled: bool,
    pub cap_value: f64,
    pub fba: Option<Result<FbaOut, String>>,
    pub fva: Option<Result<(f64, BTreeMap<String, (f64, f64)>), String>>,
    pub fva_fraction: f64,
    pub rko: Option<Result<KoScan, String>>,
    pub gko: Option<Result<KoScan, String>>,
    pub ko_threshold: f64,
    pub filter: String,
    pub nonzero_only: bool,
    pub variable_only: bool,
    pub graph: GraphState,
    pub stoich: Option<StoichInfo>,
    pub efm_opts: pathwaykit::efm::EfmOptions,
    pub efm: Option<Result<pathwaykit::efm::EfmResult, String>>,
    pub efm_rx: Option<Receiver<Result<pathwaykit::efm::EfmResult, String>>>,
    pub efm_sel: Option<usize>,
    pub efm_follow: bool,
    pub efm_filter: String,
    /// Only modes that consume / produce this species (net, over the boundary).
    pub efm_in: Option<String>,
    pub efm_out: Option<String>,
    /// Sort by yield (product per substrate), highest first.
    pub efm_sort_yield: bool,
    pub efm_cancelled: bool,
}

impl Default for AnalysisState {
    fn default() -> Self {
        AnalysisState {
            tab: ATab::Fba,
            opts: FbaOptions::default(),
            sense: 0,
            cap_enabled: false,
            cap_value: 100_000.0,
            fba: None,
            fva: None,
            fva_fraction: 1.0,
            rko: None,
            gko: None,
            ko_threshold: 0.5,
            filter: String::new(),
            nonzero_only: true,
            variable_only: false,
            graph: GraphState::default(),
            stoich: None,
            efm_opts: Default::default(),
            efm: None,
            efm_rx: None,
            efm_sel: None,
            efm_follow: true,
            efm_filter: String::new(),
            efm_in: None,
            efm_out: None,
            efm_sort_yield: true,
            efm_cancelled: false,
        }
    }
}

impl AnalysisState {
    pub fn has_results(&self) -> bool {
        self.fba.is_some() || self.fva.is_some() || self.rko.is_some() || self.gko.is_some() || self.stoich.is_some() || self.efm.is_some()
    }

    /// Collect the result of a running elementary-modes computation.
    pub fn poll_efm(&mut self) -> bool {
        let Some(rx) = &self.efm_rx else { return false };
        match rx.try_recv() {
            Ok(r) => {
                self.efm_rx = None;
                self.efm_sel = None;
                self.efm = Some(r);
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
            Err(_) => {
                self.efm_rx = None;
                self.efm = Some(Err("the computation thread terminated unexpectedly".into()));
                true
            }
        }
    }

    pub fn accept(&mut self, out: JobOut) {
        match out {
            JobOut::Fba(r) => self.fba = Some(r),
            JobOut::Fva(r) => self.fva = Some(r),
            JobOut::RxnKo(r) => self.rko = Some(r),
            JobOut::GeneKo(r) => self.gko = Some(r),
            JobOut::Stoich(s) => self.stoich = Some(s),
        }
    }

    fn solver_opts(&self) -> FbaOptions {
        let mut o = self.opts.clone();
        o.maximize = match self.sense {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        };
        o.bound_cap = self.cap_enabled.then_some(self.cap_value);
        o
    }
}

fn run_fba(p: &Pathway, o: &FbaOptions) -> Result<FbaOut, String> {
    let res = fba::fba(p, o).map_err(|e| e.to_string())?;
    let s = StoichMatrix::from_pathway(p);
    let flux: Vec<f64> = p.reactions.iter().map(|r| res.fluxes.get(&r.id).copied().unwrap_or(0.0)).collect();
    let mut rows = vec![0.0f64; s.species.len()];
    for (&val, (i, j)) in s.matrix.iter() {
        rows[i] += val * flux[j];
    }
    let residual = rows.iter().fold(0.0f64, |m, x| m.max(x.abs()));
    let n_nonzero = flux.iter().filter(|v| v.abs() > 1e-9).count();
    Ok(FbaOut { res, residual, n_nonzero })
}

fn run_scan(p: &Pathway, o: &FbaOptions, genes: bool) -> Result<KoScan, String> {
    let wt = fba::fba(p, o).map_err(|e| e.to_string())?.objective;
    let rows = if genes { fba::single_gene_knockouts(p, o) } else { fba::single_reaction_knockouts(p, o) }.map_err(|e| e.to_string())?;
    Ok(KoScan { wt, rows })
}

fn run_stoich(p: &Pathway) -> StoichInfo {
    let s = StoichMatrix::from_pathway(p);
    let shape = s.shape();
    let rank = s.rank();
    let null_dim = s.null_space().ncols();
    let cons_dim = s.conservation_relations().ncols();
    let dense = (shape.0 <= 40 && shape.1 <= 30 && shape.0 > 0 && shape.1 > 0).then(|| {
        let d = s.to_dense();
        (0..shape.0).map(|i| (0..shape.1).map(|j| d[(i, j)]).collect()).collect()
    });
    StoichInfo { shape, rank, null_dim, cons_dim, species: s.species.clone(), reactions: s.reactions.clone(), dense }
}

fn split_ids(s: &str) -> Vec<String> {
    s.split(|c: char| c == ',' || c == ';' || c.is_whitespace()).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect()
}

fn fmt_num(v: f64) -> String {
    if v.abs() < 1e-9 {
        "0".into()
    } else if v.abs() >= 1e5 || v.abs() < 1e-3 {
        format!("{v:.3e}")
    } else {
        format!("{v:.4}").trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

impl App {
    fn start_job(&mut self, kind: JobKind) {
        if self.job.is_some() {
            return;
        }
        let p = self.pathway.clone();
        let o = self.an.solver_opts();
        let (tx, rx) = channel();
        let label = match kind {
            JobKind::Fba => "flux balance analysis",
            JobKind::Fva(_) => "flux variability analysis",
            JobKind::RxnKo => "reaction knock-out scan",
            JobKind::GeneKo => "gene knock-out scan",
            JobKind::Stoich => "stoichiometric analysis",
        };
        std::thread::spawn(move || {
            let out = match kind {
                JobKind::Fba => JobOut::Fba(run_fba(&p, &o)),
                JobKind::Fva(frac) => JobOut::Fva(fba::fva(&p, &o, frac).map_err(|e| e.to_string()).and_then(|m| fba::fba(&p, &o).map(|r| (r.objective, m)).map_err(|e| e.to_string()))),
                JobKind::RxnKo => JobOut::RxnKo(run_scan(&p, &o, false)),
                JobKind::GeneKo => JobOut::GeneKo(run_scan(&p, &o, true)),
                JobKind::Stoich => JobOut::Stoich(run_stoich(&p)),
            };
            let _ = tx.send(out);
        });
        self.job = Some(Job { label, rx });
        self.info(format!("Running {label}…"));
    }

    pub fn analysis_ui(&mut self, ui: &mut Ui) {
        let mut start: Option<JobKind> = None;
        let mut new_sel: Option<Sel> = None;
        let mut new_hl: Option<HashSet<String>> = None;
        let mut show_flux: Option<std::collections::BTreeMap<String, f64>> = None;
        let mut edits: Vec<PendingEdit> = Vec::new();
        let busy = self.job.is_some();
        let sel = self.sel.clone();
        let p = &self.pathway;
        let an = &mut self.an;

        ui.horizontal(|ui| {
            for (t, name) in [
                (ATab::Fba, "Flux balance (FBA)"),
                (ATab::Fva, "Flux variability (FVA)"),
                (ATab::Knockouts, "Knock-outs"),
                (ATab::Graph, "Network / paths"),
                (ATab::Stoich, "Stoichiometry"),
                (ATab::Modes, "Elementary modes"),
            ] {
                ui.selectable_value(&mut an.tab, t, name);
            }
        });
        ui.separator();

        if matches!(an.tab, ATab::Fba | ATab::Fva | ATab::Knockouts) {
            solver_options(ui, an, p, &mut edits);
            ui.separator();
        }

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match an.tab {
            ATab::Fba => {
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("▶ Run FBA")).clicked() {
                        start = Some(JobKind::Fba);
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                match &an.fba {
                    None => {
                        ui.label("Maximises (or minimises) the objective subject to steady state S·v = 0 and the flux bounds of all reactions.");
                    }
                    Some(Err(e)) => {
                        ui.colored_label(RED, format!("FBA failed: {e}"));
                    }
                    Some(Ok(out)) => {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("Optimal objective value:");
                            ui.label(RichText::new(fmt_num(out.res.objective)).size(22.0).strong());
                        });
                        ui.label(format!("{} of {} reactions carry flux · mass-balance residual max|S·v| = {:.2e}", out.n_nonzero, out.res.fluxes.len(), out.residual));
                        ui.horizontal(|ui| {
                            if ui.button("Show fluxes on map").clicked() {
                                show_flux = Some(out.res.fluxes.clone());
                            }
                            ui.checkbox(&mut an.nonzero_only, "only reactions with flux");
                            ui.add(egui::TextEdit::singleline(&mut an.filter).hint_text("🔍 filter reactions").desired_width(160.0));
                        });
                        let f = an.filter.to_lowercase();
                        let mut rows: Vec<(&String, &f64)> = out
                            .res
                            .fluxes
                            .iter()
                            .filter(|(id, v)| (!an.nonzero_only || v.abs() > 1e-9) && (f.is_empty() || id.to_lowercase().contains(&f) || crate::panels::name_of(p, id).to_lowercase().contains(&f)))
                            .collect();
                        rows.sort_by(|a, b| b.1.abs().total_cmp(&a.1.abs()).then_with(|| a.0.cmp(b.0)));
                        let total = rows.len();
                        egui::Grid::new("fba_grid").striped(true).num_columns(4).show(ui, |ui| {
                            for h in ["Reaction", "Flux", "Bounds", "Equation"] {
                                ui.strong(h);
                            }
                            ui.end_row();
                            for (id, v) in rows.into_iter().take(MAX_ROWS) {
                                let Some(r) = p.reaction(id) else { continue };
                                if ui.link(crate::panels::name_of(p, id)).clicked() {
                                    new_sel = Some(Sel::Reaction(id.clone()));
                                }
                                ui.label(RichText::new(fmt_num(*v)).monospace().color(if *v > 0.0 { BLUE } else if *v < 0.0 { ORANGE } else { ui.visuals().weak_text_color() }));
                                let (lb, ub) = r.bounds(an.opts.default_bound);
                                ui.weak(format!("[{}, {}]", fmt_num(lb), fmt_num(ub)));
                                ui.monospace(equation(p, r));
                                ui.end_row();
                            }
                        });
                        if total > MAX_ROWS {
                            ui.weak(format!("… {} more rows — use the filter", total - MAX_ROWS));
                        }
                    }
                }
            }

            ATab::Fva => {
                ui.horizontal(|ui| {
                    ui.label("Fraction of optimum:");
                    ui.add(egui::DragValue::new(&mut an.fva_fraction).speed(0.01).range(0.0..=1.0));
                    if ui.add_enabled(!busy, egui::Button::new("▶ Run FVA")).clicked() {
                        start = Some(JobKind::Fva(an.fva_fraction));
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                match &an.fva {
                    None => {
                        ui.label("For every reaction: minimal and maximal flux while the objective stays at or above the given fraction of its optimum.");
                    }
                    Some(Err(e)) => {
                        ui.colored_label(RED, format!("FVA failed: {e}"));
                    }
                    Some(Ok((opt, map))) => {
                        let blocked = map.values().filter(|(lo, hi)| lo.abs() < 1e-9 && hi.abs() < 1e-9).count();
                        let fixed = map.values().filter(|(lo, hi)| (hi - lo).abs() < 1e-9 && hi.abs() >= 1e-9).count();
                        ui.label(format!("Optimum {} · {} reactions: {} blocked, {} fixed, {} variable", fmt_num(*opt), map.len(), blocked, fixed, map.len() - blocked - fixed));
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut an.variable_only, "only variable reactions");
                            ui.add(egui::TextEdit::singleline(&mut an.filter).hint_text("🔍 filter reactions").desired_width(160.0));
                            if ui.button("Highlight blocked on map").clicked() {
                                new_hl = Some(map.iter().filter(|(_, (lo, hi))| lo.abs() < 1e-9 && hi.abs() < 1e-9).map(|(id, _)| rkey(id)).collect());
                            }
                        });
                        let f = an.filter.to_lowercase();
                        let rows: Vec<(&String, &(f64, f64))> = map
                            .iter()
                            .filter(|(id, (lo, hi))| (!an.variable_only || (hi - lo).abs() > 1e-9) && (f.is_empty() || id.to_lowercase().contains(&f) || crate::panels::name_of(p, id).to_lowercase().contains(&f)))
                            .collect();
                        let total = rows.len();
                        egui::Grid::new("fva_grid").striped(true).num_columns(5).show(ui, |ui| {
                            for h in ["Reaction", "Min", "Max", "Range", "Class"] {
                                ui.strong(h);
                            }
                            ui.end_row();
                            for (id, (lo, hi)) in rows.into_iter().take(MAX_ROWS) {
                                if ui.link(crate::panels::name_of(p, id)).clicked() {
                                    new_sel = Some(Sel::Reaction(id.clone()));
                                }
                                ui.monospace(fmt_num(*lo));
                                ui.monospace(fmt_num(*hi));
                                ui.monospace(fmt_num(hi - lo));
                                if lo.abs() < 1e-9 && hi.abs() < 1e-9 {
                                    ui.colored_label(RED, "blocked");
                                } else if (hi - lo).abs() < 1e-9 {
                                    ui.colored_label(ORANGE, "fixed");
                                } else {
                                    ui.colored_label(GREEN, "variable");
                                }
                                ui.end_row();
                            }
                        });
                        if total > MAX_ROWS {
                            ui.weak(format!("… {} more rows — use the filter", total - MAX_ROWS));
                        }
                    }
                }
            }

            ATab::Knockouts => {
                ui.horizontal(|ui| {
                    ui.label("Essential if objective drops below");
                    ui.add(egui::DragValue::new(&mut an.ko_threshold).speed(0.01).range(0.0..=1.0));
                    ui.label("× wild type");
                });
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("▶ Single reaction knock-outs")).clicked() {
                        start = Some(JobKind::RxnKo);
                    }
                    if ui.add_enabled(!busy, egui::Button::new("▶ Single gene knock-outs")).clicked() {
                        start = Some(JobKind::GeneKo);
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                ui.weak("Every reaction (or gene) is blocked in turn and FBA is re-solved. Gene knock-outs evaluate the gene-protein-reaction rules.");
                for (title, scan, genes) in [("Reaction knock-outs", &an.rko, false), ("Gene knock-outs", &an.gko, true)] {
                    let Some(res) = scan else { continue };
                    ui.add_space(8.0);
                    ui.heading(title);
                    match res {
                        Err(e) => {
                            ui.colored_label(RED, format!("failed: {e}"));
                        }
                        Ok(scan) => {
                            let thr = an.ko_threshold * scan.wt.abs();
                            let essential: Vec<&String> = scan.rows.iter().filter(|(_, v)| v.is_none_or(|x| x.abs() < thr)).map(|(k, _)| k).collect();
                            ui.horizontal(|ui| {
                                ui.label(format!("Wild-type objective {} · {} of {} are essential", fmt_num(scan.wt), essential.len(), scan.rows.len()));
                                if ui.button("Highlight essential on map").clicked() {
                                    new_hl = Some(essential.iter().map(|id| if genes { ekey(id) } else { rkey(id) }).collect());
                                }
                            });
                            let mut rows: Vec<(&String, &Option<f64>)> = scan.rows.iter().collect();
                            rows.sort_by(|a, b| a.1.unwrap_or(f64::NEG_INFINITY).total_cmp(&b.1.unwrap_or(f64::NEG_INFINITY)).then_with(|| a.0.cmp(b.0)));
                            let total = rows.len();
                            egui::Grid::new(format!("ko_grid_{genes}")).striped(true).num_columns(4).show(ui, |ui| {
                                for h in [if genes { "Gene" } else { "Reaction" }, "Objective", "% of WT", "Effect"] {
                                    ui.strong(h);
                                }
                                ui.end_row();
                                for (id, v) in rows.into_iter().take(MAX_ROWS) {
                                    if ui.link(crate::panels::name_of(p, id)).clicked() {
                                        new_sel = Some(if genes { Sel::Entity(id.clone()) } else { Sel::Reaction(id.clone()) });
                                    }
                                    match v {
                                        None => {
                                            ui.monospace("infeasible");
                                            ui.monospace("—");
                                            ui.colored_label(RED, "lethal");
                                        }
                                        Some(x) => {
                                            ui.monospace(fmt_num(*x));
                                            let pct = if scan.wt.abs() > 1e-12 { 100.0 * x / scan.wt } else { 0.0 };
                                            ui.monospace(format!("{pct:.1} %"));
                                            if x.abs() < thr {
                                                ui.colored_label(RED, "essential");
                                            } else if pct < 99.0 {
                                                ui.colored_label(ORANGE, "reduced");
                                            } else {
                                                ui.colored_label(GREEN, "neutral");
                                            }
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                            if total > MAX_ROWS {
                                ui.weak(format!("… {} more rows", total - MAX_ROWS));
                            }
                        }
                    }
                }
            }

            ATab::Graph => graph_ui(ui, an, p, &sel, &mut new_hl, &mut new_sel),

            ATab::Modes => modes_ui(ui, an, p, &mut show_flux, &mut new_hl),

            ATab::Stoich => {
                ui.horizontal(|ui| {
                    if ui.add_enabled(!busy, egui::Button::new("▶ Analyse stoichiometric matrix")).clicked() {
                        start = Some(JobKind::Stoich);
                    }
                    if busy {
                        ui.spinner();
                    }
                });
                ui.weak("Builds S (rows = non-boundary species, columns = reactions; products positive, reactants negative).");
                if let Some(s) = &an.stoich {
                    ui.add_space(6.0);
                    egui::Grid::new("stoich_summary").num_columns(2).show(ui, |ui| {
                        ui.label("Matrix size (species × reactions)");
                        ui.monospace(format!("{} × {}", s.shape.0, s.shape.1));
                        ui.end_row();
                        ui.label("Rank");
                        ui.monospace(s.rank.to_string());
                        ui.end_row();
                        ui.label("Steady-state flux modes (null space of S)");
                        ui.monospace(s.null_dim.to_string());
                        ui.end_row();
                        ui.label("Conservation relations (left null space)");
                        ui.monospace(s.cons_dim.to_string());
                        ui.end_row();
                    });
                    if let Some(d) = &s.dense {
                        ui.add_space(8.0);
                        ui.label(RichText::new("Stoichiometric matrix").strong());
                        egui::ScrollArea::horizontal().id_salt("S_scroll").show(ui, |ui| {
                            egui::Grid::new("S_grid").spacing([8.0, 2.0]).show(ui, |ui| {
                                ui.label("");
                                for r in &s.reactions {
                                    ui.strong(crate::panels::short_name_of(p, r));
                                }
                                ui.end_row();
                                for (i, row) in d.iter().enumerate() {
                                    ui.strong(crate::panels::short_name_of(p, &s.species[i]));
                                    for v in row {
                                        if v.abs() < 1e-12 {
                                            ui.weak("·");
                                        } else {
                                            ui.label(RichText::new(fmt_num(*v)).monospace().color(if *v > 0.0 { BLUE } else { ORANGE }));
                                        }
                                    }
                                    ui.end_row();
                                }
                            });
                        });
                    } else {
                        ui.weak("(matrix too large to display; use File → Save to export it via a model format)");
                    }
                }
            }
        });

        if let Some(s) = new_sel {
            self.sel = s;
            self.tab = crate::app::Tab::Map;
        }
        if let Some(h) = new_hl {
            let n = h.len();
            self.highlight = h;
            self.info(format!("Highlighted {n} node(s) on the map."));
        }
        if let Some(f) = show_flux {
            self.flux = Some(f);
            self.show_flux = true;
            self.info("Flux overlay enabled — switch to the Map tab.");
        }
        self.pending.extend(edits);
        if let Some(k) = start {
            self.start_job(k);
        }
    }
}

fn solver_options(ui: &mut Ui, an: &mut AnalysisState, p: &Pathway, edits: &mut Vec<PendingEdit>) {
    egui::CollapsingHeader::new("Objective & solver options").default_open(true).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label("Objective:");
            let obj: Vec<&str> = p.reactions.iter().filter(|r| r.objective != 0.0).map(|r| r.id.as_str()).collect();
            let shown = if obj.is_empty() { "none — choose a reaction".to_string() } else { obj.iter().map(|i| crate::panels::name_of(p, i)).collect::<Vec<_>>().join(", ") };
            egui::ComboBox::from_id_salt("objective_combo").selected_text(shown).show_ui(ui, |ui| {
                egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                    for r in &p.reactions {
                        let is = r.objective != 0.0;
                        if ui.selectable_label(is, crate::panels::id_suffix(r.label(), &r.id)).clicked() && !is {
                            let id = r.id.clone();
                            edits.push(PendingEdit::new(move |p| p.set_objective(&id)));
                        }
                    }
                });
            });
            egui::ComboBox::from_id_salt("sense_combo")
                .selected_text(["sense from model", "maximise", "minimise"][an.sense])
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut an.sense, 0, "sense from model");
                    ui.selectable_value(&mut an.sense, 1, "maximise");
                    ui.selectable_value(&mut an.sense, 2, "minimise");
                });
        });
        ui.horizontal(|ui| {
            ui.label("Default bound for unbounded fluxes:");
            ui.add(egui::DragValue::new(&mut an.opts.default_bound).speed(10.0).range(0.0..=1e9));
            ui.checkbox(&mut an.cap_enabled, "clamp all bounds to ±");
            ui.add_enabled(an.cap_enabled, egui::DragValue::new(&mut an.cap_value).speed(1000.0).range(1.0..=1e12));
        });
    });
}

fn path_text(p: &Pathway, path: &[(String, Option<String>)]) -> String {
    let mut s = String::new();
    for (e, via) in path {
        if let Some(r) = via {
            s.push_str(&format!("  —[{}]→  ", crate::panels::short_name_of(p, r)));
        }
        s.push_str(&crate::panels::short_name_of(p, e));
    }
    s
}

fn id_list(ui: &mut Ui, p: &Pathway, title: &str, ids: &[String]) {
    egui::CollapsingHeader::new(format!("{title} ({})", ids.len())).id_salt(title).show(ui, |ui| {
        if ids.is_empty() {
            ui.weak("none");
        } else {
            ui.label(ids.iter().map(|i| crate::panels::name_of(p, i)).collect::<Vec<_>>().join(", "));
        }
    });
}

fn graph_ui(ui: &mut Ui, an: &mut AnalysisState, p: &Pathway, sel: &Sel, new_hl: &mut Option<HashSet<String>>, new_sel: &mut Option<Sel>) {
    let selected_entity = match sel {
        Sel::Entity(id) => Some(id.clone()),
        _ => None,
    };
    let g = &mut an.graph;

    ui.label(RichText::new("Ignore (currency metabolites such as ATP, H2O, NADH — comma separated)").strong());
    ui.add(egui::TextEdit::singleline(&mut g.ignore).hint_text("e.g. ATP, ADP, H2O").desired_width(f32::INFINITY));
    let ignore = split_ids(&g.ignore);

    ui.add_space(8.0);
    ui.group(|ui| {
        ui.label(RichText::new("Shortest path (fewest reactions)").strong());
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut g.from).hint_text("from entity id").desired_width(130.0));
            if ui.small_button("← selected").clicked() {
                if let Some(s) = &selected_entity {
                    g.from = s.clone();
                }
            }
            ui.label("→");
            ui.add(egui::TextEdit::singleline(&mut g.to).hint_text("to entity id").desired_width(130.0));
            if ui.small_button("← selected").clicked() {
                if let Some(s) = &selected_entity {
                    g.to = s.clone();
                }
            }
        });
        if ui.button("Find path").clicked() {
            let ign: Vec<&str> = ignore.iter().map(String::as_str).collect();
            let res = graph::shortest_path(p, g.from.trim(), g.to.trim(), &ign);
            if let Some(path) = &res {
                let mut hl = HashSet::new();
                for (e, via) in path {
                    hl.insert(ekey(e));
                    if let Some(r) = via {
                        hl.insert(rkey(r));
                    }
                }
                *new_hl = Some(hl);
            }
            g.path = Some(res);
        }
        match &g.path {
            None => {}
            Some(None) => {
                ui.colored_label(ORANGE, "No path found (check the ids, reversibility, or the ignore list).");
            }
            Some(Some(path)) => {
                ui.label(format!("{} reaction(s):", path.len().saturating_sub(1)));
                ui.monospace(path_text(p, path));
            }
        }
    });

    ui.add_space(8.0);
    ui.group(|ui| {
        ui.label(RichText::new("Network expansion (scope)").strong());
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut g.seeds).hint_text("seed entity ids, comma separated").desired_width(260.0));
            if ui.small_button("+ selected").clicked() {
                if let Some(s) = &selected_entity {
                    if !g.seeds.is_empty() {
                        g.seeds.push_str(", ");
                    }
                    g.seeds.push_str(s);
                }
            }
            if ui.small_button("seed with sources").on_hover_text("Entities that are produced but never consumed, plus products of exchange reactions").clicked() {
                let mut v: Vec<String> = p.reactions.iter().filter(|r| r.reactants.is_empty()).flat_map(|r| r.products.iter().map(|s| s.entity.clone())).collect();
                v.sort();
                v.dedup();
                g.seeds = v.join(", ");
            }
        });
        if ui.button("Compute scope").clicked() {
            let seeds = split_ids(&g.seeds);
            let refs: Vec<&str> = seeds.iter().map(String::as_str).collect();
            let (ents, rxns) = graph::scope(p, &refs);
            let mut hl: HashSet<String> = ents.iter().map(|e| ekey(e)).collect();
            hl.extend(rxns.iter().map(|r| rkey(r)));
            *new_hl = Some(hl);
            g.scope = Some((ents, rxns));
        }
        if let Some((ents, rxns)) = &g.scope {
            let unreachable: Vec<String> = p.entities.iter().filter(|e| !ents.contains(&e.id) && e.kind == pathwaykit::EntityKind::Compound).map(|e| e.id.clone()).collect();
            ui.label(format!("{} entities reachable, {} reactions can fire, {} compounds unreachable", ents.len(), rxns.len(), unreachable.len()));
            id_list(ui, p, "Unreachable compounds", &unreachable);
            let not_fired: Vec<String> = p.reactions.iter().filter(|r| !rxns.contains(&r.id)).map(|r| r.id.clone()).collect();
            id_list(ui, p, "Reactions that cannot fire", &not_fired);
        }
    });

    ui.add_space(8.0);
    ui.group(|ui| {
        ui.label(RichText::new("Topology").strong());
        ui.horizontal_wrapped(|ui| {
            if ui.button("Dead-end metabolites").clicked() {
                let d = graph::dead_ends(p);
                *new_hl = Some(d.0.iter().chain(&d.1).map(|e| ekey(e)).collect());
                g.dead = Some(d);
            }
            if ui.button("Cycles").clicked() {
                let ign: Vec<&str> = ignore.iter().map(String::as_str).collect();
                let c = graph::cycles(p, &ign);
                *new_hl = Some(c.iter().flatten().map(|e| ekey(e)).collect());
                g.cycles = Some(c);
            }
            if ui.button("Connected components").clicked() {
                g.comps = Some(graph::connected_components(p));
            }
        });
        if let Some((produced, consumed)) = &g.dead {
            id_list(ui, p, "Only produced (no consumer)", produced);
            id_list(ui, p, "Only consumed (no producer)", consumed);
        }
        if let Some(cycles) = &g.cycles {
            egui::CollapsingHeader::new(format!("Cycles ({})", cycles.len())).show(ui, |ui| {
                if cycles.is_empty() {
                    ui.weak("no cycles in the species graph");
                }
                for c in cycles {
                    ui.monospace(c.iter().map(|i| crate::panels::short_name_of(p, i)).collect::<Vec<_>>().join(", "));
                }
            });
        }
        if let Some(comps) = &g.comps {
            egui::CollapsingHeader::new(format!("Connected components ({})", comps.len())).show(ui, |ui| {
                for (i, c) in comps.iter().enumerate().take(50) {
                    ui.horizontal(|ui| {
                        ui.label(format!("#{} — {} entities", i + 1, c.len()));
                        if ui.small_button("highlight").clicked() {
                            *new_hl = Some(c.iter().map(|e| ekey(e)).collect());
                        }
                    });
                }
            });
        }
    });
    let _ = new_sel;
}


fn modes_ui(ui: &mut Ui, an: &mut AnalysisState, p: &Pathway, show_flux: &mut Option<BTreeMap<String, f64>>, new_hl: &mut Option<HashSet<String>>) {
    let running = an.efm_rx.is_some();
    ui.horizontal_wrapped(|ui| {
        if ui.add_enabled(!running, egui::Button::new("▶ Compute elementary modes")).clicked() {
            let (tx, rx) = std::sync::mpsc::channel();
            let (pw, o) = (p.clone(), an.efm_opts.clone());
            std::thread::spawn(move || {
                let _ = tx.send(pathwaykit::efm::compute(&pw, &o));
            });
            an.efm_rx = Some(rx);
            an.efm = None;
            an.efm_sel = None;
            an.efm_cancelled = false;
            an.efm_in = None;
            an.efm_out = None;
        }
        if running {
            ui.spinner();
            ui.label("computing…");
            if ui.button("■ Cancel").on_hover_text("The result is discarded. The background calculation itself ends at the latest at the time limit.").clicked() {
                an.efm_rx = None;
                an.efm_cancelled = true;
            }
        } else if an.efm_cancelled && an.efm.is_none() {
            ui.weak("cancelled");
        }
        ui.label("max. modes");
        ui.add(egui::DragValue::new(&mut an.efm_opts.max_modes).speed(1000.0).range(100..=5_000_000));
        ui.label("time limit (s)");
        ui.add(egui::DragValue::new(&mut an.efm_opts.max_seconds).speed(1.0).range(1.0..=3600.0));
    });
    ui.weak("Minimal steady-state flux patterns (Metatool-style). Boundary species are not balanced, reactions with bounds 0/0 are left out, direction follows the bounds / reversibility.");
    let Some(res) = &an.efm else { return };
    let res = match res {
        Ok(r) => r,
        Err(e) => {
            ui.colored_label(RED, e);
            return;
        }
    };
    ui.separator();
    ui.label(format!("{} elementary modes · {} reactions · {} balanced species · {} irreversible columns · {:.2} s", res.modes.len(), res.reactions.len(), res.n_internal, res.n_columns, res.seconds));
    let before = an.efm_sel;
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut an.efm_filter).hint_text("🔍 only modes using reaction…").desired_width(190.0));
        ui.checkbox(&mut an.efm_follow, "show selected mode on the map");
        if ui.button("Save modes as CSV…").clicked() {
            if let Some(path) = rfd::FileDialog::new().set_file_name("elementary_modes.csv").add_filter("CSV", &["csv"]).save_file() {
                let mut s = String::from("reaction");
                for i in 0..res.modes.len() {
                    s.push_str(&format!(",EM{}", i + 1));
                }
                s.push('\n');
                for (j, r) in res.reactions.iter().enumerate() {
                    s.push_str(&format!("\"{}\"", r.replace('"', "\"\"")));
                    for m in &res.modes {
                        s.push_str(&format!(",{}", fmt_num(m[j])));
                    }
                    s.push('\n');
                }
                let _ = std::fs::write(path, s);
            }
        }
    });
    let f = an.efm_filter.trim().to_lowercase();
    let name = |id: &str| crate::panels::short_name_of(p, id);
    // species at the boundary, for the input / output filter and the yield
    let mut species: Vec<String> = res.overall.iter().flat_map(|o| o.iter().map(|(m, _)| m.clone())).collect::<HashSet<_>>().into_iter().collect();
    species.sort_by_key(|m| name(m).to_lowercase());
    let net = |i: usize, m: &str| -> f64 { res.overall[i].iter().find(|(x, _)| x == m).map(|(_, c)| *c).unwrap_or(0.0) };
    ui.horizontal_wrapped(|ui| {
        for (label, sel, sign) in [("substrate (consumed)", &mut an.efm_in, -1.0), ("product (formed)", &mut an.efm_out, 1.0)] {
            let _ = sign;
            egui::ComboBox::from_label(label).selected_text(sel.as_deref().map(&name).unwrap_or_else(|| "any".into())).show_ui(ui, |ui| {
                ui.selectable_value(sel, None, "any");
                for m in &species {
                    ui.selectable_value(sel, Some(m.clone()), name(m));
                }
            });
        }
        if an.efm_in.is_some() && an.efm_out.is_some() {
            ui.checkbox(&mut an.efm_sort_yield, "sort by yield");
        }
    });
    let yield_of = |i: usize| -> Option<f64> {
        let (s, o) = (an.efm_in.as_deref()?, an.efm_out.as_deref()?);
        let (cs, co) = (net(i, s), net(i, o));
        (cs < 0.0 && co > 0.0).then(|| co / -cs)
    };
    let mut shown: Vec<usize> = (0..res.modes.len())
        .filter(|&i| f.is_empty() || res.reactions.iter().enumerate().any(|(j, r)| res.modes[i][j] != 0.0 && (r.to_lowercase().contains(&f) || crate::panels::name_of(p, r).to_lowercase().contains(&f))))
        .filter(|&i| an.efm_in.as_deref().is_none_or(|m| net(i, m) < 0.0))
        .filter(|&i| an.efm_out.as_deref().is_none_or(|m| net(i, m) > 0.0))
        .collect();
    let by_yield = an.efm_in.is_some() && an.efm_out.is_some();
    if by_yield && an.efm_sort_yield {
        shown.sort_by(|a, b| yield_of(*b).partial_cmp(&yield_of(*a)).unwrap_or(std::cmp::Ordering::Equal));
    }
    let best = shown.iter().filter_map(|i| yield_of(*i)).fold(0.0f64, f64::max);
    ui.label(if by_yield && best > 0.0 { format!("{} shown · best yield {} {} per {}", shown.len(), fmt_num(best), name(an.efm_out.as_deref().unwrap_or("")), name(an.efm_in.as_deref().unwrap_or(""))) } else { format!("{} shown", shown.len()) });
    let name = |id: &str| crate::panels::short_name_of(p, id);
    let overall = |i: usize| -> String {
        let (mut l, mut r) = (Vec::new(), Vec::new());
        for (m, c) in &res.overall[i] {
            let t = if (c.abs() - 1.0).abs() < 1e-9 { name(m) } else { format!("{} {}", fmt_num(c.abs()), name(m)) };
            if *c < 0.0 { l.push(t) } else { r.push(t) }
        }
        format!("{} → {}", l.join(" + "), r.join(" + "))
    };
    egui::ScrollArea::vertical().id_salt("efm_rows").max_height(ui.available_height() * 0.55).show_rows(ui, 18.0, shown.len(), |ui, range| {
        for k in range {
            let i = shown[k];
            let size = res.modes[i].iter().filter(|x| **x != 0.0).count();
            let sel = an.efm_sel == Some(i);
            let y = yield_of(i).map(|y| format!("  yield {}", fmt_num(y))).unwrap_or_default();
            if ui.selectable_label(sel, format!("EM{:<5} {:>3} rx{}   {}", i + 1, size, y, overall(i))).clicked() {
                an.efm_sel = Some(i);
            }
        }
    });
    if let Some(i) = an.efm_sel.filter(|i| *i < res.modes.len()) {
        ui.separator();
        ui.label(RichText::new(format!("Mode EM{}", i + 1)).strong());
        ui.label(overall(i));
        let mut flux = BTreeMap::new();
        egui::Grid::new("efm_detail").striped(true).show(ui, |ui| {
            for (j, r) in res.reactions.iter().enumerate() {
                let v = res.modes[i][j];
                if v != 0.0 {
                    flux.insert(r.clone(), v);
                    ui.label(name(r));
                    ui.label(RichText::new(fmt_num(v)).monospace().color(if v > 0.0 { BLUE } else { ORANGE }));
                    ui.end_row();
                }
            }
        });
        if ui.button("Show on map").clicked() || (an.efm_follow && before != an.efm_sel) {
            let ids: HashSet<String> = flux.keys().map(|r| format!("r:{r}")).collect();
            *new_hl = Some(ids);
            *show_flux = Some(flux);
        }
    }
}
