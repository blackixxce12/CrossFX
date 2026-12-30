//! An output calibration made ready for one stream: what the control side designs for the stages
//! that play it ([`crate::correction`], [`crate::speakers`], [`crate::side_eq`], [`crate::room`]), so that the audio
//! thread only swaps banks (design §3.2).
//!
//! The output lane's control side and the render APO's watcher thread both make it here, so a
//! device sounds the same through either.

use crossfx_core::calibration::{
    CalibrationSpec, Layout, POSITIONS, Position, ProfileSpec, TimingSpec,
};

use crate::correction::Designed;
use crate::room::RoomDesigned;
use crate::side_eq::{SideDesigned, Sides};

/// The spec, and its parts designed for the stream's rate and layout. `generation` counts the
/// changes: the audio thread compares it alone.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct StageDesign {
    pub spec: CalibrationSpec,
    pub designed: Option<Designed>,
    /// Delay frames per position, already normalised to the earliest channel (design §3.2).
    /// `None` when nothing is delayed.
    pub delays: Option<[u32; POSITIONS]>,
    /// The room cuts (design §3.3). `None` when there are none.
    pub room: Option<RoomDesigned>,
    /// The hearing check's gains. `None` too for a layout they do nothing on (a mono device).
    pub hearing: Option<SideDesigned>,
    /// The full-range response, likewise for a layout without the front pair.
    pub response: Option<SideDesigned>,
    /// The tuning by ear, a second profile.
    pub tuning: Option<Designed>,
    pub generation: u64,
}

/// Of the tuning by ear only whether it was designed, as its spec prints it.
impl std::fmt::Debug for StageDesign {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StageDesign")
            .field("spec", &self.spec)
            .field("designed", &self.designed)
            .field("delays", &self.delays)
            .field("room", &self.room)
            .field("hearing", &self.hearing)
            .field("response", &self.response)
            .field("tuning", &self.tuning.is_some())
            .field("generation", &self.generation)
            .finish()
    }
}

impl StageDesign {
    /// `spec` for a stream of `layout` at `rate`, in place of this one: `None` when it comes to the
    /// same, and with it nothing for the audio thread to do. Without a rate yet, no profile, delay
    /// or room is designed. Not for the audio thread: the design takes a while, and allocates.
    #[must_use]
    pub fn next(&self, spec: CalibrationSpec, rate: Option<f64>, layout: Layout) -> Option<Self> {
        let made = |wanted: Option<ProfileSpec>, was, before: Option<Designed>| match (wanted, rate)
        {
            // The same profile at the same rate: designed already.
            (Some(profile), Some(rate))
                if was == Some(profile) && before.is_some_and(|before| before.rate == rate) =>
            {
                before
            }
            (Some(profile), Some(rate)) => Some(Designed::for_rate(&profile, rate)),
            _ => None,
        };
        let designed = made(spec.profile, self.spec.profile, self.designed);
        let tuning = made(spec.tuning, self.spec.tuning, self.tuning);
        let delays = match (spec.timing, rate) {
            (Some(timing), Some(rate)) => delay_frames(&timing, rate, layout),
            _ => None,
        };
        let room = match (spec.room, rate) {
            (Some(room), Some(rate)) => {
                let designed = RoomDesigned::for_rate(&room, rate);
                (!designed.is_neutral()).then_some(designed)
            }
            _ => None,
        };
        let plays_on = |sides: Sides| layout.is_empty() || sides.are_in(layout.positions());
        // The same part at the same rate: designed already. One that was refused is tried again.
        let kept = |before: Option<SideDesigned>, same: bool, rate: f64| {
            before.filter(|designed| same && designed.rate == rate)
        };
        let hearing = match (spec.hearing, rate) {
            (Some(hearing), Some(rate)) if plays_on(Sides::Listener) => {
                kept(self.hearing, self.spec.hearing == spec.hearing, rate)
                    .or_else(|| SideDesigned::hearing(&hearing, rate))
            }
            _ => None,
        };
        let response = match (spec.response, rate) {
            (Some(response), Some(rate)) if plays_on(Sides::FrontPair) => {
                kept(self.response, self.spec.response == spec.response, rate)
                    .or_else(|| SideDesigned::response(&response, rate))
            }
            _ => None,
        };
        (spec != self.spec
            || designed != self.designed
            || delays != self.delays
            || room != self.room
            || hearing != self.hearing
            || response != self.response
            || tuning != self.tuning)
            .then_some(Self {
                spec,
                designed,
                delays,
                room,
                hearing,
                response,
                tuning,
                generation: self.generation + 1,
            })
    }
}

