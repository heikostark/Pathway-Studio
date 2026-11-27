//! Features built on the newer pathwaykit API: pathway metadata editor, KEGG name resolution from
//! flat files (given by path), graph export (GraphML / GML) and gzip support.

use crate::app::{App, PendingEdit};
use eframe::egui::{self, Id, TextEdit, Ui};
use pathwaykit::{self as pk, Comment, GraphKind, GraphOptions, KeggDb, Pathway, ResolveOptions, ResolveReport};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};

fn opt(v: String) -> Option<String> {
    let t = v.trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn live_multiline<F>(ui: &mut Ui, salt: &str, label: &str, current: &str, rows: usize, edits: &mut Vec<PendingEdit>, apply: F)
where
    F: FnOnce(&mut Pathway, String) + 'static,
{
    ui.label(label);
    let mut v = current.to_owned();
    if ui.add(TextEdit::multiline(&mut v).desired_rows(rows).desired_width(f32::INFINITY)).changed() {
        edits.push(PendingEdit::keyed(Id::unique(("meta", salt)), move |p| {
            apply(p, v);
            Ok(())
        }));
    }
}

/// Editor for `Pathway::meta` (description, version, dates, authors, licence, links, xrefs, comments).
pub fn metadata_editor(ui: &mut Ui, p: &Pathway, edits: &mut Vec<PendingEdit>) {
    use crate::panels::live_text;
    let m = &p.meta;
    let k = "meta";
    live_multiline(ui, "desc", "Description", m.description.as_deref().unwrap_or(""), 4, edits, |p, v| p.meta.description = opt(v));
    live_text(ui, "m_version", k, "Version", m.version.as_deref().unwrap_or(""), edits, |p, v| p.meta.version = opt(v));
    live_text(ui, "m_created", k, "Created", m.created.as_deref().unwrap_or(""), edits, |p, v| p.meta.created = opt(v));
    live_text(ui, "m_modified", k, "Modified", m.last_modified.as_deref().unwrap_or(""), edits, |p, v| p.meta.last_modified = opt(v));
    live_multiline(ui, "authors", "Authors (one per line)", &m.authors.join("\n"), 2, edits, |p, v| {
        p.meta.authors = v.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    });
    live_text(ui, "m_maint", k, "Maintainer", m.maintainer.as_deref().unwrap_or(""), edits, |p, v| p.meta.maintainer = opt(v));
    live_text(ui, "m_mail", k, "E-mail", m.email.as_deref().unwrap_or(""), edits, |p, v| p.meta.email = opt(v));
    live_text(ui, "m_lic", k, "License", m.license.as_deref().unwrap_or(""), edits, |p, v| p.meta.license = opt(v));
    live_text(ui, "m_src", k, "Data source", m.data_source.as_deref().unwrap_or(""), edits, |p, v| p.meta.data_source = opt(v));
    live_text(ui, "m_link", k, "Link", m.link.as_deref().unwrap_or(""), edits, |p, v| p.meta.link = opt(v));
    live_text(ui, "m_img", k, "Image", m.image.as_deref().unwrap_or(""), edits, |p, v| p.meta.image = opt(v));

    if !m.xrefs.is_empty() {
        egui::CollapsingHeader::new(format!("Pathway cross references ({})", m.xrefs.len())).show(ui, |ui| {
            for x in &m.xrefs {
                ui.monospace(format!("{}: {}", x.db, x.id));
            }
        });
    }
    egui::CollapsingHeader::new(format!("Comments ({})", m.comments.len())).show(ui, |ui| {
        for (i, c) in m.comments.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.weak(if c.source.is_empty() { "comment" } else { c.source.as_str() });
                if ui.small_button("🗑").on_hover_text("Remove comment").clicked() {
                    edits.push(PendingEdit::new(move |p| {
                        if i < p.meta.comments.len() {
                            p.meta.comments.remove(i);
                        }
                        Ok(())
                    }));
                }
            });
            live_multiline(ui, &format!("cm{i}"), "", &c.text, 2, edits, move |p, v| {
                if let Some(c) = p.meta.comments.get_mut(i) {
                    c.text = v;
                }
            });
        }
        if ui.button("＋ Add comment").clicked() {
            edits.push(PendingEdit::new(|p| {
                p.meta.comments.push(Comment { source: String::new(), text: String::new() });
                Ok(())
            }));
        }
    });
}

