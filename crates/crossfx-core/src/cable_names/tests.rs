use std::collections::BTreeMap;

use super::*;

const IN: &str = "{0.0.0.00000000}.{in}";
const WIDE: &str = "{0.0.0.00000000}.{wide}";
const OUT: &str = "{0.0.1.00000000}.{out}";
const NAMES: Wish = Wish {
    names: true,
    bare: false,
};
const BARE: Wish = Wish {
    names: true,
    bare: true,
};
const OFF: Wish = Wish {
    names: false,
    bare: false,
};

/// Endpoints with their two properties, and a journal "on the disk".
#[derive(Default)]
struct Pc {
    sides: Vec<Side>,
    disk: Option<Journal>,
    /// Everything done, in order.
    log: Vec<String>,
    /// Refusals by endpoint and property.
    refuse: BTreeMap<(String, bool), Refusal>,
    /// Writes that Windows accepts and forgets.
    deaf: bool,
    /// The journal cannot be written.
    no_disk: bool,
    /// Windows shows empty brackets for an empty adapter.
    brackets: bool,
    /// The run is killed before the write of this number, counted from 0.
    killed_at: Option<usize>,
    writes: usize,
    /// The run is killed once this many more changes, of the journal or of a name, have been made:
    /// also between a name and the journal, where `killed_at` never does.
    left: Option<usize>,
}

impl Pc {
    fn side(&mut self, id: &str) -> &mut Side {
        self.sides
            .iter_mut()
            .find(|side| side.id == id)
            .expect("the endpoint")
    }

    fn name(&self, id: &str) -> &str {
        self.sides
            .iter()
            .find(|side| side.id == id)
            .map_or("", |side| side.name.as_str())
    }

    fn all(&self) -> Vec<(String, String)> {
        self.sides
            .iter()
            .map(|side| (side.name.clone(), side.adapter.clone()))
            .collect()
    }

    fn journal(&self) -> Journal {
        self.disk.clone().unwrap_or_default()
    }

    /// Whether the run still lives to make one more change.
    fn lives(&mut self) -> bool {
        match &mut self.left {
            None => true,
            Some(0) => false,
            Some(left) => {
                *left -= 1;
                true
            }
        }
    }

    /// A run that is killed after `changes` changes.
    fn run_cut(&mut self, lanes: &Lanes, wish: Wish, changes: usize) {
        self.left = Some(changes);
        self.run(lanes, wish);
        self.left = None;
    }

    fn run(&mut self, lanes: &Lanes, wish: Wish) -> Outcome {
        let mut journal = self.journal();
        let steps = plan(&journal, &Journal::default(), &self.sides, lanes, wish);
        carry_out(&mut journal, steps, self)
    }
}

impl Machine for Pc {
    fn keep(&mut self, journal: &Journal) -> Result<(), String> {
        if self.no_disk {
            return Err("the disk is full".into());
        }
        if self.killed_at.is_some_and(|at| self.writes > at) || !self.lives() {
            return Ok(());
        }
        self.log.push("keep".into());
        // Through the file's own text, so that what is kept is what is read.
        self.disk = journal
            .render()
            .map(|text| Journal::parse(&text).expect("the journal reads back"));
        Ok(())
    }

    fn read(&mut self, id: &str, what: What) -> Result<String, Refusal> {
        Ok(self.side(id).now(what).to_owned())
    }

    fn shown(&mut self, id: &str) -> Result<String, Refusal> {
        let brackets = self.brackets;
        let side = self.side(id);
        Ok(if brackets {
            format!("{} ({})", side.name, side.adapter)
        } else {
            label(&side.name, &side.adapter)
        })
    }

    fn write(&mut self, id: &str, what: What, value: &str) -> Result<(), Refusal> {
        let at = self.writes;
        self.writes += 1;
        if self.killed_at.is_some_and(|killed| at >= killed) {
            return Ok(());
        }
        if let Some(refusal) = self.refuse.get(&(id.to_owned(), what == What::Name)) {
            return Err(refusal.clone());
        }
        if !self.lives() {
            return Ok(());
        }
        self.log.push(format!("write {value}"));
        if self.deaf {
            return Ok(());
        }
        let side = self.side(id);
        match what {
            What::Name => value.clone_into(&mut side.name),
            What::Adapter => value.clone_into(&mut side.adapter),
        }
        Ok(())
    }
}

