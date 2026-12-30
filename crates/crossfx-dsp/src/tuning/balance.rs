//! The tonal balance: a few questions under the listener's own music, each a slider between less and
//! more of one part of the sound, and the curve their answers ask for.
//!
//! **The model.** The wanted curve is unknown at [`KNOTS`] knots. Before the first answer it is
//! believed to be smooth, with the most to be wanted in the bass and the treble, by a mixture of
//! gaussian models: broad wishes and narrow ones, small and large, precise listeners and imprecise
//! ones ([`priors`]). An answer says where along one line the best sound lies, and nothing about the
//! rest; every model is conditioned on it and weighted by how well it had foreseen it. The curve
//! that plays moves to the mixture's mean after every answer, so each question is asked around the
//! best guess so far.
//!
//! **What an answer is not.** The slider at its stop says only "at least this much". "I hear no
//! difference" is the middle, with twice the doubt. Any answer may be a mistake: for up to two of
//! them the mixture keeps models that ignored it, and later answers decide. And all of them were
//! heard on much the same music, so the second answer on one line is no independent vote.
//!
//! **Which question.** The bass alone, the treble alone, then whatever tells the most, the bass once
//! more by the fourth. From the fourth answer on a question has to be worth its trouble; after
//! [`MOST`] there is none. The music that plays only chooses among the best few: a song without
//! bass must not end the session, nor waste a question on the bass.
//!
//! **What was heard is what the filters did**, not the curve they were meant to draw. [`BANDS`] fixed
//! filters cannot draw every curve, so both ends of a slider are fitted, the slider moves the gains
//! between them, and it is their response that the model learns from: what a fit misses stays
//! wanted, and does not pile up.
//!
//! The priors, the conditioning, the doubt, the questions and their choice, and the soft limit are
//! ported from unveil-eq by EduardR02, <https://github.com/EduardR02/unveil-eq>, MIT License,
//! Copyright (c) 2026 EduardR02. The filters in the loop are CrossFX's own.

use std::sync::OnceLock;

use crossfx_core::calibration::{FilterKind, MOST_TONE_FILTERS, ProfileFilter};

use super::{Curve, KNOTS, KNOTS_PER_OCTAVE, Music, RATE, designable_share, knot_hz};
use crate::correction::Coeffs;

/// The filters a curve is drawn with.
pub const BANDS: usize = 12;
const _: () = assert!(BANDS <= MOST_TONE_FILTERS);
/// The most and the fewest questions there are.
pub const MOST: usize = 12;
pub const LEAST: usize = 4;

/// The highest frequency an answer says anything about, Hz: beyond it few hear much, and what plays
/// there is what the shelf makes of the rest.
const JUDGED_HZ: f64 = 16_000.0;
/// How far the curve goes from its own middle, dB, and how far one answer may take it.
const LIMIT_DB: f64 = 9.0;
const STEP_DB: f64 = 7.0;
/// The least a slider does at either end, dB: under that nobody hears what is asked.
const LEAST_TRAVEL_DB: f64 = 3.0;
/// The gain of one filter, dB, either way.
const GAIN_LIMIT_DB: f64 = 11.0;
/// The slider this close to its stop stands at it.
const STOP: f64 = 0.99;
/// The models kept. The mixture triples with every answer; those after this many weigh nothing.
const MOST_MODELS: usize = 60;

/// The twelve filters: kind, frequency and Q. Found by minimising what curves drawn from [`priors`]
/// and the questions' own shapes leave over, with the gains kept small, and rounded.
const BANK: [(FilterKind, f64, f64); BANDS] = [
    (FilterKind::LowShelf, 30.0, 0.7),
    (FilterKind::Peak, 68.0, 1.2),
    (FilterKind::Peak, 110.0, 1.05),
    (FilterKind::Peak, 192.0, 1.0),
    (FilterKind::Peak, 310.0, 0.8),
    (FilterKind::Peak, 550.0, 0.85),
    (FilterKind::Peak, 960.0, 0.75),
    (FilterKind::Peak, 1750.0, 0.8),
    (FilterKind::Peak, 2850.0, 1.25),
    (FilterKind::Peak, 4400.0, 1.35),
    (FilterKind::Peak, 6700.0, 0.6),
    (FilterKind::HighShelf, 10_200.0, 0.7),
];

type Gains = [f64; BANDS];
/// A covariance between the knots, row by row.
type Matrix = Vec<Curve>;

/// The part of the sound a question is about, for the words on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Region {
    Bass,
    LowMid,
    Mid,
    Presence,
    Treble,
}

impl Region {
    fn of(hz: f64) -> Self {
        match hz {
            hz if hz < 200.0 => Self::Bass,
            hz if hz < 700.0 => Self::LowMid,
            hz if hz < 2500.0 => Self::Mid,
            hz if hz < 6000.0 => Self::Presence,
            _ => Self::Treble,
        }
    }
}

/// One question: a slider with the sound as it is in the middle.
#[derive(Clone, PartialEq)]
pub struct Question {
    pub region: Region,
    /// Whether it asks about the bass alone.
    bass: bool,
    /// The gains at either end and in the middle.
    low: Gains,
    now: Gains,
    high: Gains,
}

/// Without its gains: they say what this person likes.
impl std::fmt::Debug for Question {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Question({:?})", self.region)
    }
}

impl Question {
    /// The gains with the slider at `value`. Gain by gain in a straight line, so that nothing jumps
    /// under the hand and the middle is exactly what played before.
    fn gains(&self, value: f64) -> Gains {
        let end = if value < 0.0 { &self.low } else { &self.high };
        let along = value.abs();
        playable(std::array::from_fn(|band| {
            self.now[band] + along * (end[band] - self.now[band])
        }))
    }
}

