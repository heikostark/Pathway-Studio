//! User preferences that are kept in the INI file (see `settings`).

use crate::settings::Ini;
use pathwaykit::palette::Palette;
use pathwaykit::routing::{Hub, Mode, RouteOpts};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SvgPage {
    /// The page is exactly as large as the map.
    Fit,
    A5,
    A4,
    A3,
    Letter,
    /// Width × height in mm (`SvgOpts::custom_mm`).
    Custom,
}

impl SvgPage {
    pub const ALL: [SvgPage; 6] = [SvgPage::Fit, SvgPage::A5, SvgPage::A4, SvgPage::A3, SvgPage::Letter, SvgPage::Custom];
    pub fn name(self) -> &'static str {
        match self {
            SvgPage::Fit => "Size of the map",
            SvgPage::A5 => "A5",
            SvgPage::A4 => "A4",
            SvgPage::A3 => "A3",
            SvgPage::Letter => "US Letter",
            SvgPage::Custom => "Custom (mm)",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            SvgPage::Fit => "fit",
            SvgPage::A5 => "a5",
            SvgPage::A4 => "a4",
            SvgPage::A3 => "a3",
            SvgPage::Letter => "letter",
            SvgPage::Custom => "custom",
        }
    }
    /// Portrait size in mm.
    pub fn portrait_mm(self, custom: (f32, f32)) -> Option<(f32, f32)> {
        match self {
            SvgPage::Fit => None,
            SvgPage::A5 => Some((148.0, 210.0)),
            SvgPage::A4 => Some((210.0, 297.0)),
            SvgPage::A3 => Some((297.0, 420.0)),
            SvgPage::Letter => Some((215.9, 279.4)),
            SvgPage::Custom => Some(custom),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SvgFont {
    Sans,
    Serif,
    Mono,
    /// `SvgOpts::custom_font`
    Custom,
}

impl SvgFont {
    pub const ALL: [SvgFont; 4] = [SvgFont::Sans, SvgFont::Serif, SvgFont::Mono, SvgFont::Custom];
    pub fn name(self) -> &'static str {
        match self {
            SvgFont::Sans => "Sans-serif (Helvetica / Arial)",
            SvgFont::Serif => "Serif (Times)",
            SvgFont::Mono => "Monospace (Courier)",
            SvgFont::Custom => "Own font family…",
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            SvgFont::Sans => "sans",
            SvgFont::Serif => "serif",
            SvgFont::Mono => "mono",
            SvgFont::Custom => "custom",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SvgOpts {
    pub font: SvgFont,
    pub custom_font: String,
    /// Give every text its exact width (`textLength`) – keeps the layout, but distorts other fonts a little.
    pub fixed_text_width: bool,
    pub page: SvgPage,
    /// Landscape if the map is wider than high.
    pub auto_orientation: bool,
    pub landscape: bool,
    pub custom_mm: (f32, f32),
    pub margin_mm: f32,
    pub legend: bool,
    pub transparent: bool,
}

impl Default for SvgOpts {
    fn default() -> Self {
        SvgOpts { font: SvgFont::Sans, custom_font: "Arial".into(), fixed_text_width: true, page: SvgPage::Fit, auto_orientation: true, landscape: false, custom_mm: (200.0, 150.0), margin_mm: 10.0, legend: true, transparent: false }
    }
}

impl SvgOpts {
    /// CSS `font-family` value.
    pub fn family(&self) -> String {
        match self.font {
            SvgFont::Sans => "Helvetica, Arial, sans-serif".into(),
            SvgFont::Serif => "'Times New Roman', Times, serif".into(),
            SvgFont::Mono => "'Courier New', Courier, monospace".into(),
            SvgFont::Custom => {
                let f: String = self.custom_font.chars().filter(|c| c.is_alphanumeric() || " -_".contains(*c)).collect();
                if f.trim().is_empty() { "sans-serif".into() } else { format!("'{}', sans-serif", f.trim()) }
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct Prefs {
    /// Arrange the layout by compartment (frames around the compartments).
    pub group_compartments: bool,
    /// Lay the layout out without hub metabolites and put them next to their reactions.
    pub hubs_aside: bool,
    pub hub_threshold: usize,
    pub hide_hubs: bool,
    pub compartment_frames: bool,
    pub svg: SvgOpts,
    pub recent: Vec<PathBuf>,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs { group_compartments: true, hubs_aside: false, hub_threshold: 8, hide_hubs: false, compartment_frames: true, svg: SvgOpts::default(), recent: Vec::new() }
    }
}

impl Prefs {
    pub fn from_ini(i: &Ini) -> Prefs {
        let d = Prefs::default();
        let ds = SvgOpts::default();
        let font = SvgFont::ALL.into_iter().find(|f| Some(f.key()) == i.get("svg", "font")).unwrap_or(ds.font);
        let page = SvgPage::ALL.into_iter().find(|p| Some(p.key()) == i.get("svg", "page")).unwrap_or(ds.page);
        let recent = (1..=12).filter_map(|n| i.get("recent", &n.to_string())).filter(|s| !s.is_empty()).map(PathBuf::from).collect();
        Prefs {
            group_compartments: i.get_bool("layout", "group_compartments", d.group_compartments),
            hubs_aside: i.get_bool("layout", "hubs_aside", d.hubs_aside),
            hub_threshold: i.get_f32("layout", "hub_threshold", d.hub_threshold as f32).clamp(2.0, 1000.0) as usize,
            hide_hubs: i.get_bool("map", "hide_hubs", d.hide_hubs),
            compartment_frames: i.get_bool("map", "compartment_frames", d.compartment_frames),
            svg: SvgOpts {
                font,
                custom_font: i.get("svg", "custom_font").unwrap_or(&ds.custom_font).to_string(),
                fixed_text_width: i.get_bool("svg", "fixed_text_width", ds.fixed_text_width),
                page,
                auto_orientation: i.get_bool("svg", "auto_orientation", ds.auto_orientation),
                landscape: i.get_bool("svg", "landscape", ds.landscape),
                custom_mm: (i.get_f32("svg", "custom_width_mm", ds.custom_mm.0).clamp(20.0, 5000.0), i.get_f32("svg", "custom_height_mm", ds.custom_mm.1).clamp(20.0, 5000.0)),
                margin_mm: i.get_f32("svg", "margin_mm", ds.margin_mm).clamp(0.0, 100.0),
                legend: i.get_bool("svg", "legend", ds.legend),
                transparent: i.get_bool("svg", "transparent", ds.transparent),
            },
            recent,
        }
    }

    pub fn write_into(&self, i: &mut Ini) {
        i.set("layout", "group_compartments", self.group_compartments);
        i.set("layout", "hubs_aside", self.hubs_aside);
        i.set("layout", "hub_threshold", self.hub_threshold);
        i.set("map", "hide_hubs", self.hide_hubs);
        i.set("map", "compartment_frames", self.compartment_frames);
        let s = &self.svg;
        i.set("svg", "font", s.font.key());
        i.set("svg", "custom_font", &s.custom_font);
        i.set("svg", "fixed_text_width", s.fixed_text_width);
        i.set("svg", "page", s.page.key());
        i.set("svg", "auto_orientation", s.auto_orientation);
        i.set("svg", "landscape", s.landscape);
        i.set("svg", "custom_width_mm", s.custom_mm.0);
        i.set("svg", "custom_height_mm", s.custom_mm.1);
        i.set("svg", "margin_mm", s.margin_mm);
        i.set("svg", "legend", s.legend);
        i.set("svg", "transparent", s.transparent);
        i.sections.remove("recent");
        for (n, p) in self.recent.iter().take(12).enumerate() {
            i.set("recent", &(n + 1).to_string(), p.display());
        }
    }
}

pub fn layout_opts(p: &Prefs) -> crate::layout::LayoutOpts {
    crate::layout::LayoutOpts { group_compartments: p.group_compartments, hubs_aside: p.hubs_aside, hub_threshold: p.hub_threshold }
}

pub fn routing_from_ini(i: &Ini) -> RouteOpts {
    RouteOpts {
        mode: i.get("map", "routing").and_then(Mode::parse).unwrap_or(Mode::Auto),
        hub: match i.get("map", "hub_routing") {
            Some("always") => Hub::Always,
            Some("never") => Hub::Never,
            _ => Hub::Auto,
        },
    }
}

pub fn routing_into_ini(r: RouteOpts, i: &mut Ini) {
    i.set("map", "routing", r.mode.key());
    i.set("map", "hub_routing", match r.hub {
        Hub::Auto => "auto",
        Hub::Always => "always",
        Hub::Never => "never",
    });
}

pub fn palette_from_ini(i: &Ini) -> Palette {
    i.get("appearance", "palette").and_then(Palette::find).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prefs_roundtrip_through_ini() {
        let mut p = Prefs::default();
        p.hide_hubs = true;
        p.hub_threshold = 12;
        p.svg.page = SvgPage::A3;
        p.svg.font = SvgFont::Serif;
        p.recent = vec![PathBuf::from("/x/a.xml"), PathBuf::from("/y/b.json")];
        let mut i = Ini::default();
        p.write_into(&mut i);
        routing_into_ini(RouteOpts { mode: Mode::Smart, hub: Hub::Never }, &mut i);
        let q = Prefs::from_ini(&Ini::parse(&i.to_text()));
        assert!(q.hide_hubs && q.hub_threshold == 12 && q.svg.page == SvgPage::A3 && q.svg.font == SvgFont::Serif);
        assert_eq!(q.recent, p.recent);
        let r = routing_from_ini(&i);
        assert_eq!((r.mode, r.hub), (Mode::Smart, Hub::Never));
    }
}
