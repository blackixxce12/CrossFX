//! The 960 × 120 spectrum strip above the Pro view's controls.
//!
//! Port of `FxVisualizer` (`fxsound/Source/GUI/FxVisualizer.cpp`, `.h:51-53`). The original is a
//! JUCE component that owns no DSP at all: it asks the controller for ten band levels, shifts them
//! through a small history, and fills one `Path` of a hundred rectangles with a single vertical
//! gradient. This widget does the same, and nothing else — the analysis lives in
//! `crossfx_dsp::SpectrumAnalyser` and arrives here as [`UiState::spectrum`].
//!
//! ## What one hundred bars mean
//!
//! There are ten *bands* (`FxController::NUM_SPECTRUM_BANDS`, `FxController.h:45`) and ten *bars*
//! per band (`FxVisualizer::NUM_BARS`, `FxVisualizer.h:53`). A band's ten bars are not ten
//! frequencies: they are the last five frames of that one band, mirrored about the middle bar, so
//! each band looks like a little ripple spreading outwards from its centre
//! (`FxVisualizer.cpp:107-129`, resolved in `docs/spec/04-equalizer-visualizer.md` §B6). The mirror
//! is deliberately off by one — bar 4 shows the previous frame while bar 6 shows the one before
//! that — which is what makes the animation appear to flow left to right. That asymmetry is
//! reproduced exactly in [`ripple`].
//!
//! ## Deliberate improvements over the original
//!
//! 1. **The animation is driven by elapsed time, not by timer ticks.** The original advances its
//!    history once per vblank callback that clears a fixed `1.0 / 30.0` gate
//!    (`FxVisualizer.cpp:58-70`), with a process-wide `static` holding the last timestamp, so the
//!    ripple speed follows whatever rate the callback happens to fire at. Here
//!    [`VisualizerAnimation::advance`] steps the history on an even grid of its own
//!    (`super::cadence`), a thirtieth of a second apart or, where the display's refresh is known,
//!    the whole number of refreshes nearest to it; the decay goes by the clock.
//! 2. **Idle fades instead of snapping.** `pause()` calls `reset()`, which zeroes all hundred
//!    entries in one frame (`FxVisualizer.cpp:82-105`) — the meter collapses to a flat line
//!    between two frames. Here the level envelope releases with [`RELEASE_TAU_SECS`], so the bars
//!    fall away over about a second and reach the same flat line. The end state is identical; only
//!    the transition differs.
//! 3. **No frames once it has settled.** The original drops to a 10 fps timer while idle
//!    (`FxVisualizer.cpp:95`), redrawing a flat line ten times a second for as long as nothing
//!    plays. Here a settled strip asks for nothing ([`VisualizerAnimation::repaint_interval`]):
//!    the window's pump notices the sound coming back (0.4.0 design §12).
//! 4. **A hold-and-release envelope in front of the history.** The original has no GUI-side
//!    smoothing or peak hold whatsoever (`docs/spec/04-equalizer-visualizer.md` §B4); all temporal
//!    shaping is the DSP's one-pole mean-square smoother. [`hold_release`] adds an envelope with an
//!    *instant* attack and a release equal to that same smoother's own decay — τ = 0.2 s on the
//!    square-rooted level. Because a one-pole cannot fall faster than its time constant, the
//!    envelope is a mathematical no-op while frames keep arriving, and only takes over when they
//!    stop: a stalled analyser, a device switch, or the power going off. That is the whole point of
//!    it — it is a graceful continuation of the DSP's decay, not a second smoother in series.
//!
//! Everything else — the bar pitch, the 0 → 0.01 floor, the `GraphHigh` → `GraphLow` → `GraphHigh`
//! gradient in component space, the 0.75 alpha while no audio flows, the desaturated palette when
//! the power is off — is reproduced as the original draws it, except that the light palette's
//! grey is one that can be seen, where the original's is white on a light grey panel
//! ([`crate::theme::Palette::greyed`], 0.4.0 audit #24).

use std::time::{Duration, Instant};

use egui::{Color32, CornerRadius, Mesh, Pos2, Rect, Shape, Ui, pos2, vec2};

use crossfx_core::{NUM_SPECTRUM_BARS, SpectrumFrame, VisualizerStyle};

use crate::layout::visualizer as geometry;
use crate::state::UiState;
use crate::theme::{FxColor, Palette};
use crate::widgets::cadence::{Cadence, Refresh};

/// Spectrum bands the DSP reports (`FxController::NUM_SPECTRUM_BANDS`, `FxController.h:45`).
///
/// `crossfx_core` calls the same ten `NUM_SPECTRUM_BARS`, because the original picks ten bars per
/// band and ten bands, and the two numbers are equal by coincidence rather than by construction.
pub const NUM_BANDS: usize = NUM_SPECTRUM_BARS;

/// History bars drawn per band (`FxVisualizer::NUM_BARS`, `FxVisualizer.h:53`).
pub const NUM_BARS: usize = geometry::NUM_BARS;

/// Rectangles in one frame (`FxVisualizer.cpp:146`).
pub const BAR_COUNT: usize = NUM_BANDS * NUM_BARS;

/// Left edge of the first bar (`FxVisualizer.cpp:143`).
pub const BAR_X0: f32 = 27.0;

/// Distance from one bar's left edge to the next (`FxVisualizer.cpp:144`).
///
/// `9.1` is written as a `double` there and narrowed to `float` on assignment, so the hundredth
/// bar lands a ten-thousandth of a point away from `27 + 99 × 9.1`. [`bar_lefts`] accumulates, as
/// the original does, rather than multiplying.
pub const BAR_PITCH: f32 = 9.1;

/// Width of one bar (`FxVisualizer.cpp:151`).
pub const BAR_WIDTH: f32 = 4.0;

/// Height of a full-scale bar (`FxVisualizer.cpp:149`: `band_value * 100.0f`).
pub const BAR_FULL_HEIGHT: f32 = 100.0;

/// The value substituted for an exactly-zero bar, so silence still draws a one-point line rather
/// than nothing at all (`FxVisualizer.cpp:148`).
pub const FLOOR_VALUE: f32 = 0.01;

/// Corner radius of the panel behind the bars (`FxVisualizer.cpp:136`).
pub const CORNER_RADIUS: f32 = crate::layout::PANEL_CORNER_RADIUS;

/// Height over which the gradient runs, in component coordinates (`FxVisualizer.cpp:185-189`).
///
/// The component is 120 points tall but the gradient is defined from y = 0 to y = 100; JUCE clamps
/// to the end colour past the last stop, so rows 100..120 stay `GraphHigh`.
pub const GRADIENT_SPAN: f32 = 100.0;

/// Where `GraphLow` sits in the ramp (`FxVisualizer.cpp:191`: `addColour(0.5f, GraphLow)`).
pub const GRADIENT_MID: f32 = 0.5;

/// Gradient alpha while audio is flowing (`FxVisualizer.cpp:182`).
pub const ALPHA_ACTIVE: f32 = 1.0;

/// Gradient alpha while it is not (`FxVisualizer.cpp:179`).
pub const ALPHA_IDLE: f32 = 0.75;

/// Release time constant of the level envelope, in seconds.
///
/// `SPECTRUM_DEFAULT_TIME_CONSTANT = 10.0` (`dsp/ptutil/include/spectrum.h:47`, used at
/// `dsp/ptutil/DspUtil/spectrum/spectrumSet.cpp:47`) is 10 nepers per second on the *mean square*,
/// i.e. τ = 0.1 s there and τ = 0.2 s on the square-rooted level the visualizer draws. Matching it
/// exactly is what makes [`hold_release`] invisible on live data — see the module docs.
pub const RELEASE_TAU_SECS: f32 = 0.2;

/// Below this a level is snapped to exactly zero.
///
/// An exponential release never reaches zero, but [`bar_height`] only substitutes the one-point
/// floor for an *exactly* zero bar, as the original does. Without a snap the idle meter would draw
/// sub-point slivers for ever instead of the flat line `reset()` produces, and would never stop
/// asking for 30 Hz repaints. [`FLOOR_VALUE`] is the natural place to snap: a level below it draws
/// a bar shorter than the line the original substitutes for silence, so there is nothing left to
/// see. Reached about 0.9 s after the signal stops (τ · ln 100).
pub const SETTLE_FLOOR: f32 = FLOOR_VALUE;

