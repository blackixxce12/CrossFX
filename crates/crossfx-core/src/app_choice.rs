//! Which application's preset is in force (item 3.6, design S, "Choosing").
//!
//! On Windows one preset works at a time: while an application with its own preset is in charge,
//! that preset applies to everything CrossFX processes. This module is the pure chooser: facts
//! observed on a 200 ms tick and a logical clock in, the application in charge out. It never
//! touches Windows, files or the audio engine, so every threshold and every awkward sequence is
//! decided here and tested with a fake clock.
//!
//! The idea is that while several programs sound, switches are rare and come from something the
//! user did:
//!
//! - **Alone** (nothing else is sounding): an application with a rule takes over when its stream
//!   starts or it is heard.
//! - **Something else is sounding**: only the application whose window has been in front for 3 s
//!   without a break, and that is sounding itself, may take over. A background application never
//!   does.
//! - **Giving way**: an established application (heard for 25 slots of 200 ms, 5 s in all, since
//!   it took over) keeps the preset through gaps of up to 30 s. One that stopped, or a ping that
//!   never became established, gives way after 10 s of quiet (0.5 s or at once when something
//!   else sounds).
//! - **Against flapping**: an application released twice within 60 s because of other sound is
//!   left out for 60 s.
//!
//! Rules match with [`AppKey::best_match`]. The caller passes every output-lane rule it has, in
//! the store's order, with [`ChoiceRule::has_preset`] saying whether the rule names an output
//! preset that exists and loads: a rule that follows the lane takes part in the match and masks a
//! more general rule for the applications it covers, but an application whose winning rule has no
//! preset never takes over. While the lane waits (asleep, `RETURN_WAIT`, a vanished device,
//! reconnecting) the choice is frozen. When the lane ends for good вЂ” power off, detached,
//! stepping aside, no virtual device вЂ” the choice is nobody.

use std::collections::HashMap;

use crate::AppKey;

/// How long the window in front must stay in front without a break before its application may
/// take over while something else is sounding.
pub const FRONT_HOLD_MS: u64 = 3_000;
/// The slot in which heard observations count toward establishment at most once: 200 ms.
pub const HEARD_SLOT_MS: u64 = 200;
/// How long an application must have been heard since it took over to be established: 5 s, in
/// slots of [`HEARD_SLOT_MS`] (25 slots; at most one heard observation counts per slot).
pub const ESTABLISH_MS: u64 = 5_000;
/// How many heard slots establish an application ([`ESTABLISH_MS`] / [`HEARD_SLOT_MS`]).
pub const ESTABLISH_SLOTS: u32 = (ESTABLISH_MS / HEARD_SLOT_MS) as u32;
/// How long a hearing keeps an application "sounding": 2 s. One meter reading covers about
/// 10 ms of each 200 ms, so a single reading decides nothing.
pub const SOUNDING_MS: u64 = 2_000;
/// How often stale hearing history, release records and flapping blocks are pruned, in logical
/// milliseconds (not observations, so an event storm cannot shorten it).
const PRUNE_INTERVAL_MS: u64 = 5_000;
/// How long an application whose streams stopped, or whose process went, holds the preset while
/// something else is sounding.
pub const RELEASE_STOPPED_SOUNDING_MS: u64 = 500;
/// How long an application whose streams stopped holds the preset in quiet.
pub const RELEASE_STOPPED_QUIET_MS: u64 = 10_000;
/// How long a ping (not established, not sounding) holds the preset in quiet; with something else
/// sounding it gives way at once.
pub const RELEASE_PING_QUIET_MS: u64 = 10_000;
/// How long an established application with its stream open but unheard keeps the preset.
pub const RELEASE_UNHEARD_MS: u64 = 30_000;
/// The window in which two releases mean the application flaps.
pub const FLAP_WINDOW_MS: u64 = 60_000;
/// How long an application released twice within [`FLAP_WINDOW_MS`] is left out.
pub const FLAP_BLOCK_MS: u64 = 60_000;

/// What is known of one application at one tick.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AppPlay {
    /// Who the application is.
    pub app: AppKey,
    /// It holds a live (active) stream CrossFX processes now; `false` when its streams
    /// stopped or its process is gone.
    pub active: bool,
    /// It was heard this tick: active and above в€’60 dBFS after its volume and mute are applied
    /// (without a meter, active counts as heard).
    pub heard: bool,
}

/// One output-lane rule the app sent, in the store's order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChoiceRule {
    /// The application the rule is for.
    pub app: AppKey,
    /// Whether the rule names an output preset that exists and loads; `false` for a rule that
    /// follows the output lane, which takes part in matching so that it masks a more general
    /// rule for the applications it covers, but never takes over itself.
    pub has_preset: bool,
}

/// The facts of one observation.
#[derive(Debug, Clone, Default)]
pub struct ChoiceInput<'a> {
    /// Every output-lane rule the app sent, in the store's order, with whether it names an output
    /// preset that exists and loads.
    pub rules: &'a [ChoiceRule],
    /// Every application with a session on the lane's virtual device, or the APO's target, this tick.
    pub plays: &'a [AppPlay],
    /// The application whose window is in front, matched by program name; `None` when no window
    /// of a known application is in front (CrossFX's own, the shell, an unreadable window).
    pub front: Option<&'a AppKey>,
    /// The lane is on and processing: false for power off, a detached lane, a lane yielded to the
    /// original FxSound, or a mode with neither a virtual device nor an engaged APO. The choice becomes nobody.
    pub enabled: bool,
    /// The lane waits (asleep, `RETURN_WAIT`, a vanished device, reconnecting): the choice is
    /// frozen exactly as it was and no timer runs.
    pub frozen: bool,
}

