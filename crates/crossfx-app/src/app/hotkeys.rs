//! The controller's side of the global keyboard shortcuts: [`crate::hotkeys`] on Windows, the
//! desktop's portal (`crate::portal`) on Linux, one block in Settings ▸ General for both.

use crossfx_core::HotkeyCommand;
use crossfx_ui::dialogs::settings::HotkeyPane;

use super::App;
use crate::hotkeys::Shortcuts;
use crate::wake::Waker;

/// What the controller keeps for the shortcuts. Nothing until [`App::serve_hotkeys`], which only
/// the running program calls.
#[derive(Default)]
pub(super) struct HotkeyLink {
    /// Windows: the chords.
    shortcuts: Option<Shortcuts>,
    /// Windows: the presses, from the thread that holds the chords.
    #[cfg(windows)]
    pressed: Option<crossbeam_channel::Receiver<HotkeyCommand>>,
    #[cfg(target_os = "linux")]
    desktop: Desktop,
}

/// What is known of the desktop's portal.
#[cfg(target_os = "linux")]
#[derive(Default)]
struct Desktop {
    /// `None` until the program serves the shortcuts: no test speaks to the session's portal.
    waker: Option<Waker>,
    portal: Option<crate::portal::Portal>,
    /// What it says.
    events: Option<crossbeam_channel::Receiver<crate::portal::PortalEvent>>,
    available: bool,
    asking: bool,
    failed: bool,
    triggers: [Option<String>; HotkeyCommand::COUNT],
}