/// Largest number of history steps one [`VisualizerAnimation::advance`] will run.
///
/// The history is [`NUM_BARS`] deep, so ten steps replace every bar in it: after a stall longer
/// than a third of a second, catching up frame by frame would burn time producing a picture
/// identical to the one ten steps give.
const MAX_CATCHUP_STEPS: usize = NUM_BARS;

/// Upper bound on one frame's delta, so a resumed-from-suspend frame cannot dump a minute of
/// backlog into the accumulator.
const MAX_DELTA_SECS: f32 = 1.0;

/// The soonest the strip asks for a frame, for a step that fell due while this one was painted.
const SOONEST: Duration = Duration::from_micros(100);

/// Peak-hold and history state, kept across frames.
///
/// This is the whole of the widget's memory: a released level per band, the mirrored history per
/// band, and when the next 30 Hz step is due. It is pure data with no egui dependency, so the
/// ripple and the envelope can be — and are — tested without a rendering context.
#[derive(Debug, Clone, PartialEq)]
pub struct VisualizerAnimation {
    /// The held level of each band, after [`hold_release`].
    level: [f32; NUM_BANDS],
    /// Each band's ten history bars, newest in the middle (`FxVisualizer::band_graph_`).
    graph: [[f32; NUM_BARS]; NUM_BANDS],
    /// Smoothly decaying peak-hold per band for the bars and LED-matrix styles.
    peaks: [f32; NUM_BANDS],
    /// Continuous animation phase for the wave, pulse and aurora styles; advances only while
    /// the strip is unsettled, so a resting strip holds still.
    phase: f32,
    /// The ripple's steps.
    cadence: Cadence,
    /// When the last frame was, on egui's clock.
    last: f64,
    /// What the window says of the frame being painted.
    frame: Option<FrameStart>,
}

/// What the window knows of the frame it is painting and egui does not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameStart {
    /// When it began: egui's time of the frame, on the system's clock.
    pub at: Instant,
    /// The display's refresh, where the system tells it.
    pub refresh: Option<Refresh>,
}

impl Default for VisualizerAnimation {
    fn default() -> Self {
        Self::new()
    }
}

impl VisualizerAnimation {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            level: [0.0; NUM_BANDS],
            graph: [[0.0; NUM_BARS]; NUM_BANDS],
            peaks: [0.0; NUM_BANDS],
            phase: 0.0,
            cadence: Cadence::new(),
            last: 0.0,
            frame: None,
        }
    }

    /// What the window knows of the frame it is about to paint. Without it the strip goes by
    /// egui's time alone.
    pub const fn set_frame(&mut self, frame: FrameStart) {
        self.frame = Some(frame);
    }

    /// Clear every bar, as `FxVisualizer::reset` does (`FxVisualizer.cpp:99-105`).
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// The hundred bars in paint order: band 0's ten, then band 1's, and so on.
    #[must_use]
    pub fn bars(&self) -> &[f32] {
        self.graph.as_slice().as_flattened()
    }

    /// `true` once every bar and every held level is exactly zero — the state `reset()` leaves the
    /// original in, and the point at which the widget stops asking for 30 Hz repaints.
    #[must_use]
    pub fn is_settled(&self) -> bool {
        self.level.iter().all(|&l| l == 0.0)
            && self.peaks.iter().all(|&p| p == 0.0)
            && self.bars().iter().all(|&b| b == 0.0)
    }

    /// How long after the last [`Self::advance`] the strip wants its next frame: at the next step
    /// while anything in it is still moving — the original's 30 fps (`FxVisualizer.cpp:78`) — and
    /// never once it has settled.
    ///
    /// The original keeps a 10 fps timer running while idle (`:95`), which redraws a flat line
    /// ten times a second for as long as nothing plays. Nothing here needs it: sound coming back
    /// reaches the window through its pump, which wakes for the engine's news and looks at the
    /// meters at least once a second (0.4.0 design §12), and the first frame with sound in it
    /// unsettles the strip again.
    #[must_use]
    pub fn repaint_interval(&self) -> Option<Duration> {
        let due = self.cadence.due()?;
        Some(Duration::try_from_secs_f64(due - self.last).unwrap_or_default())
    }

    /// Bring the animation to the frame at `now`, in seconds on egui's clock.
    ///
    /// `spectrum` is the latest band levels and `active` is [`UiState::audio_active`] (and the
    /// power state — see [`VisualizerWidget::show`]). The envelope is updated every call from the
    /// time since the last one, which is what makes the decay frame-rate independent; the history
    /// ripples on its own even grid of 30 Hz (`super::cadence`).
    ///
    /// When `active` is false the bands are fed zero, which is how the original's
    /// `FxController::getSpectrumBandValues` behaves too — it substitutes a constant for every
    /// band while audio is off (`FxController.cpp:2896-2903`) and the component is reset anyway.
    pub fn advance(&mut self, spectrum: &SpectrumFrame, active: bool, now: f64) {
        let dt = (now - std::mem::replace(&mut self.last, now)) as f32;
        let dt = if dt.is_finite() {
            dt.clamp(0.0, MAX_DELTA_SECS)
        } else {
            0.0
        };

        let decay = decay_factor(dt, RELEASE_TAU_SECS);
        for ((level, peak), &raw) in self
            .level
            .iter_mut()
            .zip(self.peaks.iter_mut())
            .zip(spectrum.iter())
        {
            let incoming = if active { sanitise(raw) } else { 0.0 };
            *level = hold_release(*level, incoming, decay);
            let decayed_peak = (*peak - dt * 0.9).max(0.0);
            let next_peak = (*level).max(decayed_peak);
            *peak = if next_peak < SETTLE_FLOOR {
                0.0
            } else {
                next_peak
            };
        }

        let refresh = self.frame.and_then(|frame| frame.refresh);
        let steps = self.cadence.steps(now, refresh);
        for _ in 0..steps.min(MAX_CATCHUP_STEPS) {
            for (bars, &level) in self.graph.iter_mut().zip(self.level.iter()) {
                ripple(bars, level);
            }
        }
        if !self.is_settled() {
            self.phase = (self.phase + dt * 2.4) % (std::f32::consts::TAU * 64.0);
        }
        if self.is_settled() {
            self.cadence.rest();
        }
    }
}

/// The spectrum strip.
///
/// Purely a renderer: it reads [`UiState`], animates the scratch state it was handed, paints, and
/// emits no [`crate::state::UiAction`] because the original is not interactive — it takes no mouse
/// input at all (`FxVisualizer.cpp:38`: `setOpaque(false)` and no listener).
pub struct VisualizerWidget<'a> {
    state: &'a UiState,
    animation: &'a mut VisualizerAnimation,
}

impl<'a> VisualizerWidget<'a> {
    pub fn new(state: &'a UiState, animation: &'a mut VisualizerAnimation) -> Self {
        Self { state, animation }
    }

    /// Animate and draw into an exact rectangle — `layout::pro::visualizer()`, 960 × 120.
    ///
    /// Two independent flags drive the look, exactly as in the original:
    ///
    /// * `state.audio_active` (`FxController::isAudioProcessing`) sets the gradient alpha and
    ///   whether the bars move (`FxVisualizer.cpp:60-70,179-182`).
    /// * `state.controls_enabled()` (`Component::isEnabled`, set from the power state at
    ///   `FxProView.cpp:122`) desaturates the gradient and freezes the history — `update()` returns
    ///   immediately when disabled (`FxVisualizer.cpp:107-110`) and `enablementChanged()` resets it
    ///   (`FxVisualizer.cpp:158-169`).
    ///
    /// Note that the alpha follows audio activity even when the component is disabled, because
    /// `calcGradient` never looks at the enabled flag for it (`FxVisualizer.cpp:179-182`).
    pub fn show(self, ui: &mut Ui, rect: Rect, palette: Palette) {
        let enabled = self.state.controls_enabled();
        let audio_active = self.state.audio_active;
        let now = ui.input(|i| i.time);

        let intensity = self.state.effective_visualizer_intensity();
        let spectrum = self.state.spectrum.map(|level| intensify(level, intensity));
        self.animation
            .advance(&spectrum, audio_active && enabled, now);

        let style = self.state.effective_visualizer_style();
        paint_styled(
            ui,
            rect,
            palette,
            enabled,
            audio_active,
            style,
            self.animation,
        );

        // At the next step while anything is still moving; nothing once it has settled (see
        // `repaint_interval`). egui counts from now, the step is due counted from the frame's
        // beginning. Never zero, which egui takes for two frames at once.
        if let Some(interval) = self.animation.repaint_interval() {
            let spent = self
                .animation
                .frame
                .map_or(Duration::ZERO, |f| f.at.elapsed());
            ui.ctx()
                .request_repaint_after(interval.saturating_sub(spent).max(SOONEST));
        }
    }
}