fn side(id: &str, direction: DeviceDirection, name: &str) -> Side {
    Side {
        id: id.into(),
        direction,
        name: name.into(),
        adapter: ADAPTER.into(),
        cable: r"ROOT\MEDIA\0001".into(),
        standard: true,
        installed: 7,
    }
}

fn cable() -> Vec<Side> {
    vec![
        side(IN, DeviceDirection::Output, "CABLE Input"),
        side(WIDE, DeviceDirection::Output, "CABLE In 16ch"),
        side(OUT, DeviceDirection::Input, "CABLE Output"),
    ]
}

fn second() -> Vec<Side> {
    cable()
        .into_iter()
        .filter(|side| side.id != WIDE)
        .map(|side| Side {
            id: format!("{}-a", side.id),
            adapter: "VB-Audio Cable A".into(),
            cable: r"ROOT\MEDIA\0002".into(),
            standard: false,
            ..side
        })
        .collect()
}

fn pc() -> Pc {
    Pc {
        sides: cable(),
        ..Pc::default()
    }
}

/// The lanes on these endpoints, and nothing known of one that is on none.
fn lanes(output: Option<&str>, input: Option<&str>) -> Lanes {
    let on = |id: Option<&str>| id.map_or(Stand::Unknown, |id| Stand::On(id.to_owned()));
    Lanes {
        output: on(output),
        input: on(input),
    }
}

fn names_of(pc: &Pc) -> Vec<&str> {
    pc.sides.iter().map(|side| side.name.as_str()).collect()
}

#[test]
fn only_the_sides_the_lanes_use_are_named_and_each_is_in_the_journal_first() {
    let mut pc = pc();
    let outcome = pc.run(&lanes(Some(WIDE), Some(OUT)), NAMES);
    assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, INPUT]);
    assert_eq!(outcome.refused, None);
    assert_eq!(outcome.changes.len(), 2);
    assert_eq!(pc.log[..2], ["keep", "write CrossFX Output"]);
    assert!(pc.journal().entries.iter().all(|entry| entry.done));
    assert!(pc.sides.iter().all(|side| side.adapter == ADAPTER));
    // A second run has nothing to do.
    let log = pc.log.len();
    assert_eq!(
        pc.run(&lanes(Some(WIDE), Some(OUT)), NAMES),
        Outcome::default()
    );
    assert_eq!(pc.log.len(), log);
}

#[test]
fn turning_it_off_puts_every_byte_back_and_empties_the_journal() {
    let mut pc = pc();
    pc.side(OUT).name = "Мой кабель  é ".into();
    let before = pc.all();
    let both = lanes(Some(WIDE), Some(OUT));
    pc.run(&both, BARE);
    assert!(pc.side(WIDE).adapter.is_empty() && pc.side(OUT).adapter.is_empty());
    assert_eq!(pc.side(IN).adapter, ADAPTER, "no lane is on that one");
    pc.run(&both, OFF);
    assert_eq!(pc.all(), before);
    assert_eq!(pc.disk, None);
    // Likewise with nothing known of the lanes, and by the uninstall.
    pc.run(&both, BARE);
    pc.run(&Lanes::default(), OFF);
    assert_eq!(pc.all(), before);
    pc.run(&both, BARE);
    let mut journal = pc.journal();
    let steps = plan_thorough(
        &journal,
        &Journal::default(),
        &pc.sides,
        &Lanes::default(),
        OFF,
    );
    carry_out(&mut journal, steps, &mut pc);
    assert_eq!(pc.all(), before);
}

#[test]
fn while_nothing_is_known_of_the_lanes_nothing_is_done() {
    let mut pc = pc();
    assert_eq!(pc.run(&Lanes::default(), BARE), Outcome::default());
    assert_eq!(pc.run(&lanes(Some("{speakers}"), None), BARE).changes, []);
    assert_eq!(pc.log, [""; 0]);
    // The next start, a lane switched off, a device that is away: the names given before stay, and
    // so do they once the lanes are up.
    let both = lanes(Some(WIDE), Some(OUT));
    pc.run(&both, BARE);
    let (log, named) = (pc.log.len(), pc.all());
    for lanes in [Lanes::default(), both.clone(), Lanes::default()] {
        assert_eq!(pc.run(&lanes, BARE), Outcome::default());
    }
    let away = pc.sides.remove(1);
    assert_eq!(
        pc.run(&Lanes::UNUSED, BARE).changes.len(),
        2,
        "the microphone's name and adapter"
    );
    pc.sides.insert(1, away);
    assert_eq!(pc.name(WIDE), OUTPUT, "its own went nowhere");
    pc.run(&both, BARE);
    assert_eq!(pc.all(), named);
    assert!(pc.log.len() > log);
    assert_eq!(
        CableNames::of(&Journal::default(), &cable(), &Lanes::default()),
        CableNames {
            lanes: Lanes::UNUSED,
            ..CableNames::default()
        }
    );
}

