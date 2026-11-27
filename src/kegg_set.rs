//! KEGG map sets: all KGML files with the same map number in a folder (e.g. `hsa00010.xml`,
//! `ko00010.xml`, `ec00010.xml`, `rn00010.xml`) are merged into one pathway (see
//! `pathwaykit::keggset`) that is drawn like the KEGG map image. This module adds the layer
//! visibility and the "Open KEGG map set" window.

use crate::app::App;
use eframe::egui::{self, TextEdit};
use pathwaykit::{self as pk, Pathway};
pub use pk::keggset::{discover, BoxGeom, LayerKind};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Layer {
    /// KGML `org` attribute: `ec`, `ko`, `rn` or an organism code such as `hsa`.
    pub key: String,
    pub kind: LayerKind,
    pub title: String,
    pub visible: bool,
    pub file: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct KeggMap {
    pub number: String,
    pub title: String,
    pub layers: Vec<Layer>,
    /// Box geometry by KGML entry id (identical in all files).
    pub boxes: HashMap<String, BoxGeom>,
}

/// Merge the given KGML files into one pathway; only the enzyme layer is visible at first.
pub fn merge(files: &[PathBuf]) -> Result<(Pathway, KeggMap), String> {
    let (p, set) = pk::keggset::merge(files)?;
    let layers = set.layers.into_iter().map(|l| Layer { visible: l.kind == LayerKind::Enzyme, key: l.key, kind: l.kind, title: l.title, file: l.file }).collect();
    Ok((p, KeggMap { number: set.number, title: set.title, layers, boxes: set.boxes }))
}

/// Window state of "Open KEGG map set".
#[derive(Default)]
pub struct KeggWin {
    pub open: bool,
    pub path_text: String,
    pub sets: Vec<(String, Vec<PathBuf>)>,
    pub chosen: usize,
    pub msg: String,
}

impl App {
    /// Load a KEGG map set from a folder (or from one of its files).
    pub fn load_kegg_set(&mut self, files: Vec<PathBuf>) {
        match merge(&files) {
            Ok((p, map)) => {
                let (ne, nr, nl) = (p.entities.len(), p.reactions.len(), map.layers.len());
                let names = map.layers.iter().map(|l| l.title.clone()).collect::<Vec<_>>().join(", ");
                let number = map.number.clone();
                self.set_pathway(p, None);
                // reactions sit on their box
                for r in &self.pathway.reactions {
                    if let Some(g) = r.extra.get("kegg_box").and_then(|b| map.boxes.get(b)) {
                        self.layout.insert(crate::layout::rkey(&r.id), eframe::egui::pos2(g.x, g.y));
                    }
                }
                self.kegg = Some(map);
                self.info(format!("KEGG map {number}: {nl} layers ({names}) merged — {ne} entities, {nr} reactions."));
            }
            Err(e) => self.error(format!("Could not merge KEGG files: {e}")),
        }
    }

    pub fn scan_kegg_path(&mut self) {
        let t = self.kegg_win.path_text.trim().trim_matches('"').to_string();
        let path = PathBuf::from(&t);
        self.kegg_win.sets = discover(&path);
        self.kegg_win.chosen = 0;
        self.kegg_win.msg = if t.is_empty() {
            String::new()
        } else if self.kegg_win.sets.is_empty() {
            format!("No KGML files named like <organism><number>.xml found in {}.", if path.is_dir() { path.display().to_string() } else { path.parent().map(|p| p.display().to_string()).unwrap_or_default() })
        } else {
            String::new()
        };
    }

    pub fn kegg_window(&mut self, ctx: &egui::Context) {
        if !self.kegg_win.open {
            return;
        }
        let mut open = true;
        let mut scan = false;
        let mut load: Option<Vec<PathBuf>> = None;
        egui::Window::new("Open KEGG map set").open(&mut open).default_width(480.0).show(ctx, |ui| {
            ui.label("Reads all KGML files of a folder that share the same map number (e.g. hsa00010, ko00010, ec00010, rn00010) and shows them on one map.");
            ui.horizontal(|ui| {
                ui.label("Path");
                let r = ui.add(TextEdit::singleline(&mut self.kegg_win.path_text).desired_width(f32::INFINITY).hint_text("folder, or one file of the set"));
                if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    scan = true;
                }
            });
            ui.horizontal(|ui| {
                if ui.button("Folder…").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.kegg_win.path_text = d.to_string_lossy().into_owned();
                        scan = true;
                    }
                }
                if ui.button("File…").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("KGML", &["xml", "kgml"]).pick_file() {
                        self.kegg_win.path_text = f.to_string_lossy().into_owned();
                        scan = true;
                    }
                }
                if ui.button("Scan").clicked() {
                    scan = true;
                }
            });
            if !self.kegg_win.msg.is_empty() {
                ui.colored_label(egui::Color32::from_rgb(210, 80, 60), &self.kegg_win.msg);
            }
            if !self.kegg_win.sets.is_empty() {
                ui.separator();
                let label = |s: &(String, Vec<PathBuf>)| format!("{}  ({} files)", s.0, s.1.len());
                let cur = label(&self.kegg_win.sets[self.kegg_win.chosen.min(self.kegg_win.sets.len() - 1)]);
                egui::ComboBox::from_id_salt("kegg_set_combo").selected_text(cur).show_ui(ui, |ui| {
                    for (i, s) in self.kegg_win.sets.iter().enumerate() {
                        ui.selectable_value(&mut self.kegg_win.chosen, i, label(s));
                    }
                });
                let i = self.kegg_win.chosen.min(self.kegg_win.sets.len() - 1);
                for f in &self.kegg_win.sets[i].1 {
                    ui.monospace(f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                }
                if ui.button("Load map").clicked() {
                    load = Some(self.kegg_win.sets[i].1.clone());
                }
            }
        });
        if scan {
            self.scan_kegg_path();
        }
        if let Some(files) = load {
            self.load_kegg_set(files);
            open = false;
        }
        self.kegg_win.open = open;
    }
}