/// A slider position within its range; nonsense is the middle.
fn position(value: f64) -> f64 {
    if value.is_finite() {
        value.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

// ------------------------------------------------------------------------------------- the knots

fn dot(a: &Curve, b: &Curve) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

fn peak(curve: &Curve) -> f64 {
    (curve.iter())
        .take(judged_knots())
        .fold(0.0, |peak, db| peak.max(db.abs()))
}

/// The knots up to [`JUDGED_HZ`].
fn judged_knots() -> usize {
    (1..KNOTS)
        .take_while(|&knot| knot_hz(knot) <= JUDGED_HZ)
        .count()
        + 1
}

/// Take the common gain out: how loud the whole is, is not the curve's to say.
fn centred(mut curve: Curve, weights: &Curve) -> Curve {
    let mean = dot(weights, &curve);
    for db in &mut curve {
        *db -= mean;
    }
    curve
}

/// How much each knot counts: less at the ends of hearing, not at all above [`JUDGED_HZ`]; together
/// 1.
fn audibility() -> Curve {
    let end = KNOTS_PER_OCTAVE * (JUDGED_HZ / 20.0).log2();
    let last = (KNOTS - 1) as f64;
    let mut weights: Curve = std::array::from_fn(|knot| {
        let at = knot as f64;
        let ends = (0.65 + 0.075 * at).min(0.4 + 0.14 * (last - at)).min(1.0);
        let first = if knot == 0 { 0.5 } else { 1.0 };
        ends * first * (end - at + 0.5).clamp(0.0, 1.0)
    });
    let sum: f64 = weights.iter().sum();
    for weight in &mut weights {
        *weight /= sum;
    }
    weights
}

/// What an answer along `line` measures: `h · curve` is how far a curve goes along it, blind to any
/// common gain. With the line's own size, RMS dB.
fn projection(weights: &Curve, line: &Curve) -> (Curve, f64) {
    let mean = dot(weights, line);
    let rms = (weights.iter().zip(line))
        .map(|(weight, db)| weight * (db - mean) * (db - mean))
        .sum::<f64>()
        .sqrt();
    let mut h = [0.0; KNOTS];
    if rms > 1e-8 {
        for (h, (weight, db)) in h.iter_mut().zip(weights.iter().zip(line)) {
            *h = weight * (db - mean) / rms;
        }
    }
    (h, rms)
}

/// `k · h`.
fn product(k: &[Curve], h: &Curve) -> Curve {
    let mut out = [0.0; KNOTS];
    for (out, row) in out.iter_mut().zip(k) {
        *out = row.iter().zip(h).map(|(k, h)| k * h).sum();
    }
    out
}

fn trace(k: &[Curve], weights: &Curve) -> f64 {
    (weights.iter().zip(k).enumerate())
        .map(|(knot, (weight, row))| weight * row[knot])
        .sum()
}

/// `curve` changed by `change`, softly held within [`LIMIT_DB`]. Only a move towards the limit is
/// squeezed: scaling both ways would take away the way back.
fn moved(curve: &Curve, change: &Curve, weights: &Curve) -> Curve {
    let mut next = *curve;
    for (db, step) in next.iter_mut().zip(&centred(*change, weights)) {
        let side = step.signum();
        let room = (LIMIT_DB - side * *db).max(1e-6);
        let excess = step.abs() - 0.75 * room;
        if excess <= 0.0 {
            *db += step;
        } else {
            // Rational: the slope is one where it begins, and it never arrives.
            let tail = 0.25 * room;
            *db = side * (LIMIT_DB - tail * tail / (tail + excess));
        }
    }
    let mut next = centred(next, weights);
    let most = peak(&next);
    if most > LIMIT_DB {
        for db in &mut next {
            *db *= LIMIT_DB / most;
        }
    }
    next
}

// ----------------------------------------------------------------------------------- the filters

/// What band `band` does at the knots with this gain, dB.
fn band_curve(band: usize, gain_db: f64) -> Curve {
    let (kind, hz, q) = BANK[band];
    let section = Coeffs::design(kind, hz, gain_db, q, RATE);
    std::array::from_fn(|knot| {
        10.0 * (section.power_at(knot_hz(knot), RATE))
            .max(f64::MIN_POSITIVE)
            .log10()
    })
}

/// What the bank does at the knots, without its common gain.
fn drawn(gains: &Gains, weights: &Curve) -> Curve {
    let mut curve = [0.0; KNOTS];
    for (band, &gain) in gains.iter().enumerate() {
        if gain != 0.0 {
            for (sum, db) in curve.iter_mut().zip(band_curve(band, gain)) {
                *sum += db;
            }
        }
    }
    centred(curve, weights)
}

/// The gains as the filters carry them: hundredths of a decibel, and as much of them as a profile
/// can be designed with.
fn playable(gains: Gains) -> Gains {
    let rounded = |gains: Gains| gains.map(|gain| (gain * 100.0).round() / 100.0);
    let gains = rounded(gains);
    let share = designable_share(&filters(&gains));
    if share < 1.0 {
        // Rounded towards nothing, or the hundredths could undo what the share is for.
        gains.map(|gain| (gain * share * 100.0).trunc() / 100.0)
    } else {
        gains
    }
}

fn filters(gains: &Gains) -> Vec<ProfileFilter> {
    (BANK.iter().zip(gains))
        .filter(|(_, gain)| gain.abs() >= 0.005)
        .map(|(&(kind, hz, q), &gain)| ProfileFilter {
            kind,
            fc: hz as f32,
            gain_db: gain as f32,
            q: q as f32,
        })
        .collect()
}

/// Least squares with every unknown within its bounds, `matrix · x ≈ goal`: one unknown at a time,
/// round and round. The bands overlap only with their neighbours, so it settles quickly.
fn solve(matrix: &[Gains; BANDS], goal: &Gains, bounds: impl Fn(usize) -> (f64, f64)) -> Gains {
    const ROUNDS: usize = 80;
    let mut x = [0.0; BANDS];
    for _ in 0..ROUNDS {
        let mut most: f64 = 0.0;
        for band in 0..BANDS {
            let row = &matrix[band];
            let others: f64 = row.iter().zip(&x).map(|(a, x)| a * x).sum::<f64>();
            let (low, high) = bounds(band);
            let next = (x[band] + (goal[band] - others) / row[band]).clamp(low, high);
            most = most.max((next - x[band]).abs());
            x[band] = next;
        }
        if most < 1e-5 {
            break;
        }
    }
    x
}

/// The normal equations of `curves` for `goal`, with a little against large gains: neighbours that
/// fight each other draw nothing and cost headroom.
fn normal(curves: &[Curve; BANDS], goal: &Curve, weights: &Curve) -> ([Gains; BANDS], Gains) {
    let weighted: [Curve; BANDS] =
        std::array::from_fn(|band| std::array::from_fn(|knot| curves[band][knot] * weights[knot]));
    let mut matrix = [[0.0; BANDS]; BANDS];
    for a in 0..BANDS {
        for b in 0..=a {
            matrix[a][b] = dot(&weighted[a], &curves[b]);
            matrix[b][a] = matrix[a][b];
        }
        matrix[a][a] += RIDGE;
    }
    (
        matrix,
        std::array::from_fn(|band| dot(&weighted[band], goal)),
    )
}

const RIDGE: f64 = 5e-4;

/// The gains that draw `target` best, whatever common gain it takes, starting from `gains`.
/// A filter's decibels are not quite in step with its gain, hence a few steps of Gauss-Newton.
fn fit(target: &Curve, mut gains: Gains, weights: &Curve) -> Gains {
    const STEPS: usize = 4;
    const NUDGE_DB: f64 = 0.5;
    for _ in 0..STEPS {
        let mut left = *target;
        let slopes: [Curve; BANDS] = std::array::from_fn(|band| {
            let here = band_curve(band, gains[band]);
            let there = band_curve(band, gains[band] + NUDGE_DB);
            for (left, db) in left.iter_mut().zip(&here) {
                *left -= db;
            }
            let slope = std::array::from_fn(|knot| (there[knot] - here[knot]) / NUDGE_DB);
            centred(slope, weights)
        });
        let left = centred(left, weights);
        let (matrix, mut goal) = normal(&slopes, &left, weights);
        for (goal, gain) in goal.iter_mut().zip(&gains) {
            *goal -= RIDGE * gain;
        }
        let step = solve(&matrix, &goal, |band| {
            (-GAIN_LIMIT_DB - gains[band], GAIN_LIMIT_DB - gains[band])
        });
        let mut most: f64 = 0.0;
        for (gain, step) in gains.iter_mut().zip(&step) {
            *gain += step;
            most = most.max(step.abs());
        }
        if most < 0.005 {
            break;
        }
    }
    // What a fit adds on its own must not pass the limit either.
    for _ in 0..3 {
        let most = peak(&drawn(&gains, weights));
        if most <= LIMIT_DB {
            break;
        }
        for gain in &mut gains {
            *gain *= LIMIT_DB / most;
        }
    }
    playable(gains)
}

// ----------------------------------------------------------------------- what is known beforehand

/// What is believed of the wanted curve before anything is heard: a covariance, how likely it is,
/// and how far answers scatter about it at best.
struct Prior {
    k: Matrix,
    weight: f64,
    floor: f64,
}

/// A listener can like the broad balance and still have a bad seal or a pair of opposed resonances,
/// so broad and local wishes vary on their own. Large moves can come of a bad start or of careless
/// answers: each belief goes with precise and with imprecise ones, and the session tells which.
fn priors() -> Vec<Prior> {
    let bass = |x: f64| 2.7 / (1.0 + (3.2 * (x - 2.8)).exp2());
    let high = |x: f64| 2.7 / (1.0 + (4.0 * (7.6 - x)).exp2());
    let seal = |x: f64| 1.6 / (1.0 + (5.0 * (x - 1.5)).exp2());
    let detail = |x: f64| 1.8 / (1.0 + (5.0 * (7.0 - x)).exp2()) / (1.0 + (6.0 * (x - 9.8)).exp2());
    let bell = |d: f64, width: f64| (-0.5 * (d / width) * (d / width)).exp();
    let mut priors = Vec::new();
    for scale in [0.22, 1.8] {
        for (local, weight) in [(0.42, 0.3), (1.8, 0.2)] {
            let covariance = |row: usize, column: usize| {
                let x = row as f64 / KNOTS_PER_OCTAVE;
                let y = column as f64 / KNOTS_PER_OCTAVE;
                let broad = bass(x) * bass(y) + high(x) * high(y) + 1.55 * 1.55 * bell(x - y, 1.08);
                let fine = seal(x) * seal(y)
                    + 0.7 * 0.7 * bell(x - y, 0.46)
                    + detail(x) * detail(y) * bell(x - y, 0.26);
                scale * broad + local * fine
            };
            let k: Matrix = (0..KNOTS)
                .map(|row| std::array::from_fn(|column| covariance(row, column)))
                .collect();
            for (share, floor) in [(0.72, 0.11_f64), (0.28, 0.58)] {
                priors.push(Prior {
                    k: k.clone(),
                    weight: weight * share,
                    floor: floor * floor,
                });
            }
        }
    }
    priors
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    LowShelf,
    HighShelf,
    Bump,
}

/// A question that can be put into words, as the bank draws it.
struct Candidate {
    shape: Shape,
    /// Where it is, octaves above 20 Hz.
    at: f64,
    /// Its line, dB at the knots, its highest point 1.
    line: Curve,
    /// Whether it leaves all above 400 Hz alone.
    bass: bool,
}

struct Tables {
    weights: Curve,
    priors: Vec<Prior>,
    candidates: Vec<Candidate>,
}

/// What never changes, computed once.
fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let weights = audibility();
        Tables {
            weights,
            priors: priors(),
            candidates: candidates(&weights),
        }
    })
}