/// The APO mode or FxSound's driver: nobody listens to the cable, so nothing is called by
/// CrossFX's name; and it is named again when a lane comes back.
#[test]
fn a_cable_no_lane_has_a_use_for_gets_its_names_back() {
    let mut pc = pc();
    let speakers = Lanes {
        output: Stand::On(WIDE.into()),
        input: Stand::Unused,
    };
    for _ in 0..2 {
        pc.run(&speakers, BARE);
        assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, "CABLE Output"]);
        pc.run(&Lanes::UNUSED, BARE);
        assert_eq!(pc.sides, cable());
        assert_eq!(pc.disk, None);
    }
    // Each side by itself: the microphone stays on the cable the speakers have left.
    pc.run(&lanes(Some(WIDE), Some(OUT)), NAMES);
    let microphone = Lanes {
        output: Stand::Unused,
        input: Stand::On(OUT.into()),
    };
    pc.run(&microphone, NAMES);
    assert_eq!(names_of(&pc), ["CABLE Input", "CABLE In 16ch", INPUT]);
    // A name the user gave meanwhile is left, and is theirs when the lane is back.
    pc.side(OUT).name = "Voice".into();
    pc.run(&Lanes::UNUSED, NAMES);
    assert_eq!(pc.name(OUT), "Voice");
    pc.run(&microphone, NAMES);
    assert_eq!(pc.name(OUT), "Voice");
}

/// The cable was the microphone's and is the speakers' now, whose lane is the only one known to be
/// on it: "CrossFX Input" there would give a call the PC's sound.
#[test]
fn a_cable_that_is_the_other_lane_s_keeps_no_name_of_the_first() {
    let mut pc = pc();
    pc.run(&lanes(None, Some(OUT)), BARE);
    assert_eq!(names_of(&pc), ["CABLE Input", "CABLE In 16ch", INPUT]);
    pc.run(&lanes(Some(WIDE), None), BARE);
    assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, "CABLE Output"]);
    assert_eq!(pc.side(OUT).adapter, ADAPTER);
    pc.run(&lanes(None, Some(OUT)), BARE);
    assert_eq!(names_of(&pc), ["CABLE Input", "CABLE In 16ch", INPUT]);
}

#[test]
fn the_other_cable_is_not_touched() {
    let mut pc = pc();
    pc.sides.extend(second());
    let other = pc.all()[3..].to_vec();
    pc.run(&lanes(Some(WIDE), None), BARE);
    assert_eq!(pc.all()[3..], other);
}

#[test]
fn two_lanes_on_two_cables_name_a_side_of_each() {
    let mut pc = pc();
    pc.sides.extend(second());
    let mic = format!("{OUT}-a");
    pc.run(&lanes(Some(WIDE), Some(&mic)), NAMES);
    assert_eq!(
        names_of(&pc),
        ["CABLE Input", OUTPUT, "CABLE Output", "CABLE Input", INPUT]
    );
    // The microphone lane off for now: its name stays where it is.
    pc.run(&lanes(Some(WIDE), None), NAMES);
    assert_eq!(pc.name(&mic), INPUT);
    // Moved to the first cable: the name moves with it, and is on one device only.
    pc.run(&lanes(None, Some(OUT)), NAMES);
    assert_eq!(
        names_of(&pc),
        [
            "CABLE Input",
            "CABLE In 16ch",
            INPUT,
            "CABLE Input",
            "CABLE Output"
        ]
    );
}

#[test]
fn a_name_the_user_gave_is_theirs_until_the_switch_is_turned_anew() {
    let mut pc = pc();
    let both = lanes(Some(WIDE), Some(OUT));
    pc.run(&both, NAMES);
    pc.side(OUT).name = "Voice".into();
    assert_eq!(pc.run(&both, NAMES).changes, []);
    assert_eq!(pc.name(OUT), "Voice");
    // Also when it is the very name it had.
    pc.side(WIDE).name = "CABLE In 16ch".into();
    pc.run(&both, NAMES);
    assert_eq!(pc.name(WIDE), "CABLE In 16ch");
    pc.run(&both, BARE);
    assert_eq!(pc.side(WIDE).adapter, ADAPTER);
    pc.run(&both, OFF);
    assert_eq!(names_of(&pc), ["CABLE Input", "CABLE In 16ch", "Voice"]);
    pc.run(&both, NAMES);
    assert_eq!(pc.name(OUT), INPUT);
    pc.run(&both, OFF);
    assert_eq!(pc.name(OUT), "Voice");
}

