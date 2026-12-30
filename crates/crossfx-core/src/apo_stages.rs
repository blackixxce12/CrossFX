//! What the render APO plays besides the presets' chain (blob v1.2, 1.3.0): the output calibration
//! of its device, the soft stop, and the calibration window's test sound; and the effect's answer
//! about that sound (`Volatile` store, [`APO_PROBE_PID`]).
//!
//! # The v1.2 extension
//!
//! It follows the v1.1 body ([`APO_BLOB_BODY_LEN_V1_1`]; the reverb slot is zero when the snapshot
//! has no custom reverb) and has one fixed length, [`APO_BLOB_STAGES_EXT_LEN`], whatever is in it:
//!
//! | Offset | Bytes | What |
//! |---|---|---|
//! | 0 | 4 | flags (`FLAG_SOFT_STOP`…); a bit this version does not know is ignored |
//! | 4 | 328 | the headphone profile: count `u8`, 3 reserved, preamp `f32`, 20 × (kind `u8`, 3 reserved, fc, gain, Q `f32`) |
//! | 332 | 56 | the speakers: polarity mask `u32`, 13 levels `f32` dB |
//! | 388 | 52 | the delays: 13 × `f32` ms |
//! | 440 | 76 | the room cuts: count `u8`, 3 reserved, 6 × (fc, gain, Q `f32`) |
//! | 516 | 32 | the test sound: window's generation `u32`, id `u64`, sound, two arguments, listening, step, three positions `u8`, volume `f32` dB, 8 reserved |
//! | 548 | 56 | the hearing check: 7 gains `f32` dB for the left side, 7 for the right |
//! | 604 | 152 | the full-range response, for the left speaker and then the right: count `u8`, 3 reserved, 6 × (fc, gain, Q `f32`) |
//!
//! The sounds: 1 a channel (its index), 2 the front pair, 3 the phase page's (the channel inverted,
//! 1 when it is first), 4 the timing bursts (three positions, each one up, 0 for none), 5 the bass
//! sweep, 6 a tone of the hearing check (the index of its frequency, the dB it is turned down by;
//! the first position byte is the ear: 1 left, 2 right, 3 both), 7 the full-range sweeps (two
//! positions), 8 the subwoofer's alignment.
//!
//! # The v1.3 extension (1.3.5)
//!
//! [`APO_BLOB_TUNING_EXT_LEN`] bytes behind the v1.2 one, written only when there is a tuning by
//! ear: its filters, laid out as the headphone profile's are (count, 3 reserved, preamp, 20
//! filters), and how loud a preview says it is. Its three flags stand with the others. An effect
//! that knows only v1.2 plays everything else as before, and says so by its `known_minor`.
//!
//! | Offset | Bytes | What |
//! |---|---|---|
//! | 0 | 328 | the tuning's filters |
//! | 328 | 4 | its loudness on the music that plays, `f32` dB ([`TUNING_LOUDNESS_DB`]) |
//!
//! The loudness is read with its flag and the preview's alone; one out of range is left out, and
//! the tuning plays by what pink noise says of it.
//!
//! The sound 9 is the sweep: where it starts and ends (`SweepSound`), and in the first position byte
//! which way it goes, whether it is noise and whether it goes round. An older effect does not know
//! it and refuses it, so the writer asks for `known_minor` first ([`least_minor_for`]).
//!
//! A writer uses the v1.2 extension only when there is something in it ([`ApoStages::is_empty`]), and an effect
//! that knows only v1.1 or v1.0 ignores it, so an old effect plays the presets as before.
//!
//! **Every part is read fail-closed on its own**, as the settings are (`crate::calibration`): one
//! value out of range switches that part off, never clamps it. The effect runs in `audiodg.exe`,
//! which any program of the user can write to through the same store, so the limits are checked
//! here and not trusted from the writer. The loudness of the test sound is not on the wire: only who
//! listens, how often "Louder" was pressed and where the device's volume stands, from which the
//! effect works out a gain that no value of theirs lifts over the lane's own limits
//! (`crossfx_dsp::probe::effect_gain_db`). A tone of the hearing check has one ceiling, the
//! headphones' row, whatever stands in those bytes.

use crate::apo::{APO_BLOB_BODY_LEN_V1_1, APO_BLOB_HEADER_LEN};
use crate::calibration::{
    CalibrationSpec, DELAY_MS, Ear, FilterKind, HEARING_BANDS, HearingSpec, Listening,
    MOST_FILTERS, MOST_RESPONSE_FILTERS, MOST_ROOM_CUTS, MeasureKind, Position, ProbePhase,
    ProbeReport, ProbeSound, ProfileFilter, ProfileSpec, ResponseFilter, ResponseSpec, RoomCut,
    RoomSpec, SpeakerSpec, SweepSound, TIMING_GROUP, TUNING_LOUDNESS_DB, TimingSpec, tone_is_known,
};

/// Bytes of the v1.2 extension.
pub const APO_BLOB_STAGES_EXT_LEN: usize = 756;
/// Body bytes of blob v1.2: the v1.1 body followed by [`APO_BLOB_STAGES_EXT_LEN`].
pub const APO_BLOB_BODY_LEN_V1_2: usize = APO_BLOB_BODY_LEN_V1_1 + APO_BLOB_STAGES_EXT_LEN;
/// Bytes of the v1.3 extension: a profile's 328, and the loudness behind them.
pub const APO_BLOB_TUNING_EXT_LEN: usize = LOUDNESS_AT + 4;
/// Where the tuning's loudness stands in the v1.3 extension.
const LOUDNESS_AT: usize = 8 + MOST_FILTERS * 16;
/// Body bytes of blob v1.3: the v1.2 body followed by [`APO_BLOB_TUNING_EXT_LEN`].
pub const APO_BLOB_BODY_LEN_V1_3: usize = APO_BLOB_BODY_LEN_V1_2 + APO_BLOB_TUNING_EXT_LEN;

/// The least minor an effect has to know to play `sound`.
#[must_use]
pub const fn least_minor_for(sound: ProbeSound) -> u16 {
    match sound {
        ProbeSound::Sweep(_) => crate::apo::APO_BLOB_MINOR_V1_3,
        _ => crate::apo::APO_BLOB_MINOR_V1_2,
    }
}

