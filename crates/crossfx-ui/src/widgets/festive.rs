//! Passive festive overlays: falling snow crystals and twinkling fairy-light garlands.
//!
//! The overlays are painted only from the window's own frames. They advance their clock and ask
//! for another frame only while the meters say sound is flowing (or the visualizer and logo are
//! still settling after it stopped), so in silence the window is not repainted for them, unless
//! the user has them move without sound; see [`UiState::ambient_motion_active`].
//!
//! [`request_frame`] is the one place that asks for those frames, for both views.

use crate::state::UiState;
use crate::theme::Palette;
use egui::{Color32, Pos2, Rect, Shape, Stroke, Ui, pos2};

/// How soon after a frame the ambient overlays ask for the next one while they move. The
/// visualizer's own sheet runs at 30 Hz; this keeps the Lite view and a settled strip from
/// repainting faster than that.
pub const FESTIVE_FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

/// Ask for the frame the ambient decorations move in next, [`FESTIVE_FRAME_INTERVAL`] from now, or
/// for none while they stand still: some thirty a second, with sound or without. egui keeps the
/// earliest request there is, so a frame painted for the pointer or the visualizer meanwhile takes
/// this one's place and none is added.
///
/// A minimised window runs no view and asks for nothing here, and hidden to the tray there is no
/// window; behind a lock screen [`UiState::out_of_sight`] says so. `tail` as in
/// [`UiState::ambient_motion_active`].
pub fn request_frame(ctx: &egui::Context, state: &UiState, tail: bool) {
    if state.ambient_motion_active(tail) {
        ctx.request_repaint_after(FESTIVE_FRAME_INTERVAL);
    }
}

/// The decorations' seconds in a second of the clock. Their speeds were chosen when a frame counted
/// for a sixtieth of a second whatever it had taken, at thirty frames a second.
const PACE: f64 = 0.5;

/// How much faster snow falls while sound is flowing.
const SNOW_AUDIO_BOOST: f64 = 1.15;

/// Number of snowflakes in [`paint_snow`].
const FLAKES: usize = 42;

/// Deterministic clocks for ambient snow and garland animations.
///
/// Each moving overlay has its own continuous `f64` phase. Snow's phase accumulates
/// `dt * boost` in [`FestiveAnimation::advance`], so sound starting or stopping changes its
/// speed without changing the integrated position it was already at; and none of the phases
/// wraps hourly (the old shared clock's `% 3600` reset every particle and twinkle at once).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FestiveAnimation {
    elapsed: f64,
    snow_phase: f64,
    garland_phase: f64,
    /// When the last frame that moved them was, on egui's clock; `None` at rest.
    last: Option<f64>,
}

impl FestiveAnimation {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            elapsed: 0.0,
            snow_phase: 0.0,
            garland_phase: 0.0,
            last: None,
        }
    }

    /// Bring the clocks to the frame at `now`, on egui's clock, while the overlays are `moving`
    /// ([`UiState::ambient_motion_active`]); `audio_active` as in [`Self::advance`].
    ///
    /// By the time between the frames and not by their number: in a silent window the pointer
    /// moving over it is what most frames are for, and the snow would race along with it. The
    /// first frame after a rest moves nothing, however long the rest was.
    pub fn tick(&mut self, now: f64, moving: bool, audio_active: bool) {
        let last = std::mem::replace(&mut self.last, moving.then_some(now));
        if let (true, Some(last)) = (moving, last) {
            self.advance(((now - last) * PACE) as f32, audio_active);
        }
    }

    /// Advance the ambient clocks by `dt` seconds. `audio_active` is whether sound is flowing
    /// and the power is on; it boosts only the snow's speed, integrated into `snow_phase`. The
    /// callers advance the clocks only while the overlays move; at rest they hold their last
    /// values, so nothing asks for a repaint.
    pub fn advance(&mut self, dt: f32, audio_active: bool) {
        if dt.is_finite() && dt > 0.0 {
            let dt = f64::from(dt.min(0.25));
            let boost = if audio_active { SNOW_AUDIO_BOOST } else { 1.0 };
            self.elapsed += dt;
            self.snow_phase += dt * boost;
            self.garland_phase += dt;
        }
    }

    /// The shared unboosted ambient clock, in seconds, for the rainbow wordmark.
    #[must_use]
    pub fn elapsed(&self) -> f32 {
        self.elapsed as f32
    }

    /// The integrated snow clock: its position is continuous across audio start/stop and
    /// never jumps at an hour boundary.
    #[must_use]
    pub const fn snow_phase(&self) -> f64 {
        self.snow_phase
    }

    /// The integrated garland twinkle clock, in seconds.
    #[must_use]
    pub const fn garland_phase(&self) -> f64 {
        self.garland_phase
    }
}

