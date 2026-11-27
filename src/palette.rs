//! Colour palettes live in `pathwaykit::palette`; this adds the current selection and egui colours.

use eframe::egui::Color32;
use pathwaykit::EntityKind;
pub use pathwaykit::palette::Palette;
use std::sync::atomic::{AtomicU8, Ordering};

static CURRENT: AtomicU8 = AtomicU8::new(0);

fn c32(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

pub trait PaletteExt: Sized {
    fn current() -> Palette;
    fn set_current(self);
    /// (fill, outline) of an entity kind.
    fn colors(self, k: EntityKind) -> (Color32, Color32);
    /// (fill, outline) of reactions.
    fn reaction_colors(self) -> (Color32, Color32);
}

impl PaletteExt for Palette {
    fn current() -> Palette {
        Palette::ALL[(CURRENT.load(Ordering::Relaxed) as usize).min(Palette::ALL.len() - 1)]
    }
    fn set_current(self) {
        CURRENT.store(Palette::ALL.iter().position(|p| *p == self).unwrap_or(0) as u8, Ordering::Relaxed);
    }
    fn colors(self, k: EntityKind) -> (Color32, Color32) {
        let (f, o) = self.kind(k);
        (c32(f), c32(o))
    }
    fn reaction_colors(self) -> (Color32, Color32) {
        let (f, o) = self.reaction();
        (c32(f), c32(o))
    }
}