const FLAG_SOFT_STOP: u32 = 1 << 0;
const FLAG_PROFILE: u32 = 1 << 1;
const FLAG_SPEAKERS: u32 = 1 << 2;
const FLAG_TIMING: u32 = 1 << 3;
const FLAG_ROOM: u32 = 1 << 4;
const FLAG_COMPARE: u32 = 1 << 5;
const FLAG_PREVIEW: u32 = 1 << 6;
const FLAG_SWAP_FRONT: u32 = 1 << 7;
const FLAG_PROBE: u32 = 1 << 8;
const FLAG_HEARING: u32 = 1 << 9;
const FLAG_RESPONSE: u32 = 1 << 10;
const FLAG_COMPARE_HEARING: u32 = 1 << 11;
const FLAG_TUNING: u32 = 1 << 12;
const FLAG_COMPARE_TUNING: u32 = 1 << 13;
const FLAG_TUNING_LOUDNESS: u32 = 1 << 14;

/// The bits of the sweep's first position byte.
const SWEEP_FALLS: u8 = 1 << 0;
const SWEEP_NOISE: u8 = 1 << 1;
const SWEEP_ROUND: u8 = 1 << 2;

/// Where the hearing check's gains start, and each side of the full-range response.
const HEARING_AT: usize = 548;
const RESPONSE_AT: [usize; 2] = [604, 680];

/// FILETIME ticks (100 ns) in one second.
const TICKS_PER_SECOND: u64 = 10_000_000;

/// The lowest volume an arm carries, dB: a device's slider at the bottom.
pub const APO_PROBE_LOWEST_VOLUME_DB: f32 = -100.0;

/// The calibration window's test sound as the effect is asked for it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ApoProbeArm {
    /// When it was asked for (UTC `FILETIME`), and its identity: the engine never gives two
    /// requests the same moment, so an effect that has played or refused an id never plays it
    /// again, whichever of its objects reads it and however often the blob is renewed.
    pub id: u64,
    /// The window's own count ([`crate::calibration::ProbeRequest::generation`]), which the report
    /// names back.
    pub generation: u32,
    pub sound: ProbeSound,
    pub listening: Listening,
    pub step: u8,
    /// The device's own volume when it was asked for, dB, `0.0` when it is not known. The effect
    /// plays in front of that volume and cannot see it.
    pub volume_db: f32,
}

impl ApoProbeArm {
    /// Whether it is a microphone measurement's signal, which bypasses the speakers and the room.
    #[must_use]
    pub const fn is_measure(&self) -> bool {
        self.sound.is_measure()
    }

    /// Whether it may still start at `now` in an effect that has been up since `since` (both UTC
    /// `FILETIME`): asked for after that, not in the future, and no longer ago than
    /// [`crate::calibration::PROBE_START_LIMIT`]. A blob left in the registry by an earlier run,
    /// or read by a graph Windows has just built, therefore plays nothing.
    #[must_use]
    pub fn may_start(&self, now: u64, since: u64) -> bool {
        let limit = crate::calibration::PROBE_START_LIMIT.as_secs() * TICKS_PER_SECOND;
        self.id != 0 && self.id >= since && now.checked_sub(self.id).is_some_and(|age| age <= limit)
    }
}

/// What the effect plays besides the presets' chain. The default is nothing, which is also what a
/// blob without the extension reads as.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct ApoStages {
    /// Soften a sound its program cut off (`crossfx_dsp::soft_stop`).
    pub soft_stop: bool,
    /// The device's output calibration, or the calibration window's preview of it.
    pub calibration: CalibrationSpec,
    /// The test sound asked for, kept in the blob until it is over: taking it out stops it.
    pub probe: Option<ApoProbeArm>,
}

impl ApoStages {
    /// Whether a blob needs no extension for it.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Whether the v1.3 extension is needed to carry it whole.
    #[must_use]
    pub const fn is_tuned(&self) -> bool {
        self.calibration.tuning.is_some()
    }

    /// Append the v1.2 extension, [`APO_BLOB_STAGES_EXT_LEN`] bytes, and the v1.3 one where it is
    /// needed ([`Self::is_tuned`]).
    pub(crate) fn encode(&self, out: &mut Vec<u8>) {
        let start = out.len();
        let put = |out: &mut Vec<u8>, value: f32| out.extend_from_slice(&value.to_le_bytes());
        let calibration = &self.calibration;
        let speakers = calibration.speakers.unwrap_or(SpeakerSpec::NEUTRAL);
        let loudness = calibration.tuning_loudness_db.filter(|_| self.is_tuned());
        let mut flags = 0;
        for (flag, on) in [
            (FLAG_SOFT_STOP, self.soft_stop),
            (FLAG_PROFILE, calibration.profile.is_some()),
            (FLAG_SPEAKERS, calibration.speakers.is_some()),
            (FLAG_TIMING, calibration.timing.is_some()),
            (FLAG_ROOM, calibration.room.is_some()),
            (FLAG_COMPARE, calibration.compare),
            (FLAG_PREVIEW, calibration.preview),
            (FLAG_SWAP_FRONT, speakers.swap_front),
            (FLAG_PROBE, self.probe.is_some()),
            (FLAG_HEARING, calibration.hearing.is_some()),
            (FLAG_RESPONSE, calibration.response.is_some()),
            (FLAG_COMPARE_HEARING, calibration.compare_hearing),
            (FLAG_TUNING, calibration.tuning.is_some()),
            (FLAG_COMPARE_TUNING, calibration.compare_tuning),
            (FLAG_TUNING_LOUDNESS, loudness.is_some()),
        ] {
            if on {
                flags |= flag;
            }
        }
        out.extend_from_slice(&flags.to_le_bytes());

        encode_profile(calibration.profile.as_ref(), out);

        let inverted = speakers
            .invert
            .iter()
            .enumerate()
            .filter(|&(_, &on)| on)
            .fold(0_u32, |mask, (index, _)| mask | 1 << index);
        out.extend_from_slice(&inverted.to_le_bytes());
        for level in speakers.levels_db {
            put(out, level);
        }

        for delay in calibration.timing.unwrap_or(TimingSpec::NEUTRAL).delays_ms {
            put(out, delay);
        }

        let room = calibration.room.unwrap_or(RoomSpec::NONE);
        out.extend_from_slice(&[room.len, 0, 0, 0]);
        for cut in &room.cuts {
            put(out, cut.fc);
            put(out, cut.gain_db);
            put(out, cut.q);
        }

        let mut probe = [0_u8; 32];
        if let Some(arm) = &self.probe {
            probe[0..4].copy_from_slice(&arm.generation.to_le_bytes());
            probe[4..12].copy_from_slice(&arm.id.to_le_bytes());
            // 0 is "none", so a position is written one up.
            let named = |position: Position| position.index() as u8 + 1;
            let mut places = [0_u8; TIMING_GROUP];
            let (sound, first, second) = match arm.sound {
                ProbeSound::Channel(channel) => (1, channel, 0),
                ProbeSound::Front => (2, 0, 0),
                ProbeSound::Phase {
                    invert,
                    inverted_first,
                } => (3, invert, u8::from(inverted_first)),
                ProbeSound::Measure(MeasureKind::Timing { channels }) => {
                    places = channels.map(|channel| channel.map_or(0, named));
                    (4, 0, 0)
                }
                ProbeSound::Measure(MeasureKind::Bass) => (5, 0, 0),
                ProbeSound::Tone { ear, hz, down } => {
                    places[0] = match ear {
                        Ear::Left => 1,
                        Ear::Right => 2,
                        Ear::Both => 3,
                    };
                    (6, hz, down)
                }
                ProbeSound::Measure(MeasureKind::Full { channels }) => {
                    for (place, channel) in places.iter_mut().zip(channels) {
                        *place = channel.map_or(0, named);
                    }
                    (7, 0, 0)
                }
                ProbeSound::Measure(MeasureKind::Sub) => (8, 0, 0),
                ProbeSound::Sweep(sweep) => {
                    for (bit, on) in [
                        (SWEEP_FALLS, sweep.falls),
                        (SWEEP_NOISE, sweep.noise),
                        (SWEEP_ROUND, sweep.round),
                    ] {
                        places[0] |= if on { bit } else { 0 };
                    }
                    (9, sweep.low, sweep.high)
                }
            };
            probe[12] = sound;
            probe[13] = first;
            probe[14] = second;
            probe[15] = u8::from(arm.listening == Listening::Speakers);
            probe[16] = arm.step;
            probe[17..20].copy_from_slice(&places);
            probe[20..24].copy_from_slice(&arm.volume_db.to_le_bytes());
        }
        out.extend_from_slice(&probe);

        let hearing = calibration
            .hearing
            .map_or([[0.0; HEARING_BANDS]; 2], |hearing| {
                [hearing.left_db, hearing.right_db]
            });
        for gain in hearing.as_flattened() {
            put(out, *gain);
        }

        let response = calibration.response.unwrap_or(ResponseSpec::NONE);
        for (filters, len) in [
            (&response.left, response.len_l),
            (&response.right, response.len_r),
        ] {
            out.extend_from_slice(&[len, 0, 0, 0]);
            for filter in filters {
                put(out, filter.fc);
                put(out, filter.gain_db);
                put(out, filter.q);
            }
        }
        debug_assert_eq!(out.len() - start, APO_BLOB_STAGES_EXT_LEN);
        if self.is_tuned() {
            encode_profile(calibration.tuning.as_ref(), out);
            put(out, loudness.unwrap_or(0.0));
            debug_assert_eq!(
                out.len() - start,
                APO_BLOB_STAGES_EXT_LEN + APO_BLOB_TUNING_EXT_LEN
            );
        }
    }

