//! "Save map as image": the map is shown on its own (fitted to the canvas, without hints and the
//! layer panel), the window is captured and the map area is cropped and written as PNG or JPEG.

use crate::app::{App, Sel};
use eframe::egui::{self, ColorImage, Rect, Vec2};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub struct Shot {
    path: PathBuf,
    whole: bool,
    stage: u8,
    saved_view: (f32, Vec2),
    saved_sel: Sel,
    svg: bool,
    slot: Arc<Mutex<Option<Arc<ColorImage>>>>,
}

/// Crop `img` (window pixels) to `rect` (points) and write it; the format follows the extension.
pub fn save_cropped(img: &ColorImage, rect: Rect, ppp: f32, path: &std::path::Path) -> Result<(), String> {
    let r = rect.intersect(Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(img.width() as f32, img.height() as f32) / ppp));
    if r.width() < 2.0 || r.height() < 2.0 {
        return Err("the map area is empty".into());
    }
    let c = img.region(&r, Some(ppp));
    let (w, h) = (c.width() as u32, c.height() as u32);
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for px in &c.pixels {
        rgb.extend_from_slice(&[px.r(), px.g(), px.b()]);
    }
    let buf = image::RgbImage::from_raw(w, h, rgb).ok_or("bad image size")?;
    buf.save(path).map_err(|e| e.to_string())
}

impl App {
    /// Ask for a file name and start the export.
    pub fn save_image_dialog(&mut self, whole: bool) {
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "map".into());
        let stem = stem.trim_end_matches(".json").to_string();
        let picked = rfd::FileDialog::new().set_file_name(format!("{stem}.png")).add_filter("PNG image", &["png"]).add_filter("JPEG image", &["jpg", "jpeg"]).save_file();
        if let Some(mut path) = picked {
            if path.extension().is_none() {
                path.set_extension("png");
            }
            self.start_image_export(path, whole);
        }
    }

    pub fn save_svg_dialog(&mut self) {
        let stem = self.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "map".into());
        let stem = stem.trim_end_matches(".json").to_string();
        if let Some(mut path) = rfd::FileDialog::new().set_file_name(format!("{stem}.svg")).add_filter("SVG vector image", &["svg"]).save_file() {
            path.set_extension("svg");
            self.start_image_export(path, true);
        }
    }

    pub fn start_image_export(&mut self, path: PathBuf, whole: bool) {
        let svg = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("svg"));
        self.shot = Some(Shot { path, svg, whole, stage: 0, saved_view: (self.zoom, self.offset), saved_sel: std::mem::replace(&mut self.sel, Sel::None), slot: Arc::new(Mutex::new(None)) });
    }

    /// Advance the export; called at the start of every frame.
    pub(crate) fn drive_image_export(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let ctx = &ctx;
        if self.shot.as_ref().is_some_and(|s| s.svg) {
            let shot = self.shot.take().unwrap();
            self.sel = shot.saved_sel.clone();
            let res = self.capture_svg(ui).and_then(|s| std::fs::write(&shot.path, s).map_err(|e| e.to_string()));
            match res {
                Ok(()) => self.info(format!("Map saved as SVG: {}", shot.path.display())),
                Err(e) => self.error(format!("Could not save the SVG: {e}")),
            }
            if self.exit_after_export {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            return;
        }
        let Some(shot) = self.shot.as_mut() else { return };
        ctx.request_repaint();
        match shot.stage {
            0 => {
                if shot.whole {
                    self.fit_pending = true;
                }
                shot.stage = 1;
            }
            1 => {
                let slot = shot.slot.clone();
                let c = ctx.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::ScreenshotCallback::new(move |img| {
                    if let Ok(mut s) = slot.lock() {
                        *s = Some(img);
                    }
                    c.request_repaint();
                })));
                shot.stage = 2;
            }
            _ => {
                let img = shot.slot.lock().ok().and_then(|mut s| s.take());
                if let Some(img) = img {
                    let shot = self.shot.take().unwrap();
                    let res = save_cropped(&img, self.canvas_rect, ctx.pixels_per_point(), &shot.path);
                    (self.zoom, self.offset) = shot.saved_view;
                    self.sel = shot.saved_sel;
                    match res {
                        Ok(()) => self.info(format!("Map saved as image: {}", shot.path.display())),
                        Err(e) => self.error(format!("Could not save the image: {e}")),
                    }
                    if self.exit_after_export {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn crops_and_writes_png_and_jpeg() {
        let img = ColorImage::filled([200, 100], egui::Color32::from_rgb(10, 200, 30));
        let dir = std::env::temp_dir().join(format!("ps_img_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for ext in ["png", "jpg"] {
            let f = dir.join(format!("m.{ext}"));
            save_cropped(&img, Rect::from_min_size(egui::pos2(10.0, 10.0), Vec2::new(80.0, 40.0)), 1.0, &f).unwrap();
            let back = image::open(&f).unwrap();
            assert_eq!((back.width(), back.height()), (80, 40));
        }
        assert!(save_cropped(&img, Rect::NOTHING, 1.0, &dir.join("x.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
