//! The real device the output lane plays to, watched for being muted or at 0 %.
//!
//! What decides is [`crossfx_core::silent_output::Watch`]; here is what it is fed with. The device's
//! volume control is registered on the control thread as the lane's stream starts, and dropped there
//! with it, so that it follows every change of the lane's target: nothing is polled. The loudest
//! sample the stream wrote comes through one atomic ([`StreamShared::take_peak`]), read on the
//! engine's beat. A device with no volume control, or one that will not say, is unknown, and nothing
//! is said of it. Nothing here writes a volume or a mute.
//!
//! [`crossfx_core::quiet_output::Watch`] is fed with the same, for a device whose own level is low;
//! what the user may have done about that is in [`super::levelling`].
//!
//! [`StreamShared::take_peak`]: super::stream::StreamShared::take_peak

use std::time::Instant;

use crossfx_core::DeviceDirection;
use crossfx_core::messages::AudioToUi;
use crossfx_core::quiet_output::{FULL_WITHIN, Standing};
use crossfx_core::silent_output::{RealOutput, Watch};

use super::{Engine, System, VolumeWatch};

/// The real device of the output lane's running stream.
pub(super) struct RealDevice {
    id: String,
    label: String,
    volume: Option<Box<dyn VolumeWatch>>,
    /// CrossFX cannot level it ([`super::levelling`], "Bluetooth").
    by_hand: bool,
    watch: Watch,
}

impl RealDevice {
    pub(super) fn is(&self, id: &str) -> bool {
        self.id == id
    }

    fn room(&self) -> Option<f32> {
        let room = self.volume.as_ref().and_then(|volume| volume.room());
        room.filter(|room| room.is_finite())
    }

    fn standing(&self) -> Standing {
        Standing::of(self.watch.levels(), self.room())
    }
}

impl<S: System> Engine<S> {
    /// The output lane's stream has started to the real endpoint `id`. A virtual device picked as
    /// the lane's target is not watched: its sound goes on from there, and its level is somebody
    /// else's to set.
    pub(super) fn watch_real_output(&mut self, id: &str, now: Instant) {
        self.leave_real_output();
        let left = self.silenced_by_somebody.take();
        if !self
            .endpoints
            .iter()
            .any(|endpoint| endpoint.id == id && endpoint.virtual_kind().is_none())
        {
            return;
        }
        let volume = self.system.watch_real_volume(id);
        let real = volume.as_ref().and_then(|volume| volume.levels());
        let virtual_device = self.virtual_levels();
        let real = RealDevice {
            id: id.to_owned(),
            label: self.label_of(id),
            watch: Watch::new(now, real, virtual_device, left.as_deref() == Some(id)),
            by_hand: self.is_bluetooth(id) && volume.as_ref().is_some_and(|volume| volume.own()),
            volume,
        };
        let standing = self.standing(&real);
        self.quiet_output.lane(now, id, standing, virtual_device);
        self.real_output = Some(real);
    }

    /// The stream of `direction`'s lane is no more.
    pub(super) fn forget_real_output(&mut self, direction: DeviceDirection) {
        if direction == DeviceDirection::Output {
            self.leave_real_output();
        }
    }

    /// A device somebody silenced while the lane played there is remembered until the lane's next
    /// stream: started anew on the same device, the lane did not find it so.
    fn leave_real_output(&mut self) {
        if let Some(real) = self.real_output.take() {
            self.silenced_by_somebody = real.watch.silenced_by_somebody().then_some(real.id);
        }
    }

    pub(super) fn real_levels_changed(&mut self, now: Instant) {
        self.real_device_moved();
        if let Some(real) = self.real_output.as_mut() {
            let levels = real.volume.as_ref().and_then(|volume| volume.levels());
            real.watch.real(now, levels);
        }
        if let Some(real) = self.real_output.as_ref() {
            let standing = self.standing(real);
            self.quiet_output.real(now, standing);
        }
    }

    /// A levelled device the lane makes up for is not low: what is heard is what the slider says.
    fn standing(&self, real: &RealDevice) -> Standing {
        if self.lane_makes_up() {
            Standing::Enough
        } else {
            real.standing()
        }
    }

    pub(super) fn virtual_levels_changed(&mut self, now: Instant) {
        let levels = self.virtual_levels();
        if let Some(real) = self.real_output.as_mut() {
            real.watch.virtual_device(now, levels);
            self.quiet_output.virtual_device(levels);
        }
    }

    fn virtual_levels(&self) -> Option<crossfx_core::silent_output::Levels> {
        let volume = self.lanes.output.volume.as_ref();
        volume.and_then(|volume| volume.levels())
    }

    /// The engine's beat: what the lane wrote since the last one.
    pub(super) fn listen_to_real_output(&mut self, now: Instant) {
        if let (Some(real), Some(stream)) =
            (self.real_output.as_mut(), self.lanes.output.stream.as_ref())
        {
            let peak = stream.shared().take_peak();
            self.lane_gain.heard(peak);
            real.watch.beat(now, peak);
            self.quiet_output.beat(now, peak);
        }
    }

    fn lane_is_bypassed(&self) -> bool {
        let stream = self.lanes.output.stream.as_ref();
        stream.is_some_and(|stream| {
            self.defaults.get(DeviceDirection::Output).main()
                != Some(stream.plan().capture.as_str())
        })
    }

    /// [`AudioToUi::RealOutput`], when it reads otherwise than the GUI was last told.
    pub(super) fn publish_real_output(&mut self) {
        let now = self.real_output.as_ref().map(|real| RealOutput {
            device: real.id.clone(),
            label: real.label.clone(),
            levels: real.watch.levels(),
            silence: real.watch.silence(),
            audible: real.watch.audible(),
            quiet: crossfx_core::quiet_output::Quiet {
                by_hand: real.by_hand,
                kept: self.is_levelled(&real.id),
                room: real.room().map(|room| room > FULL_WITHIN),
                bypassed: self.lane_is_bypassed(),
                ..self.quiet_output.quiet()
            },
        });
        if now == self.real_output_told {
            return;
        }
        if let Some((real, silence)) = now
            .as_ref()
            .and_then(|real| Some((real, real.silence?)))
            .filter(|(_, silence)| {
                self.real_output_told
                    .as_ref()
                    .and_then(|told| told.silence)
                    .is_none_or(|told| told.why != silence.why)
            })
        {
            log::info!(
                "output lane: sound plays to {}, which is silent in Windows ({:?})",
                real.label,
                silence.why
            );
        }
        self.real_output_told.clone_from(&now);
        self.notify(AudioToUi::RealOutput(now));
    }
}