/// Deterministic snowflake state for `phase`: `(centre, radius, depth)` in `clip`.
fn snowflake(index: usize, clip: Rect, phase: f64) -> (Pos2, f32, f32) {
    let seed_x = f64::from(hash01(index as u32, 17));
    let seed_y = f64::from(hash01(index as u32, 53));
    let depth = f64::from(hash01(index as u32, 97)); // 0 = far, 1 = near
    let speed = 14.0 + depth * 26.0;
    let radius = 1.2 + depth * 2.4;
    let sway_amp = 4.0 + depth * 9.0;
    let sway_freq = 0.7 + f64::from(hash01(index as u32, 131)) * 1.1;
    let w = f64::from(clip.width().max(1.0));
    let h = f64::from(clip.height().max(1.0));

    let y_travel = (seed_y * h + phase * speed).rem_euclid(h + 16.0);
    let y = f64::from(clip.top()) - 8.0 + y_travel;
    let x = f64::from(clip.left())
        + (seed_x * w + (phase * sway_freq + seed_y * std::f64::consts::TAU).sin() * sway_amp)
            .rem_euclid(w);
    (pos2(x as f32, y as f32), radius as f32, depth as f32)
}

/// Paint multi-depth falling snowflakes clipped inside `window`, at the integrated `phase`.
pub fn paint_snow(ui: &Ui, window: Rect, phase: f64, palette: Palette) {
    if !window.is_positive() {
        return;
    }
    let clip = window.shrink(4.0);
    let painter = ui.painter_at(clip);
    let snow_tint = if palette.is_dark() {
        Color32::from_rgb(240, 248, 255)
    } else {
        Color32::from_rgb(130, 175, 220)
    };

    for i in 0..FLAKES {
        let (center, radius, depth) = snowflake(i, clip, phase);

        let alpha = ((0.22 + depth * 0.45) * 255.0).round() as u8;
        let colour =
            Color32::from_rgba_unmultiplied(snow_tint.r(), snow_tint.g(), snow_tint.b(), alpha);

        if depth > 0.68 {
            // Crisp 6-spoke crystal with soft halo.
            let halo_alpha = (f32::from(alpha) * 0.28).round() as u8;
            painter.circle_filled(
                center,
                radius * 1.7,
                Color32::from_rgba_unmultiplied(
                    snow_tint.r(),
                    snow_tint.g(),
                    snow_tint.b(),
                    halo_alpha,
                ),
            );
            let stroke = Stroke::new(1.0, colour);
            for arm in 0..3 {
                let angle = arm as f32 * (std::f32::consts::PI / 3.0) + (phase * 0.35) as f32;
                let dx = angle.cos() * radius;
                let dy = angle.sin() * radius;
                painter.line_segment(
                    [
                        pos2(center.x - dx, center.y - dy),
                        pos2(center.x + dx, center.y + dy),
                    ],
                    stroke,
                );
            }
        } else {
            painter.circle_filled(center, radius, colour);
        }
    }
}

/// The twinkle brightness of bulb `index` at the integrated `phase`, before the audio boost.
fn garland_twinkle(index: usize, phase: f64) -> f32 {
    let phase_offset = index as f64 * 1.17;
    (0.55 + 0.45 * (phase * 2.6 + phase_offset).sin()) as f32
}