#[test]
fn a_cable_updated_or_installed_again_is_named_again() {
    let mut pc = pc();
    let both = lanes(Some(WIDE), Some(OUT));
    pc.run(&both, NAMES);
    // Updated in place: the same endpoints, VB-Audio's names, a later driver.
    for (side, old) in pc.sides.iter_mut().zip(cable()) {
        side.name = old.name;
        side.installed = 8;
    }
    pc.run(&both, NAMES);
    assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, INPUT]);
    // Installed again: new endpoints. What the journal says of the old ones hurts nobody.
    pc.sides = cable();
    for side in &mut pc.sides {
        side.id.push_str("-new");
    }
    let (wide, out) = (format!("{WIDE}-new"), format!("{OUT}-new"));
    pc.run(&lanes(Some(&wide), Some(&out)), NAMES);
    assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, INPUT]);
    pc.run(&lanes(Some(&wide), Some(&out)), OFF);
    assert_eq!(
        names_of(&pc),
        ["CABLE Input", "CABLE In 16ch", "CABLE Output"]
    );
}

#[test]
fn a_run_killed_at_any_write_is_finished_or_undone_by_the_next() {
    let both = lanes(Some(WIDE), Some(OUT));
    for at in 0..4 {
        for wish in [BARE, OFF] {
            let mut pc = pc();
            pc.killed_at = Some(at);
            pc.run(&both, BARE);
            pc.killed_at = None;
            pc.run(&both, wish);
            if wish == OFF {
                assert_eq!(pc.sides, cable(), "killed at {at}");
                assert_eq!(pc.disk, None, "killed at {at}");
            } else {
                assert_eq!(
                    names_of(&pc),
                    ["CABLE Input", OUTPUT, INPUT],
                    "killed at {at}"
                );
                pc.run(&both, OFF);
                assert_eq!(pc.sides, cable(), "killed at {at}");
            }
        }
    }
}

/// A name that went back and a journal that was not written any more: nobody but CrossFX touched
/// the device, so it is named again once a lane is back (VI-1).
#[test]
fn a_return_cut_off_anywhere_is_not_taken_for_the_user_s_hand() {
    let both = lanes(Some(WIDE), Some(OUT));
    for own in ["CABLE In 16ch", "Mine"] {
        for wish in [NAMES, BARE] {
            for cut in 0..16 {
                let mut pc = pc();
                pc.side(WIDE).name = own.into();
                let before = pc.all();
                pc.run(&both, wish);
                let named = pc.all();
                pc.run_cut(&Lanes::UNUSED, wish, cut);
                pc.run(&both, wish);
                assert_eq!(pc.all(), named, "{own}, cut after {cut}");
                assert!(pc.journal().entries.iter().all(|e| e.done && !e.users));
                pc.run(&both, OFF);
                assert_eq!(pc.all(), before, "{own}, cut after {cut}");
            }
        }
    }
    // Likewise what a refusal of the second name takes back of the first.
    for cut in 0..8 {
        let mut pc = pc();
        pc.refuse.insert((OUT.into(), true), Refusal::AccessDenied);
        pc.run_cut(&both, NAMES, cut);
        pc.refuse.clear();
        pc.run(&both, NAMES);
        assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, INPUT], "{cut}");
    }
}

/// Windows refuses the engine the way back, and the elevated helper does it in its place.
#[test]
fn a_name_the_helper_put_back_is_not_taken_for_the_user_s_hand() {
    let mut pc = pc();
    let speakers = lanes(Some(WIDE), None);
    pc.run(&speakers, NAMES);
    pc.refuse.insert((WIDE.into(), true), Refusal::AccessDenied);
    let refused = pc.run(&Lanes::UNUSED, NAMES).refused;
    assert_eq!(refused, Some(Refusal::AccessDenied));
    assert_eq!(pc.name(WIDE), OUTPUT);
    pc.refuse.clear();
    pc.side(WIDE).name = "CABLE In 16ch".into();
    pc.run(&speakers, NAMES);
    assert_eq!(pc.name(WIDE), OUTPUT);
}