/// The delay frames of a timing part at `rate` for the lane's `layout`: each position rounded to
/// its nearest frame, the earliest position's delay subtracted from all, so adding the same
/// delay to every channel adds no latency (design §3.2). `None` when nothing is delayed.
#[must_use]
pub fn delay_frames(timing: &TimingSpec, rate: f64, layout: Layout) -> Option<[u32; POSITIONS]> {
    let rate = rate.max(1.0);
    let round = |ms: f32| -> u32 { (f64::from(ms) * rate / 1000.0).round().max(0.0) as u32 };
    let in_layout: Vec<Position> = layout.positions().iter().flatten().copied().collect();
    let positions: Vec<Position> = if in_layout.is_empty() {
        Position::ALL.to_vec()
    } else {
        in_layout
    };
    let earliest = positions
        .iter()
        .map(|position| round(timing.delays_ms[position.index()]))
        .min()
        .unwrap_or(0);
    let mut frames = [0_u32; POSITIONS];
    for (slot, &ms) in frames.iter_mut().zip(&timing.delays_ms) {
        *slot = round(ms).saturating_sub(earliest);
    }
    frames.iter().any(|&frame| frame > 0).then_some(frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossfx_core::calibration::{
        FilterKind, HearingSpec, ProfileFilter, ProfileSpec, ResponseFilter, ResponseSpec, RoomCut,
        RoomSpec,
    };

    #[test]
    fn a_design_changes_only_when_what_is_heard_does() {
        let stereo = Layout::of_mask(0x3, 2);
        let mut timing = TimingSpec::NEUTRAL;
        timing.delays_ms[Position::FrontLeft.index()] = 1.0;
        timing.delays_ms[Position::FrontRight.index()] = 3.0;
        let spec = CalibrationSpec {
            profile: ProfileSpec::new(
                &[ProfileFilter {
                    kind: FilterKind::Peak,
                    fc: 1000.0,
                    gain_db: 3.0,
                    q: 1.0,
                }],
                -3.0,
            ),
            timing: Some(timing),
            room: RoomSpec::new(&[RoomCut {
                fc: 63.0,
                gain_db: -4.0,
                q: 4.0,
            }]),
            hearing: HearingSpec::new([1.0; 7], [2.0; 7]),
            response: ResponseSpec::new(
                &[ResponseFilter::NONE; 2],
                &[ResponseFilter {
                    gain_db: 2.0,
                    ..ResponseFilter::NONE
                }],
            ),
            ..CalibrationSpec::default()
        };
        let empty = StageDesign::default();
        assert_eq!(
            empty.next(CalibrationSpec::default(), Some(48e3), stereo),
            None
        );
        let unrated = empty.next(spec, None, stereo).expect("the spec is news");
        assert_eq!(
            (unrated.designed, unrated.delays, unrated.room),
            (None, None, None)
        );
        let first = unrated.next(spec, Some(48e3), stereo).expect("a rate");
        assert_eq!(first.generation, 2);
        assert!(first.designed.is_some_and(|made| made.design.is_some()));
        assert!(first.room.is_some());
        assert!(
            first
                .hearing
                .is_some_and(|made| made.rate == 48e3 && made.len_l > 0)
        );
        assert!(
            first
                .response
                .is_some_and(|made| (made.len_l, made.len_r) == (0, 1))
        );
        let delays = first.delays.expect("the right is delayed");
        assert_eq!(delays[Position::FrontLeft.index()], 0);
        assert_eq!(delays[Position::FrontRight.index()], 96);
        assert_eq!(first.next(spec, Some(48e3), stereo), None);
        let faster = first.next(spec, Some(96e3), stereo).expect("another rate");
        assert_eq!(
            faster.delays.expect("delayed")[Position::FrontRight.index()],
            192
        );
        assert!(faster.hearing.is_some_and(|made| made.rate == 96e3));
        // A comparison is news, with the same design; a mono device plays neither side.
        let compared = CalibrationSpec {
            compare_hearing: true,
            ..spec
        };
        let resting = first.next(compared, Some(48e3), stereo).expect("news");
        assert_eq!((resting.hearing, resting.generation), (first.hearing, 3));
        let mono = first
            .next(spec, Some(48e3), Layout::of_mask(0x4, 1))
            .expect("another layout");
        assert_eq!((mono.hearing, mono.response), (None, None));
        // The tuning is designed beside the profile, and leaves its design as it was.
        let tuned = CalibrationSpec {
            tuning: spec.profile,
            ..spec
        };
        let tuned = first.next(tuned, Some(48e3), stereo).expect("news");
        // Printed, it is there or not, in the spec and designed, and no number more.
        let (printed, without) = (format!("{tuned:?}"), format!("{first:?}"));
        assert_eq!(printed.matches("tuning: true").count(), 2);
        let numbers = |printed: &str| printed.matches("b0").count() + printed.matches("fc").count();
        assert_eq!(numbers(&printed), numbers(&without));
        assert_eq!(tuned.tuning, tuned.designed);
        assert_eq!(tuned.designed, first.designed);
        assert_eq!(tuned.next(tuned.spec, Some(48e3), stereo), None);
    }
}