/// Why the application in charge is about to give way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReleaseKind {
    /// Its streams stopped or its process is gone.
    Stopped,
    /// Not established and not sounding: a ping, or an open silent stream.
    Ping,
    /// Established, stream open but unheard.
    Unheard,
}

/// A release condition: its kind and whether something else was sounding, which chooses the
/// threshold for [`ReleaseKind::Stopped`] and [`ReleaseKind::Ping`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ReleaseKey {
    kind: ReleaseKind,
    other_sounding: bool,
}

/// The application in charge, and how long it has been heard since it took over.
#[derive(Debug, Clone)]
struct Charge {
    app: AppKey,
    /// Heard slots since it took over ([`ESTABLISH_SLOTS`] makes it established); at most one
    /// observation counts in each slot of [`HEARD_SLOT_MS`], so an event storm cannot establish
    /// an application early.
    heard_ticks: u32,
    /// The slot (`clock / HEARD_SLOT_MS`) of the last observation counted toward `heard_ticks`.
    last_counted_slot: u64,
    /// The logical time it was last heard, while it is in charge.
    last_heard_clock: Option<u64>,
    /// The release condition being timed, and since when.
    release: Option<(ReleaseKey, u64)>,
}

/// The chooser's state: what has been heard, who is in charge, and the timers around them.
#[derive(Debug, Clone, Default)]
pub struct Chooser {
    /// Logical time in milliseconds: it advances with the facts' clock and stops while the choice
    /// is frozen.
    clock: u64,
    /// The last timestamp given.
    last_now: Option<u64>,
    /// The application in charge.
    charge: Option<Charge>,
    /// For each application, the logical time (milliseconds) it was last heard at.
    heard_at: HashMap<AppKey, u64>,
    /// The window in front and when it came there, continuously.
    front: Option<(AppKey, u64)>,
    /// The rules seen last observation, so a rule changed live is noticed.
    rules: Vec<ChoiceRule>,
    /// Which applications had an active stream at the last observation, so that a stream starting
    /// is told from one held open silently.
    was_active: Vec<AppKey>,
    /// Logical times of releases caused by other sound, within [`FLAP_WINDOW_MS`], per
    /// application.
    releases: HashMap<AppKey, Vec<u64>>,
    /// Until when an application is left out after flapping.
    blocked_until: HashMap<AppKey, u64>,
    /// The last observation was frozen: the front timer and hearing history restart on waking.
    was_frozen: bool,
    /// When history was last pruned, in logical milliseconds.
    last_prune: Option<u64>,
}

impl Chooser {
    /// A fresh chooser: nobody in force.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The application in force now.
    #[must_use]
    pub fn in_force(&self) -> Option<&AppKey> {
        self.charge.as_ref().map(|charge| &charge.app)
    }

    /// Forget the choice and every timer, as a fresh chooser would (tests, a reset).
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Observe the facts at `now_ms` (a monotonic clock, milliseconds) and return the application
    /// in charge after the observation, or `None` for the user's own preset.
    pub fn observe(&mut self, now_ms: u64, input: &ChoiceInput<'_>) -> Option<AppKey> {
        let delta = match self.last_now {
            Some(last) => now_ms.saturating_sub(last),
            None => 0,
        };
        self.last_now = Some(now_ms);

        if !input.enabled {
            // The lane ended for good or is not processing: nobody, fresh when it comes back.
            self.clock += delta;
            self.charge = None;
            self.heard_at.clear();
            self.front = None;
            self.rules.clear();
            self.was_active.clear();
            self.was_frozen = false;
            self.last_prune = None;
            return None;
        }
        if input.frozen {
            // Waiting: the choice is frozen and no timer runs; the clock does not advance.
            self.was_frozen = true;
            return self.charge.as_ref().map(|charge| charge.app.clone());
        }
        let resumed = std::mem::take(&mut self.was_frozen);
        self.clock += delta;
        if resumed {
            // A sleep or a wait breaks the window in front and makes the hearing history stale;
            // the choice itself is kept and its timers start again from this observation.
            self.heard_at.clear();
            self.front = None;
            self.was_active.clear();
            if let Some(charge) = self.charge.as_mut() {
                charge.release = None;
            }
        }

        // One fact per application, in the caller's order.
        let plays = normalised_plays(input.plays);
        for play in &plays {
            if play.active && play.heard {
                self.heard_at.insert(play.app.clone(), self.clock);
            }
        }
        self.prune_history();

        // Where the window is in front, and for how long without a break.
        if let Some((known, _)) = &self.front {
            if input.front.is_none_or(|cur| !same_app(known, cur)) {
                self.front = input.front.map(|cur| (cur.clone(), self.clock));
            }
        } else {
            self.front = input.front.map(|cur| (cur.clone(), self.clock));
        }

        // Rules changed live: a rule that no longer matches the application in charge, or no
        // longer names a preset for it, releases it at once, with no flapping count, and a new
        // one can take over this very observation.
        let rules_changed = self.rules != input.rules;
        if rules_changed {
            self.rules = input.rules.to_vec();
            if let Some(charge) = &self.charge
                && rule_match(&self.rules, &charge.app).is_none()
            {
                self.charge = None;
            }
        }

        // Keep the charge, or release it when its time is up.
        if let Some(mut charge) = self.charge.take() {
            let fact = find_play(&plays, &charge.app);
            let active = fact.is_some_and(|play| play.active);
            let heard_now = fact.is_some_and(|play| play.active && play.heard);
            if heard_now {
                let slot = self.clock / HEARD_SLOT_MS;
                if slot > charge.last_counted_slot {
                    charge.heard_ticks = charge
                        .heard_ticks
                        .saturating_add(1)
                        .min(ESTABLISH_SLOTS.saturating_mul(2));
                    charge.last_counted_slot = slot;
                }
                charge.last_heard_clock = Some(self.clock);
                charge.release = None;
            }
            let established = charge.heard_ticks >= ESTABLISH_SLOTS;
            let other = other_sounding(&plays, &self.heard_at, self.clock, Some(&charge.app));
            let release: Option<(ReleaseKey, u64, u64)> = if !active {
                let key = ReleaseKey {
                    kind: ReleaseKind::Stopped,
                    other_sounding: other,
                };
                let deadline = if other {
                    RELEASE_STOPPED_SOUNDING_MS
                } else {
                    RELEASE_STOPPED_QUIET_MS
                };
                let since = match charge.release {
                    Some((was, since)) if was == key => since,
                    _ => self.clock,
                };
                Some((key, since, deadline))
            } else if established {
                if heard_now {
                    None
                } else {
                    let key = ReleaseKey {
                        kind: ReleaseKind::Unheard,
                        other_sounding: other,
                    };
                    let since = charge.last_heard_clock.unwrap_or(self.clock);
                    Some((key, since, RELEASE_UNHEARD_MS))
                }
            } else if is_sounding(&plays, &self.heard_at, self.clock, &charge.app) {
                None
            } else {
                let key = ReleaseKey {
                    kind: ReleaseKind::Ping,
                    other_sounding: other,
                };
                let deadline = if other { 0 } else { RELEASE_PING_QUIET_MS };
                let since = match charge.release {
                    Some((was, since)) if was == key => since,
                    _ => self.clock,
                };
                Some((key, since, deadline))
            };
            match release {
                Some((key, since, deadline)) => {
                    charge.release = Some((key, since));
                    if self.clock.saturating_sub(since) >= deadline {
                        if key.other_sounding {
                            self.note_release(&charge.app);
                        }
                        // Released: nobody, unless another qualifies below.
                    } else {
                        self.charge = Some(charge);
                    }
                }
                None => {
                    charge.release = None;
                    self.charge = Some(charge);
                }
            }
        }

        // Who may take over now.
        if let Some(target) = self.takeover(&plays, input.front, rules_changed) {
            let already = self
                .charge
                .as_ref()
                .is_some_and(|charge| same_app(&charge.app, &target.app));
            if !already {
                if let Some(old) = self.charge.take() {
                    // Displaced by another application: the old one was released because of
                    // other sound, which counts against flapping.
                    self.note_release(&old.app);
                }
                let heard_now = target.active && target.heard;
                self.charge = Some(Charge {
                    app: target.app.clone(),
                    heard_ticks: u32::from(heard_now),
                    last_counted_slot: self.clock / HEARD_SLOT_MS,
                    last_heard_clock: heard_now.then_some(self.clock),
                    release: None,
                });
            }
        }

        // Remember which streams were active, for telling a stream starting next tick.
        let active_now: Vec<AppKey> = plays
            .iter()
            .filter(|play| play.active)
            .map(|play| play.app.clone())
            .collect();
        self.was_active = active_now;

        self.charge.as_ref().map(|charge| charge.app.clone())
    }