/// Zero anything outside `0.0..=1.0`, as the GUI re-checks before storing a band value
/// (`FxVisualizer.cpp:116-119`).
///
/// A NaN fails the range test and is zeroed too, which the original's pair of comparisons does not
/// do — there it would poison the history for five frames.
#[must_use]
pub fn sanitise(value: f32) -> f32 {
    if (0.0..=1.0).contains(&value) {
        value
    } else {
        0.0
    }
}

/// A band's level as the strip shows it at `intensity`, 1.0 being the original's.
///
/// Above it a quiet band rises by the whole of `intensity` and a loud one by less and less, full
/// scale staying full scale: a plain multiplication would press every loud band flat against the
/// top. The curve is steeper than the envelope's release nowhere, so [`hold_release`] stays the
/// no-op on live sound it is without it. Below, every band is simply lower.
///
/// What is drawn only: the sound and what the analysis reports of it are as they were, and so the
/// strip answers alike for the speakers and the microphone, in every style and every sound mode.
#[must_use]
pub fn intensify(level: f32, intensity: f32) -> f32 {
    let level = sanitise(level);
    if !intensity.is_finite() || intensity <= 0.0 {
        level
    } else if intensity > 1.0 {
        intensity * level / (1.0 + (intensity - 1.0) * level)
    } else {
        intensity * level
    }
}

/// One frame's worth of exponential decay: `exp(-dt / tau)`.
///
/// Multiplicative in `dt`, so N small steps decay exactly as much as one step of their sum — that
/// is the property that makes the animation frame-rate independent.
#[must_use]
pub fn decay_factor(dt: f32, tau: f32) -> f32 {
    if !dt.is_finite() || dt <= 0.0 || tau <= 0.0 {
        return 1.0;
    }
    (-dt / tau).exp()
}

/// The level envelope: follow a rising band instantly, release a falling one by `decay`.
///
/// `decay` comes from [`decay_factor`] with [`RELEASE_TAU_SECS`]. Values that fall below
/// [`SETTLE_FLOOR`] snap to exactly zero so that [`bar_height`] draws the original's one-point
/// floor line rather than an invisible sliver.
#[must_use]
pub fn hold_release(previous: f32, incoming: f32, decay: f32) -> f32 {
    let incoming = sanitise(incoming);
    let released = if previous.is_finite() {
        previous * decay
    } else {
        0.0
    };
    let held = incoming.max(released);
    if held < SETTLE_FLOOR { 0.0 } else { held }
}

/// Shift one band's ten-bar history and drop `value` into the middle.
///
/// The exact unrolled form of `FxVisualizer::update`'s inner loop (`FxVisualizer.cpp:121-127`),
/// which reads `j + 1` while writing `j` and `9 - j`. Resolved, the outgoing bars are
///
/// ```text
/// bar   0     1     2     3     4     5    6     7     8     9
/// shows v-5   v-4   v-3   v-2   v-1   v    v-2   v-3   v-4   v-5
/// ```
///
/// so the left half runs one frame ahead of the right half. That off-by-one is the original's, and
/// it is the reason the ripple reads as flowing outwards rather than pulsing symmetrically.
pub fn ripple(bars: &mut [f32; NUM_BARS], value: f32) {
    let [_, o1, o2, o3, o4, o5, ..] = *bars;
    bars[0] = o1;
    bars[9] = o1;
    bars[1] = o2;
    bars[8] = o2;
    bars[2] = o3;
    bars[7] = o3;
    bars[3] = o4;
    bars[6] = o4;
    bars[4] = o5;
    bars[5] = sanitise(value);
}

/// Height in points of a bar holding `value` (`FxVisualizer.cpp:148-149`).
///
/// An exactly-zero bar becomes [`FLOOR_VALUE`], so silence draws a one-point line across the
/// middle of the strip instead of disappearing. The clamp is defensive: callers pass values that
/// have already been through [`sanitise`], but a public function must not hand back a negative
/// height and invert a rectangle.
#[must_use]
pub fn bar_height(value: f32) -> f32 {
    let value = if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let value = if value == 0.0 { FLOOR_VALUE } else { value };
    value * BAR_FULL_HEIGHT
}

/// The left edges of all hundred bars, accumulated exactly as the original accumulates them.
///
/// `x += 9.1f` a hundred times is not `27 + i * 9.1`: by the last bar the two differ by about
/// 1e-4 points. Irrelevant on screen, but reproducing the accumulation costs nothing and keeps a
/// screenshot diff honest.
#[must_use]
pub fn bar_lefts() -> [f32; BAR_COUNT] {
    let mut lefts = [0.0; BAR_COUNT];
    let mut x = BAR_X0;
    for left in &mut lefts {
        *left = x;
        x += BAR_PITCH;
    }
    lefts
}

/// The rectangle of one bar, given the widget's rectangle and the bar's local left edge.
///
/// Bars are centred on the strip's own mid-line (`FxVisualizer.cpp:151`:
/// `bounds.getHeight() / 2.0f - height / 2.0f`), so a full-scale bar spans y 10..110 of the 120
/// point strip and a silent one spans 59.5..60.5.
#[must_use]
pub fn bar_rect(rect: Rect, left: f32, value: f32) -> Rect {
    let height = bar_height(value);
    let centre = rect.top() + rect.height() / 2.0;
    Rect::from_min_size(
        pos2(rect.left() + left, centre - height / 2.0),
        vec2(BAR_WIDTH, height),
    )
}

/// The gradient colour at `y` points below the top of the strip.
///
/// `GraphHigh` at y = 0, `GraphLow` at y = 50, `GraphHigh` again at y = 100, and clamped to
/// `GraphHigh` below that (`FxVisualizer.cpp:185-196`, plus JUCE's clamping past the last stop).
/// The ramp is in *component* space and shared by all hundred bars, not per bar: a short bar
/// therefore samples only the `GraphLow` waist, and a tall one runs high → low → high from tip to
/// base.
#[must_use]
pub fn gradient_colour(high: Color32, low: Color32, y: f32) -> Color32 {
    let t = if y.is_finite() {
        (y / GRADIENT_SPAN).clamp(0.0, 1.0)
    } else {
        0.0
    };
    if t <= GRADIENT_MID {
        high.lerp_to_gamma(low, t / GRADIENT_MID)
    } else {
        low.lerp_to_gamma(high, (t - GRADIENT_MID) / (1.0 - GRADIENT_MID))
    }
}

/// The two gradient stop colours for the current state.
///
/// `calcGradient` picks them from the palette when enabled and desaturates them when not, then
/// applies the audio-activity alpha to both (`FxVisualizer.cpp:177-197`). The desaturation is
/// [`Palette::greyed`]: the original's in the dark palette, and in the light one a grey that can
/// still be seen, where the original's turns both colours white (0.4.0 audit #24).
#[must_use]
pub fn graph_colours(palette: Palette, enabled: bool, audio_active: bool) -> (Color32, Color32) {
    let alpha = if audio_active {
        ALPHA_ACTIVE
    } else {
        ALPHA_IDLE
    };
    if enabled {
        (
            palette.color_alpha(FxColor::GraphHigh, alpha),
            palette.color_alpha(FxColor::GraphLow, alpha),
        )
    } else {
        (
            with_alpha(palette.greyed(palette.color(FxColor::GraphHigh)), alpha),
            with_alpha(palette.greyed(palette.color(FxColor::GraphLow)), alpha),
        )
    }
}

fn paint(ui: &Ui, rect: Rect, palette: Palette, enabled: bool, audio_active: bool, bars: &[f32]) {
    if !rect.is_positive() {
        return;
    }

    // Clipped to the strip so a bar can never bleed over the panel behind it.
    let painter = ui.painter_at(rect);

    // `ControlBackground` at alpha 1.0, radius 8 (`FxVisualizer.cpp:135-136`).
    painter.rect_filled(
        rect,
        CornerRadius::same(CORNER_RADIUS as u8),
        palette.color(FxColor::ControlBackground),
    );

    let (high, low) = graph_colours(palette, enabled, audio_active);

    // The original fills one `Path` of a hundred rectangles with one gradient brush
    // (`FxVisualizer.cpp:141-156`). egui has no gradient brush, so the equivalent is one untextured
    // mesh whose vertex colours are sampled from the same component-space ramp.
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(BAR_COUNT * 8);
    mesh.reserve_triangles(BAR_COUNT * 6);
    for (&left, &value) in bar_lefts().iter().zip(bars.iter()) {
        push_bar(&mut mesh, rect, left, value, high, low);
    }
    painter.add(Shape::mesh(mesh));
}