/// Paint a decorative catenary wire with twinkling fairy lights below the titlebar divider.
pub fn paint_garland(
    ui: &Ui,
    window: Rect,
    divider_y: f32,
    phase: f64,
    audio_active: bool,
    palette: Palette,
) {
    if !window.is_positive() {
        return;
    }
    let painter = ui.painter_at(window.shrink(4.0));
    let left = window.left() + 22.0;
    let right = window.right() - 22.0;
    let span = (right - left).max(40.0);
    let swags = if span > 700.0 { 7 } else { 4 };
    let sag = 10.5_f32;
    let wire_colour = if palette.is_dark() {
        Color32::from_rgba_unmultiplied(54, 88, 66, 210)
    } else {
        Color32::from_rgba_unmultiplied(46, 78, 56, 200)
    };

    let bulb_colours = [
        Color32::from_rgb(245, 72, 82),   // ruby red
        Color32::from_rgb(255, 206, 72),  // warm gold
        Color32::from_rgb(66, 212, 134),  // emerald
        Color32::from_rgb(86, 204, 248),  // ice cyan
        Color32::from_rgb(255, 240, 210), // warm white
    ];

    let swag_w = span / swags as f32;
    let mut bulb_index = 0_usize;

    for s in 0..swags {
        let sx0 = left + s as f32 * swag_w;
        let mut pts = Vec::with_capacity(13);
        for step in 0..=12 {
            let u = step as f32 / 12.0;
            let x = sx0 + u * swag_w;
            let drop = 4.0 * u * (1.0 - u) * sag;
            pts.push(pos2(x, divider_y + drop));
        }
        painter.add(Shape::line(pts, Stroke::new(1.3, wire_colour)));

        for sub in [0.22_f32, 0.50, 0.78] {
            let bx = sx0 + sub * swag_w;
            let by = divider_y + 4.0 * sub * (1.0 - sub) * sag + 2.8;
            let pos = pos2(bx, by);

            let base = bulb_colours[bulb_index % bulb_colours.len()];
            let twinkle = garland_twinkle(bulb_index, phase);
            let boost = if audio_active { 1.0 } else { 0.82 };
            let intensity = (twinkle * boost).clamp(0.25, 1.0);

            // Socket cap.
            painter.rect_filled(
                Rect::from_center_size(pos2(bx, by - 2.6), egui::vec2(2.8, 2.2)),
                egui::CornerRadius::same(1),
                wire_colour,
            );

            // Outer soft radial glow.
            painter.circle_filled(
                pos,
                7.2,
                Color32::from_rgba_unmultiplied(
                    base.r(),
                    base.g(),
                    base.b(),
                    (intensity * 36.0).round() as u8,
                ),
            );
            painter.circle_filled(
                pos,
                4.3,
                Color32::from_rgba_unmultiplied(
                    base.r(),
                    base.g(),
                    base.b(),
                    (intensity * 90.0).round() as u8,
                ),
            );
            // Bright bulb core.
            let core = base.lerp_to_gamma(Color32::WHITE, 0.32 * intensity);
            painter.circle_filled(
                pos,
                2.5,
                Color32::from_rgba_unmultiplied(
                    core.r(),
                    core.g(),
                    core.b(),
                    (180.0 + intensity * 75.0).round() as u8,
                ),
            );
            bulb_index += 1;
        }
    }
}

