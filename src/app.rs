//! Application state, edit pipeline (with undo/redo), file handling and the main UI loop.

use crate::analysis::{AnalysisState, Job};
use crate::example;
use crate::layout::{self, Layout};
use crate::palette::PaletteExt;
use eframe::egui::{self, Color32, Id, Key, Modifiers, Pos2, Rect, Vec2};
use pathwaykit::{self as pk, EntityKind, Format, Pathway};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;

pub type Edit = Box<dyn FnOnce(&mut Pathway) -> pk::Result<()>>;

/// One queued modification of the model. UI code collects these while drawing and the app applies
/// them afterwards, so the widgets only ever need shared access to the pathway.
pub struct PendingEdit {
    /// Edits with the same key (e.g. keystrokes in one text field) share one undo step.
    pub key: Option<Id>,
    pub f: Edit,
    /// Selection to switch to if the edit succeeds (e.g. after a rename).
    pub sel: Option<Sel>,
    pub ok_msg: Option<String>,
}

impl PendingEdit {
    pub fn new(f: impl FnOnce(&mut Pathway) -> pk::Result<()> + 'static) -> Self {
        PendingEdit { key: None, f: Box::new(f), sel: None, ok_msg: None }
    }
    pub fn keyed(key: Id, f: impl FnOnce(&mut Pathway) -> pk::Result<()> + 'static) -> Self {
        PendingEdit { key: Some(key), f: Box::new(f), sel: None, ok_msg: None }
    }
    pub fn select(mut self, s: Sel) -> Self {
        self.sel = Some(s);
        self
    }
    pub fn msg(mut self, m: impl Into<String>) -> Self {
        self.ok_msg = Some(m.into());
        self
    }
}

#[derive(Clone, PartialEq, Eq, Default, Debug)]
pub enum Sel {
    #[default]
    None,
    Entity(String),
    Reaction(String),
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Map,
    Analysis,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SaveFormat {
    Sbml,
    Kgml,
    BioPax,
    Gpml,
    CobraJson,
    PathwayJson,
    Metatool,
}

impl SaveFormat {
    pub const ALL: [SaveFormat; 7] =
        [SaveFormat::Sbml, SaveFormat::Kgml, SaveFormat::BioPax, SaveFormat::Gpml, SaveFormat::CobraJson, SaveFormat::PathwayJson, SaveFormat::Metatool];

    pub fn label(self) -> &'static str {
        match self {
            SaveFormat::Sbml => "SBML (with FBC)",
            SaveFormat::Kgml => "KGML",
            SaveFormat::BioPax => "BioPAX Level 3",
            SaveFormat::Gpml => "GPML",
            SaveFormat::CobraJson => "COBRA JSON",
            SaveFormat::PathwayJson => "Pathway JSON (pathwaykit native)",
            SaveFormat::Metatool => "Metatool input file",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            SaveFormat::Sbml => "xml",
            SaveFormat::Kgml => "xml",
            SaveFormat::BioPax => "owl",
            SaveFormat::Gpml => "gpml",
            SaveFormat::CobraJson => "json",
            SaveFormat::PathwayJson => "json",
            SaveFormat::Metatool => "dat",
        }
    }
    fn format(self) -> Option<Format> {
        match self {
            SaveFormat::Sbml => Some(Format::Sbml),
            SaveFormat::Kgml => Some(Format::Kgml),
            SaveFormat::BioPax => Some(Format::BioPax),
            SaveFormat::Gpml => Some(Format::Gpml),
            SaveFormat::CobraJson => Some(Format::CobraJson),
            SaveFormat::PathwayJson | SaveFormat::Metatool => None,
        }
    }
}

pub struct Forms {
    pub ent_id: String,
    pub ent_name: String,
    pub ent_kind: EntityKind,
    pub ent_comp: Option<String>,
    pub rxn_id: String,
    pub rxn_eq: String,
    pub rxn_autocreate: bool,
    pub comp_id: String,
    pub comp_name: String,
}

impl Default for Forms {
    fn default() -> Self {
        Forms {
            ent_id: String::new(),
            ent_name: String::new(),
            ent_kind: EntityKind::Compound,
            ent_comp: None,
            rxn_id: String::new(),
            rxn_eq: String::new(),
            rxn_autocreate: true,
            comp_id: String::new(),
            comp_name: String::new(),
        }
    }
}

