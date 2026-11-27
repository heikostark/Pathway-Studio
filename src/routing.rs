//! Line routing lives in `pathwaykit::routing`; this wrapper converts egui types.

use eframe::egui::{Pos2, Rect};
pub use pathwaykit::routing::{Hub, Mode, RouteOpts};
use pathwaykit::geom::{Point, Rect as KRect};

fn pt(p: Pos2) -> Point {
    Point::new(p.x, p.y)
}

pub fn route(mode: Mode, a: Pos2, b: Pos2, hint: Option<Pos2>, obstacles: &[Rect]) -> Vec<Pos2> {
    let obs: Vec<KRect> = obstacles.iter().map(|r| KRect::from_min_max(pt(r.min), pt(r.max))).collect();
    pathwaykit::routing::route(mode, pt(a), pt(b), hint.map(pt), &obs).into_iter().map(|p| Pos2::new(p.x, p.y)).collect()
}