/// One shelf or one bump at a time. No shelf turns between 160 and 900 Hz: it would be one more
/// question about the bass, and not a clean one.
fn candidates(weights: &Curve) -> Vec<Candidate> {
    /// How alike a question and what the bank makes of it have to be.
    const LIKENESS: f64 = 0.9;
    let steps = |from: f64, to: f64, by: f64| {
        (0..)
            .map(move |step| from + by * f64::from(step))
            .take_while(move |at| *at <= to + 1e-9)
    };
    let shelf = |at: f64, x: f64| 1.0 / (1.0 + (3.5 * (x - at)).exp2());
    let mut shapes: Vec<(Shape, f64, f64)> = Vec::new();
    shapes.extend(steps(1.25, 3.0, 0.25).map(|at| (Shape::LowShelf, at, 0.0)));
    shapes.extend(steps(5.5, 9.0, 0.25).map(|at| (Shape::HighShelf, at, 0.0)));
    shapes.extend(steps(0.75, 9.5, 0.25).map(|at| (Shape::Bump, at, 0.6)));
    for width in [1.1, 2.0] {
        shapes.extend(steps(0.75, 9.25, 0.5).map(|at| (Shape::Bump, at, width)));
    }
    const REFERENCE_DB: f64 = 3.0;
    let bands: [Curve; BANDS] = std::array::from_fn(|band| {
        centred(
            band_curve(band, REFERENCE_DB).map(|db| db / REFERENCE_DB),
            weights,
        )
    });
    let judged = judged_knots();
    (shapes.into_iter())
        .filter_map(|(shape, at, width)| {
            let meant: Curve = std::array::from_fn(|knot| {
                let x = knot as f64 / KNOTS_PER_OCTAVE;
                match shape {
                    Shape::LowShelf => shelf(at, x),
                    Shape::HighShelf => 1.0 - shelf(at, x),
                    Shape::Bump => {
                        let off = (x - at) / width;
                        (-4.0 * off * off).exp2()
                    }
                }
            });
            let (first, rest) = (&meant[..judged], &meant[18..judged]);
            let range = |part: &[f64]| {
                part.iter().copied().fold(f64::NEG_INFINITY, f64::max)
                    - part.iter().copied().fold(f64::INFINITY, f64::min)
            };
            let bass = range(rest) < 0.2 * range(first);
            let (matrix, goal) = normal(&bands, &centred(meant, weights), weights);
            let gains = solve(&matrix, &goal, |_| (-100.0, 100.0));
            let mut line = [0.0; KNOTS];
            for (gain, band) in gains.iter().zip(&bands) {
                for (line, db) in line.iter_mut().zip(band) {
                    *line += gain * db;
                }
            }
            let (h, _) = projection(weights, &line);
            let (_, size) = projection(weights, &meant);
            let most = peak(&line);
            if most < 1e-6 || dot(&h, &meant) < LIKENESS * size {
                return None;
            }
            Some(Candidate {
                shape,
                at,
                line: line.map(|db| db / most),
                bass,
            })
        })
        .collect()
}

// ------------------------------------------------------------------------------------- the model

