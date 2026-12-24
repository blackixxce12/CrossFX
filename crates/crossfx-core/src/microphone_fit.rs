//! Which microphones CrossFX's effect can be used on, and what stands in its way on the others.
//!
//! The engine looks at every connected microphone, not only at the selected one: a user whose
//! microphone cannot have the effect is to be told which of the others can. This is a first look,
//! read without rights of an administrator; what the user can agree to in detail is the elevated
//! helper's word ([`crate::apo_offers`]).

/// What stands between CrossFX's effect and one microphone.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MicrophoneObstacle {
    /// Windows' "audio enhancements" are off: no effect runs there. The user can agree to turn
    /// them on.
    EnhancementsOff,
    /// The maker's own effects are there. The user can agree how CrossFX's runs with them.
    VendorEffects,
    /// An effect pack of Windows, chosen in Windows' settings.
    EffectPack,
    /// Windows' format for the microphone is outside what the effect accepts, or says nothing.
    DeviceFormat,
    /// It is no real device: a virtual cable, another program's microphone.
    Virtual,
    /// Windows shows it and the headset's sound as one Bluetooth device.
    CombinedBluetooth,
    /// Its driver does not work.
    DriverNotWorking,
    /// Windows keeps no effect settings for it, so there is no place for an effect.
    NoEffectSettings,
    /// Its effect settings could not be read, or make no sense.
    Unreadable,
    /// It is a real device on a bus — as Windows names it — where nothing says that Windows runs
    /// another program's effect: the new laptops' `SOUNDWIRE` and AMD's `ACP` among them. The
    /// name is empty where Windows gives none.
    Bus(String),
}

impl MicrophoneObstacle {
    /// Whether the user can agree to what it takes: the effect then works all the same.
    #[must_use]
    pub const fn needs_consent(&self) -> bool {
        matches!(self, Self::EnhancementsOff | Self::VendorEffects)
    }

    /// The obstacle of a microphone on the bus Windows calls `enumerator`, which is none of
    /// [`crate::apo::HARDWARE_ENUMERATORS`]. `ROOT` and `SWD` are where software devices are.
    #[must_use]
    pub fn of_bus(enumerator: &str) -> Self {
        let bus = enumerator.trim();
        if ["ROOT", "SWD"]
            .iter()
            .any(|software| software.eq_ignore_ascii_case(bus))
        {
            Self::Virtual
        } else {
            Self::Bus(bus.to_owned())
        }
    }
}

/// One connected microphone and what stands in the effect's way on it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MicrophoneFit {
    /// Its endpoint id, as the device list names it.
    pub endpoint: String,
    /// Its name as Windows shows it.
    pub name: String,
    /// Why the effect cannot be used on it as things are; `None`: it can, or runs already.
    pub obstacle: Option<MicrophoneObstacle>,
}

impl MicrophoneFit {
    /// Whether the effect cannot be used on it, whatever the user agrees to in CrossFX.
    #[must_use]
    pub fn unfit(&self) -> bool {
        self.obstacle
            .as_ref()
            .is_some_and(|obstacle| !obstacle.needs_consent())
    }
}

/// The microphones the effect can be used on besides `selected`: those that need nothing first,
/// then those that need the user's consent, each in the order given.
#[must_use]
pub fn alternatives<'a>(
    microphones: &'a [MicrophoneFit],
    selected: Option<&str>,
) -> Vec<&'a MicrophoneFit> {
    let mut fit: Vec<&MicrophoneFit> = microphones
        .iter()
        .filter(|microphone| !microphone.unfit() && Some(microphone.endpoint.as_str()) != selected)
        .collect();
    fit.sort_by_key(|microphone| microphone.obstacle.is_some());
    fit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn microphone(id: &str, obstacle: Option<MicrophoneObstacle>) -> MicrophoneFit {
        MicrophoneFit {
            endpoint: id.to_owned(),
            name: format!("Microphone {id}"),
            obstacle,
        }
    }

    #[test]
    fn a_software_device_is_virtual_and_an_unknown_bus_keeps_its_name() {
        for bus in ["ROOT", " root ", "SWD"] {
            assert_eq!(
                MicrophoneObstacle::of_bus(bus),
                MicrophoneObstacle::Virtual,
                "{bus}"
            );
        }
        for bus in ["SOUNDWIRE", "ACP", "BTHLEDEVICE", ""] {
            assert_eq!(
                MicrophoneObstacle::of_bus(bus),
                MicrophoneObstacle::Bus(bus.to_owned()),
                "{bus}"
            );
        }
    }

    #[test]
    fn only_what_the_user_can_agree_to_is_no_refusal() {
        assert!(!microphone("a", None).unfit());
        assert!(!microphone("a", Some(MicrophoneObstacle::EnhancementsOff)).unfit());
        assert!(!microphone("a", Some(MicrophoneObstacle::VendorEffects)).unfit());
        for obstacle in [
            MicrophoneObstacle::EffectPack,
            MicrophoneObstacle::DeviceFormat,
            MicrophoneObstacle::Virtual,
            MicrophoneObstacle::CombinedBluetooth,
            MicrophoneObstacle::DriverNotWorking,
            MicrophoneObstacle::NoEffectSettings,
            MicrophoneObstacle::Unreadable,
            MicrophoneObstacle::Bus("SOUNDWIRE".to_owned()),
        ] {
            assert!(
                microphone("a", Some(obstacle.clone())).unfit(),
                "{obstacle:?}"
            );
        }
    }

    #[test]
    fn the_ready_microphones_are_offered_before_those_that_need_a_consent() {
        let all = [
            microphone("asks", Some(MicrophoneObstacle::VendorEffects)),
            microphone("virtual", Some(MicrophoneObstacle::Virtual)),
            microphone("ready", None),
            microphone("selected", None),
        ];
        let ids = |selected: Option<&str>| {
            alternatives(&all, selected)
                .into_iter()
                .map(|microphone| microphone.endpoint.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(Some("selected")), ["ready", "asks"]);
        assert_eq!(ids(None), ["ready", "selected", "asks"]);
        assert!(alternatives(&all[1..2], None).is_empty());
    }
}