impl App {
    /// Register the shortcuts the settings have. A press wakes the GUI thread
    /// ([`App::take_hotkeys`]).
    #[cfg(windows)]
    pub fn serve_hotkeys(&mut self, waker: &Waker) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let system = crate::win::hotkeys::SystemHotkeys::start(crate::wake::WakingSender::new(
            tx,
            waker.clone(),
        ));
        self.hotkeys.pressed = Some(rx);
        self.serve_hotkeys_with(Box::new(system));
    }

    /// Ask the desktop for the shortcuts when the user set them up before. A press wakes the GUI
    /// thread ([`App::take_hotkeys`]).
    #[cfg(target_os = "linux")]
    pub fn serve_hotkeys(&mut self, waker: &Waker) {
        self.hotkeys.desktop.waker = Some(waker.clone());
        if self.settings.hotkeys.portal {
            self.set_up_hotkeys();
        }
    }

    /// Register the settings' chords with `registrar`.
    #[cfg(any(windows, test))]
    pub(crate) fn serve_hotkeys_with(&mut self, registrar: Box<dyn crate::hotkeys::Registrar>) {
        self.hotkeys.shortcuts = Some(Shortcuts::new(registrar, &self.settings.hotkeys));
    }

    /// [`App::serve_hotkeys`] with nobody to register with and no key ever pressed: for the
    /// window's tests, which are in another crate.
    #[cfg(windows)]
    #[doc(hidden)]
    pub fn serve_no_hotkeys_for_tests(&mut self) {
        self.serve_hotkeys_with(Box::new(Nobody));
    }

    /// The row that records now: for the window's tests.
    #[doc(hidden)]
    #[must_use]
    pub fn recording_hotkey(&self) -> Option<HotkeyCommand> {
        self.hotkeys.shortcuts.as_ref()?.recording()
    }

    /// Let go of every shortcut: the program is going.
    pub fn stop_hotkeys(&mut self) {
        self.hotkeys = HotkeyLink::default();
    }

    /// The shortcuts pressed since the last call.
    #[cfg(windows)]
    pub fn take_hotkeys(&mut self) -> Vec<HotkeyCommand> {
        self.hotkeys
            .pressed
            .as_ref()
            .map_or_else(Vec::new, |pressed| pressed.try_iter().collect())
    }

    /// The shortcuts pressed since the last call; whatever else the portal said is taken in.
    #[cfg(target_os = "linux")]
    pub fn take_hotkeys(&mut self) -> Vec<HotkeyCommand> {
        let events: Vec<_> = self
            .hotkeys
            .desktop
            .events
            .as_ref()
            .map_or_else(Vec::new, |events| events.try_iter().collect());
        events
            .into_iter()
            .filter_map(|event| self.portal_said(event))
            .collect()
    }

    /// Take in what the portal said; the command, when a shortcut was pressed.
    #[cfg(target_os = "linux")]
    fn portal_said(&mut self, event: crate::portal::PortalEvent) -> Option<HotkeyCommand> {
        use crate::portal::PortalEvent;
        let desktop = &mut self.hotkeys.desktop;
        match event {
            PortalEvent::Activated(command) => return Some(command),
            PortalEvent::Available(available) => {
                desktop.available = available;
                desktop.asking &= available;
            }
            PortalEvent::Bound(keys) => {
                desktop.asking = false;
                desktop.failed = false;
                desktop.triggers = Default::default();
                for (command, text) in keys {
                    desktop.triggers[command as usize] = Some(text);
                }
                self.remember_the_portal(true);
            }
            PortalEvent::Cancelled => {
                desktop.asking = false;
                // Turned down with nothing set up: the next start does not ask again.
                if desktop.triggers.iter().all(Option::is_none) {
                    self.remember_the_portal(false);
                }
            }
            PortalEvent::Failed => {
                desktop.asking = false;
                desktop.failed = true;
            }
            PortalEvent::Closed => {
                desktop.asking = false;
                desktop.triggers = Default::default();
            }
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn remember_the_portal(&mut self, set_up: bool) {
        if self.settings.hotkeys.portal != set_up {
            self.settings.hotkeys.portal = set_up;
            self.persist_settings();
        }
    }

    /// Look for the portal, unless it was found or is being looked for already.
    #[cfg(target_os = "linux")]
    fn find_the_portal(&mut self) {
        let desktop = &mut self.hotkeys.desktop;
        let Some(waker) = &desktop.waker else { return };
        if desktop
            .portal
            .as_ref()
            .is_none_or(crate::portal::Portal::ended)
        {
            let (tx, rx) = crossbeam_channel::unbounded();
            let events = crate::wake::WakingSender::new(tx, waker.clone());
            desktop.portal = Some(crate::portal::Portal::start(
                crate::portal::PortalBus::Session,
                events,
            ));
            desktop.events = Some(rx);
        }
    }

    /// "Set up shortcuts…": the desktop asks the user for the keys.
    #[cfg(target_os = "linux")]
    pub fn set_up_hotkeys(&mut self) {
        self.find_the_portal();
        let descriptions =
            HotkeyCommand::ALL.map(|command| crossfx_core::i18n::tr(command.label()));
        let desktop = &mut self.hotkeys.desktop;
        desktop.failed = false;
        desktop.asking = desktop
            .portal
            .as_ref()
            .is_some_and(|portal| portal.set_up(descriptions));
    }

    /// Windows has no portal, and its window no "Set up shortcuts…".
    #[cfg(windows)]
    pub const fn set_up_hotkeys(&mut self) {}

    /// Settings opened: a chord that could not be registered is tried again, and on Linux the
    /// desktop is asked whether it has the portal.
    pub fn hotkeys_reopened(&mut self) {
        if let Some(shortcuts) = &mut self.hotkeys.shortcuts {
            shortcuts.reopened(&self.settings.hotkeys);
        }
        #[cfg(target_os = "linux")]
        self.find_the_portal();
    }

    /// Record the next chord for `command`, or stop recording it.
    pub fn record_hotkey(&mut self, command: HotkeyCommand) {
        if let Some(shortcuts) = &mut self.hotkeys.shortcuts {
            shortcuts.toggle_recording(command, &self.settings.hotkeys);
        }
    }

    /// Take in what a recording row heard, and stop it unless the block is `in_sight`: drawn, with
    /// nothing over it, in a window that has the focus. True while a row records, which the window
    /// then looks in on again soon.
    pub fn poll_hotkeys(&mut self, in_sight: bool) -> bool {
        let Some(shortcuts) = &mut self.hotkeys.shortcuts else {
            return false;
        };
        let changed = shortcuts.poll(&mut self.settings.hotkeys);
        if !in_sight {
            shortcuts.stop_recording(&self.settings.hotkeys);
        }
        let recording = shortcuts.recording().is_some();
        if changed {
            self.persist_settings();
        }
        recording
    }

    /// What Settings ▸ General ▸ "Keyboard shortcuts" shows.
    #[must_use]
    pub fn hotkey_pane(&self) -> HotkeyPane {
        if let Some(shortcuts) = &self.hotkeys.shortcuts {
            return shortcuts.pane(&self.settings.hotkeys);
        }
        #[cfg(target_os = "linux")]
        if self.hotkeys.desktop.available {
            let desktop = &self.hotkeys.desktop;
            return HotkeyPane::Portal {
                triggers: desktop.triggers.clone(),
                asking: desktop.asking,
                failed: desktop.failed,
            };
        }
        HotkeyPane::on(crossfx_core::PLATFORM)
    }
}

/// See [`App::serve_no_hotkeys_for_tests`].
#[cfg(windows)]
struct Nobody;

#[cfg(windows)]
impl crate::hotkeys::Registrar for Nobody {
    fn register(
        &mut self,
        _: HotkeyCommand,
        _: crossfx_core::hotkeys::Chord,
    ) -> Result<(), crate::hotkeys::RegisterError> {
        Ok(())
    }

    fn unregister(&mut self, _: HotkeyCommand) {}

    fn listen(&mut self, _: bool) {}

    fn presses(&mut self) -> Vec<crate::hotkeys::Press> {
        Vec::new()
    }

    fn name(&self, chord: crossfx_core::hotkeys::Chord) -> String {
        chord.to_string()
    }

    fn types(&self, _: crossfx_core::hotkeys::Chord) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::tests::FakeRegistrar;
    use crossfx_core::hotkeys::Chord;

    #[test]
    fn a_recording_ends_with_the_windows_focus_and_the_program_lets_go_of_every_chord() {
        let mut app = App::headless_for_tests();
        let system = FakeRegistrar::default();
        let chord = Chord::parse("Ctrl+Alt+P").expect("a chord");
        app.settings
            .hotkeys
            .set_chord(HotkeyCommand::OnOff, Some(chord));
        app.serve_hotkeys_with(Box::new(system.clone()));
        assert_eq!(system.0.borrow().registered.len(), 1);

        app.record_hotkey(HotkeyCommand::OpenClose);
        assert!(app.poll_hotkeys(true));
        system.0.borrow_mut().presses = vec![(chord.modifiers(), u16::from(b'W'))];
        assert!(!app.poll_hotkeys(true), "a chord ends it");
        assert_eq!(system.0.borrow().registered.len(), 2);

        app.record_hotkey(HotkeyCommand::OpenClose);
        assert!(system.0.borrow().registered.is_empty());
        assert!(!app.poll_hotkeys(false));
        assert_eq!(system.0.borrow().registered.len(), 2);
        app.record_hotkey(HotkeyCommand::OpenClose);
        app.set_window_shown(false);
        assert_eq!(system.0.borrow().registered.len(), 2);

        app.stop_hotkeys();
        assert!(system.0.borrow().registered.is_empty());
    }

    /// What the desktop's answers leave in the block and in the settings.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_portals_answers_show_in_the_block_and_decide_whether_the_next_start_asks() {
        use crate::portal::PortalEvent;
        let mut app = App::headless_for_tests();
        assert_eq!(app.hotkey_pane(), HotkeyPane::Commands);
        app.portal_said(PortalEvent::Available(true));
        app.portal_said(PortalEvent::Bound(vec![(
            HotkeyCommand::NextPreset,
            "Meta+N".to_owned(),
        )]));
        assert!(app.settings.hotkeys.portal);
        let mut triggers: [Option<String>; HotkeyCommand::COUNT] = Default::default();
        triggers[HotkeyCommand::NextPreset as usize] = Some("Meta+N".to_owned());
        assert_eq!(
            app.hotkey_pane(),
            HotkeyPane::Portal {
                triggers,
                asking: false,
                failed: false,
            }
        );
        // Turned down later, with the shortcuts still there: they stay.
        app.portal_said(PortalEvent::Cancelled);
        assert!(app.settings.hotkeys.portal);
        app.portal_said(PortalEvent::Closed);
        app.portal_said(PortalEvent::Cancelled);
        assert!(!app.settings.hotkeys.portal);
        assert_eq!(
            app.portal_said(PortalEvent::Activated(HotkeyCommand::OnOff)),
            Some(HotkeyCommand::OnOff)
        );
        app.portal_said(PortalEvent::Available(false));
        assert_eq!(app.hotkey_pane(), HotkeyPane::Commands);
    }
}