/// Deterministic `0.0..=1.0` hash from two integers for particle placement.
fn hash01(a: u32, b: u32) -> f32 {
    let mut x = a.wrapping_mul(0x9E37_79B9) ^ b.wrapping_mul(0x85EB_CA6B);
    x ^= x >> 13;
    x = x.wrapping_mul(0xC2B2_AE35);
    x ^= x >> 16;
    (x & 0x00FF_FFFF) as f32 / 16_777_215.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::ThemeMode;

    #[test]
    fn snow_and_garland_paint_without_panicking() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, egui::vec2(1040.0, 588.0));
        let palette = Palette::new(ThemeMode::Dark);
        let mut anim = FestiveAnimation::new();
        anim.advance(0.5, true);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            },
            |ui| {
                paint_snow(ui, rect, anim.snow_phase(), palette);
                paint_garland(ui, rect, 57.0, anim.garland_phase(), true, palette);
            },
        );
        output.textures_delta.clear();
        assert!(output.shapes.len() > 20);
    }

    #[test]
    fn the_festive_clock_ignores_invalid_and_negative_steps() {
        let mut anim = FestiveAnimation::new();
        anim.advance(f32::NAN, false);
        anim.advance(f32::INFINITY, false);
        anim.advance(-1.0, false);
        assert_eq!(anim.elapsed(), 0.0);
        anim.advance(0.25, false);
        assert_eq!(anim.elapsed(), 0.25);
        anim.advance(1.0, false);
        assert!((anim.elapsed() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn the_festive_clock_goes_by_the_time_and_not_by_the_frames() {
        // Ten seconds: thirty frames a second, and a pointer moving on a 144 Hz display.
        for rate in [30_u32, 144] {
            let mut anim = FestiveAnimation::new();
            for frame in 0..=rate * 10 {
                anim.tick(f64::from(frame) / f64::from(rate), true, false);
            }
            assert!(
                (f64::from(anim.elapsed()) - 10.0 * PACE).abs() < 1e-3,
                "{rate} Hz: {}",
                anim.elapsed()
            );
        }
    }

    #[test]
    fn a_rest_is_not_made_up_for() {
        let mut anim = FestiveAnimation::new();
        anim.tick(1.0, true, false);
        anim.tick(1.1, true, false);
        let moved = anim.clone();
        anim.tick(1.2, false, false);
        assert_eq!(anim.elapsed(), moved.elapsed(), "it holds still");
        anim.tick(900.0, true, false);
        assert_eq!(anim.elapsed(), moved.elapsed(), "and goes on from there");
        anim.tick(900.1, true, false);
        assert!(anim.elapsed() > moved.elapsed());
    }

    #[test]
    fn snow_moves_without_teleporting_when_sound_starts_or_stops() {
        // The old clock multiplied its accumulated elapsed time by the audio boost when it
        // painted, so toggling `audio_active` at t = 5 s teleported every flake 10–30 px.
        let mut anim = FestiveAnimation::new();
        for _ in 0..20 {
            anim.advance(0.25, false);
        }
        assert!((anim.elapsed() - 5.0).abs() < 1e-5);
        // Tall enough that no flake crosses its wrap boundary in this test.
        let clip = Rect::from_min_size(pos2(0.0, 0.0), egui::vec2(1000.0, 5000.0));
        let positions = |anim: &FestiveAnimation| -> Vec<Pos2> {
            (0..FLAKES)
                .map(|i| snowflake(i, clip, anim.snow_phase()).0)
                .collect()
        };

        let before = positions(&anim);
        let phase_before = anim.snow_phase();
        let dt = 0.01_f32;
        anim.advance(dt, true);
        assert!(
            (anim.snow_phase() - phase_before - f64::from(dt) * SNOW_AUDIO_BOOST).abs() < 1e-9,
            "sound boosts the integrated phase"
        );
        let after_start = positions(&anim);
        for (index, (a, b)) in before.iter().zip(&after_start).enumerate() {
            let moved = (*a - *b).length();
            assert!(
                moved < 1.0,
                "flake {index} jumped {moved} px when sound started"
            );
        }

        let phase_before = anim.snow_phase();
        anim.advance(dt, false);
        assert!(
            (anim.snow_phase() - phase_before - f64::from(dt)).abs() < 1e-9,
            "stopping sound keeps the phase continuous"
        );
        let after_stop = positions(&anim);
        for (index, (a, b)) in after_start.iter().zip(&after_stop).enumerate() {
            let moved = (*a - *b).length();
            assert!(
                moved < 1.0,
                "flake {index} jumped {moved} px when sound stopped"
            );
        }
        // The shared clock is unboosted, so the wordmark and garland phases stay apart.
        assert!((anim.elapsed() - 5.02).abs() < 1e-4);
        assert!((anim.garland_phase() - 5.02).abs() < 1e-6);
    }

    #[test]
    fn the_festive_phases_do_not_reset_at_the_hour_boundary() {
        let mut anim = FestiveAnimation::new();
        for _ in 0..14_399 {
            anim.advance(0.25, false); // 3599.75 s
        }
        anim.advance(0.15, false); // 3599.9 s
        let elapsed = f64::from(anim.elapsed());
        assert!((elapsed - 3599.9).abs() < 1e-3, "{elapsed}");
        let snow = anim.snow_phase();
        let garland = anim.garland_phase();
        let twinkle_before = garland_twinkle(0, garland);
        anim.advance(0.2, false);
        assert!(
            anim.elapsed() > 3600.0,
            "no hourly wrap: {}",
            anim.elapsed()
        );
        assert!((anim.snow_phase() - snow - 0.2).abs() < 1e-6);
        assert!((anim.garland_phase() - garland - 0.2).abs() < 1e-6);
        let twinkle_after = garland_twinkle(0, anim.garland_phase());
        assert!(
            (twinkle_after - twinkle_before).abs() < 0.3,
            "garland twinkle jumped from {twinkle_before} to {twinkle_after} across the hour"
        );
    }
}
