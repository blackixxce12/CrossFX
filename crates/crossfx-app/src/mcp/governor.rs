//! The assistant's volume and tone envelope for the output lane.
//!
//! The user's rule: the assistant may lower master gain, bass, effects and equalizer bands as
//! much as it likes, but may raise a value by at most one small step per call and never above
//! the level the user set. The governor remembers, per governed parameter, the user's `ceiling`
//! and the value `known` to have been left by the assistant. Before every call it compares the
//! current output values with `known`: any difference is a change the user made in CrossFX (the
//! window, the command line, the tray, the bus, a preset or undo), and that current value
//! becomes the new ceiling. Ceilings never rise because of an assistant call.
//!
//! The state lives only in memory in `App`; it is never written to `settings.toml`. After a
//! restart the ceiling is whatever value was saved — including changes the assistant made before
//! the restart — and the assistant cannot raise above that saved level.
//!
//! The application also marks each non-assistant change explicitly ([`McpGovernor::reset_all`],
//! [`McpGovernor::reset_params`]) so that a user action leaving a value where it was (Restore
//! Defaults, Undo, selecting a flat preset) still makes that value the new ceiling. Assistant
//! changes are marked as known only ([`McpGovernor::record_known`]) and never raise a ceiling.

use super::round3;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// How close two values must be to count as the assistant's own previous change rather than a
/// user edit.
pub const EPS: f64 = 0.001;

/// Master-gain step per assistant call, in dB.
pub const MASTER_STEP: f64 = 3.0;
/// Bass step per assistant call, in dB.
pub const BASS_STEP: f64 = 3.0;
/// Equalizer-band step per assistant call, in dB.
pub const EQ_STEP: f64 = 3.0;
/// Effect step per assistant call, on the 0..10 scale (equivalent to 3 dB on the bass scale).
pub const EFFECT_STEP: f64 = 2.0;

/// One governed parameter of the output lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Param {
    Master,
    Bass,
    /// One of the four governed effects, by its `Effect` discriminant: clarity (Fidelity),
    /// ambience, surround, dynamic boost.
    Effect(usize),
    /// Equalizer band by its 0-based index.
    Eq(usize),
}

impl Param {
    /// A short name for error messages and `limited_by` details.
    #[must_use]
    pub fn describe(self) -> String {
        match self {
            Self::Master => "master gain".to_owned(),
            Self::Bass => "bass".to_owned(),
            Self::Effect(0) => "clarity".to_owned(),
            Self::Effect(1) => "ambience".to_owned(),
            Self::Effect(2) => "surround".to_owned(),
            Self::Effect(3) => "dynamic_boost".to_owned(),
            Self::Effect(other) => format!("effect {other}"),
            Self::Eq(band) => format!("equalizer band {band}"),
        }
    }

    /// The largest raise one assistant call may ask for.
    #[must_use]
    pub fn step(self) -> f64 {
        match self {
            Self::Master => MASTER_STEP,
            Self::Bass => BASS_STEP,
            Self::Eq(_) => EQ_STEP,
            Self::Effect(_) => EFFECT_STEP,
        }
    }

    /// The unit named in `limits`.
    #[must_use]
    pub fn unit(self) -> &'static str {
        match self {
            Self::Master | Self::Bass | Self::Eq(_) => "dB",
            Self::Effect(_) => "0-10",
        }
    }
}

/// Every governed value of the output lane at one moment.
#[derive(Debug, Clone, PartialEq)]
pub struct ParamValues {
    pub master_gain_db: f64,
    pub bass_db: f64,
    /// Clarity, ambience, surround, dynamic boost: the four governed effects in `Effect`
    /// discriminant order (0..=3), on the 0..10 scale.
    pub effects: [f64; 4],
    /// Every equalizer band's gain in dB, in band order.
    pub eq: Vec<f64>,
}

impl ParamValues {
    /// All the parameters this snapshot holds, in a fixed order.
    #[must_use]
    pub fn params(&self) -> Vec<Param> {
        let mut params = vec![Param::Master, Param::Bass];
        params.extend((0..self.effects.len()).map(Param::Effect));
        params.extend((0..self.eq.len()).map(Param::Eq));
        params
    }

    #[must_use]
    pub fn get(&self, param: Param) -> Option<f64> {
        match param {
            Param::Master => Some(self.master_gain_db),
            Param::Bass => Some(self.bass_db),
            Param::Effect(index) => self.effects.get(index).copied(),
            Param::Eq(band) => self.eq.get(band).copied(),
        }
    }