pub struct App {
    pub pathway: Pathway,
    pub layout: Layout,
    pub sel: Sel,
    pub tab: Tab,

    // canvas view
    pub offset: Vec2,
    pub zoom: f32,
    pub fit_pending: bool,
    pub last_rects: HashMap<String, Rect>,
    pub drag_node: Option<String>,
    pub ctx_target: Option<(Option<String>, Pos2)>,
    pub view_center: Pos2,
    pub spawn: HashMap<String, Pos2>,
    pub highlight: HashSet<String>,
    /// Extra drawing information of a loaded GPML file (waypoints, anchors, colours, labels).
    /// Label being dragged: node key and its live offset (world units).
    /// Element kinds ("Compound", …, "Reaction", "Relations") switched off on the map.
    pub hidden: HashSet<String>,
    pub routing: crate::routing::RouteOpts,
    /// True while the map is drawn off-screen for the SVG export (no overlays, no background).
    pub capturing: bool,
    pub shot: Option<crate::imgexport::Shot>,
    pub exit_after_export: bool,
    pub canvas_rect: Rect,
    pub label_live: Option<(String, eframe::egui::Vec2)>,
    /// Label rectangles of the last frame: key -> (rect, label sits outside its element).
    pub last_labels: std::collections::HashMap<String, (eframe::egui::Rect, bool)>,
    pub last_lines: Vec<(String, Vec<Pos2>)>,
    pub geo_reactions: HashSet<String>,
    pub show_flux: bool,
    pub flux: Option<BTreeMap<String, f64>>,

    // editing
    pub pending: Vec<PendingEdit>,
    pub undo: Vec<Pathway>,
    pub redo: Vec<Pathway>,
    pub last_key: Option<Id>,
    pub forms: Forms,
    pub filter_e: String,
    pub filter_r: String,

    // files / status
    pub path: Option<PathBuf>,
    pub last_save: Option<(PathBuf, SaveFormat)>,
    pub dirty: bool,
    pub status: (String, bool),
    title: String,
    pub show_about: bool,
    pub kegg: Option<crate::kegg_set::KeggMap>,
    pub kegg_win: crate::kegg_set::KeggWin,
    pub resolve: crate::extras::ResolveState,
    pub export: crate::extras::ExportState,
    /// Compress saved / exported files with gzip.
    pub gzip: bool,

    // analysis
    pub an: AnalysisState,
    pub job: Option<Job>,
    pub stale: bool,

    /// Settings kept in the INI file.
    pub prefs: crate::prefs::Prefs,
    /// Text last written to the INI file (to save only on change).
    pub settings_saved: String,
    pub svg_win: bool,
    pub layout_win: bool,
}

impl App {
    pub fn new(ctx: &egui::Context) -> Self {
        let ini = crate::settings::load();
        ctx.set_theme(match ini.get("appearance", "theme") {
            Some("dark") => egui::ThemePreference::Dark,
            Some("light") => egui::ThemePreference::Light,
            _ => egui::ThemePreference::System,
        });
        crate::palette::Palette::set_current(crate::prefs::palette_from_ini(&ini));
        let prefs = crate::prefs::Prefs::from_ini(&ini);
        let p = example::glycolysis_toy().unwrap_or_default();
        let layout = layout::auto_layout_with(&p, &crate::prefs::layout_opts(&prefs));
        let settings_saved = ini.to_text();
        App {
            pathway: p,
            layout,
            sel: Sel::None,
            tab: Tab::Map,
            offset: Vec2::ZERO,
            zoom: 1.0,
            fit_pending: true,
            last_rects: HashMap::new(),
            drag_node: None,
            ctx_target: None,
            view_center: Pos2::ZERO,
            spawn: HashMap::new(),
            highlight: HashSet::new(),
            hidden: HashSet::new(),
            routing: crate::prefs::routing_from_ini(&ini),
            capturing: false,
            shot: None,
            exit_after_export: false,
            canvas_rect: Rect::NOTHING,
            label_live: None,
            last_labels: Default::default(),
            last_lines: Vec::new(),
            geo_reactions: HashSet::new(),
            show_flux: false,
            flux: None,
            pending: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            last_key: None,
            forms: Forms::default(),
            filter_e: String::new(),
            filter_r: String::new(),
            path: None,
            last_save: None,
            dirty: false,
            status: ("Ready. Right-click the map to add nodes, or load a pathway via File → Open.".into(), false),
            title: String::new(),
            show_about: false,
            kegg: None,
            kegg_win: Default::default(),
            resolve: Default::default(),
            export: Default::default(),
            gzip: false,
            an: AnalysisState::default(),
            job: None,
            stale: false,
            prefs,
            settings_saved,
            svg_win: false,
            layout_win: false,
        }
    }