/// Paint the strip in its chosen style.
///
/// The classic style is the original's hundred-bar ripple; the five other styles reuse the same
/// ten-band levels, release envelope and 30 Hz cadence, so switching styles adds no frames and no
/// idle work — every painter reads the one [`VisualizerAnimation`] the widget advances.
#[allow(clippy::too_many_arguments)]
pub fn paint_styled(
    ui: &Ui,
    rect: Rect,
    palette: Palette,
    enabled: bool,
    audio_active: bool,
    style: VisualizerStyle,
    animation: &VisualizerAnimation,
) {
    if style == VisualizerStyle::Classic {
        paint(ui, rect, palette, enabled, audio_active, animation.bars());
        return;
    }
    if !rect.is_positive() {
        return;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        CornerRadius::same(CORNER_RADIUS as u8),
        palette.color(FxColor::ControlBackground),
    );
    let (high, low) = graph_colours(palette, enabled, audio_active);
    let alpha = if audio_active {
        ALPHA_ACTIVE
    } else {
        ALPHA_IDLE
    };
    let colour_or_grey = |id: FxColor| {
        if enabled {
            with_alpha(palette.color(id), alpha)
        } else {
            with_alpha(palette.greyed(palette.color(id)), alpha)
        }
    };
    let peak_colour = colour_or_grey(FxColor::SliderHighlight);
    let eq_start = colour_or_grey(FxColor::EqStart);
    match style {
        VisualizerStyle::Classic => {}
        VisualizerStyle::Wave => {
            paint_wave(&painter, rect, &animation.level, animation.phase, high, low);
        }
        VisualizerStyle::Bars => paint_bars(
            &painter,
            rect,
            &animation.level,
            &animation.peaks,
            high,
            low,
            peak_colour,
        ),
        VisualizerStyle::Pulse => {
            paint_pulse(&painter, rect, &animation.level, animation.phase, high, low);
        }
        VisualizerStyle::Dots => paint_dots(
            &painter,
            rect,
            palette,
            &animation.level,
            &animation.peaks,
            high,
            low,
            eq_start,
            peak_colour,
        ),
        VisualizerStyle::Aurora => paint_aurora(
            &painter,
            rect,
            &animation.level,
            animation.phase,
            high,
            low,
            eq_start,
        ),
    }
}

/// Smooth cosine interpolation across the 10 spectrum bands at `t` in `0.0..=1.0`.
fn sample_bands(levels: &[f32; NUM_BANDS], t: f32) -> f32 {
    let scaled = t.clamp(0.0, 1.0) * (NUM_BANDS - 1) as f32;
    let idx = (scaled.floor() as usize).min(NUM_BANDS - 2);
    let frac = scaled - idx as f32;
    let mu = (1.0 - (frac * std::f32::consts::PI).cos()) * 0.5;
    sanitise(levels[idx]) * (1.0 - mu) + sanitise(levels[idx + 1]) * mu
}

fn paint_wave(
    painter: &egui::Painter,
    rect: Rect,
    levels: &[f32; NUM_BANDS],
    phase: f32,
    high: Color32,
    low: Color32,
) {
    const SAMPLES: usize = 120;
    let left = rect.left() + 24.0;
    let right = rect.right() - 24.0;
    let width = (right - left).max(1.0);
    let mid_y = rect.center().y;
    let max_amp = rect.height() * 0.42;

    let mut top_pts = Vec::with_capacity(SAMPLES);
    let mut bot_pts = Vec::with_capacity(SAMPLES);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(SAMPLES * 2);
    mesh.reserve_triangles((SAMPLES - 1) * 6);

    let fill_edge = with_alpha(high, 0.32);
    let fill_core = with_alpha(low, 0.14);

    for i in 0..SAMPLES {
        let u = i as f32 / (SAMPLES - 1) as f32;
        let x = left + u * width;
        let band = sample_bands(levels, u);
        let ripple_mod = if band > 0.005 {
            0.78 + 0.22 * (u * 18.0 - phase * 2.2).sin()
        } else {
            1.0
        };
        let amp = (band * ripple_mod * max_amp).max(0.75);
        let ty = mid_y - amp;
        let by = mid_y + amp;
        top_pts.push(pos2(x, ty));
        bot_pts.push(pos2(x, by));

        mesh.colored_vertex(pos2(x, ty), fill_edge);
        mesh.colored_vertex(pos2(x, by), fill_core);
        if i > 0 {
            let base = (i as u32 - 1) * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 2, base + 1, base + 3);
        }
    }

    painter.add(Shape::mesh(mesh));
    painter.add(Shape::line(
        top_pts.clone(),
        egui::Stroke::new(4.5, with_alpha(low, 0.20)),
    ));
    painter.add(Shape::line(
        bot_pts.clone(),
        egui::Stroke::new(4.5, with_alpha(high, 0.20)),
    ));
    painter.add(Shape::line(top_pts, egui::Stroke::new(2.0, low)));
    painter.add(Shape::line(bot_pts, egui::Stroke::new(2.0, high)));
}

fn paint_bars(
    painter: &egui::Painter,
    rect: Rect,
    levels: &[f32; NUM_BANDS],
    peaks: &[f32; NUM_BANDS],
    high: Color32,
    low: Color32,
    peak_colour: Color32,
) {
    const BARS: usize = 30;
    let pad_x = 26.0;
    let usable_w = (rect.width() - pad_x * 2.0).max(1.0);
    let pitch = usable_w / BARS as f32;
    let bar_w = (pitch * 0.62).max(4.0);
    let bottom = rect.bottom() - 10.0;
    let max_h = (rect.height() - 20.0).max(1.0);

    let mut mesh = Mesh::default();
    mesh.reserve_vertices(BARS * 4);
    mesh.reserve_triangles(BARS * 6);

    for i in 0..BARS {
        let u = i as f32 / (BARS - 1) as f32;
        let val = sample_bands(levels, u);
        let peak = sample_bands(peaks, u);
        let h = (val * max_h).max(2.0);
        let x0 = rect.left() + pad_x + i as f32 * pitch + (pitch - bar_w) * 0.5;
        let x1 = x0 + bar_w;
        let y0 = bottom - h;

        let base = u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX);
        mesh.colored_vertex(pos2(x0, y0), low);
        mesh.colored_vertex(pos2(x1, y0), low);
        mesh.colored_vertex(pos2(x0, bottom), high);
        mesh.colored_vertex(pos2(x1, bottom), high);
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 2, base + 1, base + 3);

        if peak > val + 0.015 {
            let py = bottom - peak * max_h;
            painter.rect_filled(
                Rect::from_min_size(pos2(x0, py - 2.0), vec2(bar_w, 2.5)),
                CornerRadius::same(1),
                peak_colour,
            );
        }
    }
    painter.add(Shape::mesh(mesh));
}