#[test]
fn a_refusal_changes_nothing_and_is_told() {
    let both = lanes(Some(WIDE), Some(OUT));
    for refused in [WIDE, OUT] {
        let mut pc = pc();
        pc.refuse
            .insert((refused.into(), true), Refusal::AccessDenied);
        let outcome = pc.run(&both, BARE);
        assert_eq!(outcome.refused, Some(Refusal::AccessDenied));
        assert_eq!(outcome.changes, []);
        assert_eq!(pc.sides, cable());
        assert_eq!(pc.disk, None);
    }
    // Windows says yes and does nothing.
    let mut pc = pc();
    pc.deaf = true;
    assert_eq!(pc.run(&both, NAMES).refused, Some(Refusal::NotTaken));
    assert_eq!(pc.disk, None);
}

#[test]
fn a_refused_adapter_leaves_the_names() {
    let mut pc = pc();
    pc.refuse.insert((OUT.into(), false), Refusal::AccessDenied);
    let outcome = pc.run(&lanes(Some(WIDE), Some(OUT)), BARE);
    assert_eq!(outcome.refused, Some(Refusal::AccessDenied));
    assert_eq!(outcome.changes.len(), 2);
    assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, INPUT]);
    assert!(pc.sides.iter().all(|side| side.adapter == ADAPTER));
}

#[test]
fn no_journal_no_change() {
    let mut pc = pc();
    pc.no_disk = true;
    let outcome = pc.run(&lanes(Some(WIDE), Some(OUT)), BARE);
    assert!(matches!(outcome.refused, Some(Refusal::NoJournal(_))));
    assert_eq!(pc.sides, cable());
    assert_eq!(pc.log, [""; 0]);
}

#[test]
fn empty_brackets_are_filled_with_crossfxs_name() {
    let mut pc = pc();
    pc.brackets = true;
    let both = lanes(Some(WIDE), Some(OUT));
    assert_eq!(pc.run(&both, BARE).refused, None);
    for id in [WIDE, OUT] {
        assert_eq!(pc.side(id).adapter, "CrossFX");
    }
    assert_eq!(pc.run(&both, BARE), Outcome::default());
    assert_eq!(
        pc.journal().adapter_of(WIDE),
        Some(ADAPTER),
        "the cable is still known"
    );
    pc.run(&both, NAMES);
    assert!(pc.sides.iter().all(|side| side.adapter == ADAPTER));
}

#[test]
fn names_with_no_record_are_vb_cables_own() {
    let both = lanes(Some(WIDE), Some(OUT));
    // With the second way in and without it, and beside another cable whose adapter is numbered.
    let old: Vec<Side> = cable().into_iter().filter(|side| side.id != WIDE).collect();
    let numbered: Vec<Side> = cable()
        .into_iter()
        .map(|side| Side {
            adapter: format!("2- {ADAPTER}"),
            ..side
        })
        .collect();
    for (sides, way_in) in [(cable(), WIDE), (old, IN), (numbered, WIDE)] {
        let both = lanes(Some(way_in), Some(OUT));
        let mut pc = Pc {
            sides: sides.clone(),
            ..Pc::default()
        };
        pc.run(&both, BARE);
        pc.disk = None;
        // Another account of this PC: nothing is written, and its journal can put them back.
        assert_eq!(pc.run(&both, BARE).changes, []);
        pc.run(&both, OFF);
        assert_eq!(pc.sides, sides);
        // The uninstall, with no record at all.
        pc.run(&both, BARE);
        let mut journal = Journal::default();
        let steps = plan_thorough(
            &journal,
            &Journal::default(),
            &pc.sides,
            &Lanes::default(),
            OFF,
        );
        carry_out(&mut journal, steps, &mut pc);
        assert_eq!(pc.sides, sides);
    }
    // A cable whose names are not known keeps CrossFX's: none is made up for it.
    let mut pc = Pc {
        sides: second(),
        ..Pc::default()
    };
    let mic = lanes(None, Some(&format!("{OUT}-a")));
    pc.run(&mic, NAMES);
    pc.disk = None;
    let steps = plan_thorough(
        &Journal::default(),
        &Journal::default(),
        &pc.sides,
        &both,
        OFF,
    );
    assert_eq!(steps, []);
}