    pub fn set(&mut self, param: Param, value: f64) {
        match param {
            Param::Master => self.master_gain_db = value,
            Param::Bass => self.bass_db = value,
            Param::Effect(index) => {
                if let Some(slot) = self.effects.get_mut(index) {
                    *slot = value;
                }
            }
            Param::Eq(band) => {
                if let Some(slot) = self.eq.get_mut(band) {
                    *slot = value;
                }
            }
        }
    }

    /// Whether two snapshots differ in any value by more than the tolerance that treats them as
    /// equal.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.master_gain_db == other.master_gain_db
            && self.bass_db == other.bass_db
            && self.effects == other.effects
            && self.eq == other.eq
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct LimitEntry {
    ceiling: f64,
    known: f64,
}

/// Why a raise was held back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitReason {
    Step,
    Ceiling,
}

impl LimitReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Step => "step",
            Self::Ceiling => "ceiling",
        }
    }
}

/// The governor's decision for one requested target, before the application applies it.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub current: f64,
    pub target: f64,
    pub applied: f64,
    pub allowed: f64,
    pub increasing: bool,
    pub limited: bool,
    pub reasons: Vec<LimitReason>,
}

/// A preset or a device's remembered preset that would raise a governed value further than one
/// assistant call may.
#[derive(Debug, Clone, PartialEq)]
pub struct Violation {
    pub param: Param,
    pub current: f64,
    pub requested: f64,
    pub allowed: f64,
}

/// The in-memory envelope state. See the module docs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct McpGovernor {
    entries: BTreeMap<Param, LimitEntry>,
    eq_len: Option<usize>,
}

impl McpGovernor {
    /// Sync the ceilings with the output lane's current values at the start of every call: a
    /// parameter the user changed since the assistant last touched it (or one seen for the first
    /// time) takes its current value as both ceiling and known. The ceiling never moves because
    /// of a comparison where the value still equals `known`.
    pub fn sync(&mut self, values: &ParamValues) {
        if self.eq_len != Some(values.eq.len()) {
            self.eq_len = Some(values.eq.len());
            self.entries
                .retain(|param, _| !matches!(param, Param::Eq(_)));
        }
        for param in values.params() {
            let Some(current) = values.get(param) else {
                continue;
            };
            match self.entries.get_mut(&param) {
                Some(entry) => {
                    if (current - entry.known).abs() > EPS {
                        entry.ceiling = current;
                        entry.known = current;
                    }
                }
                None => {
                    self.entries.insert(
                        param,
                        LimitEntry {
                            ceiling: current,
                            known: current,
                        },
                    );
                }
            }
        }
    }

    /// The ceiling the governor holds for `param`, for tests and diagnostics.
    #[must_use]
    pub fn ceiling(&self, param: Param) -> Option<f64> {
        self.entries.get(&param).map(|entry| entry.ceiling)
    }

    fn entry(&self, param: Param, current: f64) -> LimitEntry {
        self.entries.get(&param).copied().unwrap_or(LimitEntry {
            ceiling: current,
            known: current,
        })
    }

    /// Decide what `target` becomes for `param`, given the current values. A decrease or an
    /// unchanged value applies as asked; an increase is capped at the user's ceiling and at one
    /// step above the current value.
    #[must_use]
    pub fn decide(&self, values: &ParamValues, param: Param, target: f64) -> Decision {
        let current = values.get(param).unwrap_or(0.0);
        let entry = self.entry(param, current);
        if target <= current {
            return Decision {
                current,
                target,
                applied: target,
                allowed: current,
                increasing: false,
                limited: false,
                reasons: Vec::new(),
            };
        }
        let step = param.step();
        let allowed = entry.ceiling.min(current + step).max(current);
        let limited = target > allowed;
        let mut reasons = Vec::new();
        if limited {
            if target > current + step {
                reasons.push(LimitReason::Step);
            }
            if entry.ceiling < target && entry.ceiling <= allowed {
                reasons.push(LimitReason::Ceiling);
            }
        }
        Decision {
            current,
            target,
            applied: if limited { allowed } else { target },
            allowed,
            increasing: true,
            limited,
            reasons,
        }
    }

