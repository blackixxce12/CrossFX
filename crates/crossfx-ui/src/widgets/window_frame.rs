//! The window's own edge and drop shadow, where nobody else draws them.
//!
//! On Linux the compositor frames a window as the user set it up, and CrossFX adds nothing. On
//! Windows the compositor's frame does not follow corners of CrossFX's radius and is switched off
//! (`crossfx-app`, `win::frame`), so the window is made larger than what shows of it by a
//! transparent [`gutter`] on every side — the original's `SHADOW_WIDTH` (`FxWindow.h:44`) — with
//! [`paint_shadow`] in it, and [`paint_edge`] draws a line along the inside of the window.
//!
//! Neither moves, so neither asks for a frame.

use crate::layout::{SHADOW_WIDTH, WINDOW_CORNER_RADIUS};
use crate::theme::Palette;
use egui::{Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2};

/// The shadow's opacity where it meets the window, fading to nothing at the gutter's outer edge.
const SHADOW_ALPHA: f32 = 0.38;
/// Points of a quarter circle the shadow's corners are drawn with.
const CORNER_STEPS: usize = 12;
/// Bands the shadow's fall-off is drawn with.
const FADE_STEPS: usize = 5;
/// How far the shadow reaches in under the window's edge, so that the edge's own anti-aliased
/// pixels have it behind them and no lighter seam shows.
const TUCK: f32 = 0.5;

/// The width of the transparent band round the window, in points at `pixels_per_point`.
///
/// [`SHADOW_WIDTH`] rounded to whole pixels: the window's content starts where the band ends, and
/// between two pixels every line and letter of it would be smeared over both.
#[must_use]
pub fn gutter(pixels_per_point: f32) -> f32 {
    if pixels_per_point.is_finite() && pixels_per_point > 0.0 {
        (SHADOW_WIDTH * pixels_per_point).round().max(1.0) / pixels_per_point
    } else {
        SHADOW_WIDTH
    }
}

/// Paint the shadow of `window` into the `gutter` round it, to go under everything else.
///
/// A ring rather than an [`egui::epaint::Shadow`], which fills the middle as well: the window is
/// see-through where a pane is larger than the view under it, and would be darkened there. The
/// ring also ends at the gutter's outer edge exactly, where the surface does.
pub fn paint_shadow(painter: &Painter, window: Rect, gutter: f32) {
    if window.is_positive() && gutter > 0.0 {
        painter.add(Shape::mesh(shadow_mesh(window, gutter)));
    }
}

fn shadow_mesh(window: Rect, gutter: f32) -> Mesh {
    let radius = WINDOW_CORNER_RADIUS.min(window.width().min(window.height()) / 2.0);
    let inner = window.shrink(radius);
    // Each corner's centre, clockwise from the right-hand bottom one, a quarter turn each.
    let corners = [
        inner.right_bottom(),
        inner.left_bottom(),
        inner.left_top(),
        inner.right_top(),
    ];
    let outline: Vec<(Pos2, Vec2)> = corners
        .into_iter()
        .enumerate()
        .flat_map(|(corner, centre)| {
            (0..=CORNER_STEPS).map(move |step| {
                let turn = corner as f32 + step as f32 / CORNER_STEPS as f32;
                (centre, Vec2::angled(turn * std::f32::consts::FRAC_PI_2))
            })
        })
        .collect();
    let mut rings = vec![(radius - TUCK.min(radius), SHADOW_ALPHA)];
    rings.extend((0..=FADE_STEPS).map(|step| {
        let out = step as f32 / FADE_STEPS as f32;
        (radius + gutter * out, SHADOW_ALPHA * (1.0 - out).powi(2))
    }));

    let mut mesh = Mesh::default();
    let around = outline.len() as u32;
    for (ring, (reach, alpha)) in (0_u32..).zip(rings) {
        let colour = Color32::from_black_alpha((alpha * 255.0).round() as u8);
        for (at, &(centre, direction)) in (0_u32..).zip(&outline) {
            mesh.colored_vertex(centre + direction * reach, colour);
            if ring > 0 {
                let next = (at + 1) % around;
                let (within, without) = ((ring - 1) * around, ring * around);
                mesh.add_triangle(within + at, without + at, without + next);
                mesh.add_triangle(within + at, without + next, within + next);
            }
        }
    }
    mesh
}

/// The width of the line along the window's edge: about a point, in whole pixels.
#[must_use]
pub fn edge_width(pixels_per_point: f32) -> f32 {
    pixels_per_point.round().max(1.0) / pixels_per_point
}

/// Paint the line along the inside of `window`'s edge.
///
/// To go right over the window's background and under all it holds, so that it cuts into nothing.
pub fn paint_edge(painter: &Painter, window: Rect, palette: Palette) {
    let width = edge_width(painter.ctx().pixels_per_point());
    painter.rect_stroke(
        window,
        CornerRadius::same(WINDOW_CORNER_RADIUS as u8),
        Stroke::new(width, palette.window_edge()),
        StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::vec2;

    #[test]
    fn the_gutter_is_the_originals_shadow_width_in_whole_pixels() {
        for (scale, pixels) in [
            (1.0, 5.0),
            (1.25, 6.0),
            (1.5, 8.0),
            (1.75, 9.0),
            (2.0, 10.0),
            (3.0, 15.0),
        ] {
            let points = gutter(scale);
            assert!((points * scale - pixels).abs() < 1e-4, "{scale}: {points}");
            assert!((points - SHADOW_WIDTH).abs() <= 0.5 / scale + 1e-4);
        }
        for nonsense in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(gutter(nonsense), SHADOW_WIDTH);
        }
    }

    #[test]
    fn the_shadow_keeps_to_the_gutter_and_fades_to_nothing_at_its_outer_edge() {
        for size in [vec2(1040.0, 588.0), vec2(550.0, 189.0), vec2(30.0, 20.0)] {
            let window = Rect::from_min_size(egui::pos2(5.0, 5.0), size);
            let mesh = shadow_mesh(window, 5.0);
            assert!(mesh.is_valid());
            let surface = window.expand(5.0);
            for vertex in &mesh.vertices {
                assert!(
                    surface.expand(1e-3).contains(vertex.pos),
                    "{:?} is off the surface",
                    vertex.pos
                );
                let at_the_surfaces_edge = !surface.shrink(1e-2).contains(vertex.pos);
                assert!(!at_the_surfaces_edge || vertex.color.a() == 0);
                // Nothing further in than the tuck: the middle stays clear.
                assert!(!window.shrink(TUCK + 7.0).contains(vertex.pos));
            }
            assert!(mesh.vertices.iter().any(|vertex| vertex.color.a() > 80));
        }
    }

    #[test]
    fn the_shadow_covers_each_place_of_the_ring_once() {
        // Overlapping triangles would blend twice and show as a darker wedge.
        let window = Rect::from_min_size(egui::pos2(5.0, 5.0), vec2(550.0, 189.0));
        let mesh = shadow_mesh(window, 5.0);
        let area: f32 = mesh
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| {
                let [a, b, c] = triangle.map(|index| mesh.vertices[index as usize].pos);
                let (u, v) = (b - a, c - a);
                (u.x * v.y - u.y * v.x) / 2.0
            })
            .sum();
        let rounded = |by: f32| {
            let radius = WINDOW_CORNER_RADIUS + by;
            window.expand(by).area() - (4.0 - std::f32::consts::PI) * radius * radius
        };
        let ring = rounded(5.0) - rounded(-TUCK);
        assert!((area.abs() - ring).abs() < 10.0, "{area} against {ring}");
    }
}