/// What the elevated helper does with what [`CableNames::of`] has it told: its journal is its own,
/// and it knows neither the lanes nor what the user named.
#[test]
fn the_helper_puts_back_what_is_not_told_and_leaves_what_is() {
    let mut pc = pc();
    pc.sides.extend(second());
    let mic = format!("{OUT}-a");
    pc.run(&lanes(Some(WIDE), Some(&mic)), NAMES);
    // The speakers in the APO mode, the microphone's lane not up yet: its name is to stay.
    let now = Lanes {
        output: Stand::Unused,
        input: Stand::Unknown,
    };
    let told = CableNames::of(&pc.journal(), &pc.sides, &now).lanes;
    assert_eq!(told.input, Stand::On(mic.clone()));
    assert_eq!(told.output, Stand::Unused);
    // Without a record of its own it leaves the name, which only the engine's journal knows.
    let nobody = Journal::default();
    assert_eq!(plan_thorough(&nobody, &nobody, &pc.sides, &told, NAMES), []);
    // The helper gave the names, and the engine's journal has them from it.
    let mut helpers = pc.journal();
    let steps = plan_thorough(&helpers, &nobody, &pc.sides, &told, NAMES);
    let mut journal = pc.disk.take();
    carry_out(&mut helpers, steps, &mut pc);
    std::mem::swap(&mut journal, &mut pc.disk);
    assert_eq!(
        names_of(&pc),
        [
            "CABLE Input",
            "CABLE In 16ch",
            "CABLE Output",
            "CABLE Input",
            INPUT
        ]
    );
    // The engine's own journal takes that for no hand of the user's.
    pc.run(&now, NAMES);
    pc.run(&lanes(Some(WIDE), Some(&mic)), NAMES);
    assert_eq!(pc.name(WIDE), OUTPUT);
    // And a name of the user's is not told at all, or the helper would write over it.
    pc.side(WIDE).name = "Games".into();
    pc.run(&lanes(Some(WIDE), Some(&mic)), NAMES);
    let told = CableNames::of(&pc.journal(), &pc.sides, &lanes(Some(WIDE), Some(&mic))).lanes;
    assert_eq!((told.output, told.input), (Stand::Unused, Stand::On(mic)));
}

#[test]
fn the_helpers_journal_says_what_a_name_was() {
    let both = lanes(Some(WIDE), Some(OUT));
    let mut pc = pc();
    pc.side(WIDE).name = "Games".into();
    pc.run(&both, NAMES);
    let helpers = pc.disk.take().expect("a journal");
    let mut journal = Journal::default();
    let steps = plan(&journal, &helpers, &pc.sides, &both, NAMES);
    carry_out(&mut journal, steps, &mut pc);
    pc.run(&both, OFF);
    assert_eq!(pc.name(WIDE), "Games");
}

/// Another account of this PC meets the names with no record of what they were: it does not make
/// one up when its lane leaves the cable, and the first account's names come back whole (VI-2).
#[test]
fn a_name_only_guessed_is_not_put_back_by_a_change_of_mode() {
    let both = lanes(Some(WIDE), Some(OUT));
    let mut pc = pc();
    pc.side(WIDE).name = "Mine".into();
    let before = pc.all();
    pc.run(&both, BARE);
    let first = pc.disk.take();
    pc.run(&both, BARE);
    let guessed = |pc: &Pc| -> Vec<(What, bool)> {
        let entries = pc.journal().entries;
        entries.iter().map(|e| (e.what, e.guessed)).collect()
    };
    let (name, adapter) = ((What::Name, true), (What::Adapter, false));
    assert_eq!(guessed(&pc), [name, name, adapter, adapter]);
    pc.run(&Lanes::UNUSED, BARE);
    assert_eq!(names_of(&pc), ["CABLE Input", OUTPUT, INPUT]);
    assert_eq!(guessed(&pc), [name, name], "still there for the switch");
    // Back on the cable: nothing to do, and nothing taken for the user's.
    pc.run(&both, NAMES);
    assert!(pc.journal().entries.iter().all(|e| e.guessed && !e.users));
    pc.disk = first;
    pc.run(&both, BARE);
    pc.run(&Lanes::UNUSED, BARE);
    assert_eq!(pc.all(), before);

    // What the helper's journal says is no guess, unless it was one there.
    for guess in [false, true] {
        let mut pc = Pc {
            sides: cable(),
            ..Pc::default()
        };
        pc.run(&both, NAMES);
        let mut helpers = pc.disk.take().expect("a journal");
        for entry in &mut helpers.entries {
            entry.guessed = guess;
        }
        let mut journal = Journal::default();
        let steps = plan(&journal, &helpers, &pc.sides, &both, NAMES);
        carry_out(&mut journal, steps, &mut pc);
        assert!(journal.entries.iter().all(|entry| entry.guessed == guess));
    }
}