    /// Put a file at the top of the list of recent files.
    pub fn remember(&mut self, path: &std::path::Path) {
        let p = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.prefs.recent.retain(|r| *r != p);
        self.prefs.recent.insert(0, p);
        self.prefs.recent.truncate(12);
    }

    /// Write the settings file if anything changed.
    pub fn persist_settings(&mut self, ctx: &egui::Context) {
        let mut ini = crate::settings::Ini::default();
        self.prefs.write_into(&mut ini);
        crate::prefs::routing_into_ini(self.routing, &mut ini);
        ini.set("appearance", "palette", crate::palette::Palette::current().key());
        ini.set("appearance", "theme", match ctx.options(|o| o.theme_preference) {
            egui::ThemePreference::Dark => "dark",
            egui::ThemePreference::Light => "light",
            egui::ThemePreference::System => "system",
        });
        let text = ini.to_text();
        if text != self.settings_saved {
            crate::settings::save(&text);
            self.settings_saved = text;
        }
    }

    pub fn info(&mut self, m: impl Into<String>) {
        self.status = (m.into(), false);
    }
    pub fn error(&mut self, m: impl Into<String>) {
        self.status = (m.into(), true);
    }

    // ------------------------------------------------------------------ model handling

    pub fn set_pathway(&mut self, p: Pathway, path: Option<PathBuf>) {
        self.layout = layout::auto_layout_with(&p, &crate::prefs::layout_opts(&self.prefs));
        self.pathway = p;
        self.path = path;
        self.last_save = None;
        self.sel = Sel::None;
        self.undo.clear();
        self.redo.clear();
        self.last_key = None;
        self.pending.clear();
        self.highlight.clear();
        self.label_live = None;
        self.last_labels.clear();
        self.kegg = None;
        self.last_lines.clear();
        self.geo_reactions.clear();
        self.flux = None;
        self.show_flux = false;
        self.an = AnalysisState::default();
        self.job = None;
        self.stale = false;
        self.dirty = false;
        self.fit_pending = true;
    }

    pub fn new_model(&mut self) {
        let mut p = Pathway::new("new_pathway", "New pathway");
        p.title = Some("New pathway".into());
        self.set_pathway(p, None);
        self.info("Created an empty pathway.");
    }

    pub fn load_example(&mut self, which: usize) {
        let r = if which == 0 { example::glycolysis_toy() } else { example::toy_network() };
        match r {
            Ok(p) => {
                let name = p.name.clone();
                self.set_pathway(p, None);
                self.info(format!("Loaded example “{name}”."));
            }
            Err(e) => self.error(format!("Could not build example: {e}")),
        }
    }

    pub fn read_any(path: &std::path::Path) -> Result<Pathway, String> {
        // read_file understands gzip and MATLAB MAT-files as well as every text format
        match pk::read_file(path) {
            Ok(p) => Ok(p),
            Err(e) => {
                let txt = std::fs::read(path).ok().and_then(|b| crate::extras::gunzip_text(&b));
                txt.and_then(|t| Pathway::from_json(&t).ok()).ok_or_else(|| e.to_string())
            }
        }
    }