    /// How long `front` has been in front without a break, if it is the window in front now.
    fn front_duration(&self, front: Option<&AppKey>) -> Option<u64> {
        match (&self.front, front) {
            (Some((known, since)), Some(cur)) if same_app(known, cur) => {
                Some(self.clock.saturating_sub(*since))
            }
            _ => None,
        }
    }

    /// The application that should take over now, if any.
    fn takeover(
        &self,
        plays: &[AppPlay],
        front: Option<&AppKey>,
        rules_changed: bool,
    ) -> Option<AppPlay> {
        let active_rules: Vec<&AppPlay> = plays
            .iter()
            .filter(|play| {
                play.active
                    && rule_match(&self.rules, &play.app).is_some()
                    && !self.is_blocked(&play.app)
            })
            .collect();
        if active_rules.is_empty() {
            return None;
        }
        // While an application is in charge it gives way by its own release table; the one thing
        // that displaces it sooner is the user bringing another application's window to the front
        // for 3 s without a break while that application sounds.
        if self.charge.is_some() {
            let front = front?;
            if self
                .front_duration(Some(front))
                .is_none_or(|held| held < FRONT_HOLD_MS)
            {
                return None;
            }
            let candidate = active_rules
                .into_iter()
                .find(|play| same_app(&play.app, front))?;
            return (self
                .charge
                .as_ref()
                .is_none_or(|charge| !same_app(&charge.app, &candidate.app))
                && is_sounding(plays, &self.heard_at, self.clock, &candidate.app))
            .then(|| candidate.clone());
        }
        // Nobody in charge: alone (nothing else is sounding), an application whose streams
        // started, or which is heard or sounding, takes over at once.
        let alone: Vec<&&AppPlay> = active_rules
            .iter()
            .filter(|play| {
                !other_sounding(plays, &self.heard_at, self.clock, Some(&play.app))
                    && (play.heard
                        || is_sounding(plays, &self.heard_at, self.clock, &play.app)
                        || rules_changed
                        || !self.was_active.iter().any(|was| same_app(was, &play.app)))
            })
            .collect();
        if !alone.is_empty() {
            if let Some(sounding) = alone
                .iter()
                .find(|play| is_sounding(plays, &self.heard_at, self.clock, &play.app))
            {
                return Some((**sounding).clone());
            }
            return Some((**alone[0]).clone());
        }
        // Something else is sounding: only the application in front for 3 s without a break, and
        // sounding itself.
        let front = front?;
        if self
            .front_duration(Some(front))
            .is_none_or(|held| held < FRONT_HOLD_MS)
        {
            return None;
        }
        let candidate = active_rules
            .into_iter()
            .find(|play| same_app(&play.app, front))?;
        if is_sounding(plays, &self.heard_at, self.clock, &candidate.app) {
            Some(candidate.clone())
        } else {
            None
        }
    }

