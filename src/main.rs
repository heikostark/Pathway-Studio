//! Pathway Studio — view, edit and analyse biological pathways (egui + pathwaykit).

mod analysis;
mod app;
mod canvas;
mod example;
mod imgexport;
mod extras;
mod map_canvas;
mod kegg_set;
mod genes;
mod layout;
mod palette;
mod prefs;
mod settings;
mod panels;
mod routing;
mod style;
mod svgexport;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1500.0, 900.0]).with_min_inner_size([900.0, 560.0]).with_title("Pathway Studio"),
        ..Default::default()
    };
    eframe::run_native("Pathway Studio", options, Box::new(|cc| {
            let mut app = app::App::new(&cc.egui_ctx);
            // optional: `pathway-studio <file>` opens a pathway right away
            if let Some(path) = std::env::args_os().nth(1) {
                app.load_path(path.into());
            }
            // optional: `pathway-studio <file> --export-image <out.png>` saves the map and quits
            let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
            // `--palette kegg|sbml|wiki|escher|colour|gray|distinct`
            if let Some(w) = args.iter().position(|a| a == "--palette").and_then(|i| args.get(i + 1)) {
                let w = w.to_string_lossy().to_lowercase();
                if let Some(pl) = pathwaykit::palette::Palette::find(&w) {
                    { use crate::palette::PaletteExt; pl.set_current(); }
                }
            }
            if let Some(i) = args.iter().position(|a| a == "--export-image") {
                if let Some(out) = args.get(i + 1) {
                    app.exit_after_export = true;
                    app.start_image_export(out.into(), true);
                }
            }
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use crate::app::{App, Sel, Tab};
    use crate::{example, panels};
    use eframe::egui;
    use pathwaykit::fba::{self, FbaOptions};

    fn frame(ctx: &egui::Context, app: &mut App) {
        let mut input = egui::RawInput::default();
        input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0)));
        ctx.run_ui(input, |ui| app.draw(ui)).drop_without_applying_deltas();
    }

    #[test]
    fn backend_fba_on_example() {
        let p = example::glycolysis_toy().unwrap();
        let o = FbaOptions::default();
        let r = fba::fba(&p, &o).unwrap();
        assert!((r.objective - 10.0).abs() < 1e-6, "objective {}", r.objective);
        let ess = fba::essential_reactions(&p, &o, 0.5).unwrap();
        assert!(ess.contains(&"HK".to_string()) && ess.contains(&"PFK".to_string()));
        let ko = fba::single_gene_knockouts(&p, &o).unwrap();
        assert_eq!(ko["hk1"].map(|v| (v - 10.0).abs() < 1e-6), Some(true)); // isozyme hk2 compensates
        assert!(ko["pfk"].map(|v| v.abs() < 1e-6).unwrap_or(true));
    }

    #[test]
    fn equation_parser() {
        let (l, r, rev) = panels::parse_equation("2 A + B <=> C").unwrap();
        assert_eq!(l, vec![("A".to_string(), 2.0), ("B".to_string(), 1.0)]);
        assert_eq!(r, vec![("C".to_string(), 1.0)]);
        assert!(rev);
        let (l, r, rev) = panels::parse_equation(" => X").unwrap();
        assert!(l.is_empty() && r.len() == 1 && !rev);
        assert!(panels::parse_equation("A B").is_err());
        assert!(panels::parse_equation("x A => B").is_err());
    }

    #[test]
    fn ui_smoke_test_all_views() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app);
        }
        // select things on the map
        app.sel = Sel::Entity("G6P".into());
        frame(&ctx, &mut app);
        app.sel = Sel::Reaction("PGI".into());
        frame(&ctx, &mut app);

        // edits through the pending queue, with undo / redo
        let before = app.pathway.reactions.len();
        app.pending.push(crate::app::PendingEdit::new(|p| p.knockout_reaction("LDH")));
        frame(&ctx, &mut app);
        assert_eq!(app.pathway.reaction("LDH").unwrap().upper_bound, Some(0.0));
        app.undo();
        assert_eq!(app.pathway.reaction("LDH").unwrap().upper_bound, Some(1000.0));
        app.redo();
        assert_eq!(app.pathway.reaction("LDH").unwrap().upper_bound, Some(0.0));
        app.undo();
        app.pending.push(crate::app::PendingEdit::new(|p| p.remove_reaction("LDH").map(|_| ())));
        frame(&ctx, &mut app);
        assert_eq!(app.pathway.reactions.len(), before - 1);
        app.undo();
        assert_eq!(app.pathway.reactions.len(), before);
        // failing edit leaves the model untouched and reports an error
        app.pending.push(crate::app::PendingEdit::new(|p| p.remove_entity("GLC", false).map(|_| ())));
        frame(&ctx, &mut app);
        assert!(app.status.1, "expected error status: {:?}", app.status);
        assert!(app.pathway.entity("GLC").is_some());

        // analysis tab: run every job and wait for the background thread
        app.tab = Tab::Analysis;
        for (tab, _) in [(crate::analysis::ATab::Fba, 0), (crate::analysis::ATab::Fva, 0), (crate::analysis::ATab::Knockouts, 0), (crate::analysis::ATab::Graph, 0), (crate::analysis::ATab::Stoich, 0)] {
            app.an.tab = tab;
            frame(&ctx, &mut app);
        }
        app.an.tab = crate::analysis::ATab::Fba;
        for i in 0..5 {
            let p = app.pathway.clone();
            let o = FbaOptions::default();
            let out = match i {
                0 => crate::analysis::JobOut::Fba(Ok(crate::analysis::FbaOut { res: fba::fba(&p, &o).unwrap(), residual: 0.0, n_nonzero: 1 })),
                1 => crate::analysis::JobOut::Fva(Ok((10.0, fba::fva(&p, &o, 1.0).unwrap()))),
                2 => crate::analysis::JobOut::RxnKo(Ok(crate::analysis::KoScan { wt: 10.0, rows: fba::single_reaction_knockouts(&p, &o).unwrap() })),
                3 => crate::analysis::JobOut::GeneKo(Ok(crate::analysis::KoScan { wt: 10.0, rows: fba::single_gene_knockouts(&p, &o).unwrap() })),
                _ => continue,
            };
            app.an.accept(out);
        }
        for tab in [crate::analysis::ATab::Fba, crate::analysis::ATab::Fva, crate::analysis::ATab::Knockouts] {
            app.an.tab = tab;
            frame(&ctx, &mut app);
        }
        // flux overlay on the map
        app.flux = app.an.fba.as_ref().and_then(|r| r.as_ref().ok()).map(|o| o.res.fluxes.clone());
        app.show_flux = true;
        app.tab = Tab::Map;
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);

        // new / examples / layout
        app.load_example(1);
        frame(&ctx, &mut app);
        app.new_model();
        frame(&ctx, &mut app);
    }

    #[test]
    fn save_and_reload_roundtrip() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        let dir = std::env::temp_dir().join(format!("pathway-studio-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for fmt in crate::app::SaveFormat::ALL {
            let path = dir.join(format!("m_{}.{}", fmt.label().split_whitespace().next().unwrap(), fmt.ext()));
            app.save_to(path.clone(), fmt);
            assert!(!app.status.1, "{:?}: {}", fmt.label(), app.status.0);
            app.load_path(path);
            assert!(!app.status.1, "{:?}: {}", fmt.label(), app.status.0);
            assert!(!app.pathway.reactions.is_empty(), "{} lost its reactions", fmt.label());
            app.load_example(0);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn file_coordinates_are_used_for_layout() {
        use pathwaykit::{Entity, EntityKind, Format, Graphics};
        let mut p = example::toy_network().unwrap();
        p.source = Format::Sbml; // not KGML: coordinates must still be honoured
        for (id, x, y) in [("A", 100.0, 50.0), ("B", 300.0, 50.0), ("C", 500.0, 90.0)] {
            let e: &mut Entity = p.entity_mut(id).unwrap();
            e.kind = EntityKind::Compound;
            e.graphics = Some(Graphics { x, y, width: 60.0, height: 24.0, ..Default::default() });
        }
        let l = crate::layout::auto_layout(&p);
        assert_eq!(l["e:A"], eframe::egui::pos2(100.0, 50.0));
        assert_eq!(l["e:C"], eframe::egui::pos2(500.0, 90.0));
        assert_eq!(l["r:R1"], eframe::egui::pos2(200.0, 50.0)); // centroid of A and B
        assert!(l.contains_key("e:g1")); // node without coordinates is still placed
    }

    #[test]
    fn genes_are_linked_and_deleted_with_their_reactions() {
        let mut p = example::glycolysis_toy().unwrap();
        // genes sit in the column of the reaction they are linked to through the gene rule
        let l = crate::layout::auto_layout(&p);
        assert_eq!(l["e:pfk"].x, l["r:PFK"].x);
        assert_eq!(crate::genes::dependent_reactions(&p, "hk1"), vec!["HK".to_string()]);
        crate::genes::delete_gene_with_reactions(&mut p, "hk1").unwrap();
        assert!(p.reaction("HK").is_none() && p.entity("hk1").is_none());
        if let Err(e) = p.validate() { panic!("{e}"); }
    }

    #[test]
    fn new_formats_metadata_and_name_resolution() {
        use std::path::Path;
        // gzip-compressed COBRA JSON and MATLAB MAT (via gz) are read
        let j = crate::app::App::read_any(Path::new("fixtures/e_coli_core.json.gz")).unwrap();
        let m = crate::app::App::read_any(Path::new("fixtures/e_coli_core.mat.gz")).unwrap();
        assert!(j.reactions.len() > 50 && m.reactions.len() > 50);
        // GPML metadata (description, last modified, license, comments)
        let g = crate::app::App::read_any(Path::new("fixtures/WP543_ketone_bodies.gpml")).unwrap();
        assert!(g.meta.description.is_some() && g.meta.last_modified.is_some() && !g.meta.comments.is_empty());
        // name resolution from a folder of flat files
        let paths = crate::extras::expand_paths("fixtures/kegg");
        assert_eq!(paths.len(), 4);
        let (db, info) = crate::extras::load_db(&paths).unwrap();
        assert!(db.len() > 0, "{info}");
        let mut k = crate::app::App::read_any(Path::new("fixtures/ko00010.xml")).unwrap();
        let before = k.entities.iter().filter(|e| e.display_name.is_some()).count();
        let rep = k.resolve_kegg_names(&db, &pathwaykit::ResolveOptions::default());
        let after = k.entities.iter().filter(|e| e.display_name.is_some()).count();
        assert!(after > before && rep.entities > 0, "{rep:?}");
        // GraphML / GML export options
        let opts = crate::extras::ExportState { species: true, ignore: "x, y".into(), ..Default::default() }.options();
        assert_eq!(opts.ignore, vec!["x".to_string(), "y".to_string()]);
        assert!(pathwaykit::graphml::write_string_with(&j, &opts).unwrap().contains("<graphml"));
        assert!(pathwaykit::gml::write_string_with(&j, &opts).unwrap().contains("graph ["));
        // gzip helper roundtrip
        assert_eq!(crate::extras::gunzip_text(&crate::extras::gzip(b"hello").unwrap()).unwrap(), "hello");
    }

    #[test]
    fn kegg_map_set_is_merged_from_a_folder() {
        use std::path::Path;
        // names with a hash prefix work as well: only the trailing map number counts
        assert_eq!(pathwaykit::keggset::split_stem("19da43ee-hsa00010"), Some(("hsa".into(), "00010".into())));
        let sets = crate::kegg_set::discover(Path::new("fixtures/map00010"));
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].0, "00010");
        assert_eq!(sets[0].1.len(), 4);
        // starting from one file finds the same set
        assert_eq!(crate::kegg_set::discover(Path::new("fixtures/map00010/ko00010.xml"))[0].1.len(), 4);
        let (p, map) = crate::kegg_set::merge(&sets[0].1).unwrap();
        assert_eq!(map.layers.len(), 4);
        assert_eq!(p.title.as_deref(), Some("Glycolysis / Gluconeogenesis"));
        // 57 reaction boxes, each with an EC enzyme, an ortholog and (for 34 of them) organism genes
        assert_eq!(p.reactions.len(), 57);
        assert_eq!(p.entities.iter().filter(|e| e.id.starts_with("ec_")).count(), 56);
        assert!(p.entities.iter().filter(|e| e.id.starts_with("hsa_")).count() >= 30);
        let r = p.reactions.iter().find(|r| r.name == "rn:R01070").unwrap();
        assert!(r.modifiers.contains(&"ec_13".to_string()) && r.modifiers.contains(&"hsa_13".to_string()) && r.modifiers.contains(&"ko_13".to_string()));
        assert_eq!(p.entity("ec_13").unwrap().label(), "4.1.2.13");
        assert_eq!(p.entity("ec_13").unwrap().kind, pathwaykit::EntityKind::Enzyme);
        assert_eq!(p.entity("ko_13").unwrap().kind, pathwaykit::EntityKind::Protein);
        assert_eq!(p.entity("hsa_13").unwrap().kind, pathwaykit::EntityKind::Gene);
        // compounds and map links exist once
        assert_eq!(p.entities.iter().filter(|e| e.kind == pathwaykit::EntityKind::Compound).count(), 31);
        assert_eq!(p.entities.iter().filter(|e| e.kind == pathwaykit::EntityKind::Map).count(), 7);
        assert!(map.boxes.contains_key("13"));
        // the merged model is a normal pathway: it validates and runs through the analysis code
        if let Err(e) = p.validate() { panic!("{e}"); }
    }

    #[test]
    fn map_can_be_aligned_and_labels_moved() {
        use crate::map_canvas::{label_cfg, label_edit, LabelAt};
        use eframe::egui::{vec2, Pos2};
        let ctx = eframe::egui::Context::default();
        let mut app = crate::app::App::new(&ctx);
        let sets = crate::kegg_set::discover(std::path::Path::new("fixtures/map00010"));
        app.load_kegg_set(sets[0].1.clone());
        let span = |app: &crate::app::App| {
            let pts: Vec<Pos2> = app.layout.values().copied().collect();
            let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.x), a.1.max(p.x)));
            let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |a, p| (a.0.min(p.y), a.1.max(p.y)));
            (x1 - x0, y1 - y0)
        };
        app.align_map(true);
        let (w, h) = span(&app);
        app.align_map(false);
        let (w2, h2) = span(&app);
        assert!((w2 - h).abs() < 1.0 && (h2 - w).abs() < 1.0, "horizontal view is the vertical one rotated by 90 degrees");
        app.align_map(true);
        let (w3, h3) = span(&app);
        assert!((w3 - w).abs() < 1.0 && (h3 - h).abs() < 1.0, "and back");
        // label position / offset are stored on the element
        let mut p = app.pathway.clone();
        (label_edit("e:40", Some(LabelAt::Left), Some(vec2(3.0, -2.0))).f)(&mut p).unwrap();
        let (at, off) = label_cfg(&p.entity("40").unwrap().extra);
        assert_eq!(at, LabelAt::Left);
        assert_eq!(off, vec2(3.0, -2.0));
        (label_edit("e:40", Some(LabelAt::Auto), Some(vec2(0.0, 0.0))).f)(&mut p).unwrap();
        assert!(p.entity("40").unwrap().extra.get("label_at").is_none());
    }

    #[test]
    fn appearance_is_editable_and_stored_per_element() {
        use crate::style::{prop_edit, Gfx, ShapeKind};
        let mut p = crate::example::glycolysis_toy().unwrap();
        let id = p.entities[0].id.clone();
        (prop_edit(&format!("e:{id}"), "g_fill", Some("#ff0000".into())).f)(&mut p).unwrap();
        (prop_edit(&format!("e:{id}"), "g_shape", Some("rounded".into())).f)(&mut p).unwrap();
        (prop_edit(&format!("e:{id}"), "g_hide", Some("1".into())).f)(&mut p).unwrap();
        let g = Gfx::from_extra(&p.entity(&id).unwrap().extra);
        assert_eq!(g.fill, Some([255, 0, 0]));
        assert_eq!(g.shape, Some(ShapeKind::Rounded));
        assert!(g.hidden);
        (crate::style::reset_edit(&format!("e:{id}")).f)(&mut p).unwrap();
        assert_eq!(Gfx::from_extra(&p.entity(&id).unwrap().extra), Gfx::default());
    }

    #[test]
    fn layers_and_routing_render_on_every_format() {
        let ctx = eframe::egui::Context::default();
        let mut app = crate::app::App::new(&ctx);
        app.hidden.insert("Compound".into());
        app.hidden.insert("Reaction".into());
        for mode in crate::routing::Mode::ALL {
            for hub in crate::routing::Hub::ALL {
                app.routing = crate::routing::RouteOpts { mode, hub };
                frame(&ctx, &mut app);
            }
        }
        assert!(app.last_rects.keys().all(|k| !k.starts_with("r:")), "hidden reactions have no marker");
    }

    #[test]
    fn metatool_file_loads_saves_and_gets_elementary_modes() {
        let ctx = eframe::egui::Context::default();
        let mut app = crate::app::App::new(&ctx);
        app.load_path("fixtures/metatool/example.dat".into());
        assert!(!app.status.1, "{}", app.status.0);
        assert_eq!(app.pathway.reactions.len(), 24);
        let dir = std::env::temp_dir().join(format!("ps_mt_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.dat");
        app.save_to(out.clone(), crate::app::SaveFormat::Metatool);
        assert!(!app.status.1, "{}", app.status.0);
        app.load_path(out);
        assert_eq!(app.pathway.reactions.len(), 24);
        let r = pathwaykit::efm::compute(&app.pathway, &Default::default()).unwrap();
        assert!(!r.modes.is_empty() && r.modes.len() == r.overall.len());
        for pl in pathwaykit::palette::Palette::ALL {
            { use crate::palette::PaletteExt; pl.set_current(); }
            frame(&ctx, &mut app);
        }
        { use crate::palette::PaletteExt; pathwaykit::palette::Palette::Distinct.set_current(); }
        app.an.efm = Some(Ok(r));
        app.an.tab = crate::analysis::ATab::Modes;
        app.tab = crate::app::Tab::Analysis;
        frame(&ctx, &mut app);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn theme_follows_the_system_theme() {
        for (sys, dark) in [(egui::Theme::Dark, true), (egui::Theme::Light, false)] {
            let ctx = egui::Context::default();
            let mut app = App::new(&ctx);
            let mut input = egui::RawInput::default();
            input.screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1500.0, 900.0)));
            input.system_theme = Some(sys);
            ctx.run_ui(input, |ui| app.draw(ui)).drop_without_applying_deltas();
            assert_eq!(ctx.global_style().visuals.dark_mode, dark, "{sys:?}");
        }
    }

    #[test]
    fn compartments_hubs_and_filters() {
        use crate::layout::{self, LayoutOpts};
        let p = crate::app::App::read_any(std::path::Path::new("fixtures/e_coli_core.json.gz")).unwrap();
        let comp = layout::compartments_of(&p);
        let n: std::collections::HashSet<_> = comp.values().collect();
        assert!(n.len() >= 2, "compartments: {n:?}");
        // grouped layout places every node and separates the compartments
        let plain = layout::auto_layout_with(&p, &LayoutOpts { group_compartments: false, hubs_aside: false, hub_threshold: 8 });
        let grouped = layout::auto_layout_with(&p, &LayoutOpts::default());
        assert_eq!(plain.len(), grouped.len());
        for e in &p.entities {
            assert!(grouped.contains_key(&layout::ekey(&e.id)));
        }
        let hubs = layout::hub_ids(&p, 8);
        assert!(hubs.len() >= 3 && hubs.len() < p.entities.len() / 2, "{} hubs", hubs.len());
        let aside = layout::auto_layout_with(&p, &LayoutOpts { group_compartments: true, hubs_aside: true, hub_threshold: 8 });
        assert_eq!(aside.len(), grouped.len());

        // the app draws it with frames and without hubs
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        app.set_pathway(p, None);
        app.tab = Tab::Map;
        frame(&ctx, &mut app);
        app.prefs.hide_hubs = true;
        app.prefs.hubs_aside = true;
        app.prefs.hub_threshold = 6;
        app.auto_layout();
        app.layout_win = true;
        app.svg_win = true;
        frame(&ctx, &mut app);
        frame(&ctx, &mut app);

        // elementary modes: filters, yield and cancelling
        app.load_metatool_example();
        let r = pathwaykit::efm::compute(&app.pathway, &Default::default()).unwrap();
        let sp: Vec<String> = r.overall.iter().flat_map(|o| o.iter().map(|(m, _)| m.clone())).collect();
        assert!(!sp.is_empty());
        app.an.efm = Some(Ok(r));
        // pick a consumed and a produced species so the yield column is exercised
        let (mut s_in, mut s_out) = (None, None);
        if let Some(Ok(r)) = &app.an.efm {
            for o in &r.overall {
                for (m, c) in o {
                    if *c < 0.0 && s_in.is_none() { s_in = Some(m.clone()); }
                    if *c > 0.0 && s_out.is_none() { s_out = Some(m.clone()); }
                }
            }
        }
        assert!(s_in.is_some() && s_out.is_some());
        app.an.efm_in = s_in;
        app.an.efm_out = s_out;
        app.an.tab = crate::analysis::ATab::Modes;
        app.tab = Tab::Analysis;
        frame(&ctx, &mut app);
        let (tx, rx) = std::sync::mpsc::channel::<Result<pathwaykit::efm::EfmResult, String>>();
        app.an.efm = None;
        app.an.efm_rx = Some(rx);
        frame(&ctx, &mut app);
        drop(tx);
    }

    #[test]
    fn recent_files_are_listed_once_and_limited() {
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx);
        for n in 0..20 {
            app.remember(std::path::Path::new(&format!("/nonexistent/m{n}.xml")));
        }
        app.remember(std::path::Path::new("/nonexistent/m5.xml"));
        assert_eq!(app.prefs.recent.len(), 12);
        assert!(app.prefs.recent[0].ends_with("m5.xml"));
        assert_eq!(app.prefs.recent.iter().filter(|p| p.ends_with("m5.xml")).count(), 1);
        frame(&ctx, &mut app);
    }
}