    pub fn open_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter("Pathway files", &["xml", "sbml", "kgml", "owl", "rdf", "biopax", "gpml", "json", "mat", "gz", "dat", "meta", "txt"])
            .add_filter("All files", &["*"])
            .pick_file();
        if let Some(path) = picked {
            self.load_path(path);
        }
    }

    pub fn load_path(&mut self, path: PathBuf) {
        // a folder is opened as a KEGG map set
        if path.is_dir() {
            let sets = crate::kegg_set::discover(&path);
            match sets.into_iter().next() {
                Some((_, files)) => self.load_kegg_set(files),
                None => self.error(format!("No KGML files named <organism><number>.xml in {}.", path.display())),
            }
            return;
        }
        match Self::read_any(&path) {
            Ok(p) => {
                let (ne, nr) = (p.entities.len(), p.reactions.len());
                let fmt = format!("{:?}", p.source);
                let warn = p.validate().err().map(|e| format!(" — validation warning: {e}")).unwrap_or_default();
                let warn = format!("{warn}{}", p.extra.get("metatool_warnings").map(|w| format!(" — notes: {w}")).unwrap_or_default());
                self.set_pathway(p, Some(path.clone()));
                self.remember(&path);
                if self.resolve.auto && self.resolve.db.is_some() {
                    self.queue_resolve();
                }
                self.info(format!("Opened {} ({fmt}): {ne} entities, {nr} reactions{warn}", path.display()));
            }
            Err(e) => self.error(format!("Could not open {}: {e}", path.display())),
        }
    }

    pub fn merge_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Pathway files", &["xml", "sbml", "kgml", "owl", "gpml", "json", "mat", "gz"]).pick_file() else {
            return;
        };
        match Self::read_any(&path) {
            Ok(other) => {
                self.pending.push(PendingEdit::new(move |p| p.merge(&other).map(|_| ())).msg(format!("Merged {}", path.display())));
            }
            Err(e) => self.error(format!("Could not read {}: {e}", path.display())),
        }
    }

    pub fn save_as(&mut self, fmt: SaveFormat) {
        let stem = if self.pathway.name.trim().is_empty() { "pathway".to_string() } else { self.pathway.name.replace(' ', "_") };
        let picked = rfd::FileDialog::new()
            .set_file_name(format!("{stem}.{}", fmt.ext()))
            .add_filter(fmt.label(), &[fmt.ext()])
            .save_file();
        if let Some(path) = picked {
            self.save_to(path, fmt);
        }
    }

    pub fn save_to(&mut self, path: PathBuf, fmt: SaveFormat) {
        let mut note = String::new();
        let text = match fmt.format() {
            Some(f) => pk::write_string(&self.pathway, f).map_err(|e| e.to_string()),
            None if fmt == SaveFormat::Metatool => pathwaykit::metatool::write(&self.pathway).map(|(t, w)| {
                if !w.is_empty() {
                    note = format!(" ({} note(s): {})", w.len(), w.join("; "));
                }
                t
            }),
            None => self.pathway.to_json().map_err(|e| e.to_string()),
        };
        let res = text.and_then(|t| self.write_text(&path, &t));
        match res {
            Ok(path) => {
                self.info(format!("Saved {} as {}.{note}", path.display(), fmt.label()));
                self.dirty = false;
                self.path = Some(path.clone());
                self.remember(&path);
                self.last_save = Some((path, fmt));
            }
            Err(e) => self.error(format!("Save failed: {e}")),
        }
    }

    pub fn quick_save(&mut self) {
        match self.last_save.clone() {
            Some((p, f)) => self.save_to(p, f),
            None => self.save_as(SaveFormat::Sbml),
        }
    }

    // ------------------------------------------------------------------ edit pipeline

    pub fn apply_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let edits = std::mem::take(&mut self.pending);
        let mut changed = false;
        for e in edits {
            let new_group = e.key.is_none() || e.key != self.last_key;
            let backup = self.pathway.clone();
            match (e.f)(&mut self.pathway) {
                Ok(()) => {
                    if new_group {
                        self.undo.push(backup);
                        if self.undo.len() > 200 {
                            self.undo.remove(0);
                        }
                    }
                    self.last_key = e.key;
                    self.redo.clear();
                    changed = true;
                    if let Some(s) = e.sel {
                        self.sel = s;
                    }
                    if let Some(m) = e.ok_msg {
                        self.info(m);
                    }
                }
                Err(err) => {
                    self.pathway = backup;
                    self.error(err.to_string());
                }
            }
        }
        if changed {
            self.after_change();
        }
    }

    fn after_change(&mut self) {
        self.dirty = true;
        self.stale = true;
        self.highlight.clear();
        match &self.sel {
            Sel::Entity(id) if self.pathway.entity(id).is_none() => self.sel = Sel::None,
            Sel::Reaction(id) if self.pathway.reaction(id).is_none() => self.sel = Sel::None,
            _ => {}
        }
        layout::place_missing(&self.pathway, &mut self.layout, &self.spawn, self.view_center);
        self.spawn.clear();
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo.pop() {
            let cur = std::mem::replace(&mut self.pathway, prev);
            self.redo.push(cur);
            self.last_key = None;
            self.after_change();
            self.info("Undo");
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo.pop() {
            let cur = std::mem::replace(&mut self.pathway, next);
            self.undo.push(cur);
            self.last_key = None;
            self.after_change();
            self.info("Redo");
        }
    }

    pub fn auto_layout(&mut self) {
        self.layout = layout::auto_layout_with(&self.pathway, &crate::prefs::layout_opts(&self.prefs));
        self.fit_pending = true;
    }

    // ------------------------------------------------------------------ background jobs

    fn poll_job(&mut self, ctx: &egui::Context) {
        let Some(job) = &self.job else { return };
        match job.rx.try_recv() {
            Ok(out) => {
                self.job = None;
                self.stale = false;
                self.an.accept(out);
                self.info("Analysis finished.");
            }
            Err(TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(80)),
            Err(TryRecvError::Disconnected) => {
                self.job = None;
                self.error("The analysis thread terminated unexpectedly (solver failure?).");
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl App {
    /// One frame of the whole UI (kept separate from the `eframe::App` impl so it can be tested headlessly).
    pub fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.poll_job(&ctx);
        if self.an.efm_rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
            if self.an.poll_efm() {
                self.info("Elementary modes finished.");
            }
        }
        self.drive_image_export(ui);
        self.options_windows(&ctx);
        self.persist_settings(&ctx);

        // dropped files
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).collect());
        if let Some(p) = dropped.into_iter().next() {
            self.load_path(p);
        }

        // keyboard shortcuts
        let typing = ctx.egui_wants_keyboard_input();
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z)) || ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Y)) {
            self.redo();
        } else if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Z)) {
            self.undo();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::S)) {
            self.quick_save();
        }
        if ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::O)) {
            self.open_dialog();
        }
        if !typing && ctx.input(|i| i.key_pressed(Key::Delete)) {
            match self.sel.clone() {
                Sel::Reaction(id) => self.pending.push(PendingEdit::new(move |p| p.remove_reaction(&id).map(|_| ())).select(Sel::None)),
                Sel::Entity(id) => {
                    let is_gene = self.pathway.entity(&id).is_some_and(|e| e.kind == EntityKind::Gene);
                    if is_gene {
                        self.pending.push(PendingEdit::new(move |p| crate::genes::delete_gene_with_reactions(p, &id)).select(Sel::None));
                    } else {
                        self.pending.push(PendingEdit::new(move |p| p.remove_entity(&id, false).map(|_| ())).select(Sel::None));
                    }
                }
                Sel::None => {}
            }
        }

        self.menu_bar(ui);

        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                let (msg, is_err) = &self.status;
                let color = if *is_err { Color32::from_rgb(220, 70, 70) } else { ui.visuals().text_color() };
                ui.colored_label(color, msg);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(j) = &self.job {
                        ui.spinner();
                        ui.label(format!("running {}…", j.label));
                    }
                    ui.weak(format!(
                        "{} entities · {} reactions · {} compartments",
                        self.pathway.entities.len(),
                        self.pathway.reactions.len(),
                        self.pathway.compartments.len()
                    ));
                });
            });
        });

        egui::Panel::left("model_panel").default_size(290.0).show(ui, |ui| self.left_panel(ui));

        if self.tab == Tab::Map {
            egui::Panel::right("inspector_panel").default_size(330.0).show(ui, |ui| self.right_panel(ui));
        }

        egui::CentralPanel::default().show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Map, "🗺 Map");
                ui.selectable_value(&mut self.tab, Tab::Analysis, "📊 Analysis");
                if self.stale && self.an.has_results() {
                    ui.separator();
                    ui.colored_label(Color32::from_rgb(220, 160, 40), "⚠ model changed since the last analysis — results may be outdated");
                }
            });
            ui.separator();
            match self.tab {
                Tab::Map => self.canvas(ui),
                Tab::Analysis => self.analysis_ui(ui),
            }
        });

        if self.show_about {
            let mut open = true;
            egui::Window::new("About Pathway Studio").open(&mut open).collapsible(false).show(&ctx, |ui| {
                ui.heading("Pathway Studio");
                ui.label("A desktop frontend for viewing, editing and analysing biological pathways.");
                ui.label("Built with egui and the pathwaykit library: KGML, SBML/FBC, BioPAX, GPML, COBRA JSON and MATLAB MAT (read), GraphML / GML (export), gzip, metadata and KEGG name resolution.");
                ui.separator();
                ui.label("Map: drag nodes, drag the background to pan, mouse wheel to zoom, right-click for actions.");
                ui.label("Shortcuts: Ctrl+Z / Ctrl+Y undo/redo, Ctrl+S save, Ctrl+O open, Del delete selection.");
            });
            self.show_about = open;
        }

        self.kegg_window(&ctx);
        self.resolve_window(&ctx);
        self.export_window(&ctx);
        self.apply_pending();

        // window title
        let name = self.pathway.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| self.pathway.name.clone());
        let title = format!("{}{} — Pathway Studio", name, if self.dirty { " *" } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }
}

