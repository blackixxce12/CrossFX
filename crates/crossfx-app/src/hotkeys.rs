//! Windows' global keyboard shortcuts: which chords are registered, which row records, and why a
//! chord was not taken (Settings ▸ General ▸ "Keyboard shortcuts").
//!
//! [`Shortcuts`] decides; a [`Registrar`] does what only Windows can (`win::hotkeys`), and the
//! tests give it one of their own. On Linux the desktop owns the keys (`crate::portal`).
//!
//! Every chord is released while a row records, so that one in use can be pressed, and registered
//! again as the recording ends, however it ends.

use crossfx_core::hotkeys::{Chord, HotkeyCommand, HotkeySettings, Modifiers, Recorded, record};
use crossfx_ui::dialogs::settings::{HotkeyPane, HotkeyProblem, HotkeyRow};

/// Why the system did not register a chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegisterError {
    /// Another program holds it.
    Taken,
    /// Anything else.
    Refused,
}

/// A key pressed while a row records: its virtual-key code and the modifiers held with it.
pub type Press = (Modifiers, u16);

/// The system's side of the shortcuts.
pub trait Registrar {
    /// Register `chord` for `command`, which holds none.
    ///
    /// # Errors
    /// When another program holds the chord, or the system refuses it.
    fn register(&mut self, command: HotkeyCommand, chord: Chord) -> Result<(), RegisterError>;

    /// Let go of `command`'s chord.
    fn unregister(&mut self, command: HotkeyCommand);

    /// Start or stop listening for the keys a row records.
    fn listen(&mut self, on: bool);

    /// The keys pressed since the last call, while listening.
    fn presses(&mut self) -> Vec<Press>;

    /// The chord as the user's keyboard layout names it.
    fn name(&self, chord: Chord) -> String;

    /// The characters the user's keyboard layouts type with `chord`, through AltGr: registered, it
    /// takes them from every program.
    fn types(&self, chord: Chord) -> Option<String>;
}

/// Why a chord does not run its command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    Rules(crossfx_core::hotkeys::ChordError),
    Used(Chord, HotkeyCommand),
    Registering(Chord, RegisterError),
}

/// The shortcuts of one run. Dropping them releases every chord.
pub struct Shortcuts {
    registrar: Box<dyn Registrar>,
    /// The chord registered for each command.
    held: [Option<Chord>; HotkeyCommand::COUNT],
    /// Why a saved chord is not registered.
    failed: [Option<Problem>; HotkeyCommand::COUNT],
    recording: Option<HotkeyCommand>,
    /// Why the last chord pressed into a row was not taken.
    refused: Option<(HotkeyCommand, Problem)>,
}

impl Shortcuts {
    /// Register what `saved` has. A chord that cannot be registered keeps its place there.
    #[must_use]
    pub fn new(registrar: Box<dyn Registrar>, saved: &HotkeySettings) -> Self {
        let mut shortcuts = Self {
            registrar,
            held: [None; HotkeyCommand::COUNT],
            failed: [None; HotkeyCommand::COUNT],
            recording: None,
            refused: None,
        };
        shortcuts.register_all(saved);
        shortcuts
    }

    /// Settings opened: what was said is over, and what could not be registered is tried again.
    pub fn reopened(&mut self, saved: &HotkeySettings) {
        self.refused = None;
        self.register_all(saved);
    }

    /// The row that records.
    #[must_use]
    pub const fn recording(&self) -> Option<HotkeyCommand> {
        self.recording
    }

    /// Record the next chord for `command`; stop, when its row records already.
    pub fn toggle_recording(&mut self, command: HotkeyCommand, saved: &HotkeySettings) {
        let was = self.recording;
        self.refused = None;
        if was == Some(command) {
            self.stop_recording(saved);
            return;
        }
        for command in HotkeyCommand::ALL {
            self.release(command);
        }
        self.recording = Some(command);
        if was.is_none() {
            self.registrar.listen(true);
        }
    }