fn paint_pulse(
    painter: &egui::Painter,
    rect: Rect,
    levels: &[f32; NUM_BANDS],
    phase: f32,
    high: Color32,
    low: Color32,
) {
    const PILLS: usize = 40;
    let pad_x = 26.0;
    let usable_w = (rect.width() - pad_x * 2.0).max(1.0);
    let pitch = usable_w / PILLS as f32;
    let pill_w = (pitch * 0.55).max(4.0);
    let mid_y = rect.center().y;
    let max_h = (rect.height() - 20.0).max(1.0);

    // Subtle horizontal spine behind the pills.
    painter.hline(
        (rect.left() + pad_x)..=(rect.right() - pad_x),
        mid_y,
        egui::Stroke::new(1.0, with_alpha(low, 0.25)),
    );

    for i in 0..PILLS {
        let u = i as f32 / (PILLS - 1) as f32;
        let band = sample_bands(levels, u);
        let beat = if band > 0.005 {
            0.85 + 0.15 * (u * 10.0 - phase * 1.8).cos()
        } else {
            1.0
        };
        let level = (band * beat).clamp(0.0, 1.0);
        let h = (level * max_h).max(3.0);
        let x0 = rect.left() + pad_x + i as f32 * pitch + (pitch - pill_w) * 0.5;
        let pill = Rect::from_min_size(pos2(x0, mid_y - h * 0.5), vec2(pill_w, h));
        let colour = high.lerp_to_gamma(low, level);
        if level > 0.12 {
            painter.rect_filled(
                pill.expand2(vec2(1.5, 2.0)),
                CornerRadius::same(5),
                with_alpha(colour, 0.18),
            );
        }
        painter.rect_filled(pill, CornerRadius::same(4), colour);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_dots(
    painter: &egui::Painter,
    rect: Rect,
    palette: Palette,
    levels: &[f32; NUM_BANDS],
    peaks: &[f32; NUM_BANDS],
    high: Color32,
    low: Color32,
    mid: Color32,
    peak_colour: Color32,
) {
    const COLS: usize = 32;
    const ROWS: usize = 10;
    let pad_x = 28.0;
    let pad_y = 11.0;
    let usable_w = (rect.width() - pad_x * 2.0).max(1.0);
    let usable_h = (rect.height() - pad_y * 2.0).max(1.0);
    let col_pitch = usable_w / COLS as f32;
    let row_pitch = usable_h / ROWS as f32;
    let cell_w = (col_pitch * 0.68).max(4.0);
    let cell_h = (row_pitch * 0.64).max(3.0);
    let unlit = palette.color_alpha(FxColor::Outline, 0.45);

    for c in 0..COLS {
        let u = c as f32 / (COLS - 1) as f32;
        let level = sample_bands(levels, u);
        let peak = sample_bands(peaks, u);
        let lit_rows = (level * ROWS as f32).round() as usize;
        let peak_row = if peak > SETTLE_FLOOR {
            Some(
                ((peak * ROWS as f32).ceil() as usize)
                    .saturating_sub(1)
                    .min(ROWS - 1),
            )
        } else {
            None
        };
        let x0 = rect.left() + pad_x + c as f32 * col_pitch + (col_pitch - cell_w) * 0.5;
        for r in 0..ROWS {
            // Row 0 is bottom, row ROWS - 1 is top.
            let y0 =
                rect.bottom() - pad_y - (r + 1) as f32 * row_pitch + (row_pitch - cell_h) * 0.5;
            let cell = Rect::from_min_size(pos2(x0, y0), vec2(cell_w, cell_h));
            let is_peak = peak_row == Some(r) && r >= lit_rows;
            let colour = if is_peak {
                peak_colour
            } else if r < lit_rows {
                let t = r as f32 / (ROWS - 1) as f32;
                if t < 0.5 {
                    high.lerp_to_gamma(mid, t * 2.0)
                } else {
                    mid.lerp_to_gamma(low, (t - 0.5) * 2.0)
                }
            } else {
                unlit
            };
            painter.rect_filled(cell, CornerRadius::same(2), colour);
        }
    }
}

fn paint_aurora(
    painter: &egui::Painter,
    rect: Rect,
    levels: &[f32; NUM_BANDS],
    phase: f32,
    high: Color32,
    low: Color32,
    mid: Color32,
) {
    const SAMPLES: usize = 96;
    let left = rect.left() + 18.0;
    let right = rect.right() - 18.0;
    let width = (right - left).max(1.0);
    let base_y = rect.bottom() - 10.0;
    let max_h = (rect.height() - 22.0).max(1.0);

    let layers = [
        (0usize, 4usize, 1.0_f32, 0.32_f32, high, 0.0_f32),
        (3usize, 7usize, 1.35_f32, 0.36_f32, mid, 1.7_f32),
        (6usize, 10usize, 1.75_f32, 0.42_f32, low, 3.1_f32),
    ];

    for (start, end, freq, alpha, colour, offset) in layers {
        let energy = levels[start..end]
            .iter()
            .copied()
            .map(sanitise)
            .fold(0.0_f32, f32::max);
        let mut ridge = Vec::with_capacity(SAMPLES);
        let mut mesh = Mesh::default();
        mesh.reserve_vertices(SAMPLES * 2);
        mesh.reserve_triangles((SAMPLES - 1) * 6);

        let top_col = with_alpha(colour, alpha);
        let bot_col = with_alpha(colour, 0.02);

        for i in 0..SAMPLES {
            let u = i as f32 / (SAMPLES - 1) as f32;
            let x = left + u * width;
            let local = sample_bands(levels, u);
            let env = (0.45 * energy + 0.55 * local).clamp(0.0, 1.0);
            let wave = 0.72
                + 0.28
                    * ((u * std::f32::consts::TAU * freq + phase + offset).sin() * 0.65
                        + (u * std::f32::consts::TAU * (freq * 1.7) - phase * 0.8 + offset).cos()
                            * 0.35);
            let h = (env * wave * max_h).max(1.5);
            let y = base_y - h;
            ridge.push(pos2(x, y));

            mesh.colored_vertex(pos2(x, y), top_col);
            mesh.colored_vertex(pos2(x, base_y), bot_col);
            if i > 0 {
                let base = (i as u32 - 1) * 2;
                mesh.add_triangle(base, base + 1, base + 2);
                mesh.add_triangle(base + 2, base + 1, base + 3);
            }
        }
        painter.add(Shape::mesh(mesh));
        painter.add(Shape::line(ridge, egui::Stroke::new(1.8, colour)));
    }
}

/// Append one bar to `mesh` as a vertical gradient strip.
///
/// The strip is split at every breakpoint of the ramp that falls inside the bar — the `GraphLow`
/// waist at y = 50 and the clamp at y = 100. Without those splits a tall bar would interpolate
/// straight from its `GraphHigh` tip to its `GraphHigh` base and lose the waist entirely, which is
/// the one place where the naive four-vertex quad from the spec's sketch goes visibly wrong.
fn push_bar(mesh: &mut Mesh, rect: Rect, left: f32, value: f32, high: Color32, low: Color32) {
    let bar = bar_rect(rect, left, value);

    let mut rows = [bar.top(); 4];
    let mut count = 1;
    for breakpoint in [GRADIENT_SPAN * GRADIENT_MID, GRADIENT_SPAN] {
        let y = rect.top() + breakpoint;
        if y > bar.top() && y < bar.bottom() {
            rows[count] = y;
            count += 1;
        }
    }
    rows[count] = bar.bottom();
    count += 1;

    let base = u32::try_from(mesh.vertices.len()).unwrap_or(u32::MAX);
    for (row, &y) in rows[..count].iter().enumerate() {
        let colour = gradient_colour(high, low, y - rect.top());
        mesh.colored_vertex(pos2(bar.left(), y), colour);
        mesh.colored_vertex(pos2(bar.right(), y), colour);
        if row > 0 {
            let quad = base + (row as u32 - 1) * 2;
            mesh.add_triangle(quad, quad + 1, quad + 2);
            mesh.add_triangle(quad + 2, quad + 1, quad + 3);
        }
    }
}

/// `juce::Colour::withAlpha`.
fn with_alpha(colour: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(
        colour.r(),
        colour.g(),
        colour.b(),
        (alpha.clamp(0.0, 1.0) * 255.0).round() as u8,
    )
}

/// The position of the spectrum strip's centre line, exposed for tests and callers that want to
/// line something up with it.
#[must_use]
pub fn centre_line(rect: Rect) -> Pos2 {
    pos2(rect.center().x, rect.top() + rect.height() / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::ThemeMode;

    fn strip() -> Rect {
        Rect::from_min_size(pos2(40.0, 149.0), vec2(geometry::WIDTH, geometry::HEIGHT))
    }

    fn frame(value: f32) -> SpectrumFrame {
        [value; NUM_BANDS]
    }

    /// The time from one of the strip's frames to the next.
    const FRAME_INTERVAL_SECS: f32 = 1.0 / 30.0;

    /// A frame `dt` seconds after the one before.
    fn after(animation: &mut VisualizerAnimation, level: f32, active: bool, dt: f32) {
        let now = animation.last + f64::from(dt);
        animation.advance(&frame(level), active, now);
    }

    #[test]
    fn the_strip_holds_one_hundred_bars() {
        assert_eq!(BAR_COUNT, 100);
        assert_eq!(VisualizerAnimation::new().bars().len(), BAR_COUNT);
        assert_eq!(strip().size(), vec2(960.0, 120.0));
    }

    #[test]
    fn the_bar_pitch_reproduces_the_originals_accumulated_x() {
        let lefts = bar_lefts();
        assert_eq!(lefts[0], BAR_X0);
        assert!((lefts[1] - 36.1).abs() < 1e-4, "{}", lefts[1]);
        // 27 + 99 * 9.1, reached by accumulation.
        assert!((lefts[99] - 927.9).abs() < 1e-3, "{}", lefts[99]);
        // Every gap is one pitch, and the visible gap between two bars is 5.1.
        for pair in lefts.windows(2) {
            assert!((pair[1] - pair[0] - BAR_PITCH).abs() < 1e-3);
        }
        assert!((BAR_PITCH - BAR_WIDTH - 5.1).abs() < 1e-6);
    }

    #[test]
    fn the_last_bar_leaves_the_documented_right_margin() {
        let last = bar_lefts()[BAR_COUNT - 1];
        let right_margin = geometry::WIDTH - (last + BAR_WIDTH);
        assert!((right_margin - 28.1).abs() < 1e-3, "{right_margin}");
        // Slightly wider than the 27 point left margin — an asymmetry of the original's.
        assert!(right_margin > BAR_X0);
    }

    #[test]
    fn a_silent_bar_draws_the_one_point_floor_line() {
        assert_eq!(bar_height(0.0), 1.0);
        let rect = bar_rect(strip(), BAR_X0, 0.0);
        assert_eq!(rect.height(), 1.0);
        assert_eq!(rect.top() - strip().top(), 59.5);
        assert_eq!(rect.bottom() - strip().top(), 60.5);
        assert_eq!(rect.width(), BAR_WIDTH);
    }

    #[test]
    fn a_full_scale_bar_spans_one_hundred_points_about_the_centre() {
        assert_eq!(bar_height(1.0), 100.0);
        let rect = bar_rect(strip(), BAR_X0, 1.0);
        assert_eq!(rect.top() - strip().top(), 10.0);
        assert_eq!(rect.bottom() - strip().top(), 110.0);
        assert_eq!(rect.left(), strip().left() + BAR_X0);
        assert_eq!(centre_line(strip()).y - strip().top(), 60.0);
    }

    #[test]
    fn bar_height_is_linear_between_the_floor_and_full_scale() {
        assert_eq!(bar_height(0.5), 50.0);
        assert_eq!(bar_height(0.25), 25.0);
        // Defensive clamping: neither an out-of-range nor a NaN value inverts the rectangle.
        assert_eq!(bar_height(-1.0), 1.0);
        assert_eq!(bar_height(2.0), 100.0);
        assert_eq!(bar_height(f32::NAN), 1.0);
    }

    #[test]
    fn out_of_range_band_values_are_zeroed_like_the_original() {
        assert_eq!(sanitise(0.0), 0.0);
        assert_eq!(sanitise(0.5), 0.5);
        assert_eq!(sanitise(1.0), 1.0);
        assert_eq!(sanitise(-0.001), 0.0);
        assert_eq!(sanitise(1.001), 0.0);
        assert_eq!(sanitise(f32::NAN), 0.0);
        assert_eq!(sanitise(f32::INFINITY), 0.0);
    }

    #[test]
    fn the_ripple_mirrors_the_history_with_the_originals_off_by_one() {
        let mut bars = [0.0_f32; NUM_BARS];
        for value in [0.1, 0.2, 0.3, 0.4, 0.5, 0.6] {
            ripple(&mut bars, value);
        }
        // docs/spec/04-equalizer-visualizer.md §B6: v-5 v-4 v-3 v-2 v-1 v v-2 v-3 v-4 v-5.
        assert_eq!(
            bars,
            [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.4, 0.3, 0.2, 0.1],
            "the left half must run one frame ahead of the right half"
        );
    }

    #[test]
    fn the_ripple_zeroes_an_out_of_range_value_before_storing_it() {
        let mut bars = [0.0_f32; NUM_BARS];
        ripple(&mut bars, 7.0);
        assert_eq!(bars[5], 0.0);
        ripple(&mut bars, 0.75);
        assert_eq!(bars[5], 0.75);
    }

    #[test]
    fn ten_ripple_steps_flush_the_whole_history() {
        let mut bars = [0.0_f32; NUM_BARS];
        for _ in 0..6 {
            ripple(&mut bars, 1.0);
        }
        assert!(bars.iter().all(|&b| b == 1.0));
        for _ in 0..NUM_BARS {
            ripple(&mut bars, 0.0);
        }
        assert_eq!(bars, [0.0; NUM_BARS]);
    }

    #[test]
    fn the_decay_factor_is_multiplicative_so_the_rate_does_not_follow_the_frame_rate() {
        let one_long = decay_factor(0.1, RELEASE_TAU_SECS);
        let three_short = decay_factor(0.1 / 3.0, RELEASE_TAU_SECS).powi(3);
        assert!(
            (one_long - three_short).abs() < 1e-6,
            "{one_long} {three_short}"
        );
        // exp(-0.1 / 0.2) = exp(-0.5).
        assert!((one_long - (-0.5_f32).exp()).abs() < 1e-6);
        // Degenerate arguments hold the value rather than destroying it.
        assert_eq!(decay_factor(0.0, RELEASE_TAU_SECS), 1.0);
        assert_eq!(decay_factor(-1.0, RELEASE_TAU_SECS), 1.0);
        assert_eq!(decay_factor(0.1, 0.0), 1.0);
        assert_eq!(decay_factor(f32::NAN, RELEASE_TAU_SECS), 1.0);
    }

    #[test]
    fn the_envelope_follows_a_rising_level_instantly() {
        let decay = decay_factor(FRAME_INTERVAL_SECS, RELEASE_TAU_SECS);
        assert_eq!(hold_release(0.0, 0.8, decay), 0.8);
        assert_eq!(hold_release(0.2, 1.0, decay), 1.0);
    }

    #[test]
    fn the_envelope_is_a_no_op_while_the_dsp_smoother_is_still_decaying() {
        // A one-pole with the same time constant cannot fall faster than the envelope releases, so
        // on live data the envelope always picks the incoming value.
        let dt = FRAME_INTERVAL_SECS;
        let decay = decay_factor(dt, RELEASE_TAU_SECS);
        let mut previous = 1.0_f32;
        let mut dsp = 1.0_f32;
        let mut steps = 0;
        while dsp >= SETTLE_FLOOR {
            dsp *= decay_factor(dt, RELEASE_TAU_SECS);
            let held = hold_release(previous, dsp, decay);
            if dsp < SETTLE_FLOOR {
                // Below the floor both the held value and the incoming one would draw the same
                // one-point line, and the envelope snaps so the meter can stop repainting.
                assert_eq!(held, 0.0);
                break;
            }
            assert!((held - dsp).abs() < 1e-6, "held {held} vs dsp {dsp}");
            previous = held;
            steps += 1;
        }
        assert!(
            steps > 20,
            "the no-op stretch was too short to mean anything"
        );
    }

    #[test]
    fn the_envelope_releases_a_lost_signal_by_one_time_constant_per_tau() {
        let decay = decay_factor(RELEASE_TAU_SECS, RELEASE_TAU_SECS);
        let held = hold_release(1.0, 0.0, decay);
        assert!((held - (-1.0_f32).exp()).abs() < 1e-6, "{held}");
    }

    #[test]
    fn the_envelope_snaps_to_zero_once_a_bar_would_be_invisible() {
        let decay = decay_factor(FRAME_INTERVAL_SECS, RELEASE_TAU_SECS);
        let mut level = 1.0_f32;
        let mut steps = 0;
        while level > 0.0 {
            level = hold_release(level, 0.0, decay);
            steps += 1;
            assert!(steps < 1000, "the release never reached the settle floor");
        }
        // exp(-t / 0.2) < 0.01 at t ~ 0.92 s, which is 28 steps of the 30 Hz grid.
        assert!((26..=30).contains(&steps), "{steps} steps to settle");
        assert_eq!(level, 0.0);
        assert_eq!(bar_height(level), 1.0, "a settled bar draws the floor line");
    }

    #[test]
    fn a_live_frame_reaches_the_middle_bar_of_every_band() {
        let mut animation = VisualizerAnimation::new();
        after(&mut animation, 0.5, true, FRAME_INTERVAL_SECS);
        for band in 0..NUM_BANDS {
            let bars = &animation.bars()[band * NUM_BARS..(band + 1) * NUM_BARS];
            assert_eq!(bars[5], 0.5, "band {band}");
            assert_eq!(bars[4], 0.0, "band {band} history is still empty");
        }
        assert!(!animation.is_settled());
    }

    #[test]
    fn sound_after_silence_shows_at_once_and_the_next_step_a_thirtieth_of_a_second_later() {
        let mut animation = VisualizerAnimation::new();
        after(&mut animation, 0.0, true, 5.0);
        after(&mut animation, 1.0, true, 0.008);
        assert_eq!(animation.bars()[5], 1.0);
        assert_eq!(
            animation.bars()[4],
            0.0,
            "one step, however long the rest was"
        );
        // Four 8 ms frames are 32 ms; the fifth crosses 33.3 ms.
        for _ in 0..4 {
            after(&mut animation, 1.0, true, 0.008);
        }
        assert_eq!(animation.bars()[4], 0.0, "too early to step");
        after(&mut animation, 1.0, true, 0.008);
        assert_eq!(animation.bars()[4], 1.0);
    }

    #[test]
    fn a_long_stall_costs_no_more_steps_than_the_history_is_deep() {
        let mut animation = VisualizerAnimation::new();
        after(&mut animation, 0.5, true, 1.0);
        after(&mut animation, 0.9, true, 3600.0);
        assert!(animation.bars().iter().all(|&b| b == 0.9));
        assert_eq!(MAX_CATCHUP_STEPS, NUM_BARS);
        assert!(animation.repaint_interval().expect("moving").as_secs_f32() < 0.04);
    }

    #[test]
    fn silence_settles_the_meter_to_the_flat_line_the_original_resets_to() {
        let mut animation = VisualizerAnimation::new();
        for _ in 0..20 {
            after(&mut animation, 1.0, true, FRAME_INTERVAL_SECS);
        }
        assert!(animation.bars().iter().all(|&b| b == 1.0));

        // Two seconds of silence: the envelope releases and ten ripple steps flush the history.
        for _ in 0..60 {
            after(&mut animation, 0.0, false, FRAME_INTERVAL_SECS);
        }
        assert!(animation.is_settled());
        assert!(animation.bars().iter().all(|&b| b == 0.0));
        assert!(animation.bars().iter().all(|&b| bar_height(b) == 1.0));
    }

    #[test]
    fn the_strip_asks_for_thirty_frames_a_second_while_it_moves_and_none_once_it_has_settled() {
        let mut animation = VisualizerAnimation::new();
        assert_eq!(
            animation.repaint_interval(),
            None,
            "a flat line is not redrawn ten times a second, as the original's idle timer did"
        );
        after(&mut animation, 0.6, true, FRAME_INTERVAL_SECS);
        let asked = animation.repaint_interval().expect("moving").as_secs_f32();
        assert!((asked - FRAME_INTERVAL_SECS).abs() < 1e-6, "{asked}");
        // A frame painted for something else asks for what is left.
        after(&mut animation, 0.6, true, 0.01);
        let asked = animation.repaint_interval().expect("moving").as_secs_f32();
        assert!((asked - FRAME_INTERVAL_SECS + 0.01).abs() < 1e-6, "{asked}");
        // The sound stops: the bars fall away at the same pace, and then nothing more is asked.
        let mut frames = 0;
        while animation.repaint_interval().is_some() {
            after(&mut animation, 0.0, false, FRAME_INTERVAL_SECS);
            frames += 1;
            assert!(frames < 90, "the strip never settled");
        }
        assert!(animation.is_settled());
    }

    #[test]
    fn an_inactive_frame_is_fed_zero_whatever_the_dsp_reports() {
        let mut animation = VisualizerAnimation::new();
        for _ in 0..20 {
            after(&mut animation, 1.0, false, FRAME_INTERVAL_SECS);
        }
        assert!(animation.is_settled());
    }

    #[test]
    fn reset_clears_every_bar() {
        let mut animation = VisualizerAnimation::new();
        for _ in 0..20 {
            after(&mut animation, 0.9, true, FRAME_INTERVAL_SECS);
        }
        assert!(!animation.is_settled());
        animation.reset();
        assert!(animation.is_settled());
        assert_eq!(animation, VisualizerAnimation::new());
    }

    #[test]
    fn the_release_tracks_the_same_curve_at_every_frame_rate() {
        // The newest bar holds the envelope as it stood at the last 30 Hz step, so at any frame
        // rate it must sit between the true continuous envelope now and one step ago. Anything
        // that made the decay follow the frame rate — a per-frame multiplier, say — would leave
        // that bracket immediately.
        let release_secs = 0.4;
        for rate in [30.0_f32, 60.0, 144.0, 240.0] {
            let dt = 1.0 / rate;
            let mut animation = VisualizerAnimation::new();
            for _ in 0..(rate as usize / 2) {
                after(&mut animation, 1.0, true, dt);
            }
            assert_eq!(
                animation.bars()[5],
                1.0,
                "{rate} Hz never reached full scale"
            );

            let frames = (release_secs / dt).round() as usize;
            for _ in 0..frames {
                after(&mut animation, 0.0, true, dt);
            }

            let elapsed = frames as f32 * dt;
            let newest = animation.bars()[5];
            let now = (-elapsed / RELEASE_TAU_SECS).exp();
            let one_step_ago = (-(elapsed - FRAME_INTERVAL_SECS) / RELEASE_TAU_SECS).exp();
            assert!(
                newest >= now - 1e-3 && newest <= one_step_ago + 1e-3,
                "{rate} Hz gave {newest}, outside {now}..={one_step_ago}"
            );
        }
    }

    #[test]
    fn the_gradient_runs_high_then_low_then_high_over_the_first_hundred_points() {
        let palette = Palette::new(ThemeMode::Dark);
        let (high, low) = graph_colours(palette, true, true);
        assert_eq!(gradient_colour(high, low, 0.0), high);
        assert_eq!(gradient_colour(high, low, 50.0), low);
        assert_eq!(gradient_colour(high, low, 100.0), high);
        // Quarter way down is halfway between the two stops.
        assert_eq!(
            gradient_colour(high, low, 25.0),
            high.lerp_to_gamma(low, 0.5)
        );
        assert_eq!(
            gradient_colour(high, low, 75.0),
            low.lerp_to_gamma(high, 0.5)
        );
    }

    #[test]
    fn the_gradient_clamps_below_the_hundred_point_stop() {
        let palette = Palette::new(ThemeMode::Dark);
        let (high, low) = graph_colours(palette, true, true);
        // The strip is 120 points tall but the ramp ends at 100, and JUCE holds the end colour.
        assert_eq!(gradient_colour(high, low, 110.0), high);
        assert_eq!(gradient_colour(high, low, geometry::HEIGHT), high);
        assert_eq!(gradient_colour(high, low, -5.0), high);
    }

    #[test]
    fn the_enabled_gradient_uses_the_two_graph_colours_from_fxtheme() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::new(mode);
            let (high, low) = graph_colours(palette, true, true);
            assert_eq!(high, palette.color(FxColor::GraphHigh));
            assert_eq!(low, palette.color(FxColor::GraphLow));
        }
    }

    #[test]
    fn the_disabled_dark_gradient_matches_the_precomputed_grey_table() {
        // docs/spec/04-equalizer-visualizer.md §A8/§B8.
        let (high, low) = graph_colours(Palette::new(ThemeMode::Dark), false, true);
        assert_eq!(high, Color32::from_rgb(0xd5, 0xd5, 0xd5));
        assert_eq!(low, Color32::from_rgb(0xfe, 0xfe, 0xfe));
    }

    #[test]
    fn the_powered_off_strip_reads_at_three_to_one_on_its_panel_in_both_palettes() {
        // 0.4.0 audit #24: the original's `withSaturation(0)` turned both light graph colours
        // white on the #e0e0e0 panel, 1.3:1, and the strip vanished with the power off.
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let palette = Palette::new(mode);
            let panel = palette.color(FxColor::ControlBackground);
            let (high, low) = graph_colours(palette, false, true);
            for grey in [high, low] {
                assert!(
                    grey.r() == grey.g() && grey.g() == grey.b(),
                    "{mode:?}: {grey:?}"
                );
                let ratio = crate::theme::contrast_ratio(grey, panel);
                assert!(ratio >= 3.0, "{mode:?}: {grey:?} is {ratio:.2}:1");
            }
        }
        let (high, low) = graph_colours(Palette::new(ThemeMode::Light), false, true);
        assert_ne!(high, Color32::WHITE);
        assert_ne!(low, Color32::WHITE);
    }

    #[test]
    fn the_gradient_dims_to_three_quarter_alpha_while_no_audio_flows() {
        let palette = Palette::new(ThemeMode::Dark);
        let (active_high, active_low) = graph_colours(palette, true, true);
        assert_eq!(active_high.a(), 255);
        assert_eq!(active_low.a(), 255);

        let (idle_high, idle_low) = graph_colours(palette, true, false);
        assert_eq!(idle_high.a(), 191);
        assert_eq!(idle_low.a(), 191);
        assert_eq!(idle_high, palette.color_alpha(FxColor::GraphHigh, 0.75));

        // The dimming follows audio activity even when the power is off, because `calcGradient`
        // never consults the enabled flag for the alpha (`FxVisualizer.cpp:179-182`).
        let (disabled_high, _) = graph_colours(palette, false, false);
        assert_eq!(disabled_high.a(), 191);
    }

    #[test]
    fn the_dimmed_grey_keeps_the_three_quarter_alpha_in_both_palettes() {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let (high, low) = graph_colours(Palette::new(mode), false, false);
            assert_eq!((high.a(), low.a()), (191, 191), "{mode:?}");
        }
    }

    #[test]
    fn a_tall_bar_is_split_at_the_waist_so_the_gradient_survives() {
        let rect = strip();
        let mut mesh = Mesh::default();
        push_bar(&mut mesh, rect, BAR_X0, 1.0, Color32::RED, Color32::BLUE);
        // Tip, waist at y = 50, clamp at y = 100, base: four rows of two vertices.
        assert_eq!(mesh.vertices.len(), 8);
        assert_eq!(mesh.indices.len(), 3 * 6);
        assert!(mesh.is_valid());

        let ys: Vec<f32> = mesh.vertices.iter().map(|v| v.pos.y - rect.top()).collect();
        assert_eq!(ys, vec![10.0, 10.0, 50.0, 50.0, 100.0, 100.0, 110.0, 110.0]);
        // The waist really is the low colour, which is the whole reason for splitting.
        assert_eq!(mesh.vertices[2].color, Color32::BLUE);
        // The tip is *not* the full high colour: the ramp is in component space, so a bar that
        // starts 10 points down is already a fifth of the way towards the waist.
        assert_eq!(
            mesh.vertices[0].color,
            Color32::RED.lerp_to_gamma(Color32::BLUE, 0.2)
        );
        // y = 100 is the ramp's end stop, and the two points below it are clamped to it.
        assert_eq!(mesh.vertices[4].color, Color32::RED);
        assert_eq!(mesh.vertices[6].color, Color32::RED);
    }

    #[test]
    fn a_short_bar_is_one_quad_sampling_only_the_waist() {
        let rect = strip();
        let mut mesh = Mesh::default();
        // A bar of value 0.1 spans y 55..65, entirely below the waist and above the clamp.
        push_bar(&mut mesh, rect, BAR_X0, 0.1, Color32::RED, Color32::BLUE);
        assert_eq!(mesh.vertices.len(), 4);
        assert_eq!(mesh.indices.len(), 6);
        for vertex in &mesh.vertices {
            assert_ne!(
                vertex.color,
                Color32::RED,
                "a short bar never reaches a tip"
            );
        }
    }

    #[test]
    fn every_bar_of_a_full_frame_stays_inside_the_strip() {
        let rect = strip();
        for (&left, value) in bar_lefts().iter().zip([0.0, 0.5, 1.0].into_iter().cycle()) {
            let bar = bar_rect(rect, left, value);
            assert!(rect.contains_rect(bar), "{bar:?} escapes {rect:?}");
        }
    }

    #[test]
    fn the_mesh_covers_every_bar_of_the_hundred() {
        let rect = strip();
        let mut mesh = Mesh::default();
        for &left in bar_lefts().iter() {
            push_bar(&mut mesh, rect, left, 0.0, Color32::RED, Color32::BLUE);
        }
        // A floor bar is a single quad, so a hundred of them are a hundred quads.
        assert_eq!(mesh.vertices.len(), BAR_COUNT * 4);
        assert!(mesh.is_valid());
        let bounds = mesh.calc_bounds();
        assert!((bounds.left() - (rect.left() + BAR_X0)).abs() < 1e-3);
        assert!((bounds.right() - (rect.left() + 931.9)).abs() < 1e-2);
    }

    #[test]
    fn intensity_lifts_the_quiet_and_never_flattens_the_loud() {
        for level in [0.0, 0.01, 0.3, 0.77, 1.0] {
            assert_eq!(intensify(level, 1.0), level, "the original's");
        }
        // A quiet voice moves the strip nearly as many times more as was asked for.
        assert!(intensify(0.05, 4.0) > 0.17);
        for intensity in [0.5, 0.9, 1.1, 2.0, 4.0] {
            assert_eq!(intensify(0.0, intensity), 0.0, "silence stays silence");
            let mut last = 0.0;
            for step in 1..=100 {
                let level = step as f32 / 100.0;
                let shown = intensify(level, intensity);
                assert!(
                    shown > last,
                    "{intensity}: {level} is not told from the one below"
                );
                assert!(shown <= 1.0);
                assert_eq!(shown > level, intensity > 1.0 && step < 100, "{level}");
                last = shown;
                // Falling as the analysis does, the shown level never falls faster than the
                // envelope: the envelope adds nothing of its own.
                assert!(intensify(level * 0.9, intensity) >= shown * 0.9 - 1e-6);
            }
        }
        assert_eq!(intensify(1.0, 4.0), 1.0);
        for bad in [f32::NAN, -0.5, 1.5] {
            assert_eq!(intensify(bad, 2.0), 0.0);
        }
        assert_eq!(intensify(0.4, f32::NAN), 0.4);
    }

    #[test]
    fn the_strip_draws_the_intensity_chosen() {
        let height = |intensity: u32, parity: crossfx_core::WindowsParity| {
            let ctx = egui::Context::default();
            let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(geometry::WIDTH, geometry::HEIGHT));
            let state = UiState {
                power: true,
                audio_active: true,
                spectrum: [0.1; NUM_BANDS],
                visualizer_intensity: intensity,
                windows_parity: parity,
                ..UiState::default()
            };
            let mut animation = VisualizerAnimation::new();
            let input = egui::RawInput {
                screen_rect: Some(rect),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                VisualizerWidget::new(&state, &mut animation).show(
                    ui,
                    rect,
                    Palette::new(ThemeMode::Dark),
                );
            })
            .textures_delta
            .clear();
            animation.level[0]
        };
        use crossfx_core::WindowsParity::{Interface, Off};
        assert!((height(100, Off) - 0.1).abs() < 1e-6);
        assert!(height(300, Off) > 0.2);
        assert!(
            (height(300, Interface) - 0.1).abs() < 1e-6,
            "the original's"
        );
    }

    #[test]
    fn every_visualizer_style_renders_cleanly_in_active_and_disabled_states() {
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(geometry::WIDTH, geometry::HEIGHT));
        let palette = Palette::new(ThemeMode::Dark);
        let mut animation = VisualizerAnimation::new();
        for _ in 0..10 {
            after(&mut animation, 0.8, true, FRAME_INTERVAL_SECS);
        }
        for style in VisualizerStyle::ALL {
            for enabled in [true, false] {
                for audio_active in [true, false] {
                    let mut output = ctx.run_ui(
                        egui::RawInput {
                            screen_rect: Some(rect),
                            ..Default::default()
                        },
                        |ui| {
                            paint_styled(
                                ui,
                                rect,
                                palette,
                                enabled,
                                audio_active,
                                style,
                                &animation,
                            );
                        },
                    );
                    output.textures_delta.clear();
                    assert!(
                        !output.shapes.is_empty(),
                        "{style:?} enabled={enabled} active={audio_active} painted nothing"
                    );
                }
            }
        }
    }

    #[test]
    fn peaks_and_phase_settle_with_the_history_and_hold_still_at_rest() {
        let mut animation = VisualizerAnimation::new();
        for _ in 0..30 {
            after(&mut animation, 0.9, true, FRAME_INTERVAL_SECS);
        }
        assert!(!animation.is_settled());
        assert!(animation.peaks.iter().any(|&p| p > 0.0));
        let moving_phase = animation.phase;
        assert!(moving_phase > 0.0);
        for _ in 0..120 {
            after(&mut animation, 0.0, false, FRAME_INTERVAL_SECS);
        }
        assert!(animation.is_settled());
        assert!(animation.peaks.iter().all(|&p| p == 0.0));
        assert_eq!(animation.repaint_interval(), None);
        let resting_phase = animation.phase;
        after(&mut animation, 0.0, false, FRAME_INTERVAL_SECS);
        assert_eq!(
            animation.phase, resting_phase,
            "a resting strip holds still"
        );
    }
}