/// One belief about what is still wanted, a gaussian over the change from the curve that plays.
#[derive(Clone)]
struct Model {
    k: Matrix,
    mean: Curve,
    weight: f64,
    floor: f64,
    /// How many answers it takes for mistakes.
    ignored: u8,
}

/// What is known after some answers.
#[derive(Clone)]
struct State {
    models: Vec<Model>,
    /// What plays, and its curve.
    gains: Gains,
    curve: Curve,
    /// What the answers measured.
    heard: Vec<Curve>,
}

/// What scatters an answer besides the listener: the width of the slider, and whatever is still
/// wrong in the rest of the sound. As that gets less, a late answer can outweigh an early one.
fn noise(rest: f64, travel: f64) -> f64 {
    // 0.45 · 0.2^1.5 is what an ordinary piece of music leaves unheard.
    let slider = 0.035 * travel;
    slider * slider + 0.45 * 0.45 * 0.008 + 0.12 * 0.12 * rest.max(0.0)
}

/// How likely answer number `number` says nothing of what is wanted. The first question comes before
/// one knows what to listen for, and who cannot tell leaves the slider in the middle.
fn doubt(number: usize, value: f64) -> f64 {
    let doubt = match number {
        0 | 1 => 0.3,
        2 | 3 => 0.15,
        _ => 0.05,
    };
    if value == 0.0 { 2.0 * doubt } else { doubt }
}

impl State {
    fn new() -> Self {
        Self {
            models: (tables().priors.iter())
                .map(|prior| Model {
                    k: prior.k.clone(),
                    mean: [0.0; KNOTS],
                    weight: prior.weight,
                    floor: prior.floor,
                    ignored: 0,
                })
                .collect(),
            gains: [0.0; BANDS],
            curve: [0.0; KNOTS],
            heard: Vec::new(),
        }
    }

    /// Learn from the slider having been left at `value`, and move to what is now believed best.
    fn learn(&mut self, question: &Question, value: f64) {
        let weights = &tables().weights;
        let (low, high) = (
            drawn(&question.gains(-1.0), weights),
            drawn(&question.gains(1.0), weights),
        );
        // The line the slider moved along where it was left.
        let line: Curve = std::array::from_fn(|knot| {
            let (low, now, high) = (low[knot], self.curve[knot], high[knot]);
            if value > 0.0 {
                high - now
            } else if value < 0.0 {
                now - low
            } else {
                0.5 * (high - low)
            }
        });
        let (h, travel) = projection(weights, &line);
        if travel < 1e-6 {
            return;
        }
        let chosen = if value == 0.0 {
            0.0
        } else {
            dot(&h, &drawn(&question.gains(value), weights)) - dot(&h, &self.curve)
        };
        // The same music throughout: a second answer on one line is no second vote.
        let shared: f64 = (self.heard.iter())
            .map(|earlier| dot(&line, earlier) / travel)
            .map(|overlap| overlap * overlap)
            .sum();
        self.heard.push(h);

        let stop = value.abs() >= STOP;
        // Listeners stop a little short of where they would like to be.
        let level = chosen * if stop { 1.0 } else { 1.06 };
        let wrong = doubt(self.heard.len(), value);
        let anywhere = if stop { 0.1 } else { 1.3 / travel };
        let mistaken: Vec<Model> = (self.models.iter())
            .filter(|model| model.ignored < 2)
            .map(|model| Model {
                weight: model.weight * wrong * anywhere,
                ignored: model.ignored + 1,
                ..model.clone()
            })
            .collect();
        for model in &mut self.models {
            model.weight *= 1.0 - wrong;
            model.condition(&h, level, travel, shared, stop.then_some(value.signum()));
        }
        self.models.extend(mistaken);
        (self.models).sort_by(|a, b| b.weight.total_cmp(&a.weight));
        self.models.truncate(MOST_MODELS);
        self.settle();
    }

    /// Move the curve to the mixture's mean, as far as the limits and the filters go, and let every
    /// model count from there.
    fn settle(&mut self) {
        let weights = &tables().weights;
        let mass: f64 = self.models.iter().map(|model| model.weight).sum();
        let mut wanted = [0.0; KNOTS];
        for model in &mut self.models {
            model.weight /= mass;
            for (wanted, mean) in wanted.iter_mut().zip(&model.mean) {
                *wanted += model.weight * mean;
            }
        }
        let most = peak(&centred(wanted, weights));
        let share = if most > STEP_DB { STEP_DB / most } else { 1.0 };
        let target = moved(&self.curve, &wanted.map(|db| db * share), weights);
        self.gains = fit(&target, self.gains, weights);
        self.curve = drawn(&self.gains, weights);
        // What the filters could not draw is still wanted. What the limits took is not: it would
        // be asked for again and again.
        for model in &mut self.models {
            for knot in 0..judged_knots() {
                model.mean[knot] += target[knot] - self.curve[knot];
            }
            for (mean, wanted) in model.mean.iter_mut().zip(&wanted) {
                *mean -= wanted;
            }
        }
    }

    /// The next question after `asked` answers, or `None` when none is worth asking.
    fn next(&self, asked: usize, bass_asked: usize, seed: u32, music: &Music) -> Option<Question> {
        /// How many of the best questions the music chooses among.
        const FEW: usize = 3;
        if asked >= MOST {
            return None;
        }
        let tables = tables();
        let weights = &tables.weights;
        let (k, floor) = self.pooled();
        let total = trace(&k, weights);
        let last_bass = asked == 3 && bass_asked < 2;
        let in_turn = |candidate: &Candidate| match (candidate.shape, asked) {
            (Shape::LowShelf, 0) => true,
            (Shape::HighShelf, 1) => candidate.at >= 6.5,
            (_, 0 | 1) => false,
            (shape, _) if last_bass => shape == Shape::LowShelf,
            // Two questions about the bass are enough. More annoy, and tell next to nothing.
            _ => bass_asked < 2 || !candidate.bass,
        };
        let mut options: Vec<Choice<'_>> = (tables.candidates.iter())
            .filter(|candidate| in_turn(candidate))
            .filter_map(|candidate| {
                self.weigh(candidate, &k, total, floor, scramble(seed, asked) & 1 == 1)
            })
            .collect();
        options.sort_by(|a, b| b.score.total_cmp(&a.score));
        // A question has to be worth more than its trouble, in squared dB.
        let tired = 0.04 * asked as f64;
        let trouble = 0.25 * 0.25 + tired * tired;
        if asked >= LEAST && options.first().is_none_or(|best| best.score < trouble) {
            return None;
        }
        // The music only puts the best few different ones in another order.
        let mut tried: Vec<&Choice<'_>> = Vec::new();
        let mut best: Option<(f64, &Choice<'_>)> = None;
        for option in &options {
            if tried.len() >= FEW || best.is_some_and(|(score, _)| option.score <= score) {
                break;
            }
            let alike = |other: &&Choice<'_>| {
                dot(&other.h, &option.candidate.line).abs() > 0.86 * option.size
            };
            if tried.iter().any(alike) {
                continue;
            }
            tried.push(option);
            let heard = music.coverage(&centred(option.candidate.line, weights), weights);
            let score = option.score * (0.3 + 0.7 * heard);
            if best.is_none_or(|(most, _)| score > most) {
                best = Some((score, option));
            }
        }
        best.map(|(_, option)| self.ask(option))
    }