    /// Stop recording, if a row does: the window lost the focus, hid, or closed its pane. The
    /// reason the last chord was refused stays to be read.
    pub fn stop_recording(&mut self, saved: &HotkeySettings) {
        if self.recording.take().is_some() {
            self.registrar.listen(false);
            self.register_all(saved);
        }
    }

    /// Take in the keys pressed since the last call. True when `saved` changed.
    pub fn poll(&mut self, saved: &mut HotkeySettings) -> bool {
        if self.recording.is_none() {
            return false;
        }
        for (modifiers, key) in self.registrar.presses() {
            let Some(command) = self.recording else { break };
            match record(modifiers, key) {
                Recorded::Waiting => {}
                Recorded::Cancelled => {
                    self.refused = None;
                    self.stop_recording(saved);
                }
                Recorded::Cleared => {
                    self.refused = None;
                    saved.set_chord(command, None);
                    self.stop_recording(saved);
                    return true;
                }
                Recorded::Refused(why) => self.refused = Some((command, Problem::Rules(why))),
                Recorded::Chord(chord) => match self.take(command, chord, saved) {
                    Ok(()) => {
                        self.refused = None;
                        saved.set_chord(command, Some(chord));
                        self.stop_recording(saved);
                        return true;
                    }
                    Err(problem) => self.refused = Some((command, problem)),
                },
            }
        }
        false
    }

    /// The block as the window shows it.
    #[must_use]
    pub fn pane(&self, saved: &HotkeySettings) -> HotkeyPane {
        let rows = HotkeyCommand::ALL.map(|command| HotkeyRow {
            chord: saved.chord(command).map(|chord| self.registrar.name(chord)),
            problem: self
                .refused
                .filter(|(row, _)| *row == command)
                .map(|(_, problem)| problem)
                // A row that records has nothing registered to speak of.
                .or_else(|| {
                    self.failed[command as usize].filter(|_| self.recording != Some(command))
                })
                .map(|problem| self.said(problem))
                .or_else(|| {
                    let held = self.held[command as usize]?;
                    self.registrar.types(held).map(HotkeyProblem::Types)
                }),
        });
        HotkeyPane::Editors {
            rows,
            recording: self.recording,
        }
    }

    fn said(&self, problem: Problem) -> HotkeyProblem {
        let name = |chord| self.registrar.name(chord);
        match problem {
            Problem::Rules(why) => HotkeyProblem::Chord(why),
            Problem::Used(chord, by) => HotkeyProblem::Used {
                chord: name(chord),
                by,
            },
            Problem::Registering(chord, RegisterError::Taken) => HotkeyProblem::Taken(name(chord)),
            Problem::Registering(chord, RegisterError::Refused) => {
                HotkeyProblem::Refused(name(chord))
            }
        }
    }

    /// Register `chord` for `command`, unless another row has it.
    fn take(
        &mut self,
        command: HotkeyCommand,
        chord: Chord,
        saved: &HotkeySettings,
    ) -> Result<(), Problem> {
        if let Some(by) = HotkeyCommand::ALL
            .into_iter()
            .find(|other| *other != command && saved.chord(*other) == Some(chord))
        {
            return Err(Problem::Used(chord, by));
        }
        self.registrar
            .register(command, chord)
            .map_err(|why| Problem::Registering(chord, why))?;
        self.held[command as usize] = Some(chord);
        Ok(())
    }

    /// Make what is registered what `saved` says, as far as the system lets it. Of two rows with
    /// one chord, which only a hand edit of the file makes, the first has it.
    fn register_all(&mut self, saved: &HotkeySettings) {
        if self.recording.is_some() {
            return;
        }
        for command in HotkeyCommand::ALL {
            if self.held[command as usize] != saved.chord(command) {
                self.release(command);
            }
        }
        for command in HotkeyCommand::ALL {
            let row = command as usize;
            let wanted = saved.chord(command);
            if self.held[row] == wanted {
                self.failed[row] = None;
                continue;
            }
            let Some(chord) = wanted else { continue };
            let result = match self.held.iter().position(|held| *held == Some(chord)) {
                Some(other) => Err(Problem::Used(chord, HotkeyCommand::ALL[other])),
                None => self
                    .registrar
                    .register(command, chord)
                    .map_err(|why| Problem::Registering(chord, why)),
            };
            match result {
                Ok(()) => {
                    self.held[row] = Some(chord);
                    self.failed[row] = None;
                }
                Err(problem) => {
                    if self.failed[row] != Some(problem) {
                        log::warn!(
                            "the shortcut {chord} of {} does not work: {problem:?}",
                            command.key()
                        );
                    }
                    self.failed[row] = Some(problem);
                }
            }
        }
    }