/// Every state two accounts can bring the cable to, each run of either cut off anywhere or not:
/// a name of the user's is on its device or in a journal that will put it back, and is on the
/// device again once neither account has a use for the cable. And one account alone never takes
/// what it did itself for the user's hand (VI-1, VI-2).
#[test]
fn two_accounts_cut_off_anywhere_lose_no_name() {
    const OWN: [(&str, &str); 2] = [(WIDE, "Mine"), (OUT, "Voice")];
    type State = (Vec<Side>, [Option<Journal>; 2]);
    let step = |(sides, disks): &State, who: usize, lanes: &Lanes, cut: Option<usize>| -> State {
        let mut pc = Pc {
            sides: sides.clone(),
            disk: disks[who].clone(),
            left: cut,
            ..Pc::default()
        };
        pc.run(lanes, NAMES);
        let mut disks = disks.clone();
        disks[who] = pc.disk;
        (pc.sides, disks)
    };
    let own = |sides: &[Side]| -> bool {
        OWN.iter()
            .all(|(id, name)| sides.iter().any(|s| s.id == *id && s.name == *name))
    };
    // For two accounts one lane is enough: the sides do not meet, and both make 1600 states.
    let speakers = lanes(Some(WIDE), None);
    let both = lanes(Some(WIDE), Some(OUT));
    for (accounts, named) in [(1, &both), (2, &speakers)] {
        let mut sides = cable();
        for side in &mut sides {
            if let Some((_, name)) = OWN.iter().find(|(id, _)| *id == side.id) {
                side.name = (*name).into();
            }
        }
        let mut states: Vec<State> = vec![(sides, [None, None])];
        let mut at = 0;
        while at < states.len() {
            let state = states[at].clone();
            at += 1;
            let entries = || state.1.iter().flatten().flat_map(|j| &j.entries);
            for (id, name) in OWN {
                let kept = state.0.iter().any(|s| s.id == id && s.name == name)
                    || entries().any(|e| e.id == id && e.before == name && !e.users && !e.guessed);
                assert!(kept, "{name} is lost: {state:?}");
            }
            if accounts == 1 {
                assert!(entries().all(|e| !e.users && !e.guessed), "{state:?}");
            }
            let mut done = state.clone();
            for who in 0..accounts {
                done = step(&done, who, &Lanes::UNUSED, None);
            }
            assert!(own(&done.0), "{state:?} ends as {done:?}");
            for who in 0..accounts {
                for lanes in [named, &Lanes::UNUSED] {
                    for cut in (0..6).map(Some).chain([None]) {
                        let next = step(&state, who, lanes, cut);
                        if !states.contains(&next) {
                            states.push(next);
                        }
                    }
                }
            }
        }
        assert!(at > 5 * accounts, "{at} states");
    }
}

#[test]
fn an_endpoint_that_is_away_keeps_its_entry() {
    let both = lanes(Some(WIDE), Some(OUT));
    let mut pc = pc();
    pc.run(&both, NAMES);
    let out = pc.sides.pop().expect("the way out");
    pc.run(&both, OFF);
    assert_eq!(pc.journal().entries.len(), 1);
    pc.sides.push(out);
    pc.run(&Lanes::default(), OFF);
    assert_eq!(pc.sides, cable());
}

#[test]
fn vb_cable_is_known_by_its_service_or_hardware_id() {
    assert!(is_vb_cable(Some("vbaudiovacmme"), &[]));
    assert!(is_vb_cable(None, &["VBAudioVACWDM".into()]));
    assert!(!is_vb_cable(
        Some("IntcAzAudAddService"),
        &["HDAUDIO".into()]
    ));
    assert!(!is_vb_cable(None, &[]));
    assert_eq!(vb_audio("2- VB-Audio Virtual Cable"), Some(VbAudio::Cable));
    assert_eq!(vb_audio("VB-Audio Cable B"), Some(VbAudio::Other));
    assert_eq!(vb_audio("Virtual Audio Cable"), None);
}

#[test]
fn a_gone_cable_is_known_by_the_names_it_was_given() {
    for label in [
        "CrossFX Output",
        "CrossFX Input",
        "CrossFX Input (CrossFX)",
        "CrossFX Input ()",
    ] {
        assert!(is_our_label(label), "{label}");
    }
    for label in [
        "CrossFX",
        "CrossFX Input (Realtek)",
        "Speakers",
        "My CrossFX Input",
    ] {
        assert!(!is_our_label(label), "{label}");
    }
}