    /// The whole mixture as one covariance, blind to a common gain, and its mean floor. Where the
    /// models disagree, a line is worth asking about again.
    fn pooled(&self) -> (Matrix, f64) {
        let weights = &tables().weights;
        let mut k = vec![[0.0; KNOTS]; KNOTS];
        let mut floor = 0.0;
        for model in &self.models {
            floor += model.weight * model.floor;
            let rows = k.iter_mut().zip(&model.k);
            for ((sums, row), left) in rows.zip(&model.mean) {
                for ((sum, k), right) in sums.iter_mut().zip(row).zip(&model.mean) {
                    *sum += model.weight * (k + left * right);
                }
            }
        }
        let mean = product(&k, weights);
        let common = dot(weights, &mean);
        for (row, left) in k.iter_mut().zip(&mean) {
            for (k, right) in row.iter_mut().zip(&mean) {
                *k += common - left - right;
            }
        }
        (k, floor)
    }

    /// What asking `candidate` would tell; `None` for one that was asked twice.
    fn weigh<'a>(
        &self,
        candidate: &'a Candidate,
        k: &[Curve],
        total: f64,
        floor: f64,
        mut turned: bool,
    ) -> Option<Choice<'a>> {
        let weights = &tables().weights;
        let (h, size) = projection(weights, &candidate.line);
        let spread = product(k, &h);
        let variance = dot(&h, &spread).max(0.0);
        let level = dot(&h, &self.curve);
        let travel = (2.35 * variance.sqrt()).max(1.05 + level.abs()).min(3.0);
        // The squared error it is expected to take away over the whole curve; and, since errors of
        // opposite sign side by side cancel on a broad line and are still heard, the contrast over
        // half an octave.
        let (_, whole) = projection(weights, &spread);
        let mut gain = whole * whole;
        for knot in 2..KNOTS {
            let step = spread[knot] - spread[knot - 2];
            gain += 0.75 * weights[knot] * step * step;
        }
        let mut asked = 0;
        for earlier in &self.heard {
            let overlap = dot(earlier, &candidate.line) / size;
            if overlap.abs() > 0.72 {
                // Asked before: the other way round this time, against a leaning to one side.
                turned = overlap > 0.0;
            }
            if overlap.abs() > 0.8 {
                asked += 1;
            }
        }
        (asked < 2).then(|| Choice {
            candidate,
            h,
            size,
            travel,
            turned,
            score: gain / (variance + floor + noise(total - variance, travel)),
        })
    }

    /// Put `option` into filters.
    fn ask(&self, option: &Choice<'_>) -> Question {
        let weights = &tables().weights;
        let line = centred(option.candidate.line, weights);
        let most = peak(&line);
        let reach = (option.travel * most / option.size).clamp(LEAST_TRAVEL_DB, STEP_DB) / most;
        let towards = |side: f64| {
            let target = moved(&self.curve, &line.map(|db| side * reach * db), weights);
            fit(&target, self.gains, weights)
        };
        let side = if option.turned { -1.0 } else { 1.0 };
        Question {
            region: match option.candidate.shape {
                Shape::LowShelf => Region::Bass,
                Shape::HighShelf => Region::Treble,
                Shape::Bump => Region::of(20.0 * option.candidate.at.exp2()),
            },
            bass: option.candidate.bass,
            low: towards(-side),
            now: self.gains,
            high: towards(side),
        }
    }
}

/// A question that could be asked next.
struct Choice<'a> {
    candidate: &'a Candidate,
    h: Curve,
    size: f64,
    travel: f64,
    turned: bool,
    score: f64,
}

impl Model {
    /// Condition on `h · wanted` being `level`, or beyond it on the side of `stop`.
    fn condition(&mut self, h: &Curve, level: f64, travel: f64, shared: f64, stop: Option<f64>) {
        let weights = &tables().weights;
        let common = product(&self.k, weights);
        let total = trace(&self.k, weights) - dot(weights, &common);
        let spread = product(&self.k, h);
        let variance = dot(h, &spread).max(0.0);
        let expected =
            variance + (self.floor + noise(total - variance, travel)) * (1.0 + 0.6 * shared);
        let error = level - dot(h, &self.mean);
        let z = (error / expected.sqrt()).clamp(-4.0, 4.0);
        let (mut gain, mut shrink) = (error / expected, 1.0 / expected);
        if let Some(side) = stop {
            // A bound: the chance of wanting at least this much. A model that wants more already
            // learns nothing, and the others keep more doubt than an answer would leave them.
            self.weight /= 1.0 + (side * (1.596 * z + 0.0714 * z * z * z)).exp();
            if side * error <= 0.0 {
                (gain, shrink) = (0.0, 0.0);
            } else {
                shrink *= 0.45;
            }
        } else {
            // Heavier tails than a gaussian's: one odd answer must not decide between the models.
            self.weight *= (1.0 + z * z / 5.0).powi(-3) / expected.sqrt();
        }
        let common = dot(weights, &spread);
        for (row, left) in self.k.iter_mut().zip(&spread) {
            let step = left * shrink;
            for (k, right) in row.iter_mut().zip(&spread) {
                *k -= step * right;
            }
        }
        for (mean, spread) in self.mean.iter_mut().zip(&spread) {
            *mean += gain * (spread - common);
        }
    }
}

/// A number that differs for every seed and every question, always the same for the same.
fn scramble(seed: u32, asked: usize) -> u32 {
    let state = seed.wrapping_add(asked as u32).wrapping_mul(0x9e37_79b9);
    state ^ (state >> 16)
}

// ----------------------------------------------------------------------------------- the session

/// One session of questions and what came of it.
#[derive(Clone)]
pub struct Balance {
    seed: u32,
    /// Every question and where its slider was left.
    answers: Vec<(Question, f64)>,
    state: State,
    question: Option<Question>,
}

/// Without a number of the answers: they say what this person likes.
impl std::fmt::Debug for Balance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Balance(..)")
    }
}