    /// Make the current values the ceilings for every governed parameter, for a non-assistant
    /// action such as picking a preset, undo, Restore Defaults, or selecting a device. Unlike
    /// [`McpGovernor::sync`], this also moves a ceiling whose value happens to equal `known`
    /// already: the user's action is the later word on the level.
    pub fn reset_all(&mut self, values: &ParamValues) {
        self.eq_len = Some(values.eq.len());
        let params = values.params();
        self.entries.retain(|param, _| params.contains(param));
        for param in params {
            if let Some(value) = values.get(param) {
                self.entries.insert(
                    param,
                    LimitEntry {
                        ceiling: value,
                        known: value,
                    },
                );
            }
        }
    }

    /// Make the current values the ceilings for `params` after a non-assistant change to those
    /// controls (even when the new value equals the old one).
    pub fn reset_params(&mut self, values: &ParamValues, params: &[Param]) {
        if self.eq_len != Some(values.eq.len()) {
            self.eq_len = Some(values.eq.len());
            self.entries
                .retain(|param, _| !matches!(param, Param::Eq(_)));
        }
        for &param in params {
            if let Some(value) = values.get(param) {
                self.entries.insert(
                    param,
                    LimitEntry {
                        ceiling: value,
                        known: value,
                    },
                );
            }
        }
    }

    /// Record the actual value the application ended up at after an assistant change. The
    /// ceiling is left untouched: an assistant call never raises it.
    pub fn record_known(&mut self, param: Param, actual: f64) {
        match self.entries.get_mut(&param) {
            Some(entry) => entry.known = actual,
            None => {
                self.entries.insert(
                    param,
                    LimitEntry {
                        ceiling: actual,
                        known: actual,
                    },
                );
            }
        }
    }

    /// Record every governed value after an assistant action such as selecting a preset or a
    /// device: `known` follows the new output values, while each existing ceiling stays as it
    /// was. Parameters new to the snapshot (a changed band ladder) start with the current value
    /// as their ceiling.
    pub fn record_known_all(&mut self, values: &ParamValues) {
        self.eq_len = Some(values.eq.len());
        let params = values.params();
        self.entries.retain(|param, _| params.contains(param));
        for param in params {
            if let Some(value) = values.get(param) {
                self.record_known(param, value);
            }
        }
    }

    /// Check whether selecting a preset or device whose governed values become `candidate` would
    /// raise any parameter above one assistant step or the user's ceiling. The whole selection
    /// is refused when any parameter would: nothing is clamped and nothing is applied.
    pub fn check_candidate(
        &self,
        current: &ParamValues,
        candidate: &ParamValues,
    ) -> Result<(), Violation> {
        for param in current.params() {
            let Some(cur) = current.get(param) else {
                continue;
            };
            let Some(requested) = candidate.get(param) else {
                continue;
            };
            if requested <= cur {
                continue;
            }
            let entry = self.entry(param, cur);
            let allowed = entry.ceiling.min(cur + param.step()).max(cur);
            if requested > allowed {
                return Err(Violation {
                    param,
                    current: cur,
                    requested,
                    allowed,
                });
            }
        }
        Ok(())
    }

    /// The `limits` object of `get_status` and of every write result: for each governed
    /// parameter, the step, the user's ceiling, how much this assistant could still raise it in
    /// one call, and the unit.
    #[must_use]
    pub fn limits(&self, values: &ParamValues) -> Value {
        let limit = |param: Param| limit_json(param, self, values);
        let effects = |index: usize| limit(Param::Effect(index));
        let eq: Vec<Value> = (0..values.eq.len())
            .map(|band| {
                let mut item = limit(Param::Eq(band));
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("band".to_owned(), json!(band));
                }
                item
            })
            .collect();
        json!({
            "master_gain_db": limit(Param::Master),
            "bass_db": limit(Param::Bass),
            "effects": {
                "clarity": effects(0),
                "ambience": effects(1),
                "surround": effects(2),
                "dynamic_boost": effects(3),
            },
            "eq_bands": eq,
        })
    }
}