    fn is_blocked(&self, app: &AppKey) -> bool {
        self.blocked_until
            .iter()
            .any(|(key, &until)| same_app(key, app) && self.clock < until)
    }

    /// Record a release caused by other sound; the second within 60 s blocks the application for
    /// 60 s.
    fn note_release(&mut self, app: &AppKey) {
        let key = self
            .blocked_until
            .keys()
            .chain(self.releases.keys())
            .find(|key| same_app(key, app))
            .cloned()
            .unwrap_or_else(|| app.clone());
        let times = self.releases.entry(key.clone()).or_default();
        times.retain(|&at| self.clock.saturating_sub(at) <= FLAP_WINDOW_MS);
        times.push(self.clock);
        if times.len() >= 2 {
            self.blocked_until
                .insert(key, self.clock.saturating_add(FLAP_BLOCK_MS));
            times.clear();
        }
    }

    fn prune_history(&mut self) {
        if self
            .last_prune
            .is_some_and(|at| self.clock.saturating_sub(at) < PRUNE_INTERVAL_MS)
        {
            return;
        }
        let clock = self.clock;
        self.last_prune = Some(clock);
        self.heard_at
            .retain(|_, &mut at| clock.saturating_sub(at) < SOUNDING_MS * 2);
        self.releases.retain(|_, times| {
            times.retain(|&at| clock.saturating_sub(at) <= FLAP_WINDOW_MS);
            !times.is_empty()
        });
        self.blocked_until.retain(|_, &mut until| clock < until);
    }
}

/// One fact per application: the first key wins, and activity and hearing are the union.
fn normalised_plays(plays: &[AppPlay]) -> Vec<AppPlay> {
    let mut out: Vec<AppPlay> = Vec::with_capacity(plays.len());
    for play in plays {
        if play.app.is_empty() {
            continue;
        }
        let heard = play.active && play.heard;
        if let Some(existing) = out.iter_mut().find(|known| same_app(&known.app, &play.app)) {
            existing.active |= play.active;
            existing.heard |= heard;
        } else {
            out.push(AppPlay {
                app: play.app.clone(),
                active: play.active,
                heard,
            });
        }
    }
    out
}

fn same_app(a: &AppKey, b: &AppKey) -> bool {
    a == b || a.matches(b)
}

fn find_play<'a>(plays: &'a [AppPlay], app: &AppKey) -> Option<&'a AppPlay> {
    plays.iter().find(|play| same_app(&play.app, app))
}

/// The index of the rule matching `app` best, if any — and only when that winning rule names a
/// preset of its own. A more specific rule that follows the lane keeps the application from
/// falling through to a more general rule that names one.
fn rule_match(rules: &[ChoiceRule], app: &AppKey) -> Option<usize> {
    if rules.is_empty() {
        return None;
    }
    let index = app.best_match(rules.iter().map(|rule| &rule.app))?;
    rules[index].has_preset.then_some(index)
}

/// Whether `app` is sounding now: active and heard within the last [`SOUNDING_MS`].
fn is_sounding(plays: &[AppPlay], heard_at: &HashMap<AppKey, u64>, now: u64, app: &AppKey) -> bool {
    let Some(play) = find_play(plays, app) else {
        return false;
    };
    if !play.active {
        return false;
    }
    heard_recently(heard_at, now, &play.app)
        .or_else(|| heard_recently(heard_at, now, app))
        .is_some()
}

/// The latest logical time at which any key naming the same application as `app` was heard
/// within [`SOUNDING_MS`]; stale keys left under an old name the same program used before its
/// description arrived must not hide a fresh one.
fn heard_recently(heard_at: &HashMap<AppKey, u64>, now: u64, app: &AppKey) -> Option<u64> {
    heard_at
        .iter()
        .filter(|(key, _)| same_app(key, app))
        .filter_map(|(_, &at)| (now.saturating_sub(at) < SOUNDING_MS).then_some(at))
        .max()
}

