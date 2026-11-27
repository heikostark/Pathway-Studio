//! Vector export: the map is drawn once into an off-screen egui layer; the recorded shapes are
//! translated one by one into SVG elements (so the file looks exactly like the map on screen).

use crate::app::App;
use crate::prefs::{SvgOpts, SvgPage};
use eframe::egui::epaint::{ColorMode, Shape};
use eframe::egui::{self, Color32, Id, LayerId, Order, Pos2, Rect, Vec2};
use std::fmt::Write;

fn rgb(c: Color32) -> String {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    format!("#{r:02x}{g:02x}{b:02x}")
}

fn paint(attr: &str, c: Color32) -> String {
    let a = c.to_srgba_unmultiplied()[3];
    if a == 0 {
        return format!(" {attr}=\"none\"");
    }
    let op = if a == 255 { String::new() } else { format!(" {attr}-opacity=\"{:.3}\"", a as f32 / 255.0) };
    format!(" {attr}=\"{}\"{op}", rgb(c))
}

fn stroke_attrs(width: f32, c: Color32) -> String {
    if width <= 0.0 || c.a() == 0 {
        " stroke=\"none\"".into()
    } else {
        format!("{} stroke-width=\"{:.2}\" stroke-linejoin=\"round\" stroke-linecap=\"round\"", paint("stroke", c), width)
    }
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn pts(p: &[Pos2]) -> String {
    p.iter().map(|q| format!("{:.2},{:.2}", q.x, q.y)).collect::<Vec<_>>().join(" ")
}

/// Append the SVG for `shape` to `out`.
pub fn emit(out: &mut String, shape: &Shape, o: &SvgOpts) {
    match shape {
        Shape::Vec(v) => {
            // runs of line segments with the same stroke (dashed lines!) become one <path>
            let mut i = 0;
            while i < v.len() {
                if let Shape::LineSegment { stroke, .. } = &v[i] {
                    let mut j = i;
                    let mut d = String::new();
                    while let Some(Shape::LineSegment { points, stroke: s2 }) = v.get(j) {
                        if s2 != stroke {
                            break;
                        }
                        let _ = write!(d, "M{:.1} {:.1}L{:.1} {:.1}", points[0].x, points[0].y, points[1].x, points[1].y);
                        j += 1;
                    }
                    if j - i > 1 {
                        if stroke.width > 0.0 {
                            let _ = writeln!(out, "<path d=\"{d}\" fill=\"none\"{}/>", stroke_attrs(stroke.width, stroke.color));
                        }
                        i = j;
                        continue;
                    }
                }
                emit(out, &v[i], o);
                i += 1;
            }
        }
        Shape::Circle(c) => {
            let _ = writeln!(out, "<circle cx=\"{:.2}\" cy=\"{:.2}\" r=\"{:.2}\"{}{}/>", c.center.x, c.center.y, c.radius, paint("fill", c.fill), stroke_attrs(c.stroke.width, c.stroke.color));
        }
        Shape::LineSegment { points, stroke } => {
            if stroke.width > 0.0 {
                let _ = writeln!(out, "<line x1=\"{:.2}\" y1=\"{:.2}\" x2=\"{:.2}\" y2=\"{:.2}\" fill=\"none\"{}/>", points[0].x, points[0].y, points[1].x, points[1].y, stroke_attrs(stroke.width, stroke.color));
            }
        }
        Shape::Path(p) => {
            let (w, col) = match &p.stroke.color {
                ColorMode::Solid(c) => (p.stroke.width, *c),
                _ => (0.0, Color32::TRANSPARENT),
            };
            let tag = if p.closed { "polygon" } else { "polyline" };
            let _ = writeln!(out, "<{tag} points=\"{}\"{}{}/>", pts(&p.points), paint("fill", if p.closed { p.fill } else { Color32::TRANSPARENT }), stroke_attrs(w, col));
        }
        Shape::Rect(r) => {
            let half = r.stroke.width / 2.0;
            let rect = match r.stroke_kind {
                egui::StrokeKind::Inside => r.rect.shrink(half),
                egui::StrokeKind::Outside => r.rect.expand(half),
                egui::StrokeKind::Middle => r.rect,
            };
            let rx = r.corner_radius.nw as f32;
            let _ = writeln!(
                out,
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" rx=\"{:.2}\"{}{}/>",
                rect.min.x,
                rect.min.y,
                rect.width().max(0.0),
                rect.height().max(0.0),
                rx,
                paint("fill", r.fill),
                stroke_attrs(r.stroke.width, r.stroke.color)
            );
        }
        Shape::Text(t) => {
            let Some(sec) = t.galley.job.sections.first() else { return };
            let size = sec.format.font_id.size;
            let color = if sec.format.color == Color32::PLACEHOLDER { t.override_text_color.unwrap_or(t.fallback_color) } else { sec.format.color };
            for row in &t.galley.rows {
                let g = &row.row.glyphs;
                let (Some(first), Some(last)) = (g.first(), g.last()) else { continue };
                let text: String = g.iter().map(|x| x.chr).collect();
                if text.trim().is_empty() {
                    continue;
                }
                let x = t.pos.x + row.pos.x + first.pos.x;
                let y = t.pos.y + row.pos.y + first.pos.y;
                let len = last.pos.x + last.advance_width - first.pos.x;
                let fit = if o.fixed_text_width { format!(" textLength=\"{len:.2}\" lengthAdjust=\"spacingAndGlyphs\"") } else { String::new() };
                let _ = writeln!(
                    out,
                    "<text x=\"{x:.2}\" y=\"{y:.2}\" font-size=\"{size:.2}\" font-family=\"{}\"{fit} xml:space=\"preserve\"{}>{}</text>",
                    esc(&o.family()),
                    paint("fill", color),
                    esc(&text)
                );
            }
        }
        _ => {}
    }
}

fn collect(ctx: &egui::Context, layer: LayerId) -> Vec<Shape> {
    ctx.graphics_mut(|g| {
        let Some(list) = g.get_mut(layer) else { return Vec::new() };
        let shapes: Vec<Shape> = list.all_entries().map(|c| c.shape.clone()).collect();
        // the layer must not appear in the window
        for i in 0..shapes.len() {
            list.reset_shape(egui::layers::ShapeIdx(i));
        }
        shapes
    })
}

fn bounds(shapes: &[Shape]) -> Option<Rect> {
    shapes.iter().map(|s| s.visual_bounding_rect()).filter(|r| r.is_finite() && r.width() > 0.0 || r.height() > 0.0).reduce(|a, b| a.union(b)).filter(|r| r.is_finite())
}

impl App {
    /// Draw the whole map off-screen and return it as an SVG document.
    pub(crate) fn capture_svg(&mut self, ui: &mut egui::Ui) -> Result<String, String> {
        let ctx = ui.ctx().clone();
        if self.layout.is_empty() {
            return Err("the map is empty".into());
        }
        let extent = self.layout.values().fold(0.0f32, |m, p| m.max(p.x.abs()).max(p.y.abs())) + 2000.0;
        let big = Rect::from_center_size(Pos2::ZERO, Vec2::splat(extent * 2.0));
        let (zoom, offset, sel) = (self.zoom, self.offset, std::mem::replace(&mut self.sel, crate::app::Sel::None));
        (self.zoom, self.offset, self.capturing) = (1.0, Vec2::ZERO, true);
        let map_layer = LayerId::new(Order::Foreground, Id::unique("svg_map"));
        let legend_layer = LayerId::new(Order::Foreground, Id::unique("svg_legend"));
        let painter = ctx.layer_painter(map_layer).with_clip_rect(big);
        let resp = ui.interact(Rect::NOTHING, Id::unique("svg_dummy"), egui::Sense::hover());
        self.draw_map(ui, &painter, big, &resp);
        let map_shapes = collect(&ctx, map_layer);
        (self.zoom, self.offset, self.capturing, self.sel) = (zoom, offset, false, sel);

        let o = self.prefs.svg.clone();
        let b = bounds(&map_shapes).ok_or("nothing to draw")?;
        let (lp_shapes, all) = if o.legend {
            let lp = ctx.layer_painter(legend_layer).with_clip_rect(big);
            crate::canvas::draw_legend(&lp, Pos2::new(b.left(), b.bottom() + 16.0), &self.pathway, false, Color32::from_rgb(20, 20, 24), Color32::from_white_alpha(225));
            let sh = collect(&ctx, legend_layer);
            let all = bounds(&sh).map(|l| b.union(l)).unwrap_or(b);
            (sh, all)
        } else {
            (Vec::new(), b)
        };
        let all = all.expand(14.0);
        let legend_shapes = lp_shapes;

        let mut s = String::new();
        let _ = writeln!(s, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        // page: the map is scaled to fit the page minus margins and centred
        let (width, height, vb) = match o.page.portrait_mm(o.custom_mm) {
            None => (format!("{:.0}", all.width()), format!("{:.0}", all.height()), all),
            Some((pw, ph)) => {
                let landscape = if o.page == SvgPage::Custom { false } else if o.auto_orientation { all.width() > all.height() } else { o.landscape };
                let (pw, ph) = if landscape { (ph, pw) } else { (pw, ph) };
                let (iw, ih) = ((pw - 2.0 * o.margin_mm).max(10.0), (ph - 2.0 * o.margin_mm).max(10.0));
                let scale = (iw / all.width()).min(ih / all.height()); // mm per map unit
                let (uw, uh) = (pw / scale, ph / scale);
                let c = all.center();
                (format!("{pw:.1}mm"), format!("{ph:.1}mm"), Rect::from_center_size(c, Vec2::new(uw, uh)))
            }
        };
        let _ = writeln!(s, "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\" viewBox=\"{:.2} {:.2} {:.2} {:.2}\">", vb.min.x, vb.min.y, vb.width(), vb.height());
        let _ = writeln!(s, "<title>{}</title>", esc(&self.pathway.name));
        if !o.transparent {
            let _ = writeln!(s, "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\" fill=\"#ffffff\"/>", vb.min.x, vb.min.y, vb.width(), vb.height());
        }
        for sh in map_shapes.iter().chain(legend_shapes.iter()) {
            emit(&mut s, sh, &o);
        }
        s.push_str("</svg>\n");
        Ok(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, Stroke};
    #[test]
    fn shapes_become_svg_elements() {
        let mut s = String::new();
        let o = SvgOpts::default();
        emit(&mut s, &Shape::circle_filled(pos2(5.0, 6.0), 3.0, Color32::from_rgb(1, 2, 3)), &o);
        emit(&mut s, &Shape::line_segment([pos2(0.0, 0.0), pos2(4.0, 4.0)], Stroke::new(1.5, Color32::BLACK)), &o);
        emit(&mut s, &Shape::rect_filled(Rect::from_min_size(pos2(1.0, 1.0), Vec2::new(10.0, 5.0)), 2.0, Color32::WHITE), &o);
        emit(&mut s, &Shape::convex_polygon(vec![pos2(0.0, 0.0), pos2(3.0, 0.0), pos2(0.0, 3.0)], Color32::RED, Stroke::NONE), &o);
        assert!(s.contains("<circle cx=\"5.00\"") && s.contains("fill=\"#010203\""));
        assert!(s.contains("<line ") && s.contains("<rect ") && s.contains("<polygon "));
    }
}