impl Balance {
    /// A session with nothing answered. `seed` decides which end of a slider is which: the same
    /// seed and the same answers under the same music ask the same.
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let state = State::new();
        Self {
            seed,
            answers: Vec::new(),
            question: state.next(0, 0, seed, &Music::new()),
            state,
        }
    }

    /// The question to answer now, `None` when there is nothing left worth asking.
    #[must_use]
    pub const fn question(&self) -> Option<&Question> {
        self.question.as_ref()
    }

    /// How many were answered.
    #[must_use]
    pub const fn asked(&self) -> usize {
        self.answers.len()
    }

    /// How many there are at most.
    #[must_use]
    pub const fn most() -> usize {
        MOST
    }

    /// Whether enough was answered to stop here.
    #[must_use]
    pub const fn can_finish(&self) -> bool {
        self.answers.len() >= LEAST
    }

    /// How far along the session is, 0 to 1; 1 once nothing is left to ask.
    #[must_use]
    pub fn progress(&self) -> f32 {
        if self.question.is_none() {
            1.0
        } else {
            self.answers.len() as f32 / MOST as f32
        }
    }

    /// The filters with the slider of the question at `value`, −1 to 1; 0 is the sound as it is, and
    /// so is everything once there is no question. Always filters a profile can be designed from.
    #[must_use]
    pub fn at(&self, value: f64) -> Vec<ProfileFilter> {
        match &self.question {
            Some(question) => filters(&question.gains(position(value))),
            None => self.result(),
        }
    }

    /// The slider from end to end in steps, for [`Loudness::level`](super::Loudness::level): the one
    /// level at which every position can play.
    #[must_use]
    pub fn positions(&self) -> Vec<Vec<ProfileFilter>> {
        (-10..=10)
            .map(|step| self.at(f64::from(step) / 10.0))
            .collect()
    }

    /// The slider was left at `value`, or no difference was heard. `music` is what it was heard on,
    /// and what the next question will be. Nothing happens when there is no question.
    pub fn answer(&mut self, value: Option<f64>, music: &Music) {
        let Some(question) = self.question.take() else {
            return;
        };
        let value = position(value.unwrap_or(0.0));
        self.state.learn(&question, value);
        self.answers.push((question, value));
        let bass = (self.answers.iter())
            .filter(|(question, _)| question.bass)
            .count();
        self.question = self.state.next(self.answers.len(), bass, self.seed, music);
    }

    /// Take the last answer back: its question again, and everything as it was before it. Whether
    /// there was one.
    pub fn undo(&mut self) -> bool {
        let Some((question, _)) = self.answers.pop() else {
            return false;
        };
        // From the beginning again rather than from a copy: a state is most of a megabyte.
        let mut state = State::new();
        for (question, value) in &self.answers {
            state.learn(question, *value);
        }
        self.state = state;
        self.question = Some(question);
        true
    }

    /// The filters the answers so far ask for: at most [`BANDS`], none that does nothing.
    #[must_use]
    pub fn result(&self) -> Vec<ProfileFilter> {
        filters(&self.state.gains)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::correction::{CHECKED_RATES, design, filters_db};
    use crate::tuning::{Mark, response_db, sections, sweep, together};
    use crossfx_core::calibration::{ProfileSpec, TUNING_GAIN_DB};

    /// Numbers that look random and are the same every time.
    struct Dice(u64);

    impl Dice {
        fn even(&mut self) -> f64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) as f64 / u64::MAX as f64
        }

        fn normal(&mut self) -> f64 {
            (-2.0 * (1.0 - self.even()).max(1e-12).ln()).sqrt()
                * (std::f64::consts::TAU * self.even()).cos()
        }
    }

    /// How far `filters` are from `target` over what is judged, RMS dB, whatever the common gain.
    /// Every knot counts the same here, unlike in the model.
    fn distance(filters: &[ProfileFilter], target: &Curve) -> f64 {
        let knots = 1..judged_knots();
        let count = knots.len() as f64;
        let sections = sections(filters, RATE);
        let left: Vec<f64> = knots
            .map(|knot| filters_db(&sections, knot_hz(knot), RATE) - target[knot])
            .collect();
        let mean = left.iter().sum::<f64>() / count;
        (left.iter().map(|db| (db - mean) * (db - mean)).sum::<f64>() / count).sqrt()
    }

    fn curve_of(filters: &[ProfileFilter]) -> Curve {
        std::array::from_fn(|knot| response_db(filters, knot_hz(knot)))
    }

    fn octaves(knot: usize) -> f64 {
        knot as f64 / KNOTS_PER_OCTAVE
    }

    /// What someone may want: a bass shelf, a treble shelf, both against each other, a tilt, a dip
    /// in the presence, or a few random bumps.
    fn wish(shape: usize, dice: &mut Dice) -> Curve {
        let mut size = |most: f64| {
            let size = 0.35 * most + 0.65 * most * dice.even();
            if dice.even() < 0.5 { -size } else { size }
        };
        let shelf = |x: f64| 1.0 / (1.0 + (3.0 * x).exp2());
        let bump = |x: f64, at: f64, width: f64| (-4.0 * ((x - at) / width).powi(2)).exp2();
        let (a, b, c) = (size(7.0), size(5.0), size(4.0));
        let at = [0, 1, 2].map(|third| 1.5 + 2.6 * f64::from(third) + 0.6 + size(0.6));
        std::array::from_fn(|knot| {
            let x = octaves(knot);
            match shape {
                0 => a * shelf(x - 2.3),
                1 => b * shelf(7.6 - x),
                2 => a * shelf(x - 2.5) - 0.6 * a * shelf(7.2 - x),
                3 => 0.7 * a * (x - 5.0) / 5.0,
                4 => c * bump(x, 7.2, 1.2) + 0.5 * b * shelf(x - 2.0),
                _ => a * bump(x, at[0], 1.6) + b * bump(x, at[1], 1.6) + c * bump(x, at[2], 1.6),
            }
        })
    }

    struct Listener {
        target: Curve,
        /// How far off a judgment is, RMS dB of what the slider changes.
        judgment: f64,
        /// How often an answer means nothing at all.
        wrong: f64,
        dice: Dice,
    }

    impl Listener {
        fn answer(&mut self, balance: &Balance) -> Option<f64> {
            if self.dice.even() < self.wrong {
                return Some(2.0 * self.dice.even() - 1.0);
            }
            let away: Vec<f64> = (-10..=10)
                .map(|step| distance(&balance.at(f64::from(step) / 10.0), &self.target))
                .collect();
            let best = (0..away.len()).min_by(|&a, &b| away[a].total_cmp(&away[b]))?;
            // Too little to hear.
            if away[10] - away[best] < 0.03 && self.dice.even() < 0.5 {
                return None;
            }
            let travel = 0.5 * distance(&balance.at(1.0), &curve_of(&balance.at(-1.0)));
            let off = self.dice.normal() * (self.judgment / travel.max(0.1)).hypot(0.012);
            let value = (best as f64 - 10.0) / 10.0 + off;
            Some((value.clamp(-1.0, 1.0) * 20.0).round() / 20.0)
        }
    }

    /// The distance to the target before and after a whole session, and how many answers it took.
    fn session(listener: &mut Listener, seed: u32) -> (f64, f64, usize) {
        let mut balance = Balance::new(seed);
        let before = distance(&balance.result(), &listener.target);
        while balance.question().is_some() {
            let answer = listener.answer(&balance);
            balance.answer(answer, &Music::new());
        }
        let after = distance(&balance.result(), &listener.target);
        (before, after, balance.asked())
    }

    #[test]
    fn listeners_end_closer_to_what_they_want_than_they_began() {
        let (mut befores, mut afters, mut worse, mut count) = (0.0, 0.0, 0, 0);
        for shape in 0..6 {
            let (mut before, mut after, mut asked) = (0.0, 0.0, 0);
            const EACH: u32 = 8;
            for person in 0..EACH {
                let mut dice = Dice(u64::from(person) * 977 + shape as u64);
                let mut listener = Listener {
                    target: wish(shape, &mut dice),
                    judgment: if person % 2 == 0 { 0.15 } else { 0.4 },
                    wrong: if person % 4 == 3 { 0.15 } else { 0.0 },
                    dice,
                };
                let (b, a, n) = session(&mut listener, person);
                assert!((LEAST..=MOST).contains(&n));
                (before, after, asked) = (before + b, after + a, asked + n);
                if a > b {
                    worse += 1;
                }
                count += 1;
            }
            println!(
                "shape {shape}: {:.2} -> {:.2} dB, {:.1} answers",
                before / f64::from(EACH),
                after / f64::from(EACH),
                asked as f64 / f64::from(EACH)
            );
            assert!(after < 0.75 * before, "shape {shape}");
            (befores, afters) = (befores + before, afters + after);
        }
        println!(
            "all: {:.2} of it left, {worse} of {count} worse",
            afters / befores
        );
        assert!(afters < 0.5 * befores);
        assert!(worse * 20 <= count, "{worse} of {count} got worse");
    }

    #[test]
    fn whoever_wants_nothing_changed_ends_near_flat() {
        let mut all = 0.0;
        for seed in 0..8 {
            let mut listener = Listener {
                target: [0.0; KNOTS],
                judgment: 0.2,
                wrong: 0.0,
                dice: Dice(u64::from(seed)),
            };
            let (_, after, asked) = session(&mut listener, seed);
            println!("flat, seed {seed}: {after:.2} dB after {asked}");
            assert!(after < 0.8, "{after}");
            all += after / 8.0;
        }
        assert!(all < 0.45, "{all}");
        // And exactly flat for one who never hears a difference.
        let mut balance = Balance::new(5);
        while balance.question().is_some() {
            balance.answer(None, &Music::new());
        }
        assert!(balance.result().is_empty());
    }

    #[test]
    fn the_bank_draws_what_the_priors_expect() {
        let tables = tables();
        let mut dice = Dice(42);
        for (broad, most_rms, most_worst) in [(true, 0.2, 1.3), (false, 0.7, 4.5)] {
            let (mut squares, mut size, mut worst, mut draws) = (0.0, 0.0, 0.0_f64, 0.0);
            for prior in tables.priors.iter().step_by(2) {
                // A square root of the covariance (Cholesky), to draw curves with.
                let mut root: Matrix = vec![[0.0; KNOTS]; KNOTS];
                for i in 0..KNOTS {
                    for j in 0..=i {
                        let sum: f64 = (0..j).map(|k| root[i][k] * root[j][k]).sum();
                        let left = prior.k[i][j] - sum;
                        root[i][j] = if i == j {
                            left.max(1e-9).sqrt()
                        } else {
                            left / root[j][j]
                        };
                    }
                }
                for _ in 0..25 {
                    let normal: Curve = std::array::from_fn(|_| dice.normal());
                    let mut curve = product(&root, &normal);
                    if broad {
                        // Smoothed over an octave: what a handful of answers can tell at all.
                        let from = curve;
                        curve = std::array::from_fn(|knot| {
                            let part = &from[knot.saturating_sub(2)..(knot + 3).min(KNOTS)];
                            part.iter().sum::<f64>() / part.len() as f64
                        });
                    }
                    let curve = moved(&[0.0; KNOTS], &curve, &tables.weights);
                    let got = drawn(&fit(&curve, [0.0; BANDS], &tables.weights), &tables.weights);
                    let left: Curve = std::array::from_fn(|knot| got[knot] - curve[knot]);
                    squares += projection(&tables.weights, &left).1.powi(2);
                    size += projection(&tables.weights, &curve).1.powi(2);
                    worst = worst.max(peak(&left));
                    draws += 1.0;
                }
            }
            let (rms, size) = (f64::sqrt(squares / draws), f64::sqrt(size / draws));
            println!("smoothed {broad}: {rms:.2} dB RMS of {size:.2}, worst {worst:.2}");
            assert!(
                rms < most_rms && worst < most_worst,
                "{broad} {rms} {worst}"
            );
            assert!(size > 1.5);
        }
    }

    /// A session under `music`, every slider left where `value` says.
    fn answered(seed: u32, music: &Music, value: impl Fn(usize) -> Option<f64>) -> Balance {
        let mut balance = Balance::new(seed);
        while balance.question().is_some() {
            balance.answer(value(balance.asked()), music);
        }
        balance
    }

    /// Music with this energy in every band of the meter.
    fn music(energy: impl Fn(usize) -> f64) -> Music {
        let bars = std::array::from_fn(|band| {
            (4.5 * crate::spectrum::BAND_WARP[band]) * (energy(band).sqrt() as f32)
        });
        let mut music = Music::new();
        for _ in 0..100 {
            music.hear(&bars, |_| 0.0, 0.1);
        }
        music
    }

    #[test]
    fn the_bass_comes_first_the_treble_second_and_the_bass_again_by_the_fourth() {
        for seed in 0..6 {
            let mut balance = Balance::new(seed);
            let mut regions = Vec::new();
            while let Some(question) = balance.question() {
                regions.push((question.region, question.bass));
                balance.answer(Some(0.3), &Music::new());
            }
            assert_eq!(regions[0], (Region::Bass, true));
            assert_eq!(regions[1].0, Region::Treble);
            let bass = |questions: &[(Region, bool)]| questions.iter().filter(|q| q.1).count();
            assert_eq!(bass(&regions[..4]), 2, "{regions:?}");
            assert_eq!(bass(&regions), 2, "{regions:?}");
        }
    }

    #[test]
    fn every_position_of_a_slider_is_equally_loud_and_within_its_headroom() {
        let music = music(|band| 2e-3 * 10_f64.powf(-0.3 * band as f64));
        let loudness = music.weights();
        let mut balance = Balance::new(3);
        while balance.question().is_some() {
            let level = loudness.level(&balance.positions());
            for step in -30..=30 {
                let filters = balance.at(f64::from(step) / 30.0);
                let preamp = loudness.preamp(level, &filters);
                let spec = ProfileSpec::new(&filters, preamp).unwrap();
                for rate in CHECKED_RATES {
                    // What the stage makes of it, which takes more preamp when more is needed.
                    let played = design(&spec, rate).unwrap().preamp_db;
                    let loud = loudness.of(&filters) + played;
                    assert!((loud - level).abs() < 0.1, "{step} {rate}: {loud} {level}");
                }
            }
            balance.answer(Some([1.0, -0.7][balance.asked() % 2]), &music);
        }
    }

    #[test]
    fn always_at_the_stop_stays_within_the_limits_and_plays_at_every_rate() {
        let marks: Vec<Mark> = [2000.0, 3000.0, 4000.0, 5000.0]
            .map(|hz| Mark {
                hz,
                width_oct: 1.0,
                db: 3.0,
            })
            .to_vec();
        let sweep = sweep::filters(&marks, 1.0);
        for seed in 0..12 {
            for values in [[1.0, 1.0], [-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]] {
                let balance = answered(seed, &Music::new(), |asked| Some(values[asked % 2]));
                let filters = balance.result();
                assert!(filters.len() <= BANDS && balance.asked() <= MOST);
                assert!((filters.iter()).all(|filter| {
                    filter.is_valid()
                        && filter.gain_db != 0.0
                        && TUNING_GAIN_DB.contains(&filter.gain_db)
                }));
                let curve = centred(curve_of(&filters), &tables().weights);
                assert!(peak(&curve) <= LIMIT_DB + 0.1, "{}", peak(&curve));
                let (sweep, tone) = together(&sweep, &filters);
                let spec = ProfileSpec::new(&[sweep, tone].concat(), 0.0).unwrap();
                for rate in CHECKED_RATES {
                    assert!(design(&spec, rate).is_ok(), "{seed} {rate}");
                }
            }
        }
    }

    #[test]
    fn the_middle_is_the_sound_as_it_is_and_nonsense_is_the_middle() {
        let mut balance = Balance::new(9);
        for _ in 0..3 {
            balance.answer(Some(0.5), &Music::new());
        }
        let now = balance.result();
        assert!(!now.is_empty());
        for value in [0.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(balance.at(value), now);
        }
        assert_eq!(balance.at(7.0), balance.at(1.0));
        assert_ne!(balance.at(1.0), balance.at(-1.0));
        let mut other = balance.clone();
        balance.answer(Some(f64::NAN), &Music::new());
        other.answer(None, &Music::new());
        assert_eq!(balance.question(), other.question());
        assert_eq!(balance.result(), other.result());
    }

    #[test]
    fn a_slider_moves_the_sound_evenly_and_far_enough_to_hear() {
        let mut balance = Balance::new(4);
        while balance.question().is_some() {
            let ends = [-1.0, 1.0].map(|end| curve_of(&balance.at(end)));
            let travel: Curve = std::array::from_fn(|knot| ends[1][knot] - ends[0][knot]);
            assert!(peak(&centred(travel, &tables().weights)) > 3.0);
            let mut last = curve_of(&balance.at(-1.0));
            for step in -19..=20 {
                let next = curve_of(&balance.at(f64::from(step) / 20.0));
                let jump = (0..KNOTS).fold(0.0, |most: f64, knot| {
                    most.max((next[knot] - last[knot]).abs())
                });
                assert!(jump < 0.7, "{jump}");
                last = next;
            }
            balance.answer(Some(0.6), &Music::new());
        }
    }

    #[test]
    fn a_stop_is_a_bound_and_no_difference_moves_nothing() {
        // The same question answered at half and at its stop: the stop goes at least as far.
        let after = |value| {
            let mut balance = Balance::new(2);
            let end = curve_of(&balance.at(1.0));
            balance.answer(value, &Music::new());
            let weights = &tables().weights;
            dot(&projection(weights, &end).0, &curve_of(&balance.result()))
        };
        let (half, stop, none) = (after(Some(0.5)), after(Some(1.0)), after(None));
        assert!(none.abs() < 0.05, "{none}");
        assert!(half > 0.3 && stop > half + 0.2, "{half} {stop}");
    }

    #[test]
    fn undo_restores_exactly() {
        let music = music(|band| 1e-3 / (1.0 + band as f64));
        let mut balance = Balance::new(77);
        assert!(!balance.undo());
        let mut steps = Vec::new();
        while balance.question().is_some() {
            steps.push(balance.clone());
            let value = [Some(0.45), None, Some(-1.0), Some(-0.2)][balance.asked() % 4];
            balance.answer(value, &music);
        }
        assert_eq!(balance.progress(), 1.0);
        let done = balance.result();
        while let Some(before) = steps.pop() {
            assert!(balance.undo());
            assert_eq!(balance.asked(), before.asked());
            assert_eq!(balance.question(), before.question());
            assert_eq!(balance.result(), before.result());
            // And what is not seen from outside: the same answers lead to the same place again.
            if before.asked() == 2 {
                let mut again = balance.clone();
                while again.question().is_some() {
                    let value = [Some(0.45), None, Some(-1.0), Some(-0.2)][again.asked() % 4];
                    again.answer(value, &music);
                }
                assert_eq!(again.result(), done);
            }
        }
        assert!(!balance.undo());
        assert!(balance.result().is_empty());
    }

    #[test]
    fn the_music_chooses_among_the_questions_but_never_ends_the_session() {
        let (bass, treble) = (
            music(|band| if band < 4 { 1e-3 } else { 1e-9 }),
            music(|band| if band < 6 { 1e-9 } else { 1e-3 }),
        );
        let mut differ = 0;
        for seed in 0..10 {
            for answers in 2..9 {
                let mut balance = Balance::new(seed);
                for _ in 0..answers {
                    balance.answer(Some(0.25), &Music::new());
                }
                let next = |music: &Music| {
                    let bass = balance.answers.iter().filter(|(q, _)| q.bass).count();
                    (balance.state).next(balance.asked(), bass, seed, music)
                };
                let (low, high) = (next(&bass), next(&treble));
                assert_eq!(low.is_some(), high.is_some());
                differ += usize::from(low != high);
            }
        }
        assert!(differ >= 10, "{differ}");
    }

    #[test]
    fn nothing_prints_what_was_answered() {
        let mut balance = Balance::new(1);
        balance.answer(Some(0.37), &Music::new());
        let text = format!("{balance:?} {:?}", balance.question());
        assert!(!text.chars().any(|c| c.is_ascii_digit()), "{text}");
    }

    #[test]
    fn timing() {
        let mut balance = Balance::new(1);
        let mut worst = 0.0_f64;
        while balance.question().is_some() {
            let start = std::time::Instant::now();
            balance.answer(Some(0.4), &Music::new());
            worst = worst.max(start.elapsed().as_secs_f64());
        }
        let start = std::time::Instant::now();
        balance.undo();
        println!(
            "answer {:.1} ms, undo {:.1} ms",
            worst * 1e3,
            start.elapsed().as_secs_f64() * 1e3
        );
        let start = std::time::Instant::now();
        let positions = balance.positions();
        println!("positions {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
        let start = std::time::Instant::now();
        let _ = crate::tuning::Loudness::pink().level(&positions);
        println!("level {:.2} ms", start.elapsed().as_secs_f64() * 1e3);
        println!("candidates {}", tables().candidates.len());
    }
}