impl App {
    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::Panel::top("menu").show(ui, |ui| {
            egui::MenuBar::new().ui(ui, |ui| {
                ui.menu_button("File", |ui| {
                    if ui.button("New pathway").clicked() {
                        self.new_model();
                        ui.close();
                    }
                    ui.menu_button("Examples", |ui| {
                        if ui.button("Glycolysis (toy model)").clicked() {
                            self.load_example(0);
                            ui.close();
                        }
                        if ui.button("A → B → C with bypass").clicked() {
                            self.load_example(1);
                            ui.close();
                        }
                    });
                    ui.separator();
                    if ui.add(egui::Button::new("Open…").shortcut_text("Ctrl+O")).clicked() {
                        self.open_dialog();
                        ui.close();
                    }
                    ui.add_enabled_ui(!self.prefs.recent.is_empty(), |ui| {
                        ui.menu_button("Open recent", |ui| {
                            let mut open = None;
                            for p in &self.prefs.recent {
                                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                                if ui.button(name).on_hover_text(p.display().to_string()).clicked() {
                                    open = Some(p.clone());
                                    ui.close();
                                }
                            }
                            ui.separator();
                            if ui.button("Clear list").clicked() {
                                self.prefs.recent.clear();
                                ui.close();
                            }
                            if let Some(p) = open {
                                self.load_path(p);
                            }
                        });
                    });
                    if ui.button("Open KEGG map set (folder)…").clicked() {
                        self.kegg_win.open = true;
                        ui.close();
                    }
                    if ui.button("Merge file into model…").clicked() {
                        self.merge_dialog();
                        ui.close();
                    }
                    ui.separator();
                    if ui.add(egui::Button::new("Save").shortcut_text("Ctrl+S")).clicked() {
                        self.quick_save();
                        ui.close();
                    }
                    ui.menu_button("Save as…", |ui| {
                        ui.checkbox(&mut self.gzip, "gzip-compress (.gz)");
                        ui.separator();
                        for f in SaveFormat::ALL {
                            if ui.button(f.label()).clicked() {
                                self.save_as(f);
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Export graph (GraphML / GML)…").clicked() {
                        self.export.open = true;
                        ui.close();
                    }
                    ui.menu_button("Save map as image", |ui| {
                        if ui.button("Whole map (PNG / JPEG)…").clicked() {
                            self.tab = Tab::Map;
                            self.save_image_dialog(true);
                            ui.close();
                        }
                        if ui.button("Current view (PNG / JPEG)…").clicked() {
                            self.tab = Tab::Map;
                            self.save_image_dialog(false);
                            ui.close();
                        }
                        if ui.button("SVG options (font, page size)…").clicked() {
                            self.svg_win = true;
                            ui.close();
                        }
                        if ui.button("Whole map as SVG (vector)…").clicked() {
                            self.tab = Tab::Map;
                            self.save_svg_dialog();
                            ui.close();
                        }
                        ui.weak("The picture has the size of the map area –\nenlarge the window for a larger image.");
                    });
                });
                ui.menu_button("Edit", |ui| {
                    if ui.add_enabled(!self.undo.is_empty(), egui::Button::new("Undo").shortcut_text("Ctrl+Z")).clicked() {
                        self.undo();
                        ui.close();
                    }
                    if ui.add_enabled(!self.redo.is_empty(), egui::Button::new("Redo").shortcut_text("Ctrl+Y")).clicked() {
                        self.redo();
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Remove unused entities").clicked() {
                        self.pending.push(PendingEdit::new(|p| {
                            p.remove_orphans();
                            Ok(())
                        }).msg("Removed entities that take part in no reaction or relation."));
                        ui.close();
                    }
                    if ui.button("Validate model").clicked() {
                        match self.pathway.validate() {
                            Ok(()) => self.info("Model is consistent (no dangling references or duplicate ids)."),
                            Err(e) => self.error(format!("Validation failed: {e}")),
                        }
                        ui.close();
                    }
                });
                ui.menu_button("Tools", |ui| {
                    if ui.button("Resolve names (KEGG flat files)…").clicked() {
                        self.resolve.open = true;
                        ui.close();
                    }
                    if ui.add_enabled(self.resolve.db.is_some(), egui::Button::new("Resolve names now")).clicked() {
                        self.queue_resolve();
                        ui.close();
                    }
                });
                ui.menu_button("View", |ui| {
                    if ui.button("Fit to window").clicked() {
                        self.fit_pending = true;
                        self.tab = Tab::Map;
                        ui.close();
                    }
                    if ui.button("Re-run automatic layout").clicked() {
                        self.auto_layout();
                        self.tab = Tab::Map;
                        ui.close();
                    }
                    if ui.button("Layout & hub options…").clicked() {
                        self.layout_win = true;
                        ui.close();
                    }
                    ui.separator();
                    ui.menu_button("Theme", |ui| {
                        ui.label("Default: follow the system theme");
                        egui::widgets::global_theme_preference_buttons(ui);
                    });
                    ui.menu_button("Colour palette", |ui| {
                        for pl in pathwaykit::palette::Palette::ALL {
                            if ui.selectable_label(pathwaykit::palette::Palette::current() == pl, pl.name()).clicked() {
                                pl.set_current();
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Align map vertically (top → bottom)").clicked() {
                        self.align_map(true);
                        self.tab = Tab::Map;
                        ui.close();
                    }
                    if ui.button("Align map horizontally (left → right)").clicked() {
                        self.align_map(false);
                        self.tab = Tab::Map;
                        ui.close();
                    }
                    ui.menu_button("Align all compound labels", |ui| {
                        for a in crate::map_canvas::LabelAt::ALL {
                            if ui.button(a.name()).clicked() {
                                self.pending.push(crate::map_canvas::align_labels(a, false));
                                ui.close();
                            }
                        }
                    });
                    if ui.button("Reset all label positions").clicked() {
                        self.pending.push(crate::map_canvas::reset_all_labels());
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Clear highlights").clicked() {
                        self.highlight.clear();
                        ui.close();
                    }
                    ui.add_enabled_ui(self.flux.is_some(), |ui| {
                        ui.checkbox(&mut self.show_flux, "Show flux overlay on map");
                    });
                });
                ui.menu_button("Help", |ui| {
                    if ui.button("About").clicked() {
                        self.show_about = true;
                        ui.close();
                    }
                });
            });
        });
    }
}

impl App {
    /// Rotate the layout by 90° so that the main reaction flow runs top → bottom (`vertical`) or
    /// left → right. Does nothing if the map is already aligned that way.
    pub fn align_map(&mut self, vertical: bool) {
        let changed = layout::align(&self.pathway, &mut self.layout, vertical);
        self.fit_pending = true;
        if changed {
            self.info(format!("Map aligned {}.", if vertical { "vertically (top → bottom)" } else { "horizontally (left → right)" }));
        } else {
            self.info(format!("The map already runs {}.", if vertical { "vertically" } else { "horizontally" }));
        }
    }
}

impl App {
    /// Windows for the layout / hub options and the SVG export options.
    pub fn options_windows(&mut self, ctx: &egui::Context) {
        use crate::prefs::{SvgFont, SvgPage};
        if self.layout_win {
            let mut open = true;
            let mut relayout = false;
            egui::Window::new("Layout & hub options").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                let n_comp = crate::layout::compartments_of(&self.pathway).values().collect::<HashSet<_>>().len();
                ui.checkbox(&mut self.prefs.group_compartments, "Group by compartment (one block per compartment)");
                ui.checkbox(&mut self.prefs.compartment_frames, "Draw frames around compartments");
                ui.weak(format!("This model has {n_comp} compartment(s); grouping needs at least two."));
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label("Hub metabolite = compound in at least");
                    ui.add(egui::DragValue::new(&mut self.prefs.hub_threshold).range(2..=1000));
                    ui.label("reactions");
                });
                let hubs = crate::layout::hub_ids(&self.pathway, self.prefs.hub_threshold);
                let mut names: Vec<String> = hubs.iter().map(|h| crate::panels::short_name_of(&self.pathway, h)).collect();
                names.sort();
                ui.weak(if names.is_empty() { "No compound reaches this threshold.".to_string() } else { format!("{} hub(s): {}", names.len(), names.join(", ")) });
                ui.checkbox(&mut self.prefs.hide_hubs, "Hide hub metabolites on the map");
                ui.checkbox(&mut self.prefs.hubs_aside, "Lay out without hubs and place them in a column at the side");
                ui.separator();
                if ui.button("Apply: re-run automatic layout").clicked() {
                    relayout = true;
                }
            });
            if relayout {
                self.auto_layout();
                self.tab = Tab::Map;
            }
            self.layout_win = open;
        }
        if self.svg_win {
            let mut open = true;
            egui::Window::new("SVG export options").open(&mut open).collapsible(false).resizable(false).show(ctx, |ui| {
                let s = &mut self.prefs.svg;
                egui::ComboBox::from_label("Font").selected_text(s.font.name()).show_ui(ui, |ui| {
                    for f in SvgFont::ALL {
                        ui.selectable_value(&mut s.font, f, f.name());
                    }
                });
                if s.font == SvgFont::Custom {
                    ui.horizontal(|ui| {
                        ui.label("Family name");
                        ui.text_edit_singleline(&mut s.custom_font);
                    });
                }
                ui.checkbox(&mut s.fixed_text_width, "Fix text widths (keeps the layout with any font)");
                ui.separator();
                egui::ComboBox::from_label("Page size").selected_text(s.page.name()).show_ui(ui, |ui| {
                    for p in SvgPage::ALL {
                        ui.selectable_value(&mut s.page, p, p.name());
                    }
                });
                if s.page == SvgPage::Custom {
                    ui.horizontal(|ui| {
                        ui.add(egui::DragValue::new(&mut s.custom_mm.0).range(20.0..=5000.0).suffix(" mm"));
                        ui.label("×");
                        ui.add(egui::DragValue::new(&mut s.custom_mm.1).range(20.0..=5000.0).suffix(" mm"));
                    });
                }
                if s.page != SvgPage::Fit {
                    ui.checkbox(&mut s.auto_orientation, "Orientation from the shape of the map");
                    if !s.auto_orientation {
                        ui.checkbox(&mut s.landscape, "Landscape");
                    }
                    ui.horizontal(|ui| {
                        ui.label("Margin");
                        ui.add(egui::DragValue::new(&mut s.margin_mm).range(0.0..=100.0).suffix(" mm"));
                    });
                }
                ui.separator();
                ui.checkbox(&mut s.legend, "Include legend");
                ui.checkbox(&mut s.transparent, "Transparent background");
                ui.separator();
                if ui.button("Save SVG…").clicked() {
                    self.tab = Tab::Map;
                    self.save_svg_dialog();
                }
            });
            self.svg_win = open;
        }
    }
}