    fn release(&mut self, command: HotkeyCommand) {
        if self.held[command as usize].take().is_some() {
            self.registrar.unregister(command);
        }
    }
}

impl Drop for Shortcuts {
    fn drop(&mut self) {
        if self.recording.is_some() {
            self.registrar.listen(false);
        }
        for command in HotkeyCommand::ALL {
            self.release(command);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crossfx_core::hotkeys::ChordError;
    use std::cell::RefCell;
    use std::rc::Rc;

    /// What a fake system has and was asked for.
    #[derive(Default)]
    pub(crate) struct Fake {
        pub(crate) registered: Vec<(HotkeyCommand, Chord)>,
        /// Chords another program holds, and chords Windows refuses.
        pub(crate) taken: Vec<Chord>,
        pub(crate) refuses: Vec<Chord>,
        pub(crate) presses: Vec<Press>,
        /// What the keyboard layout types with a chord.
        pub(crate) types: Option<(Chord, String)>,
        pub(crate) listening: bool,
    }

    /// A registrar over a [`Fake`] the test keeps a hold of.
    #[derive(Clone, Default)]
    pub(crate) struct FakeRegistrar(pub(crate) Rc<RefCell<Fake>>);

    impl Registrar for FakeRegistrar {
        fn register(&mut self, command: HotkeyCommand, chord: Chord) -> Result<(), RegisterError> {
            let mut fake = self.0.borrow_mut();
            assert!(
                fake.registered.iter().all(|(held, _)| *held != command),
                "{command:?} holds a chord already"
            );
            if fake.refuses.contains(&chord) {
                return Err(RegisterError::Refused);
            }
            if fake.taken.contains(&chord) || fake.registered.iter().any(|(_, held)| *held == chord)
            {
                return Err(RegisterError::Taken);
            }
            fake.registered.push((command, chord));
            Ok(())
        }

        fn unregister(&mut self, command: HotkeyCommand) {
            self.0
                .borrow_mut()
                .registered
                .retain(|(held, _)| *held != command);
        }

        fn listen(&mut self, on: bool) {
            let mut fake = self.0.borrow_mut();
            assert_ne!(fake.listening, on, "told twice");
            fake.listening = on;
            fake.presses.clear();
        }

        fn presses(&mut self) -> Vec<Press> {
            std::mem::take(&mut self.0.borrow_mut().presses)
        }

        fn name(&self, chord: Chord) -> String {
            chord.to_string()
        }

        fn types(&self, chord: Chord) -> Option<String> {
            let fake = self.0.borrow();
            let (typed, text) = fake.types.as_ref()?;
            (*typed == chord).then(|| text.clone())
        }
    }

    fn chord(text: &str) -> Chord {
        Chord::parse(text).expect("a chord")
    }

    fn saved(chords: &[(HotkeyCommand, &str)]) -> HotkeySettings {
        let mut saved = HotkeySettings::default();
        for (command, text) in chords {
            saved.set_chord(*command, Some(chord(text)));
        }
        saved
    }

    const NONE: Modifiers = Modifiers {
        ctrl: false,
        alt: false,
        shift: false,
        win: false,
    };

    fn press(text: &str) -> Press {
        let chord = chord(text);
        (chord.modifiers(), chord.key())
    }

    fn rows(
        shortcuts: &Shortcuts,
        saved: &HotkeySettings,
    ) -> ([HotkeyRow; HotkeyCommand::COUNT], Option<HotkeyCommand>) {
        match shortcuts.pane(saved) {
            HotkeyPane::Editors { rows, recording } => (rows, recording),
            other => panic!("{other:?}"),
        }
    }

    use HotkeyCommand::{NextPreset, OnOff, OpenClose, PreviousPreset};

    #[test]
    fn nothing_is_registered_until_something_is_set_and_everything_is_released_at_the_end() {
        let system = FakeRegistrar::default();
        let mut saved = HotkeySettings::default();
        let mut shortcuts = Shortcuts::new(Box::new(system.clone()), &saved);
        assert!(system.0.borrow().registered.is_empty());

        shortcuts.toggle_recording(OnOff, &saved);
        system.0.borrow_mut().presses = vec![
            (NONE, 0x11),
            press("Ctrl+Alt+P"),
            // Too late: the row stopped at the chord.
            press("Ctrl+Alt+Q"),
        ];
        assert!(shortcuts.poll(&mut saved));
        assert_eq!(saved.chord(OnOff), Some(chord("Ctrl+Alt+P")));
        assert_eq!(system.0.borrow().registered, [(OnOff, chord("Ctrl+Alt+P"))]);
        assert!(!system.0.borrow().listening);
        drop(shortcuts);
        assert!(system.0.borrow().registered.is_empty());
    }

    #[test]
    fn a_recording_row_has_every_chord_released_and_esc_puts_them_back() {
        let system = FakeRegistrar::default();
        let mut saved = saved(&[(OnOff, "Ctrl+Alt+P"), (OpenClose, "F13")]);
        let mut shortcuts = Shortcuts::new(Box::new(system.clone()), &saved);
        assert_eq!(system.0.borrow().registered.len(), 2);

        shortcuts.toggle_recording(OnOff, &saved);
        assert!(system.0.borrow().registered.is_empty());
        assert_eq!(rows(&shortcuts, &saved).1, Some(OnOff));
        // Another row's box: the first stops, the second records.
        shortcuts.toggle_recording(OpenClose, &saved);
        assert_eq!(shortcuts.recording(), Some(OpenClose));
        system.0.borrow_mut().presses = vec![(NONE, 0x1B)];
        assert!(!shortcuts.poll(&mut saved), "nothing to save");
        assert_eq!(shortcuts.recording(), None);
        assert_eq!(system.0.borrow().registered.len(), 2);

        // The same box again, and the window going away, stop it as well.
        shortcuts.toggle_recording(OnOff, &saved);
        shortcuts.toggle_recording(OnOff, &saved);
        assert_eq!(system.0.borrow().registered.len(), 2);
        shortcuts.toggle_recording(OnOff, &saved);
        shortcuts.stop_recording(&saved);
        assert_eq!(system.0.borrow().registered.len(), 2);
        // And a quit in the middle of one leaves nothing behind.
        shortcuts.toggle_recording(OnOff, &saved);
        drop(shortcuts);
        assert!(!system.0.borrow().listening);
        assert!(system.0.borrow().registered.is_empty());
    }

    #[test]
    fn backspace_and_delete_clear_the_row() {
        for key in [0x08, 0x2E] {
            let system = FakeRegistrar::default();
            let mut saved = saved(&[(OnOff, "Ctrl+Alt+P"), (OpenClose, "F13")]);
            let mut shortcuts = Shortcuts::new(Box::new(system.clone()), &saved);
            shortcuts.toggle_recording(OnOff, &saved);
            system.0.borrow_mut().presses = vec![(NONE, key)];
            assert!(shortcuts.poll(&mut saved));
            assert_eq!(saved.chord(OnOff), None);
            assert_eq!(system.0.borrow().registered, [(OpenClose, chord("F13"))]);
        }
    }

    #[test]
    fn a_chord_that_is_not_taken_says_why_and_the_old_one_stays() {
        let system = FakeRegistrar::default();
        system.0.borrow_mut().taken = vec![chord("Ctrl+Alt+T")];
        system.0.borrow_mut().refuses = vec![chord("Ctrl+F12")];
        let mut saved = saved(&[(OnOff, "Ctrl+Alt+P"), (OpenClose, "F13")]);
        let before = saved.clone();
        let mut shortcuts = Shortcuts::new(Box::new(system.clone()), &saved);
        shortcuts.toggle_recording(OnOff, &saved);
        for (pressed, expected) in [
            (
                (NONE, u16::from(b'A')),
                HotkeyProblem::Chord(ChordError::NeedsTwoModifiers),
            ),
            (
                press("F13"),
                HotkeyProblem::Used {
                    chord: "F13".to_owned(),
                    by: OpenClose,
                },
            ),
            (
                press("Ctrl+Alt+T"),
                HotkeyProblem::Taken("Ctrl+Alt+T".to_owned()),
            ),
            (
                press("Ctrl+F12"),
                HotkeyProblem::Refused("Ctrl+F12".to_owned()),
            ),
        ] {
            system.0.borrow_mut().presses = vec![pressed];
            assert!(!shortcuts.poll(&mut saved));
            let (rows, recording) = rows(&shortcuts, &saved);
            assert_eq!(rows[0].problem.as_ref(), Some(&expected));
            assert_eq!(recording, Some(OnOff), "still recording");
        }
        // The window goes: the old chord is back, and the reason can still be read.
        shortcuts.stop_recording(&saved);
        assert_eq!(saved, before);
        assert_eq!(system.0.borrow().registered.len(), 2);
        assert!(rows(&shortcuts, &saved).0[0].problem.is_some());
        shortcuts.reopened(&saved);
        assert!(rows(&shortcuts, &saved).0[0].problem.is_none());
    }

    #[test]
    fn a_chord_altgr_types_with_is_taken_and_its_row_says_what_is_lost() {
        let system = FakeRegistrar::default();
        system.0.borrow_mut().types = Some((chord("Ctrl+Alt+E"), "€".to_owned()));
        let mut saved = HotkeySettings::default();
        let mut shortcuts = Shortcuts::new(Box::new(system.clone()), &saved);
        shortcuts.toggle_recording(OnOff, &saved);
        system.0.borrow_mut().presses = vec![press("Ctrl+Alt+E")];
        assert!(shortcuts.poll(&mut saved));
        let shown = |shortcuts: &Shortcuts| rows(shortcuts, &saved).0[0].problem.clone();
        assert_eq!(
            shown(&shortcuts),
            Some(HotkeyProblem::Types("€".to_owned()))
        );
        // Released while a row records: AltGr types again.
        shortcuts.toggle_recording(OpenClose, &saved);
        assert_eq!(shown(&shortcuts), None);
    }

    #[test]
    fn a_saved_chord_that_cannot_be_registered_is_kept_and_tried_again() {
        let system = FakeRegistrar::default();
        system.0.borrow_mut().taken = vec![chord("Ctrl+Alt+P")];
        let saved = saved(&[
            (OnOff, "Ctrl+Alt+P"),
            (NextPreset, "F14"),
            (PreviousPreset, "F14"),
        ]);
        let mut shortcuts = Shortcuts::new(Box::new(system.clone()), &saved);
        let (shown, _) = rows(&shortcuts, &saved);
        assert_eq!(shown[0].chord.as_deref(), Some("Ctrl+Alt+P"));
        assert_eq!(
            shown[0].problem,
            Some(HotkeyProblem::Taken("Ctrl+Alt+P".to_owned()))
        );
        assert_eq!(shown[2].problem, None);
        assert_eq!(
            shown[3].problem,
            Some(HotkeyProblem::Used {
                chord: "F14".to_owned(),
                by: NextPreset
            })
        );
        system.0.borrow_mut().taken.clear();
        shortcuts.reopened(&saved);
        assert_eq!(rows(&shortcuts, &saved).0[0].problem, None);
        assert_eq!(system.0.borrow().registered.len(), 2);
    }
}