    /// Read the extension: `None` when it is shorter than [`APO_BLOB_STAGES_EXT_LEN`]. A part with
    /// a value out of its range is off (see the module documentation), and so is the tuning when
    /// the body ends before it or its minor (`minor`) did not have one. Allocation-free.
    #[must_use]
    pub(crate) fn decode(ext: &[u8], minor: u16) -> Option<Self> {
        let tuning = (minor >= crate::apo::APO_BLOB_MINOR_V1_3)
            .then(|| {
                ext.get(APO_BLOB_STAGES_EXT_LEN..)?
                    .get(..APO_BLOB_TUNING_EXT_LEN)
            })
            .flatten();
        let ext = ext.get(..APO_BLOB_STAGES_EXT_LEN)?;
        let word = |at: usize| -> Option<u32> {
            Some(u32::from_le_bytes(ext.get(at..at + 4)?.try_into().ok()?))
        };
        let number = |at: usize| word(at).map(f32::from_bits);
        let flags = word(0)?;
        let on = |flag: u32| flags & flag != 0;

        let profile = if on(FLAG_PROFILE) {
            decode_profile(ext.get(4..332)?)
        } else {
            None
        };

        let speakers = if on(FLAG_SPEAKERS) {
            let inverted = word(332)?;
            let mut spec = SpeakerSpec {
                swap_front: on(FLAG_SWAP_FRONT),
                ..SpeakerSpec::NEUTRAL
            };
            let mut valid = true;
            for position in Position::ALL {
                let index = position.index();
                let level = number(336 + index * 4)?;
                valid &= position.level_range().contains(&level);
                spec.levels_db[index] = level;
                spec.invert[index] = inverted & (1 << index) != 0;
            }
            valid.then_some(spec)
        } else {
            None
        };

        let timing = if on(FLAG_TIMING) {
            let mut spec = TimingSpec::NEUTRAL;
            let mut valid = true;
            for (index, slot) in spec.delays_ms.iter_mut().enumerate() {
                let delay = number(388 + index * 4)?;
                valid &= DELAY_MS.contains(&delay);
                *slot = delay;
            }
            valid.then_some(spec)
        } else {
            None
        };

        let room = if on(FLAG_ROOM) {
            let len = usize::from(*ext.get(440)?);
            let mut cuts = [RoomCut::NONE; MOST_ROOM_CUTS];
            for (index, cut) in cuts.iter_mut().enumerate().take(len) {
                let at = 444 + index * 12;
                *cut = RoomCut {
                    fc: number(at)?,
                    gain_db: number(at + 4)?,
                    q: number(at + 8)?,
                };
            }
            cuts.get(..len).and_then(RoomSpec::new)
        } else {
            None
        };

        let probe = if on(FLAG_PROBE) {
            decode_probe(ext.get(516..548)?)
        } else {
            None
        };

        let hearing = if on(FLAG_HEARING) {
            let mut gains = [[0.0_f32; HEARING_BANDS]; 2];
            for (index, gain) in gains.as_flattened_mut().iter_mut().enumerate() {
                *gain = number(HEARING_AT + index * 4)?;
            }
            HearingSpec::new(gains[0], gains[1])
        } else {
            None
        };

        let response = if on(FLAG_RESPONSE) {
            let mut sides = [[ResponseFilter::NONE; MOST_RESPONSE_FILTERS]; 2];
            let mut lens = [0_usize; 2];
            for ((filters, len), start) in sides.iter_mut().zip(&mut lens).zip(RESPONSE_AT) {
                *len = usize::from(*ext.get(start)?);
                for (index, filter) in filters.iter_mut().enumerate().take(*len) {
                    let at = start + 4 + index * 12;
                    *filter = ResponseFilter {
                        fc: number(at)?,
                        gain_db: number(at + 4)?,
                        q: number(at + 8)?,
                    };
                }
            }
            (sides[0].get(..lens[0]))
                .zip(sides[1].get(..lens[1]))
                .and_then(|(left, right)| ResponseSpec::new(left, right))
        } else {
            None
        };

        // Pink noise's word for a value that cannot be, not one near it.
        let loudness = (tuning.and_then(|tuning| tuning.get(LOUDNESS_AT..)?.first_chunk()))
            .map(|bytes| f32::from_le_bytes(*bytes))
            .filter(|db| {
                on(FLAG_TUNING_LOUDNESS) && on(FLAG_PREVIEW) && TUNING_LOUDNESS_DB.contains(db)
            });
        let tuning = tuning.filter(|_| on(FLAG_TUNING)).and_then(decode_profile);

        Some(Self {
            soft_stop: on(FLAG_SOFT_STOP),
            calibration: CalibrationSpec {
                profile,
                speakers,
                timing,
                room,
                hearing,
                response,
                tuning,
                tuning_loudness_db: loudness.filter(|_| tuning.is_some()),
                compare: on(FLAG_COMPARE),
                compare_hearing: on(FLAG_COMPARE_HEARING),
                compare_tuning: on(FLAG_COMPARE_TUNING),
                preview: on(FLAG_PREVIEW),
            },
            probe,
        })
    }
}