fn limit_json(param: Param, governor: &McpGovernor, values: &ParamValues) -> Value {
    let current = values.get(param).unwrap_or(0.0);
    let entry = governor.entry(param, current);
    let step = param.step();
    let allowed = entry.ceiling.min(current + step).max(current);
    let max_next_raise = (allowed - current).max(0.0);
    json!({
        "step": round3(step),
        "ceiling": round3(entry.ceiling),
        "max_next_raise": round3(max_next_raise),
        "unit": param.unit(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn values(master: f64, bass: f64, effects: [f64; 4], eq: Vec<f64>) -> ParamValues {
        ParamValues {
            master_gain_db: master,
            bass_db: bass,
            effects,
            eq,
        }
    }

    #[test]
    fn a_decrease_is_unrestricted_and_an_increase_stops_at_the_step_and_ceiling() {
        let mut governor = McpGovernor::default();
        let mut current = values(6.0, 6.0, [4.0, 4.0, 4.0, 4.0], vec![3.0; 10]);
        governor.sync(&current);

        // Down from 6 to -20 is one free call.
        let down = governor.decide(&current, Param::Master, -20.0);
        assert!(!down.limited);
        assert_eq!(down.applied, -20.0);
        // The assistant applies it.
        current.set(Param::Master, down.applied);
        governor.record_known(Param::Master, down.applied);

        // From -20 up: one step is +3 dB and the user's ceiling 6 allows it.
        let up = governor.decide(&current, Param::Master, 10.0);
        assert!(up.limited);
        assert_eq!(up.applied, -17.0);
        assert_eq!(up.reasons, vec![LimitReason::Step]);
        // A small raise within the allowed amount is not limited.
        let small = governor.decide(&current, Param::Master, -18.5);
        assert!(!small.limited);
        assert_eq!(small.applied, -18.5);
    }

    #[test]
    fn the_ceiling_is_the_users_level_and_a_user_change_becomes_the_new_one() {
        let mut governor = McpGovernor::default();
        let mut current = values(6.0, 0.0, [0.0; 4], vec![0.0; 5]);
        // The user set +6 before the assistant ran; the assistant lowers to 0, keeping the
        // user's +6 as the ceiling.
        governor.sync(&current);
        let down = governor.decide(&current, Param::Master, 0.0);
        assert!(!down.limited);
        current.set(Param::Master, 0.0);
        governor.record_known(Param::Master, 0.0);
        // Assistant raises from 0 to 3, then 6: ceiling is 6.
        for expected in [3.0, 6.0] {
            let d = governor.decide(&current, Param::Master, 10.0);
            assert_eq!(d.applied, expected);
            assert!(d.limited);
            assert!(d.reasons.contains(&LimitReason::Step));
            current.set(Param::Master, expected);
            governor.record_known(Param::Master, expected);
        }
        // A further raise at the ceiling is capped at 6.
        let d = governor.decide(&current, Param::Master, 20.0);
        assert_eq!(d.applied, 6.0);
        assert!(d.reasons.contains(&LimitReason::Ceiling));

        // User lowers to 2 in the window: sync takes it as the new ceiling.
        current.set(Param::Master, 2.0);
        governor.sync(&current);
        assert_eq!(governor.ceiling(Param::Master), Some(2.0));
        let d = governor.decide(&current, Param::Master, 5.0);
        assert_eq!(d.applied, 2.0);
        assert!(d.limited);

        // User raises to 10: the ceiling follows the user's new level. The assistant lowers to
        // 4, then a call asking for 7 (one step) is allowed: above the old ceiling of 6 now.
        current.set(Param::Master, 10.0);
        governor.sync(&current);
        assert_eq!(governor.ceiling(Param::Master), Some(10.0));
        current.set(Param::Master, 4.0);
        governor.record_known(Param::Master, 4.0);
        let d = governor.decide(&current, Param::Master, 7.0);
        assert_eq!(d.applied, 7.0);
        assert!(!d.limited);
        current.set(Param::Master, 7.0);
        governor.record_known(Param::Master, 7.0);
        let d = governor.decide(&current, Param::Master, 12.0);
        assert_eq!(d.applied, 10.0);
        assert!(d.limited);
        assert!(d.reasons.contains(&LimitReason::Ceiling));
    }

    #[test]
    fn effects_step_two_units_and_eq_steps_three_db_each_independently() {
        let mut governor = McpGovernor::default();
        // The user's levels are 4.0 for clarity, +6 dB for bass and +3 dB for band 2.
        let user = values(0.0, 6.0, [4.0, 1.0, 3.0, 4.0], vec![0.0, 0.0, 3.0]);
        governor.sync(&user);
        // The assistant first lowers each to the floor; the user's ceilings stay.
        let mut current = values(0.0, 0.0, [0.0, 0.0, 0.0, 0.0], vec![0.0, 0.0, -12.0]);
        for param in [
            Param::Bass,
            Param::Effect(0),
            Param::Effect(2),
            Param::Eq(2),
        ] {
            governor.record_known(param, current.get(param).unwrap());
        }
        // Effects step 2.0 units from the lowered value; the ceiling 4 would allow 3.0, so the
        // step is the limiting reason.
        let d = governor.decide(&current, Param::Effect(0), 5.0);
        assert_eq!(d.applied, 2.0);
        assert!(d.limited);
        assert_eq!(d.reasons, vec![LimitReason::Step]);
        // With a lower ceiling the ceiling also limits.
        let allowed = governor.decide(&current, Param::Effect(2), 5.0);
        assert_eq!(allowed.applied, 2.0);
        current.set(Param::Effect(0), 2.0);
        governor.record_known(Param::Effect(0), 2.0);
        current.set(Param::Effect(2), 2.0);
        governor.record_known(Param::Effect(2), 2.0);

        // Bass steps +3 dB per call: from 0 to 3, the step limiting a +10 dB request under the
        // +6 ceiling.
        let bass = governor.decide(&current, Param::Bass, 10.0);
        assert_eq!(bass.applied, 3.0);
        assert_eq!(bass.reasons, vec![LimitReason::Step]);
        current.set(Param::Bass, 3.0);
        governor.record_known(Param::Bass, 3.0);
        // The next call asks +4: both the step (3 dB) and the +6 ceiling are in the way.
        let bass = governor.decide(&current, Param::Bass, 7.0);
        assert_eq!(bass.applied, 6.0);
        assert_eq!(bass.reasons, vec![LimitReason::Step, LimitReason::Ceiling]);
        // EQ band 2 is at -12 and ceiling +3: a +1.5 dB call applies without being limited.
        let eq = governor.decide(&current, Param::Eq(2), -10.5);
        assert_eq!(eq.applied, -10.5);
        assert!(!eq.limited);
        // Decreasing any of them is free all the way to the bottom.
        let down = governor.decide(&current, Param::Eq(2), -12.0);
        assert!(!down.limited);
        assert_eq!(down.applied, -12.0);
        let down = governor.decide(&current, Param::Effect(0), 0.0);
        assert!(!down.limited);
    }

    #[test]
    fn a_changed_band_count_reinitialises_the_equalizer_ceilings() {
        let mut governor = McpGovernor::default();
        let ten = values(0.0, 0.0, [0.0; 4], vec![2.0; 10]);
        governor.sync(&ten);
        assert_eq!(governor.ceiling(Param::Eq(9)), Some(2.0));
        let thirty_one = values(0.0, 0.0, [0.0; 4], vec![0.0; 31]);
        governor.sync(&thirty_one);
        assert_eq!(governor.ceiling(Param::Eq(0)), Some(0.0));
        assert_eq!(governor.ceiling(Param::Eq(30)), Some(0.0));
    }

    #[test]
    fn a_candidate_preset_that_raises_too_far_is_refused_whole() {
        let mut governor = McpGovernor::default();
        // The user's ceilings are master 4, bass 6 dB, effects 2, eq bands +4; the assistant has
        // lowered the current values to bass 3, eq 1, effect 2.
        let user = values(4.0, 6.0, [2.0; 4], vec![4.0, 4.0]);
        governor.sync(&user);
        let current = values(4.0, 3.0, [2.0; 4], vec![1.0, 1.0]);
        governor.record_known(Param::Bass, 3.0);
        governor.record_known(Param::Eq(0), 1.0);
        governor.record_known(Param::Eq(1), 1.0);
        let mut candidate = current.clone();
        candidate.bass_db = 6.0; // +3 dB: allowed
        candidate.eq[0] = 4.0; // +3 dB: allowed
        assert_eq!(governor.check_candidate(&current, &candidate), Ok(()));

        candidate.eq[1] = 4.1; // more than +3 dB
        let violation = governor
            .check_candidate(&current, &candidate)
            .expect_err("band 1 too high");
        assert_eq!(violation.param, Param::Eq(1));
        assert_eq!(violation.allowed, 4.0);

        // The user's ceiling still stops a candidate within one step: the user's ceiling for
        // effect 2 is 2 while the current is 2, so even +2 is above it.
        let user_ceiling = values(4.0, 3.0, [2.0, 2.0, 2.0, 2.0], vec![1.0, 1.0]);
        let mut g = McpGovernor::default();
        g.sync(&user_ceiling);
        let mut candidate = user_ceiling.clone();
        candidate.set(Param::Effect(2), 4.0); // +2 step, but ceiling 2
        let v = g
            .check_candidate(&user_ceiling, &candidate)
            .expect_err("ceiling");
        assert_eq!(v.allowed, 2.0);
    }

    #[test]
    fn limits_report_step_ceiling_and_next_raise_for_every_parameter() {
        let mut governor = McpGovernor::default();
        let mut current = values(6.0, 4.0, [1.0, 2.0, 3.0, 4.0], vec![0.0, -1.0]);
        governor.sync(&current);
        current.set(Param::Master, 2.0);
        governor.record_known(Param::Master, 2.0);
        let limits = governor.limits(&current);
        assert_eq!(limits["master_gain_db"]["ceiling"], 6.0);
        assert_eq!(limits["master_gain_db"]["max_next_raise"], 3.0);
        assert_eq!(limits["master_gain_db"]["step"], 3.0);
        assert_eq!(limits["master_gain_db"]["unit"], "dB");
        assert_eq!(limits["effects"]["clarity"]["step"], 2.0);
        assert_eq!(limits["effects"]["clarity"]["unit"], "0-10");
        assert_eq!(limits["eq_bands"][1]["band"], 1);
        assert_eq!(limits["eq_bands"][1]["ceiling"], -1.0);
        assert_eq!(limits["bass_db"]["ceiling"], 4.0);
    }

    /// Deterministic pseudo-random walk over many calls, user edits and candidate checks:
    /// raises never pass `min(ceiling, cur + step)`, decreases are never limited by the
    /// envelope, and the ceiling never rises because of an assistant call.
    #[test]
    fn property_raises_never_exceed_the_envelope_and_ceilings_never_rise_from_assistant_calls() {
        let mut seed = 0x5eed_u64;
        let mut next = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
            (seed >> 33) as u32
        };
        for _round in 0..80 {
            let mut governor = McpGovernor::default();
            let mut current = values(0.0, 0.0, [0.0; 4], vec![-6.0, 0.0, 3.0]);
            governor.sync(&current);
            for _step in 0..60 {
                let params = current.params();
                let param = params[(next() as usize) % params.len()];
                let ceilings_before: Vec<Option<f64>> =
                    params.iter().map(|p| governor.ceiling(*p)).collect();
                let choice = next() % 10;
                if choice < 3 {
                    // User edit: random new value in the parameter's legal range.
                    let (min, max) = match param {
                        Param::Master => (-20.0, 20.0),
                        Param::Bass => (0.0, 15.0),
                        Param::Effect(_) => (0.0, 10.0),
                        Param::Eq(_) => (-12.0, 12.0),
                    };
                    let value = min + f64::from(next() % 1000) / 999.0 * (max - min);
                    current.set(param, value);
                    governor.sync(&current);
                    assert_eq!(governor.ceiling(param), Some(value));
                    // A user edit is the only place a ceiling may rise.
                    let ceilings_after: Vec<Option<f64>> =
                        params.iter().map(|p| governor.ceiling(*p)).collect();
                    for (before, after) in ceilings_before.iter().zip(&ceilings_after) {
                        if let (Some(before), Some(after)) = (before, after) {
                            assert!(after <= before || *after == value, "{before} -> {after}");
                        }
                    }
                } else {
                    let cur = current.get(param).unwrap();
                    let min = match param {
                        Param::Master => -20.0,
                        Param::Bass => 0.0,
                        Param::Eq(_) => -12.0,
                        Param::Effect(_) => 0.0,
                    };
                    let max = match param {
                        Param::Master => 20.0,
                        Param::Bass => 15.0,
                        Param::Eq(_) => 12.0,
                        Param::Effect(_) => 10.0,
                    };
                    let target = min + f64::from(next() % 1000) / 999.0 * (max - min);
                    let decision = governor.decide(&current, param, target);
                    let ceiling = governor.ceiling(param).unwrap();
                    if target <= cur {
                        assert!(!decision.limited, "decrease limited");
                        assert_eq!(decision.applied, target);
                    } else {
                        let allowed = ceiling.min(cur + param.step());
                        assert!(
                            decision.applied <= allowed + 1e-9,
                            "{}: {} > min({}, {} + {})",
                            param.describe(),
                            decision.applied,
                            ceiling,
                            cur,
                            param.step()
                        );
                        assert_eq!(
                            decision.applied,
                            if target > allowed { allowed } else { target }
                        );
                    }
                    // Assistant applies the decision and records it.
                    current.set(param, decision.applied);
                    governor.record_known(param, decision.applied);
                    // Ceiling never rose from the assistant call.
                    let ceilings_after: Vec<Option<f64>> =
                        params.iter().map(|p| governor.ceiling(*p)).collect();
                    assert_eq!(ceilings_before, ceilings_after);
                }
            }
        }
    }
}