// ---------------------------------------------------------------------------------------------
// name resolution

pub struct ResolveState {
    pub open: bool,
    /// One or more paths (files or folders) separated by `;`.
    pub path_text: String,
    pub db: Option<Arc<KeggDb>>,
    pub db_info: String,
    pub loading: Option<Receiver<Result<(KeggDb, String), String>>>,
    pub overwrite: bool,
    pub add_details: bool,
    pub apply_stoichiometry: bool,
    pub labels_from_graphics: bool,
    /// Resolve automatically every time a file is opened (while a database is loaded).
    pub auto: bool,
    pub report: Arc<Mutex<Option<ResolveReport>>>,
}

impl Default for ResolveState {
    fn default() -> Self {
        let d = ResolveOptions::default();
        ResolveState {
            open: false,
            path_text: String::new(),
            db: None,
            db_info: String::new(),
            loading: None,
            overwrite: d.overwrite,
            add_details: d.add_details,
            apply_stoichiometry: d.apply_stoichiometry,
            labels_from_graphics: d.labels_from_graphics,
            auto: false,
            report: Arc::new(Mutex::new(None)),
        }
    }
}

impl ResolveState {
    pub fn options(&self) -> ResolveOptions {
        ResolveOptions {
            overwrite: self.overwrite,
            add_details: self.add_details,
            apply_stoichiometry: self.apply_stoichiometry,
            labels_from_graphics: self.labels_from_graphics,
        }
    }
}

/// Expand a path list: files stay, folders contribute their regular files (sorted).
pub fn expand_paths(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for part in text.split(';') {
        let t = part.trim().trim_matches('"');
        if t.is_empty() {
            continue;
        }
        let path = if let Some(rest) = t.strip_prefix("~/") {
            std::env::var_os("HOME").map(|h| Path::new(&h).join(rest)).unwrap_or_else(|| PathBuf::from(t))
        } else {
            PathBuf::from(t)
        };
        if path.is_dir() {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&path)
                .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.'))).collect())
                .unwrap_or_default();
            files.sort();
            out.extend(files);
        } else {
            out.push(path);
        }
    }
    out
}

/// Load KEGG flat files (plain or gzip). Returns the database and a per-file summary.
pub fn load_db(paths: &[PathBuf]) -> Result<(KeggDb, String), String> {
    if paths.is_empty() {
        return Err("no path given".into());
    }
    let mut db = KeggDb::new();
    let mut lines = Vec::new();
    let mut failed = 0;
    for p in paths {
        match db.load_file(p) {
            Ok(n) => lines.push(format!("{}: {n} records", p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default())),
            Err(e) => {
                failed += 1;
                lines.push(format!("{}: skipped ({e})", p.display()));
            }
        }
    }
    if db.is_empty() {
        return Err(format!("no KEGG records found ({})", lines.join("; ")));
    }
    if failed > 0 {
        lines.push(format!("{failed} file(s) skipped"));
    }
    Ok((db, lines.join("\n")))
}

impl App {
    pub fn start_db_load(&mut self) {
        let paths = expand_paths(&self.resolve.path_text);
        let (tx, rx) = mpsc::channel();
        self.resolve.loading = Some(rx);
        self.resolve.db_info = format!("Loading {} file(s)…", paths.len());
        std::thread::spawn(move || {
            let _ = tx.send(load_db(&paths));
        });
    }

    /// Queue the name resolution of the current pathway (an undoable edit).
    pub fn queue_resolve(&mut self) {
        let Some(db) = self.resolve.db.clone() else {
            self.error("Load KEGG flat files first (Tools ▸ Resolve names…).");
            return;
        };
        let opts = self.resolve.options();
        let slot = self.resolve.report.clone();
        self.pending.push(
            PendingEdit::new(move |p| {
                let r = p.resolve_kegg_names(&db, &opts);
                *slot.lock().unwrap() = Some(r);
                Ok(())
            })
            .msg("Resolved names from the KEGG flat files."),
        );
    }