/// A profile as the blob has it: count `u8`, 3 reserved, preamp `f32`, 20 × (kind `u8`, 3 reserved,
/// fc, gain, Q `f32`); zeros for none.
fn encode_profile(profile: Option<&ProfileSpec>, out: &mut Vec<u8>) {
    let put = |out: &mut Vec<u8>, value: f32| out.extend_from_slice(&value.to_le_bytes());
    let (filters, len, preamp) = profile
        .map_or(([ProfileFilter::NONE; MOST_FILTERS], 0, 0.0), |profile| {
            (profile.filters, profile.len, profile.preamp_db)
        });
    out.extend_from_slice(&[len, 0, 0, 0]);
    put(out, preamp);
    for filter in &filters {
        let kind = match filter.kind {
            FilterKind::Peak => 0,
            FilterKind::LowShelf => 1,
            FilterKind::HighShelf => 2,
        };
        out.extend_from_slice(&[kind, 0, 0, 0]);
        put(out, filter.fc);
        put(out, filter.gain_db);
        put(out, filter.q);
    }
}

/// [`encode_profile`]'s bytes read back; `None` for a profile that cannot play as it stands.
/// Allocation-free.
fn decode_profile(bytes: &[u8]) -> Option<ProfileSpec> {
    let number = |at: usize| -> Option<f32> {
        Some(f32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    let len = usize::from(*bytes.first()?);
    let mut filters = [ProfileFilter::NONE; MOST_FILTERS];
    // More filters than there are places has no such slice, and is refused with it.
    for (index, filter) in filters.get_mut(..len)?.iter_mut().enumerate() {
        let at = 8 + index * 16;
        filter.kind = match bytes.get(at)? {
            0 => FilterKind::Peak,
            1 => FilterKind::LowShelf,
            2 => FilterKind::HighShelf,
            _ => return None,
        };
        filter.fc = number(at + 4)?;
        filter.gain_db = number(at + 8)?;
        filter.q = number(at + 12)?;
    }
    ProfileSpec::new(filters.get(..len)?, number(4)?)
}

/// The test sound's 32 bytes; `None` for anything this version cannot play exactly as asked.
fn decode_probe(bytes: &[u8]) -> Option<ApoProbeArm> {
    let id = u64::from_le_bytes(bytes.get(4..12)?.try_into().ok()?);
    let position = |at: usize| -> Option<Option<Position>> {
        match usize::from(*bytes.get(at)?).checked_sub(1) {
            None => Some(None),
            Some(index) => Position::ALL.get(index).map(|&position| Some(position)),
        }
    };
    let sound = match *bytes.get(12)? {
        1 => ProbeSound::Channel(*bytes.get(13)?),
        2 => ProbeSound::Front,
        3 => ProbeSound::Phase {
            invert: *bytes.get(13)?,
            inverted_first: match *bytes.get(14)? {
                0 => false,
                1 => true,
                _ => return None,
            },
        },
        4 => {
            let mut channels = [None; TIMING_GROUP];
            for (index, slot) in channels.iter_mut().enumerate() {
                *slot = position(17 + index)?;
            }
            if channels.iter().all(Option::is_none) {
                return None;
            }
            ProbeSound::Measure(MeasureKind::Timing { channels })
        }
        5 => ProbeSound::Measure(MeasureKind::Bass),
        6 => {
            let (hz, down) = (*bytes.get(13)?, *bytes.get(14)?);
            if !tone_is_known(hz, down) {
                return None;
            }
            ProbeSound::Tone {
                ear: match *bytes.get(17)? {
                    1 => Ear::Left,
                    2 => Ear::Right,
                    3 => Ear::Both,
                    _ => return None,
                },
                hz,
                down,
            }
        }
        7 => {
            let channels = [position(17)?, position(18)?];
            if channels.iter().all(Option::is_none) {
                return None;
            }
            ProbeSound::Measure(MeasureKind::Full { channels })
        }
        8 => ProbeSound::Measure(MeasureKind::Sub),
        9 => {
            let how = *bytes.get(17)?;
            if how & !(SWEEP_FALLS | SWEEP_NOISE | SWEEP_ROUND) != 0 {
                return None;
            }
            let sweep = SweepSound {
                low: *bytes.get(13)?,
                high: *bytes.get(14)?,
                falls: how & SWEEP_FALLS != 0,
                noise: how & SWEEP_NOISE != 0,
                round: how & SWEEP_ROUND != 0,
            };
            if !sweep.is_known() {
                return None;
            }
            ProbeSound::Sweep(sweep)
        }
        _ => return None,
    };
    if id == 0 {
        return None;
    }
    Some(ApoProbeArm {
        id,
        generation: u32::from_le_bytes(bytes.get(0..4)?.try_into().ok()?),
        sound,
        // Anything but a plain "speakers" is the headphones' quiet row, and a tone and the sweep are
        // always in it.
        listening: if *bytes.get(15)? == 1
            && !matches!(sound, ProbeSound::Tone { .. } | ProbeSound::Sweep(_))
        {
            Listening::Speakers
        } else {
            Listening::Headphones
        },
        step: *bytes.get(16)?,
        // Unknown is full volume: the effect then turns nothing up for it.
        volume_db: match f32::from_le_bytes(bytes.get(20..24)?.try_into().ok()?) {
            volume if volume.is_finite() => volume.clamp(APO_PROBE_LOWEST_VOLUME_DB, 0.0),
            _ => 0.0,
        },
    })
}

// -------------------------------------------------------------------------------------------------
// The effect's answer about the test sound (Volatile store, PID 5)
// -------------------------------------------------------------------------------------------------

/// Property PID of the test sound's report in the `Volatile` store (`VT_BLOB`), written only by
/// the object that plays it and only when it changes. Its own property rather than new heartbeat
/// bytes: another object of the same endpoint, on its way out or in, writes heartbeats too.
pub const APO_PROBE_PID: u32 = 5;
/// Magic of the report.
pub const APO_PROBE_MAGIC: [u8; 4] = *b"CFXP";
/// Schema version of the report.
pub const APO_PROBE_SCHEMA: u32 = 1;
/// Encoded length of the report.
pub const APO_PROBE_LEN: usize = 40;

/// Where the test sound `id` stands in the effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct ApoProbeStatus {
    /// Host process of the object that plays it.
    pub pid: u32,
    /// That object's lock.
    pub lock_serial: u32,
    /// [`ApoProbeArm::id`].
    pub id: u64,
    /// [`ApoProbeArm::generation`].
    pub generation: u32,
    pub phase: ProbePhase,
    /// "Louder" would change nothing: only the device's own volume makes it louder.
    pub slider_limits: bool,
    /// UTC `FILETIME` when it was written.
    pub written_at: u64,
}

impl ApoProbeStatus {
    /// It as the lane's report.
    #[must_use]
    pub const fn report(&self) -> ProbeReport {
        ProbeReport {
            generation: self.generation,
            phase: self.phase,
            slider_limits: self.slider_limits,
        }
    }
}

/// Encode the report: magic, schema, pid, lock serial, id (8), generation, phase (its low byte;
/// bit 8 is `slider_limits`), written_at (8).
/// Little-endian.
#[must_use]
pub fn encode_apo_probe(status: &ApoProbeStatus) -> [u8; APO_PROBE_LEN] {
    let mut out = [0_u8; APO_PROBE_LEN];
    out[0..4].copy_from_slice(&APO_PROBE_MAGIC);
    out[4..8].copy_from_slice(&APO_PROBE_SCHEMA.to_le_bytes());
    out[8..12].copy_from_slice(&status.pid.to_le_bytes());
    out[12..16].copy_from_slice(&status.lock_serial.to_le_bytes());
    out[16..24].copy_from_slice(&status.id.to_le_bytes());
    out[24..28].copy_from_slice(&status.generation.to_le_bytes());
    let phase: u32 = match status.phase {
        ProbePhase::Idle => 0,
        ProbePhase::Waiting => 1,
        ProbePhase::Playing => 2,
        ProbePhase::Ended => 3,
        ProbePhase::Dropped => 4,
        ProbePhase::Muted => 5,
    };
    let state = phase | u32::from(status.slider_limits) << 8;
    out[28..32].copy_from_slice(&state.to_le_bytes());
    out[32..40].copy_from_slice(&status.written_at.to_le_bytes());
    out
}

/// Decode a report from untrusted bytes; a wrong length, magic, schema or phase gives `None`.
#[must_use]
pub fn decode_apo_probe(bytes: &[u8]) -> Option<ApoProbeStatus> {
    if bytes.len() != APO_PROBE_LEN || bytes[0..4] != APO_PROBE_MAGIC {
        return None;
    }
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if word(4)? != APO_PROBE_SCHEMA {
        return None;
    }
    Some(ApoProbeStatus {
        pid: word(8)?,
        lock_serial: word(12)?,
        id: u64::from_le_bytes(bytes[16..24].try_into().ok()?),
        generation: word(24)?,
        slider_limits: word(28)? & 0x100 != 0,
        phase: match word(28)? & 0xFF {
            0 => ProbePhase::Idle,
            1 => ProbePhase::Waiting,
            2 => ProbePhase::Playing,
            3 => ProbePhase::Ended,
            4 => ProbePhase::Dropped,
            5 => ProbePhase::Muted,
            _ => return None,
        },
        written_at: u64::from_le_bytes(bytes[32..40].try_into().ok()?),
    })
}

/// The largest blob a writer of this version makes, header included. Far below
/// [`crate::apo::APO_BLOB_MAX_LEN`], whatever the profile holds: the extension's length is fixed.
pub const APO_BLOB_LARGEST_LEN: usize = APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_3;
const _: () = assert!(APO_BLOB_LARGEST_LEN <= crate::apo::APO_BLOB_MAX_LEN);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apo::{
        APO_BLOB_BODY_LEN_V1_0, APO_BLOB_MAX_LEN, ApoControlBlob, decode_apo_blob, encode_apo_blob,
    };
    use crate::messages::ModeReverb;

    /// Everything at once, the profile and the room with as many filters as they can have.
    fn full() -> ApoStages {
        let kinds = [
            FilterKind::Peak,
            FilterKind::LowShelf,
            FilterKind::HighShelf,
        ];
        let filters: Vec<ProfileFilter> = (0..MOST_FILTERS)
            .map(|index| ProfileFilter {
                kind: kinds[index % 3],
                fc: 20.0 + 1000.0 * index as f32,
                gain_db: index as f32 - 12.5,
                q: 0.5 + index as f32 * 0.25,
            })
            .collect();
        let cuts: Vec<RoomCut> = (0..MOST_ROOM_CUTS)
            .map(|index| RoomCut {
                fc: 40.0 + 30.0 * index as f32,
                gain_db: -(index as f32) - 0.5,
                q: 1.0 + index as f32,
            })
            .collect();
        let response: Vec<ResponseFilter> = (0..MOST_RESPONSE_FILTERS)
            .map(|index| ResponseFilter {
                fc: 350.0 + 1500.0 * index as f32,
                gain_db: 3.0 - 1.5 * index as f32,
                q: 0.5 + 0.25 * index as f32,
            })
            .collect();
        let mut speakers = SpeakerSpec {
            swap_front: true,
            ..SpeakerSpec::NEUTRAL
        };
        let mut timing = TimingSpec::NEUTRAL;
        for position in Position::ALL {
            let index = position.index();
            speakers.invert[index] = index % 2 == 1;
            speakers.levels_db[index] = -(index as f32) * 0.4;
            timing.delays_ms[index] = index as f32 * 1.25;
        }
        ApoStages {
            soft_stop: true,
            calibration: CalibrationSpec {
                profile: ProfileSpec::new(&filters, -6.25),
                speakers: Some(speakers),
                timing: Some(timing),
                room: RoomSpec::new(&cuts),
                hearing: HearingSpec::new(
                    [0.0, 0.5, 1.0, 2.0, 3.5, 5.0, 6.0],
                    [6.0, 5.5, 4.0, 3.0, 2.0, 1.0, 0.25],
                ),
                response: ResponseSpec::new(&response, &response[1..]),
                tuning: ProfileSpec::new(&filters[3..], -4.5),
                tuning_loudness_db: Some(-7.25),
                compare: true,
                compare_hearing: true,
                compare_tuning: true,
                preview: true,
            },
            probe: Some(ApoProbeArm {
                id: 0x01DC_0000_1234_5678,
                generation: 77,
                sound: ProbeSound::Measure(MeasureKind::Timing {
                    channels: [Some(Position::FrontLeft), None, Some(Position::TopCentre)],
                }),
                listening: Listening::Speakers,
                step: 3,
                volume_db: -12.5,
            }),
        }
    }

    fn blob(stages: ApoStages) -> ApoControlBlob {
        ApoControlBlob {
            engaged: true,
            generation: 5,
            renewed_at: 9,
            lease_ms: 10_000,
            stages,
            ..ApoControlBlob::default()
        }
    }

    #[test]
    fn the_fullest_blob_fits_the_limit_and_comes_back_as_it_was() {
        let mut sent = blob(full());
        sent.params.mode_reverb = ModeReverb::Custom(crate::reverb::ReverbDspParams::default());
        let stages = sent.stages;
        assert_eq!(
            stages.calibration.profile.map(|profile| profile.len),
            Some(MOST_FILTERS as u8)
        );
        assert_eq!(
            stages.calibration.room.map(|room| room.len),
            Some(MOST_ROOM_CUTS as u8)
        );
        let bytes = encode_apo_blob(&sent);
        assert_eq!(bytes.len(), APO_BLOB_LARGEST_LEN);
        assert_eq!(bytes.len(), 1492);
        assert!(bytes.len() <= APO_BLOB_MAX_LEN);
        let back = decode_apo_blob(&bytes).expect("decodes");
        assert_eq!(back.minor, 3);
        assert_eq!(back.stages, stages);
        assert!(matches!(back.params.mode_reverb, ModeReverb::Custom(_)));
    }

    #[test]
    fn every_sound_comes_back_as_it_was() {
        for sound in [
            ProbeSound::Channel(0),
            ProbeSound::Channel(7),
            ProbeSound::Front,
            ProbeSound::Phase {
                invert: 1,
                inverted_first: true,
            },
            ProbeSound::Phase {
                invert: 0,
                inverted_first: false,
            },
            ProbeSound::Measure(MeasureKind::Bass),
            ProbeSound::Measure(MeasureKind::Full {
                channels: [Some(Position::FrontLeft), Some(Position::FrontRight)],
            }),
            ProbeSound::Measure(MeasureKind::Full {
                channels: [None, Some(Position::TopCentre)],
            }),
            ProbeSound::Measure(MeasureKind::Sub),
            ProbeSound::Tone {
                ear: Ear::Left,
                hz: 0,
                down: 0,
            },
            ProbeSound::Tone {
                ear: Ear::Right,
                hz: 6,
                down: crate::calibration::TONE_MOST_DOWN,
            },
            ProbeSound::Tone {
                ear: Ear::Both,
                hz: 3,
                down: crate::calibration::TONE_SILENT,
            },
            ProbeSound::Sweep(SweepSound {
                low: 135,
                high: 231,
                falls: false,
                noise: false,
                round: false,
            }),
            ProbeSound::Sweep(SweepSound {
                low: 0,
                high: crate::calibration::SWEEP_LEAST,
                falls: true,
                noise: true,
                round: true,
            }),
        ] {
            let stages = ApoStages {
                probe: Some(ApoProbeArm {
                    id: 1,
                    generation: 2,
                    sound,
                    listening: Listening::Headphones,
                    step: 9,
                    volume_db: 0.0,
                }),
                ..ApoStages::default()
            };
            let back = decode_apo_blob(&encode_apo_blob(&blob(stages))).expect("decodes");
            assert_eq!(back.stages, stages, "{sound:?}");
        }
    }

    #[test]
    fn nothing_to_say_needs_no_extension() {
        let bytes = encode_apo_blob(&blob(ApoStages::default()));
        assert_eq!(bytes.len(), APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_0);
        assert_eq!(decode_apo_blob(&bytes).expect("decodes").minor, 0);
        let soft = ApoStages {
            soft_stop: true,
            ..ApoStages::default()
        };
        assert_eq!(encode_apo_blob(&blob(soft)).len(), 1160);
    }

    /// 1.3.0's effect is given the bytes 1.3.4 gave it until there is a tuning, and with one it
    /// plays all it knows: the tuning is behind what it reads.
    #[test]
    fn without_a_tuning_the_blob_is_that_of_1_2_and_with_one_its_start() {
        let mut plain = full();
        plain.calibration.tuning = None;
        plain.calibration.tuning_loudness_db = None;
        plain.calibration.compare_tuning = false;
        let before = encode_apo_blob(&blob(plain));
        assert_eq!((before.len(), before[6]), (1160, 2));
        assert_eq!(decode_apo_blob(&before).expect("decodes").stages, plain);

        let mut tuned = encode_apo_blob(&blob(full()));
        tuned[6..8].copy_from_slice(&2_u16.to_le_bytes());
        let mut read = decode_apo_blob(&tuned).expect("decodes").stages;
        assert_eq!(read.calibration.tuning, None, "not by a v1.2 writer's word");
        read.calibration.compare_tuning = false;
        assert_eq!(read, plain);
    }

    #[test]
    fn a_damaged_tuning_and_a_sweep_there_is_none_of_are_off_alone() {
        let tuning_at = APO_BLOB_STAGES_EXT_LEN;
        for (at, bytes) in [
            (tuning_at, [21, 0, 0, 0]),
            (tuning_at + 4, f32::NAN.to_le_bytes()),
            (tuning_at + 8, [3, 0, 0, 0]),
            (tuning_at + 12, 5.0_f32.to_le_bytes()),
            (tuning_at + 16, 25.0_f32.to_le_bytes()),
        ] {
            let read = damaged(at, bytes);
            assert_eq!(read.calibration.tuning, None, "at {at}");
            assert_eq!(read.calibration.profile, full().calibration.profile);
            assert_eq!(read.probe, full().probe);
        }
        let sweep = |low: u8, high: u8, how: u8, listening: u8| {
            let mut bytes = [0_u8; 32];
            bytes[4] = 1;
            bytes[12..18].copy_from_slice(&[9, low, high, listening, 0, how]);
            decode_probe(&bytes)
        };
        let known = sweep(135, 231, 0, 1).expect("known");
        assert_eq!(
            known.listening,
            Listening::Headphones,
            "always the quiet row"
        );
        for (low, high, how) in [(231, 135, 0), (100, 103, 0), (0, 241, 0), (0, 24, 8)] {
            assert_eq!(sweep(low, high, how, 0), None, "{low} {high} {how}");
        }
        assert_eq!(least_minor_for(known.sound), 3);
        assert_eq!(least_minor_for(ProbeSound::Front), 2);
    }

    #[test]
    fn a_loudness_that_cannot_be_is_left_out_and_the_tuning_plays() {
        let at = APO_BLOB_STAGES_EXT_LEN + 328;
        let whole = full().calibration;
        for (db, read) in [
            (0.0, Some(0.0)),
            (-60.0, Some(-60.0)),
            (f32::NAN, None),
            (f32::NEG_INFINITY, None),
            (0.1, None),
            (-61.0, None),
        ] {
            let calibration = damaged(at, db.to_le_bytes()).calibration;
            assert_eq!(calibration.tuning_loudness_db, read, "{db}");
            assert_eq!(calibration.tuning, whole.tuning, "{db}");
        }
        // Without a preview's flag, its own, or a tuning it is not read.
        let flags = |without: u32| {
            let blob = encode_apo_blob(&blob(full()));
            let at = APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_1;
            let flags = u32::from_le_bytes(blob[at..at + 4].try_into().unwrap());
            damaged(0, (flags & !without).to_le_bytes()).calibration
        };
        for without in [FLAG_PREVIEW, FLAG_TUNING_LOUDNESS] {
            let read = flags(without);
            assert_eq!((read.tuning_loudness_db, read.tuning), (None, whole.tuning));
        }
        let read = flags(FLAG_TUNING);
        assert_eq!((read.tuning_loudness_db, read.tuning), (None, None));
        let mut silent = full();
        silent.calibration.tuning_loudness_db = None;
        let back = decode_apo_blob(&encode_apo_blob(&blob(silent))).expect("decodes");
        assert_eq!(back.stages, silent);
    }

    #[test]
    fn a_reader_of_an_older_minor_plays_the_presets_as_before() {
        // What 1.2's effect does with the bytes: it reads the v1.0 body, the reverb slot at its old
        // place only for a custom reverb, and nothing behind them. Here: the same bytes under the
        // older minor's number.
        let mut bytes = encode_apo_blob(&blob(full()));
        bytes[6..8].copy_from_slice(&1_u16.to_le_bytes());
        let old = decode_apo_blob(&bytes).expect("decodes");
        assert!(old.engaged);
        assert!(old.stages.is_empty());
        assert_eq!(old.params, blob(full()).params);
    }

    #[test]
    fn a_later_minor_s_tail_is_ignored_and_a_short_extension_plays_nothing_of_its_own() {
        let mut bytes = encode_apo_blob(&blob(full()));
        bytes.extend_from_slice(&[0xAB; 40]);
        bytes[6..8].copy_from_slice(&4_u16.to_le_bytes());
        let len = (bytes.len() - APO_BLOB_HEADER_LEN) as u32;
        bytes[8..12].copy_from_slice(&len.to_le_bytes());
        assert_eq!(decode_apo_blob(&bytes).expect("decodes").stages, full());

        let cut = |len: usize| {
            let mut short = encode_apo_blob(&blob(full()));
            short.truncate(len);
            let len = (short.len() - APO_BLOB_HEADER_LEN) as u32;
            short[8..12].copy_from_slice(&len.to_le_bytes());
            decode_apo_blob(&short).expect("the presets are whole")
        };
        // Short of the tuning alone: everything else plays.
        let mut untuned = full();
        untuned.calibration.tuning = None;
        untuned.calibration.tuning_loudness_db = None;
        assert_eq!(cut(APO_BLOB_LARGEST_LEN - 1).stages, untuned);
        let read = cut(1159);
        assert!(read.stages.is_empty());
        assert_eq!(read.params, blob(full()).params);
    }

    /// The blob of [`full`] with the four bytes at `at` of the extension replaced.
    fn damaged(at: usize, bytes: [u8; 4]) -> ApoStages {
        let mut blob = encode_apo_blob(&blob(full()));
        let at = APO_BLOB_HEADER_LEN + APO_BLOB_BODY_LEN_V1_1 + at;
        blob[at..at + 4].copy_from_slice(&bytes);
        decode_apo_blob(&blob).expect("still a blob").stages
    }

    #[test]
    fn a_damaged_part_is_off_and_the_others_play() {
        let nan = f32::NAN.to_le_bytes();
        let whole = full();

        // The profile: the preamp, a filter's kind, frequency, gain and Q, and the count.
        for (at, bytes) in [
            (8, 21.0_f32.to_le_bytes()),
            (8, nan),
            (12, [3, 0, 0, 0]),
            (16, 5.0_f32.to_le_bytes()),
            (20, 25.0_f32.to_le_bytes()),
            (24, 0.0_f32.to_le_bytes()),
            (24, nan),
            (4, [21, 0, 0, 0]),
            (4, [255, 0, 0, 0]),
        ] {
            let read = damaged(at, bytes);
            assert_eq!(read.calibration.profile, None, "at {at}");
            assert_eq!(read.calibration.speakers, whole.calibration.speakers);
            assert_eq!(read.calibration.room, whole.calibration.room);
        }
        // The speakers: a boost, the front pair below its own range, the others below theirs.
        for (at, value) in [(336, 0.5), (340, -6.5), (348, -12.5), (336, f32::NAN)] {
            let read = damaged(at, value.to_le_bytes());
            assert_eq!(read.calibration.speakers, None, "at {at}");
            assert_eq!(read.calibration.profile, whole.calibration.profile);
        }
        for value in [-0.1, 20.5, f32::INFINITY, f32::NAN] {
            let read = damaged(396, value.to_le_bytes());
            assert_eq!(read.calibration.timing, None, "{value}");
        }
        // The room: a boost, a frequency out of the bass, too many cuts.
        for (at, bytes) in [
            (448, 1.0_f32.to_le_bytes()),
            (444, 500.0_f32.to_le_bytes()),
            (440, [7, 0, 0, 0]),
        ] {
            let read = damaged(at, bytes);
            assert_eq!(read.calibration.room, None, "at {at}");
            assert_eq!(read.calibration.timing, whole.calibration.timing);
        }
        // The hearing check: a cut, a gain too high, on either side. Only it is off.
        for (at, value) in [
            (548, -0.5),
            (572, 6.5),
            (576, f32::NAN),
            (600, f32::INFINITY),
        ] {
            let read = damaged(at, value.to_le_bytes());
            assert_eq!(read.calibration.hearing, None, "at {at}");
            assert_eq!(read.calibration.response, whole.calibration.response);
            assert_eq!(read.calibration.profile, whole.calibration.profile);
            assert_eq!(read.probe, whole.probe);
        }
        // The full-range response: too many filters on a side, a frequency in the bass, a gain too
        // high, a Q too narrow, in the first place of a side and in the last.
        for (at, bytes) in [
            (604, [7, 0, 0, 0]),
            (680, [255, 0, 0, 0]),
            (608, 349.0_f32.to_le_bytes()),
            (612, 3.5_f32.to_le_bytes()),
            (616, 2.5_f32.to_le_bytes()),
            (676, nan),
            (740, (-6.5_f32).to_le_bytes()),
        ] {
            let read = damaged(at, bytes);
            assert_eq!(read.calibration.response, None, "at {at}");
            assert_eq!(read.calibration.hearing, whole.calibration.hearing);
            assert_eq!(read.calibration.room, whole.calibration.room);
        }
        // The test sound: no such sound, an order that is neither, no such position, no channel.
        assert_eq!(damaged(528, [9, 0, 0, 1]).probe, None);
        // A tone: no such frequency, turned down further than there is, no such ear. The sound's
        // bytes here say "speakers" and step 3, and its first position byte is 2.
        assert_eq!(damaged(528, [6, 7, 0, 1]).probe, None);
        assert_eq!(damaged(528, [6, 0, 71, 1]).probe, None);
        assert_eq!(damaged(528, [6, 0, 254, 1]).probe, None);
        let tone = damaged(528, [6, 1, 30, 1]).probe.expect("a tone");
        assert_eq!(
            (tone.sound, tone.listening),
            (
                ProbeSound::Tone {
                    ear: Ear::Right,
                    hz: 1,
                    down: 30
                },
                Listening::Headphones
            ),
            "always the headphones' row"
        );
        assert_eq!(damaged(528, [3, 0, 2, 1]).probe, None);
        assert_eq!(damaged(532, [3, 1, 0, 14]).probe, None);
        assert_eq!(damaged(532, [3, 0, 0, 0]).probe, None);
        assert_eq!(
            damaged(528, [2, 0, 0, 7]).probe.map(|arm| arm.listening),
            Some(Listening::Headphones),
            "an unknown listener is the quiet one"
        );
        for (volume, read) in [(6.0, 0.0), (f32::NAN, 0.0), (-500.0, -100.0), (-3.0, -3.0)] {
            assert_eq!(
                damaged(536, volume.to_le_bytes())
                    .probe
                    .map(|arm| arm.volume_db),
                Some(read)
            );
        }
    }

    #[test]
    fn hostile_bytes_never_panic() {
        let whole = encode_apo_blob(&blob(full()));
        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        for _ in 0..20_000 {
            let mut bytes = whole.clone();
            for _ in 0..8 {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                let at = 16 + (seed as usize >> 8) % (bytes.len() - 16);
                bytes[at] = seed as u8;
            }
            if let Some(read) = decode_apo_blob(&bytes) {
                if let Some(profile) = read.stages.calibration.profile {
                    assert!(profile.filters().iter().all(ProfileFilter::is_valid));
                }
                if let Some(room) = read.stages.calibration.room {
                    assert!(room.cuts().iter().all(RoomCut::is_valid));
                }
                if let Some(hearing) = read.stages.calibration.hearing {
                    assert_eq!(
                        HearingSpec::new(hearing.left_db, hearing.right_db),
                        Some(hearing)
                    );
                }
                if let Some(response) = read.stages.calibration.response {
                    let mut both = response.left().iter().chain(response.right());
                    assert!(both.all(ResponseFilter::is_valid));
                }
                if let Some(arm) = read.stages.probe
                    && let ProbeSound::Tone { hz, down, .. } = arm.sound
                {
                    assert!(tone_is_known(hz, down));
                    assert_eq!(arm.listening, Listening::Headphones);
                }
            }
        }
    }

    #[test]
    fn a_test_sound_starts_only_while_it_is_fresh_and_in_the_effect_it_was_asked_of() {
        let second = TICKS_PER_SECOND;
        let arm = ApoProbeArm {
            id: 100 * second,
            generation: 1,
            sound: ProbeSound::Front,
            listening: Listening::Headphones,
            step: 0,
            volume_db: 0.0,
        };
        assert!(arm.may_start(100 * second, 50 * second));
        assert!(arm.may_start(103 * second, 100 * second));
        assert!(!arm.may_start(103 * second + 1, 50 * second), "too old");
        assert!(!arm.may_start(100 * second - 1, 50 * second), "future");
        assert!(
            !arm.may_start(101 * second, 100 * second + 1),
            "the effect came up after it"
        );
        assert!(!ApoProbeArm { id: 0, ..arm }.may_start(0, 0));
    }

    #[test]
    fn the_power_off_plays_nothing_whatever_the_stages_hold() {
        let mut blob = blob(full());
        assert!(blob.engaged && blob.wants_processing());
        blob.params.power = false;
        assert!(!blob.wants_processing());
    }

    #[test]
    fn the_report_s_forty_bytes_are_fixed() {
        let status = ApoProbeStatus {
            pid: 0x0102,
            lock_serial: 3,
            id: 0x0102_0304_0506_0708,
            generation: 9,
            phase: ProbePhase::Ended,
            slider_limits: true,
            written_at: 11,
        };
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"CFXP");
        for word in [1_u32, 0x0102, 3] {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        bytes.extend_from_slice(&0x0102_0304_0506_0708_u64.to_le_bytes());
        bytes.extend_from_slice(&9_u32.to_le_bytes());
        bytes.extend_from_slice(&0x103_u32.to_le_bytes());
        bytes.extend_from_slice(&11_u64.to_le_bytes());
        assert_eq!(encode_apo_probe(&status).as_slice(), bytes);
        assert_eq!(decode_apo_probe(&bytes), Some(status));
        for phase in [
            ProbePhase::Idle,
            ProbePhase::Waiting,
            ProbePhase::Playing,
            ProbePhase::Dropped,
            ProbePhase::Muted,
        ] {
            let status = ApoProbeStatus { phase, ..status };
            assert_eq!(decode_apo_probe(&encode_apo_probe(&status)), Some(status));
        }
        assert_eq!(decode_apo_probe(&bytes[..39]), None);
        let mut wrong = bytes.clone();
        wrong[28] = 6;
        assert_eq!(decode_apo_probe(&wrong), None, "no such phase");
        wrong = bytes;
        wrong[4] = 2;
        assert_eq!(decode_apo_probe(&wrong), None, "another schema");
    }
}
