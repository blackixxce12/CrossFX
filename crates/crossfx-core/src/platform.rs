//! What the platform this build is for has, decided once, at compile time.
//!
//! CrossFX on Linux sits on PipeWire and WirePlumber, serves D-Bus, and leaves its global
//! shortcuts to the compositor; the same code built for Windows is a WASAPI application with none
//! of those, beside the original FxSound by FxSound LLC. What the interface offers follows from
//! that, and is asked of [`PLATFORM`] rather than of a `cfg` at each control: a pane, a checkbox
//! or a line that one platform lacks names the field it depends on here, so that what Windows does
//! not have is decided in one place and can be read in one place. Linux is described as it was
//! before CrossFX had a Windows build, so nothing there changes.
//!
//! [`Platform::LINUX`] and [`Platform::WINDOWS`] are both ordinary values on both platforms: a
//! test can draw the other platform's interface without building for it.

/// One platform's description.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Platform {
    /// The D-Bus service, its methods and its properties, which "Always kept" names.
    pub dbus: bool,
    /// An echo canceller can stand in front of the voice chain — PipeWire's
    /// (`module-echo-cancel`) on Linux, WebRTC's AEC3 in the microphone lane on Windows: Settings ▸
    /// Microphone ▸ "Echo cancellation" and the line under it, with "Calibrate microphone…" under
    /// them.
    pub echo_cancel: bool,
    /// The microphone is an ordinary part of CrossFX, shown as the speakers' lane is. Where it is
    /// not, it waits behind Settings ▸ Experimental ▸ "Microphone processing"
    /// ([`crate::Settings::windows_microphone`]), which is drawn only there. Both platforms since
    /// 1.1.0, when Windows got its echo canceller (the owner's decision, 2026-11-22); in 1.0
    /// Windows was the one without.
    pub microphone_by_default: bool,
    /// 1.0 on this platform kept the microphone behind Settings ▸ Experimental ▸ "Microphone
    /// processing" ([`crate::Settings::windows_microphone`]): Windows. 1.1 decides nothing by that
    /// key — whether the microphone lane comes up is `input_enabled`'s alone, as on Linux (the
    /// owner's answer of 2026-11-23, «Включать сразу») — but still sets it when the user switches
    /// the microphone on ([`crate::Settings::set_lane_enabled`]), so that going back to 1.0 shows
    /// the microphone the user chose in 1.1 instead of hiding a lane they had switched on. Linux
    /// never had the switch and never writes the key.
    pub microphone_switch_in_1_0: bool,
    /// Echo cancellation is on until the user switches it off ([`crate::Settings::echo_cancel`],
    /// [`crate::Settings::echo_cancel_chosen`]). Windows, where the canceller is what makes the
    /// microphone an ordinary feature (the owner's decision, 2026-11-22); on Linux it stays the
    /// user's to tick, as before.
    pub echo_cancel_by_default: bool,
    /// The user can pick the device the echo canceller takes its far end from: Settings ▸
    /// Microphone ▸ "Echo reference" ([`crate::Settings::echo_reference`]). Windows, where the far
    /// end is a loopback of the device the user hears; on Linux PipeWire's canceller takes the
    /// monitor of the device the output lane plays to.
    pub echo_reference: bool,
    /// WirePlumber, and CrossFX's hook in it: Settings ▸ Experimental ▸ "Smooth moves in
    /// WirePlumber", the lines under it and "Restart WirePlumber".
    pub wireplumber: bool,
    /// Presets for applications: Settings ▸ Applications. On Linux an application with a preset
    /// of its own gets a route of its own (`docs/0.4.0-apps.md`); on Windows, since 1.2, the one
    /// preset in force follows the application in charge (item 3.6, design S, "one at a time").
    /// What the interface says when either works differs in [`Self::app_presets_at_once`] and
    /// [`Self::app_input_presets`].
    pub app_presets: bool,
    /// Several application presets work at once, each on its own route, and an application's
    /// preset affects only that application: Linux. Windows has one preset at a time, and an
    /// application's preset applies to everything CrossFX processes (W1).
    pub app_presets_at_once: bool,
    /// Applications that record can have presets of their own: Linux. Windows has no rules for
    /// the microphone lane (`--app-input-preset` is refused there); an input rule already in
    /// `apps.toml` is kept and never used.
    pub app_input_presets: bool,
    /// Global shortcuts belong to the desktop: its `GlobalShortcuts` portal asks the user for the
    /// keys, or, where there is none, the compositor's configuration binds CrossFX's commands
    /// (the table, with its note and the link to the example). Windows registers the chords the
    /// user records in Settings ▸ General itself ([`crate::hotkeys`]).
    pub compositor_shortcuts: bool,
    /// The sound mode is the user's to choose: Settings ▸ Experimental ▸ «Режим звука» / "Audio
    /// mode", with its four entries (APO, virtual cable, the FxSound driver installed by CrossFX or
    /// separately) and "Choose automatically" ([`crate::Settings::audio_mode`], item 3.5).
    /// Windows, where CrossFX can reach what applications play in more than one way; on Linux
    /// PipeWire gives every stream to CrossFX directly and the key is kept and ignored.
    pub audio_modes: bool,
    /// Windows' spatial sound, the effects of the devices and Voice Clarity can be read and told of:
    /// "Device effects…" in Settings ▸ Audio, its dialog and its notices ([`crate::enhancers`]).
    /// Windows only.
    pub device_effects: bool,
    /// "Your PC's sound along with the microphone" under Settings ▸ Microphone: mixes what the
    /// PC's programs play into the processed microphone, leaving out programs that record sound.
    /// Windows only.
    pub pc_sound_mic: bool,
}