#[test]
fn what_is_told_names_the_devices_as_windows_shows_them() {
    let both = lanes(Some(WIDE), Some(OUT));
    let mut pc = pc();
    pc.run(&both, BARE);
    let told = CableNames::of(&pc.journal(), &pc.sides, &both);
    let rows: Vec<(&str, &str)> = told
        .sides
        .iter()
        .map(|side| (side.now.as_str(), side.before.as_str()))
        .collect();
    assert_eq!(
        rows,
        [
            (OUTPUT, "CABLE In 16ch (VB-Audio Virtual Cable)"),
            (
                "CABLE Input (VB-Audio Virtual Cable)",
                "CABLE Input (VB-Audio Virtual Cable)"
            ),
            (INPUT, "CABLE Output (VB-Audio Virtual Cable)"),
        ]
    );
    assert_eq!(told.microphone.as_deref(), Some(INPUT));
    assert_eq!(told.given().map(|side| side.now.as_str()), Some(INPUT));
    // With the speakers alone on the cable, no word of the microphone.
    let told = CableNames::of(&pc.journal(), &pc.sides, &lanes(Some(WIDE), None));
    assert_eq!(told.microphone, None);
    assert_eq!(told.given().map(|side| side.now.as_str()), Some(OUTPUT));
}

#[test]
fn the_switches_read_leniently_and_are_written_only_when_moved() {
    let read = |text: &str| toml::from_str::<crate::Settings>(text).expect("settings");
    let settings = read("");
    assert!(settings.cable_names && !settings.cable_names_bare && !settings.cable_names_told);
    let text = toml::to_string(&settings).expect("text");
    assert!(!text.contains("cable_names"), "{text}");
    let settings =
        read("cable_names = \"no\"\ncable_names_bare = 1\ncable_names_told = []\npower = false\n");
    assert!(settings.cable_names && !settings.cable_names_bare && !settings.cable_names_told);
    assert!(!settings.power, "the rest of the file is read");
    let moved = read("cable_names = false\ncable_names_bare = true\ncable_names_told = true\n");
    assert_eq!(
        moved.cable_names_wish(),
        Wish {
            names: false,
            bare: true
        }
    );
    let text = toml::to_string(&moved).expect("text");
    for line in [
        "cable_names = false",
        "cable_names_bare = true",
        "cable_names_told = true",
    ] {
        assert!(text.contains(line), "{text}");
    }
}

#[test]
fn a_journal_of_a_later_version_or_none_reads() {
    let text = "later = 1\n[[entries]]\nid = \"x\"\nwhat = \"name\"\nbefore = \"a\"\nafter = \"b\"\nnew = 2\n";
    assert_eq!(Journal::parse(text).map(|j| j.entries.len()), Ok(1));
    assert_eq!(Journal::parse(""), Ok(Journal::default()));
    assert!(Journal::parse("entries = 3").is_err());
    // A guess is said only where there is one.
    let mut journal = Journal::parse(text).expect("a journal");
    assert!(!journal.render().expect("text").contains("guessed"));
    journal.entries[0].guessed = true;
    let text = journal.render().expect("text");
    assert_eq!(Journal::parse(&text), Ok(journal));
    assert_eq!(Journal::default().render(), None);
}

#[test]
fn a_name_nobody_recorded_is_the_one_its_cable_lacks() {
    use DeviceDirection::{Input, Output};
    assert_eq!(factory_name(Input, []), "CABLE Output");
    assert_eq!(factory_name(Output, []), "CABLE Input");
    assert_eq!(factory_name(Output, ["CABLE In 16ch"]), "CABLE Input");
    assert_eq!(factory_name(Output, ["CABLE Input"]), "CABLE In 16ch");
    assert_eq!(factory_name(Output, ["Games"]), "CABLE In 16ch");
}

#[test]
fn a_cable_known_by_its_adapter_s_name_alone_keeps_it() {
    let mut pc = pc();
    pc.sides.extend(second());
    let mic = format!("{OUT}-a");
    pc.run(&lanes(Some(WIDE), Some(&mic)), BARE);
    assert_eq!((pc.name(WIDE), pc.name(&mic)), (OUTPUT, INPUT));
    assert_eq!(pc.side(WIDE).adapter, "");
    assert_eq!(pc.side(&mic).adapter, "VB-Audio Cable A");
}