/// Whether some application other than `except` is sounding.
fn other_sounding(
    plays: &[AppPlay],
    heard_at: &HashMap<AppKey, u64>,
    now: u64,
    except: Option<&AppKey>,
) -> bool {
    plays.iter().any(|play| {
        play.active
            && except.is_none_or(|except| !same_app(&play.app, except))
            && is_sounding(plays, heard_at, now, &play.app)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(binary: &str, name: &str) -> AppKey {
        AppKey {
            binary: binary.to_owned(),
            name: name.to_owned(),
            flatpak: String::new(),
        }
    }

    fn play(app: &AppKey, active: bool, heard: bool) -> AppPlay {
        AppPlay {
            app: app.clone(),
            active,
            heard: active && heard,
        }
    }

    /// A fake clock ticking every 200 ms, and the facts currently in play.
    struct Sim {
        chooser: Chooser,
        clock: u64,
        rules: Vec<ChoiceRule>,
        plays: Vec<AppPlay>,
        front: Option<AppKey>,
        enabled: bool,
        frozen: bool,
    }

    fn preset_rules(keys: Vec<AppKey>) -> Vec<ChoiceRule> {
        keys.into_iter()
            .map(|app| ChoiceRule {
                app,
                has_preset: true,
            })
            .collect()
    }

    impl Sim {
        fn new(rules: Vec<AppKey>) -> Self {
            Self {
                chooser: Chooser::new(),
                clock: 0,
                rules: preset_rules(rules),
                plays: Vec::new(),
                front: None,
                enabled: true,
                frozen: false,
            }
        }

        fn observe(&mut self) -> Option<AppKey> {
            self.clock += 200;
            self.observe_at(self.clock)
        }

        fn observe_at(&mut self, now_ms: u64) -> Option<AppKey> {
            let input = ChoiceInput {
                rules: &self.rules,
                plays: &self.plays,
                front: self.front.as_ref(),
                enabled: self.enabled,
                frozen: self.frozen,
            };
            self.chooser.observe(now_ms, &input)
        }

        fn run(&mut self, n: usize) -> Option<AppKey> {
            let mut out = None;
            for _ in 0..n {
                out = self.observe();
            }
            out
        }

        fn set(&mut self, key: &AppKey, active: bool, heard: bool) {
            if let Some(slot) = self.plays.iter_mut().find(|p| p.app == *key) {
                slot.active = active;
                slot.heard = active && heard;
            } else if active {
                self.plays.push(play(key, active, heard));
            }
        }

        fn advance(&mut self, n: usize) {
            for _ in 0..n {
                let _ = self.observe();
            }
        }
    }

    #[test]
    fn alone_takes_over_at_once_and_releases_after_ten_seconds_of_quiet() {
        let game = app("bf6.exe", "Battlefield 6");
        let mut sim = Sim::new(vec![game.clone()]);
        sim.set(&game, true, true);
        assert_eq!(sim.observe(), Some(game.clone()));
        assert_eq!(sim.run(20), Some(game.clone()));
        // Streams stopped, quiet otherwise: 10 s.
        sim.set(&game, false, false);
        assert_eq!(sim.observe(), Some(game.clone()));
        for i in 0..49 {
            assert_eq!(sim.observe(), Some(game.clone()), "tick {i}");
        }
        assert_eq!(sim.observe(), None);
    }

    #[test]
    fn established_survives_thirty_second_gaps_but_a_ping_does_not() {
        let music = app("spotify.exe", "Spotify");
        let mut sim = Sim::new(vec![music.clone()]);
        sim.set(&music, true, true);
        assert_eq!(sim.observe(), Some(music.clone()));
        assert_eq!(
            sim.run(24),
            Some(music.clone()),
            "25 heard ticks: established"
        );
        sim.set(&music, true, false);
        for i in 0..149 {
            assert_eq!(sim.observe(), Some(music.clone()), "unheard tick {i}");
        }
        assert_eq!(sim.observe(), None, "30 s after the last heard tick");

        // A ping that never established: not sounding after the 10-tick window, then 10 s quiet.
        let ping = app("chat.exe", "Chat");
        let mut sim = Sim::new(vec![ping.clone()]);
        sim.set(&ping, true, true);
        assert_eq!(sim.observe(), Some(ping.clone()));
        sim.set(&ping, true, false);
        loop {
            let out = sim.observe();
            if out.is_none() {
                assert_eq!(sim.clock, 200 + 2_000 + 10_000);
                break;
            }
            assert!(sim.clock < 200 + 2_000 + 10_000, "{}", sim.clock);
        }
    }

    #[test]
    fn a_ping_over_music_waits_for_the_front_and_in_quiet_gives_way_at_once() {
        let music = app("music.exe", "Music");
        let ping = app("chat.exe", "Chat");
        let mut sim = Sim::new(vec![ping.clone()]);
        sim.set(&music, true, true);
        sim.set(&ping, true, true);
        assert_eq!(
            sim.run(30),
            None,
            "background never takes over while music sounds"
        );
        // Front for under 3 s: still no.
        sim.front = Some(ping.clone());
        assert_eq!(sim.run(15), None);
        assert_eq!(sim.observe(), Some(ping.clone()), "front 3 s and sounding");

        // Alone: the ping takes over; music without a rule starts while the ping's stream is open
        // and silent, and the chat window stays in front: released at once.
        let mut sim = Sim::new(vec![ping.clone()]);
        sim.set(&ping, true, true);
        assert_eq!(sim.observe(), Some(ping.clone()));
        sim.set(&ping, true, false);
        sim.front = Some(ping.clone());
        sim.advance(9); // still sounding by the 10-tick window
        sim.set(&music, true, true);
        assert_eq!(sim.observe(), None);
    }

    #[test]
    fn a_stopped_player_gives_way_in_half_a_second_when_a_video_starts() {
        let player = app("player.exe", "Player");
        let video = app("video.exe", "Video");
        let mut sim = Sim::new(vec![player.clone()]);
        sim.set(&player, true, true);
        assert_eq!(sim.observe(), Some(player.clone()));
        assert_eq!(sim.run(24), Some(player.clone()));
        sim.set(&player, false, false);
        sim.set(&video, true, true);
        assert_eq!(sim.observe(), Some(player.clone()));
        assert_eq!(sim.observe(), Some(player.clone()), "0.2 s");
        assert_eq!(sim.observe(), Some(player.clone()), "0.4 s");
        assert_eq!(sim.observe(), None, "0.6 s: 0.5 s is up");
    }

    #[test]
    fn two_rules_with_neither_in_front_keep_the_one_in_charge() {
        let a = app("a.exe", "Alpha");
        let b = app("b.exe", "Beta");
        let mut sim = Sim::new(vec![a.clone(), b.clone()]);
        sim.set(&a, true, true);
        assert_eq!(sim.observe(), Some(a.clone()));
        sim.set(&b, true, true);
        assert_eq!(sim.run(100), Some(a.clone()));
        // Front under 3 s, then a break, then 3 s without a break.
        sim.front = Some(b.clone());
        assert_eq!(sim.run(15), Some(a.clone()));
        assert_eq!(sim.observe(), Some(b.clone()));
    }

    #[test]
    fn front_under_three_seconds_does_not_take_over() {
        let a = app("a.exe", "Alpha");
        let b = app("b.exe", "Beta");
        let mut sim = Sim::new(vec![a.clone(), b.clone()]);
        sim.set(&a, true, true);
        assert_eq!(sim.observe(), Some(a.clone()));
        sim.set(&b, true, true);
        sim.run(20);
        sim.front = Some(b.clone());
        assert_eq!(sim.run(15), Some(a.clone()), "2.8 s");
        sim.front = None;
        assert_eq!(
            sim.observe(),
            Some(a.clone()),
            "break resets the front timer"
        );
        sim.front = Some(b.clone());
        assert_eq!(sim.run(15), Some(a.clone()));
        assert_eq!(sim.observe(), Some(b.clone()));
    }

    #[test]
    fn a_call_front_and_behind_takes_over_and_releases_once_per_call() {
        let game = app("game.exe", "Game");
        let call = app("call.exe", "Call");
        let mut sim = Sim::new(vec![game.clone(), call.clone()]);
        sim.set(&game, true, true);
        assert_eq!(sim.observe(), Some(game.clone()));
        assert_eq!(sim.run(24), Some(game.clone()), "game established");

        // Call in front over the sounding game: takes over once.
        sim.set(&call, true, true);
        sim.front = Some(call.clone());
        assert_eq!(sim.run(15), Some(game.clone()));
        assert_eq!(sim.observe(), Some(call.clone()), "call takes over");
        assert_eq!(sim.run(24), Some(call.clone()), "call established");

        // A pause of 20 s with neither window in front: the call stays in charge (30 s gap).
        sim.set(&call, true, false);
        sim.front = None;
        assert_eq!(sim.run(100), Some(call.clone()));
        // Talking again within the gap: still the call.
        sim.set(&call, true, true);
        assert_eq!(sim.run(10), Some(call.clone()));
        // Call ends while the game sounds: 0.5 s, then the game takes over directly.
        sim.set(&call, false, false);
        assert_eq!(sim.observe(), Some(call.clone()));
        assert_eq!(sim.run(2), Some(call.clone()));
        assert_eq!(
            sim.observe(),
            Some(game.clone()),
            "game directly after the call"
        );

        // Next call starts behind the sounding game: never takes over.
        sim.set(&call, true, true);
        sim.front = Some(game.clone());
        assert_eq!(sim.run(30), Some(game.clone()));
        // Brought to the front for 3 s: takes over once.
        sim.front = Some(call.clone());
        assert_eq!(sim.run(15), Some(game.clone()));
        assert_eq!(sim.observe(), Some(call.clone()));
    }

    #[test]
    fn phrases_that_stop_the_stream_flap_and_are_left_out_for_sixty_seconds() {
        let music = app("music.exe", "Music");
        let chat = app("chat.exe", "Chat");
        let mut sim = Sim::new(vec![chat.clone()]);
        sim.set(&music, true, true);
        sim.set(&chat, true, true);
        sim.front = Some(chat.clone());
        assert_eq!(sim.run(15), None);
        assert_eq!(sim.observe(), Some(chat.clone()), "first phrase takes over");
        // First stop: 0.5 s then release.
        sim.set(&chat, false, false);
        assert_eq!(sim.observe(), Some(chat.clone()));
        assert_eq!(sim.run(2), Some(chat.clone()));
        assert_eq!(sim.observe(), None);
        // Second phrase: front is still the chat, so it takes over again at once...
        sim.set(&chat, true, true);
        assert_eq!(sim.observe(), Some(chat.clone()));
        // ...and stopping again releases it a second time within 60 s: blocked for 60 s.
        sim.set(&chat, false, false);
        assert_eq!(sim.observe(), Some(chat.clone()));
        assert_eq!(sim.run(2), Some(chat.clone()));
        assert_eq!(sim.observe(), None);
        let block_until = sim.clock + 60_000;
        sim.set(&chat, true, true);
        loop {
            let out = sim.observe();
            if sim.clock == block_until {
                assert_eq!(out, Some(chat.clone()), "block over at 60 s");
                break;
            }
            assert!(sim.clock < block_until);
            assert_eq!(out, None, "blocked at {}", sim.clock);
        }
    }

    #[test]
    fn two_releases_more_than_sixty_seconds_apart_do_not_block() {
        let music = app("music.exe", "Music");
        let chat = app("chat.exe", "Chat");
        let mut sim = Sim::new(vec![chat.clone()]);
        sim.set(&music, true, true);
        sim.set(&chat, true, true);
        sim.front = Some(chat.clone());
        assert_eq!(sim.run(15), None);
        assert_eq!(sim.observe(), Some(chat.clone()));
        sim.set(&chat, false, false);
        assert_eq!(sim.observe(), Some(chat.clone()));
        assert_eq!(sim.run(2), Some(chat.clone()));
        assert_eq!(sim.observe(), None, "first release");
        // More than 60 s later, a second phrase and stop: still takes over and is not blocked.
        sim.advance(305);
        sim.set(&chat, true, true);
        assert_eq!(sim.observe(), Some(chat.clone()));
        sim.set(&chat, false, false);
        assert_eq!(sim.observe(), Some(chat.clone()));
        assert_eq!(sim.run(2), Some(chat.clone()));
        assert_eq!(sim.observe(), None, "second release");
        sim.set(&chat, true, true);
        assert_eq!(sim.observe(), Some(chat.clone()), "not blocked after 60 s");
    }

    #[test]
    fn rules_changed_live_act_at_once_and_release_immediately() {
        let a = app("a.exe", "Alpha");
        let b = app("b.exe", "Beta");
        let mut sim = Sim::new(Vec::new());
        sim.set(&a, true, false);
        sim.set(&b, true, false);
        assert_eq!(sim.run(10), None, "no rules, open silent streams");
        sim.rules.push(ChoiceRule {
            app: a.clone(),
            has_preset: true,
        });
        assert_eq!(
            sim.observe(),
            Some(a.clone()),
            "a rule added for a playing app acts at once"
        );
        // A rule for another playing app in the background does not displace the one in charge.
        sim.set(&a, true, true);
        sim.set(&b, true, true);
        sim.rules.push(ChoiceRule {
            app: b.clone(),
            has_preset: true,
        });
        assert_eq!(sim.run(5), Some(a.clone()));
        // Removing the rule of the application in charge releases it at once: a still sounds, so
        // the background b does not take over either.
        sim.rules.retain(|rule| rule.app != a);
        assert_eq!(sim.observe(), None);
        // a stops; once its sound is out of the 2 s window, b alone takes over.
        sim.set(&a, false, false);
        let mut out = None;
        for _ in 0..15 {
            out = sim.observe();
        }
        assert_eq!(out, Some(b.clone()));
        sim.rules.clear();
        assert_eq!(sim.observe(), None);
    }

    #[test]
    fn waiting_freezes_the_choice_and_power_off_detached_or_yielded_is_nobody() {
        let a = app("a.exe", "Alpha");
        let mut sim = Sim::new(vec![a.clone()]);
        sim.set(&a, true, true);
        assert_eq!(sim.observe(), Some(a.clone()));
        sim.set(&a, false, false);
        sim.frozen = true;
        assert_eq!(sim.run(100), Some(a.clone()), "frozen: timers do not run");
        sim.frozen = false;
        assert_eq!(sim.observe(), Some(a.clone()), "resumed: 10 s starts again");
        for _ in 0..49 {
            assert_eq!(sim.observe(), Some(a.clone()));
        }
        assert_eq!(sim.observe(), None);

        // Frozen before any choice: nobody, and nothing takes over while frozen.
        let mut sim = Sim::new(vec![a.clone()]);
        sim.frozen = true;
        sim.set(&a, true, true);
        assert_eq!(sim.run(20), None);
        sim.frozen = false;
        assert_eq!(sim.observe(), Some(a.clone()));

        // Power off / detached / yielded: nobody at once, fresh when enabled again.
        let mut sim = Sim::new(vec![a.clone()]);
        sim.set(&a, true, true);
        assert_eq!(sim.observe(), Some(a.clone()));
        sim.enabled = false;
        assert_eq!(sim.observe(), None);
        assert_eq!(sim.run(10), None);
        sim.enabled = true;
        assert_eq!(sim.observe(), Some(a.clone()));
    }

    #[test]
    fn a_hand_pick_keeps_the_rule_in_force_until_the_application_gives_way() {
        // The chooser decides only whose rule is in force; an override is the app's. An
        // application with a rule stays in force through anything but giving way.
        let a = app("a.exe", "Alpha");
        let mobile = app("b.exe", "Beta");
        let mut sim = Sim::new(vec![a.clone(), mobile.clone()]);
        sim.set(&a, true, true);
        sim.set(&mobile, true, true);
        sim.front = Some(a.clone());
        assert_eq!(sim.run(15), None);
        assert_eq!(sim.observe(), Some(a.clone()));
        // Streams stopped while the other still sounds: gives way in 0.5 s.
        sim.set(&a, false, false);
        assert_eq!(sim.observe(), Some(a.clone()));
        assert_eq!(sim.run(2), Some(a.clone()));
        assert_eq!(sim.observe(), Some(mobile.clone()));
    }

    #[test]
    fn property_never_an_app_without_a_rule_and_never_a_background_takeover() {
        let apps = [app("a.exe", "A"), app("b.exe", "B"), app("c.exe", "C")];
        let rules = vec![apps[0].clone(), apps[1].clone()];
        let mut rng = 0x1234_5678_9abc_def0_u64;
        let mut next = move || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 33) as u32
        };
        let mut sim = Sim::new(rules.clone());
        let mut prev: Option<AppKey> = None;
        let mut front_key: Option<AppKey> = None;
        let mut front_ticks = 0u32;
        let mut heard_at = [0u64; 3];
        let mut heard_seen = [false; 3];
        for step in 0..3000u64 {
            // The chooser's logical clock starts at zero on its first observation; the simulation
            // ticks every 200 ms, so step `step` is at internal time `step * 200`.
            let now_ms = step * 200;
            sim.plays.clear();
            let mut active = [false; 3];
            for i in 0..3 {
                active[i] = next() % 10 < 7;
                let heard = active[i] && next() % 10 < 6;
                sim.plays.push(AppPlay {
                    app: apps[i].clone(),
                    active: active[i],
                    heard,
                });
            }
            if next() % 20 == 0 {
                sim.front = match next() % 5 {
                    0..=2 => Some(apps[(next() % 3) as usize].clone()),
                    _ => None,
                };
            }
            sim.frozen = false;
            sim.enabled = true;
            let out = sim.observe();
            for (i, play) in sim.plays.iter().enumerate() {
                if play.active && play.heard {
                    heard_at[i] = now_ms;
                    heard_seen[i] = true;
                }
            }
            // Mirror the front timer: duration starts at 0 on the tick the window comes front.
            match (&front_key, &sim.front) {
                (Some(known), Some(cur)) if known == cur => front_ticks += 1,
                (_, Some(cur)) => {
                    front_key = Some(cur.clone());
                    front_ticks = 1;
                }
                (_, None) => {
                    front_key = None;
                    front_ticks = 0;
                }
            }
            if let Some(app) = &out {
                assert!(
                    rules.iter().any(|rule| app.matches(rule)),
                    "step {step}: {app:?} has no rule"
                );
            }
            if out != prev
                && let Some(front) = &sim.front
                && out.as_ref().is_some_and(|app| app == front)
            {
                // The application in front takes over only while it is sounding.
                let idx = apps.iter().position(|a| a == front).unwrap();
                let sounding = sim.plays[idx].active
                    && heard_seen[idx]
                    && now_ms.saturating_sub(heard_at[idx]) < SOUNDING_MS;
                assert!(sounding, "step {step}: front took over without sounding");
            }
            if let Some(new) = &out
                && prev.as_ref() != Some(new)
            {
                let idx = apps.iter().position(|a| a == new).unwrap();
                let other_sounding = (0..3).any(|i| {
                    i != idx
                        && sim.plays[i].active
                        && heard_seen[i]
                        && now_ms.saturating_sub(heard_at[i]) < SOUNDING_MS
                });
                let front_ok = sim.front.as_ref().is_some_and(|f| f == new)
                    && front_ticks >= 16
                    && sim.plays[idx].active
                    && heard_seen[idx]
                    && now_ms.saturating_sub(heard_at[idx]) < SOUNDING_MS;
                assert!(
                    !other_sounding || front_ok,
                    "step {step}: background takeover by {new:?} while something else sounds"
                );
            }
            prev = out;
        }
    }

    #[test]
    fn property_frozen_holds_and_disabled_is_nobody() {
        let a = app("a.exe", "A");
        let b = app("b.exe", "B");
        let rules = vec![a.clone(), b.clone()];
        let mut rng = 0xfeed_face_cafe_beef_u64;
        let mut next = move || {
            rng = rng
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (rng >> 33) as u32
        };
        let mut sim = Sim::new(rules);
        let mut prev: Option<AppKey> = None;
        for step in 0..1000 {
            sim.plays = vec![
                play(&a, next() % 4 != 0, next() % 2 == 0),
                play(&b, next() % 4 != 0, next() % 2 == 0),
            ];
            sim.front = match next() % 3 {
                0 => Some(a.clone()),
                1 => Some(b.clone()),
                _ => None,
            };
            sim.enabled = next() % 12 != 0;
            sim.frozen = next() % 7 == 0;
            let out = sim.observe();
            if !sim.enabled {
                assert_eq!(out, None, "step {step}: disabled is nobody");
            } else if sim.frozen {
                assert_eq!(out, prev, "step {step}: frozen holds the choice");
            }
            prev = out;
        }
    }

    #[test]
    fn a_following_rule_masks_a_more_general_rule_and_a_flag_change_is_noticed() {
        let generic = app("", "Discord");
        let specific = app("discord.exe", "Discord");
        let actual = app("discord.exe", "Discord");
        let mut sim = Sim::new(Vec::new());
        sim.rules = vec![
            ChoiceRule {
                app: generic.clone(),
                has_preset: true,
            },
            ChoiceRule {
                app: specific.clone(),
                has_preset: false,
            },
        ];
        sim.plays.push(play(&actual, true, true));
        assert_eq!(
            sim.run(20),
            None,
            "the specific follow route wins and is not eligible"
        );
        sim.front = Some(actual.clone());
        assert_eq!(
            sim.run(20),
            None,
            "nor in front: the follow route still wins"
        );
        // Changing only the flag of the winning rule is a rules change and takes over at once.
        sim.rules[1].has_preset = true;
        assert_eq!(sim.observe(), Some(actual.clone()));
        // Changing it back releases at once, although the general rule still names a preset.
        sim.rules[1].has_preset = false;
        assert_eq!(sim.observe(), None);
        // Dropping the specific route lets the general rule act at once.
        sim.rules.remove(1);
        assert_eq!(sim.observe(), Some(actual.clone()));
    }

    #[test]
    fn a_stale_key_under_an_old_name_does_not_hide_a_fresh_hearing() {
        let old = app("bf6.exe", "bf6");
        let new = app("bf6.exe", "Battlefield 6");
        let mut heard = HashMap::new();
        heard.insert(old.clone(), 100);
        heard.insert(new.clone(), 2_000);
        assert_eq!(heard_recently(&heard, 2_100, &old), Some(2_000));
        assert_eq!(heard_recently(&heard, 2_100, &new), Some(2_000));
        // Only the old key is fresh, the new one stale: the fresh old name still counts.
        let mut heard = HashMap::new();
        heard.insert(old.clone(), 2_000);
        heard.insert(new.clone(), 100);
        assert_eq!(heard_recently(&heard, 2_100, &new), Some(2_000));
        assert_eq!(heard_recently(&heard, 2_100, &old), Some(2_000));
        // Both out of the 2 s window: neither counts.
        assert_eq!(heard_recently(&heard, 4_101, &new), None);
    }

    #[test]
    fn rapid_observations_do_not_establish_early_or_stop_sounding_early() {
        let a = app("a.exe", "A");
        // Establish: observations every 10 ms still count at most once per 200 ms slot.
        let mut sim = Sim::new(vec![a.clone()]);
        sim.plays.push(play(&a, true, true));
        assert_eq!(sim.observe_at(0), Some(a.clone()));
        for ms in (10..=4_790).step_by(10) {
            assert_eq!(sim.observe_at(ms), Some(a.clone()));
            let charge = sim.chooser.charge.as_ref().expect("in charge");
            assert!(
                charge.heard_ticks < ESTABLISH_SLOTS,
                "established early at {ms} ms: {} slots",
                charge.heard_ticks
            );
        }
        assert_eq!(sim.observe_at(4_800), Some(a.clone()));
        assert_eq!(
            sim.chooser.charge.as_ref().map(|charge| charge.heard_ticks),
            Some(ESTABLISH_SLOTS),
            "25 slots of 200 ms establish it"
        );

        // Sounding: a ping heard once keeps the 2 s sounding window and the 10 s quiet release
        // even when the facts arrive every 10 ms instead of every 200 ms.
        let mut ping = Sim::new(vec![a.clone()]);
        ping.plays.push(play(&a, true, true));
        assert_eq!(ping.observe_at(0), Some(a.clone()));
        ping.set(&a, true, false);
        for ms in (10..=11_990).step_by(10) {
            assert_eq!(
                ping.observe_at(ms),
                Some(a.clone()),
                "released early at {ms} ms"
            );
        }
        assert_eq!(ping.observe_at(12_000), None, "2 s sounding + 10 s quiet");
    }
}