    pub fn resolve_window(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.resolve.loading {
            match rx.try_recv() {
                Ok(Ok((db, info))) => {
                    self.resolve.db_info = format!("{} records loaded\n{info}", db.len());
                    self.resolve.db = Some(Arc::new(db));
                    self.resolve.loading = None;
                }
                Ok(Err(e)) => {
                    self.resolve.db_info = format!("Failed: {e}");
                    self.resolve.loading = None;
                }
                Err(mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(mpsc::TryRecvError::Disconnected) => self.resolve.loading = None,
            }
        }
        if !self.resolve.open {
            return;
        }
        let mut open = true;
        let mut load = false;
        let mut run = false;
        egui::Window::new("Resolve names (KEGG flat files)").open(&mut open).default_width(480.0).show(ctx, |ui| {
            ui.label("KGML files only contain identifiers such as cpd:C00031. Point to the KEGG LIGAND flat files (compound, glycan, reaction, enzyme; plain or .gz) or to a folder containing them.");
            ui.horizontal(|ui| {
                ui.label("Path");
                ui.add(TextEdit::singleline(&mut self.resolve.path_text).desired_width(f32::INFINITY).hint_text("file, folder or several separated by ;"));
            });
            ui.horizontal(|ui| {
                if ui.button("Add file(s)…").clicked() {
                    if let Some(files) = rfd::FileDialog::new().pick_files() {
                        for f in files {
                            if !self.resolve.path_text.trim().is_empty() && !self.resolve.path_text.trim_end().ends_with(';') {
                                self.resolve.path_text.push_str("; ");
                            }
                            self.resolve.path_text.push_str(&f.to_string_lossy());
                        }
                    }
                }
                if ui.button("Add folder…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        if !self.resolve.path_text.trim().is_empty() && !self.resolve.path_text.trim_end().ends_with(';') {
                            self.resolve.path_text.push_str("; ");
                        }
                        self.resolve.path_text.push_str(&d.to_string_lossy());
                    }
                }
                let busy = self.resolve.loading.is_some();
                if ui.add_enabled(!busy && !self.resolve.path_text.trim().is_empty(), egui::Button::new("Load database")).clicked() {
                    load = true;
                }
                if busy {
                    ui.spinner();
                }
            });
            if !self.resolve.db_info.is_empty() {
                ui.weak(&self.resolve.db_info);
            }
            ui.separator();
            ui.checkbox(&mut self.resolve.overwrite, "Overwrite names, formulas and masses that are already set");
            ui.checkbox(&mut self.resolve.add_details, "Add formula, mass, synonyms, EC numbers and cross references");
            ui.checkbox(&mut self.resolve.apply_stoichiometry, "Set reaction coefficients from the KEGG equation");
            ui.checkbox(&mut self.resolve.labels_from_graphics, "Use map labels for genes / orthologs / maps without database entry");
            ui.checkbox(&mut self.resolve.auto, "Resolve automatically whenever a file is opened");
            ui.horizontal(|ui| {
                if ui.add_enabled(self.resolve.db.is_some(), egui::Button::new("Resolve names in current pathway")).clicked() {
                    run = true;
                }
                if self.resolve.db.is_none() {
                    ui.weak("load a database first");
                }
            });
            if let Some(r) = self.resolve.report.lock().unwrap().clone() {
                ui.separator();
                ui.label(format!(
                    "{} entities and {} reactions resolved, {} names from map labels, {} coefficients set.",
                    r.entities, r.reactions, r.labeled_from_graphics, r.stoichiometry_updated
                ));
                if !r.unresolved_entities.is_empty() {
                    ui.weak(format!("Unresolved entities: {}", r.unresolved_entities.join(", ")));
                }
                if !r.unresolved_reactions.is_empty() {
                    ui.weak(format!("Unresolved reactions: {}", r.unresolved_reactions.join(", ")));
                }
            }
        });
        if load {
            self.start_db_load();
        }
        if run {
            self.queue_resolve();
        }
        self.resolve.open = open;
    }
}