impl Platform {
    /// CrossFX on Linux.
    pub const LINUX: Self = Self {
        dbus: true,
        echo_cancel: true,
        microphone_by_default: true,
        microphone_switch_in_1_0: false,
        echo_cancel_by_default: false,
        echo_reference: false,
        wireplumber: true,
        app_presets: true,
        app_presets_at_once: true,
        app_input_presets: true,
        compositor_shortcuts: true,
        audio_modes: false,
        device_effects: false,
        pc_sound_mic: false,
    };

    /// CrossFX on Windows: none of the Linux plumbing, and an echo canceller of its own in the
    /// microphone lane.
    pub const WINDOWS: Self = Self {
        dbus: false,
        echo_cancel: true,
        microphone_by_default: true,
        microphone_switch_in_1_0: true,
        echo_cancel_by_default: true,
        echo_reference: true,
        wireplumber: false,
        app_presets: true,
        app_presets_at_once: false,
        app_input_presets: false,
        compositor_shortcuts: false,
        audio_modes: true,
        device_effects: true,
        pc_sound_mic: true,
    };
}

/// The platform this build is for.
pub const PLATFORM: Platform = if cfg!(windows) {
    Platform::WINDOWS
} else {
    Platform::LINUX
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_build_is_described_by_its_own_platform() {
        if cfg!(windows) {
            assert_eq!(PLATFORM, Platform::WINDOWS);
        } else {
            assert_eq!(PLATFORM, Platform::LINUX);
        }
    }

    #[test]
    fn linux_has_all_of_its_plumbing_and_windows_none_of_it() {
        let Platform {
            dbus,
            echo_cancel,
            microphone_by_default,
            microphone_switch_in_1_0,
            echo_cancel_by_default,
            echo_reference,
            wireplumber,
            app_presets,
            app_presets_at_once,
            app_input_presets,
            compositor_shortcuts,
            audio_modes,
            device_effects,
            pc_sound_mic,
        } = Platform::LINUX;
        assert!(dbus && echo_cancel && wireplumber && app_presets && compositor_shortcuts);
        assert!(app_presets_at_once && app_input_presets);
        assert!(
            !audio_modes && !device_effects && !pc_sound_mic,
            "PipeWire gives CrossFX every stream: no sound modes"
        );
        // Linux as it was: the microphone shown, echo cancellation the user's to tick, the far end
        // the output lane's.
        assert!(microphone_by_default);
        assert!(!(microphone_switch_in_1_0 || echo_cancel_by_default || echo_reference));

        let Platform {
            dbus,
            echo_cancel,
            microphone_by_default,
            microphone_switch_in_1_0,
            echo_cancel_by_default,
            echo_reference,
            wireplumber,
            app_presets,
            app_presets_at_once,
            app_input_presets,
            compositor_shortcuts,
            audio_modes,
            device_effects,
            pc_sound_mic,
        } = Platform::WINDOWS;
        assert!(!(dbus || wireplumber || compositor_shortcuts));
        // 1.2: presets by application on Windows too — one at a time, playback only.
        assert!(app_presets && !app_presets_at_once && !app_input_presets);
        assert!(audio_modes, "the sound-mode selector (item 3.5)");
        assert!(device_effects);
        assert!(pc_sound_mic);
        // Windows' own echo canceller (1.1.0), and with it the microphone as an ordinary feature,
        // whose lane input_enabled alone brings up; 1.0 kept it behind a switch, whose key 1.1 still
        // records for a downgrade.
        assert!(echo_cancel && microphone_by_default && echo_reference);
        assert!(microphone_switch_in_1_0 && echo_cancel_by_default);
    }
}
