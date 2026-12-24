//! An output calibration made ready for one stream: what the control side designs for the stages
//! that play it ([`crate::correction`], [`crate::speakers`], [`crate::room`]), so that the audio
//! thread only swaps banks (design §3.2).
//!
//! The output lane's control side and the render APO's watcher thread both make it here, so a
//! device sounds the same through either.

use crossfx_core::calibration::{CalibrationSpec, Layout, POSITIONS, Position, TimingSpec};

use crate::correction::Designed;
use crate::room::RoomDesigned;

/// The spec, and its parts designed for the stream's rate and layout. `generation` counts the
/// changes: the audio thread compares it alone.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StageDesign {
    pub spec: CalibrationSpec,
    pub designed: Option<Designed>,
    /// Delay frames per position, already normalised to the earliest channel (design §3.2).
    /// `None` when nothing is delayed.
    pub delays: Option<[u32; POSITIONS]>,
    /// The room cuts (design §3.3). `None` when there are none.
    pub room: Option<RoomDesigned>,
    pub generation: u64,
}

impl StageDesign {
    /// `spec` for a stream of `layout` at `rate`, in place of this one: `None` when it comes to the
    /// same, and with it nothing for the audio thread to do. Without a rate yet, no profile, delay
    /// or room is designed. Not for the audio thread: the design takes a while, and allocates.
    #[must_use]
    pub fn next(&self, spec: CalibrationSpec, rate: Option<f64>, layout: Layout) -> Option<Self> {
        let designed = match (spec.profile, rate) {
            // The same profile at the same rate: designed already.
            (Some(profile), Some(rate))
                if self.spec.profile == Some(profile)
                    && self.designed.is_some_and(|designed| designed.rate == rate) =>
            {
                self.designed
            }
            (Some(profile), Some(rate)) => Some(Designed::for_rate(&profile, rate)),
            _ => None,
        };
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
        (spec != self.spec
            || designed != self.designed
            || delays != self.delays
            || room != self.room)
            .then_some(Self {
                spec,
                designed,
                delays,
                room,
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
    use crossfx_core::calibration::{FilterKind, ProfileFilter, ProfileSpec, RoomCut, RoomSpec};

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
        let delays = first.delays.expect("the right is delayed");
        assert_eq!(delays[Position::FrontLeft.index()], 0);
        assert_eq!(delays[Position::FrontRight.index()], 96);
        assert_eq!(first.next(spec, Some(48e3), stereo), None);
        let faster = first.next(spec, Some(96e3), stereo).expect("another rate");
        assert_eq!(
            faster.delays.expect("delayed")[Position::FrontRight.index()],
            192
        );
    }
}