// ---------------------------------------------------------------------------------------------
// graph export and gzip

pub struct ExportState {
    pub open: bool,
    pub species: bool,
    pub relations: bool,
    /// Entity ids left out (comma separated), e.g. currency metabolites.
    pub ignore: String,
}

impl Default for ExportState {
    fn default() -> Self {
        ExportState { open: false, species: false, relations: true, ignore: String::new() }
    }
}

impl ExportState {
    pub fn options(&self) -> GraphOptions {
        GraphOptions {
            kind: if self.species { GraphKind::Species } else { GraphKind::Bipartite },
            ignore: self.ignore.split([',', ';', ' ']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            relations: self.relations,
        }
    }
}

pub fn gzip(text: &[u8]) -> std::io::Result<Vec<u8>> {
    pathwaykit::gzip_bytes(text).map_err(|e| std::io::Error::other(e.to_string()))
}

pub fn gunzip_text(bytes: &[u8]) -> Option<String> {
    pathwaykit::gunzip_text(bytes)
}

impl App {
    pub fn export_window(&mut self, ctx: &egui::Context) {
        if !self.export.open {
            return;
        }
        let mut open = true;
        let mut go: Option<bool> = None; // Some(true) = GraphML, Some(false) = GML
        egui::Window::new("Export graph (GraphML / GML)").open(&mut open).default_width(420.0).show(ctx, |ui| {
            ui.label("For Cytoscape, Gephi, yEd, NetworkX, igraph.");
            ui.radio_value(&mut self.export.species, false, "Bipartite graph (entities and reactions are nodes, nothing is lost)");
            ui.radio_value(&mut self.export.species, true, "Species graph (one edge per substrate/product pair)");
            ui.checkbox(&mut self.export.relations, "Export relations as edges");
            ui.horizontal(|ui| {
                ui.label("Leave out");
                ui.add(TextEdit::singleline(&mut self.export.ignore).hint_text("entity ids, e.g. atp_c, h2o_c").desired_width(f32::INFINITY));
            });
            ui.checkbox(&mut self.gzip, "gzip-compress the file (.gz)");
            ui.horizontal(|ui| {
                if ui.button("Export GraphML…").clicked() {
                    go = Some(true);
                }
                if ui.button("Export GML…").clicked() {
                    go = Some(false);
                }
            });
        });
        if let Some(graphml) = go {
            self.export_graph(graphml);
        }
        self.export.open = open;
    }

    fn export_graph(&mut self, graphml: bool) {
        let opts = self.export.options();
        let ext = if graphml { "graphml" } else { "gml" };
        let stem = if self.pathway.name.trim().is_empty() { "pathway".to_string() } else { self.pathway.name.replace(' ', "_") };
        let Some(path) = rfd::FileDialog::new().set_file_name(format!("{stem}.{ext}")).add_filter(ext, &[ext]).save_file() else { return };
        let text = if graphml { pk::graphml::write_string_with(&self.pathway, &opts) } else { pk::gml::write_string_with(&self.pathway, &opts) };
        match text.map_err(|e| e.to_string()).and_then(|t| self.write_text(&path, &t)) {
            Ok(p) => self.info(format!("Exported graph to {}.", p.display())),
            Err(e) => self.error(format!("Export failed: {e}")),
        }
    }

    /// Write text to `path`, gzip-compressed (and `.gz` appended) if the gzip option is on.
    pub fn write_text(&self, path: &Path, text: &str) -> Result<PathBuf, String> {
        if self.gzip {
            let mut p = path.to_path_buf();
            if p.extension().is_none_or(|e| e != "gz") {
                let mut s = p.into_os_string();
                s.push(".gz");
                p = PathBuf::from(s);
            }
            std::fs::write(&p, gzip(text.as_bytes()).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            Ok(p)
        } else {
            std::fs::write(path, text).map_err(|e| e.to_string())?;
            Ok(path.to_path_buf())
        }
    }
}
