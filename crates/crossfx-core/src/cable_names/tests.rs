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
        if self.killed_at.is_some_and(|at| self.writes > at) {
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

fn lanes(output: Option<&str>, input: Option<&str>) -> Lanes {
    Lanes {
        output: output.map(str::to_owned),
        input: input.map(str::to_owned),
    }
}

fn names_of(pc: &Pc) -> Vec<&str> {
    pc.sides.iter().map(|side| side.name.as_str()).collect()
}

#[test]
fn the_cable_gets_its_three_names_and_each_is_in_the_journal_first() {
    let mut pc = pc();
    let outcome = pc.run(&lanes(Some(IN), Some(IN)), NAMES);
    assert_eq!(names_of(&pc), [OUTPUT, OUTPUT_16CH, INPUT]);
    assert_eq!(outcome.refused, None);
    assert_eq!(outcome.changes.len(), 3);
    assert_eq!(pc.log[..2], ["keep", "write CrossFX Output"]);
    assert!(pc.journal().entries.iter().all(|entry| entry.done));
    assert!(pc.sides.iter().all(|side| side.adapter == ADAPTER));
    // A second run has nothing to do.
    let log = pc.log.len();
    assert_eq!(
        pc.run(&lanes(Some(IN), Some(IN)), NAMES),
        Outcome::default()
    );
    assert_eq!(pc.log.len(), log);
}

#[test]
fn turning_it_off_puts_every_byte_back_and_empties_the_journal() {
    let mut pc = pc();
    pc.side(OUT).name = "Мой кабель  é ".into();
    let before = pc.all();
    pc.run(&lanes(Some(IN), None), BARE);
    assert!(pc.sides.iter().all(|side| side.adapter.is_empty()));
    pc.run(&lanes(Some(IN), None), OFF);
    assert_eq!(pc.all(), before);
    assert_eq!(pc.disk, None);
    // Likewise with no lane on the cable any more, and by the uninstall.
    pc.run(&lanes(Some(IN), None), BARE);
    pc.run(&Lanes::default(), OFF);
    assert_eq!(pc.all(), before);
    pc.run(&lanes(Some(IN), None), BARE);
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
fn without_a_lane_on_a_cable_nothing_is_done() {
    let mut pc = pc();
    assert_eq!(pc.run(&Lanes::default(), BARE), Outcome::default());
    assert_eq!(pc.run(&lanes(Some("{speakers}"), None), BARE).changes, []);
    assert_eq!(pc.log, [""; 0]);
    // Names given before stay while the lanes are elsewhere.
    pc.run(&lanes(Some(IN), None), NAMES);
    pc.run(&Lanes::default(), NAMES);
    assert_eq!(pc.name(IN), OUTPUT);
    assert_eq!(
        CableNames::of(&Journal::default(), &cable(), &Lanes::default()),
        CableNames::default()
    );
}

#[test]
fn the_other_cable_is_not_touched() {
    let mut pc = pc();
    pc.sides.extend(second());
    let other = pc.all()[3..].to_vec();
    pc.run(&lanes(Some(IN), None), BARE);
    assert_eq!(pc.all()[3..], other);
}

#[test]
fn two_lanes_on_two_cables_name_a_side_of_each() {
    let mut pc = pc();
    pc.sides.extend(second());
    let mic = format!("{IN}-a");
    pc.run(&lanes(Some(IN), Some(&mic)), NAMES);
    assert_eq!(
        names_of(&pc),
        [OUTPUT, OUTPUT_16CH, "CABLE Output", "CABLE Input", INPUT]
    );
    // The microphone lane off for now: its name stays where it is.
    pc.run(&lanes(Some(IN), None), NAMES);
    assert_eq!(pc.name(&format!("{OUT}-a")), INPUT);
    // Moved to the first cable for good: the name moves with it, and is on one device only.
    pc.run(&lanes(Some(IN), Some(IN)), NAMES);
    assert_eq!(
        names_of(&pc),
        [OUTPUT, OUTPUT_16CH, INPUT, "CABLE Input", "CABLE Output"]
    );
}

#[test]
fn a_name_the_user_gave_is_theirs_until_the_switch_is_turned_anew() {
    let mut pc = pc();
    let both = lanes(Some(IN), Some(IN));
    pc.run(&both, NAMES);
    pc.side(OUT).name = "Voice".into();
    assert_eq!(pc.run(&both, NAMES).changes, []);
    assert_eq!(pc.name(OUT), "Voice");
    // Also when it is the very name it had.
    pc.side(IN).name = "CABLE Input".into();
    pc.run(&both, NAMES);
    assert_eq!(pc.name(IN), "CABLE Input");
    pc.run(&both, BARE);
    assert_eq!(pc.side(IN).adapter, ADAPTER);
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
    let both = lanes(Some(IN), Some(IN));
    pc.run(&both, NAMES);
    // Updated in place: the same endpoints, VB-Audio's names, a later driver.
    for (side, old) in pc.sides.iter_mut().zip(cable()) {
        side.name = old.name;
        side.installed = 8;
    }
    pc.run(&both, NAMES);
    assert_eq!(names_of(&pc), [OUTPUT, OUTPUT_16CH, INPUT]);
    // Installed again: new endpoints. What the journal says of the old ones hurts nobody.
    pc.sides = cable();
    for side in &mut pc.sides {
        side.id.push_str("-new");
    }
    let new = format!("{IN}-new");
    pc.run(&lanes(Some(&new), Some(&new)), NAMES);
    assert_eq!(names_of(&pc), [OUTPUT, OUTPUT_16CH, INPUT]);
    pc.run(&lanes(Some(&new), Some(&new)), OFF);
    assert_eq!(
        names_of(&pc),
        ["CABLE Input", "CABLE In 16ch", "CABLE Output"]
    );
}

#[test]
fn a_run_killed_at_any_write_is_finished_or_undone_by_the_next() {
    let both = lanes(Some(IN), Some(IN));
    for at in 0..6 {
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
                    [OUTPUT, OUTPUT_16CH, INPUT],
                    "killed at {at}"
                );
                pc.run(&both, OFF);
                assert_eq!(pc.sides, cable(), "killed at {at}");
            }
        }
    }
}

#[test]
fn a_refusal_changes_nothing_and_is_told() {
    let both = lanes(Some(IN), Some(IN));
    for refused in [IN, WIDE, OUT] {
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
    let outcome = pc.run(&lanes(Some(IN), Some(IN)), BARE);
    assert_eq!(outcome.refused, Some(Refusal::AccessDenied));
    assert_eq!(outcome.changes.len(), 3);
    assert_eq!(names_of(&pc), [OUTPUT, OUTPUT_16CH, INPUT]);
    assert!(pc.sides.iter().all(|side| side.adapter == ADAPTER));
}

#[test]
fn no_journal_no_change() {
    let mut pc = pc();
    pc.no_disk = true;
    let outcome = pc.run(&lanes(Some(IN), Some(IN)), BARE);
    assert!(matches!(outcome.refused, Some(Refusal::NoJournal(_))));
    assert_eq!(pc.sides, cable());
    assert_eq!(pc.log, [""; 0]);
}

#[test]
fn empty_brackets_are_filled_with_crossfxs_name() {
    let mut pc = pc();
    pc.brackets = true;
    let both = lanes(Some(IN), Some(IN));
    assert_eq!(pc.run(&both, BARE).refused, None);
    assert!(pc.sides.iter().all(|side| side.adapter == "CrossFX"));
    assert_eq!(pc.run(&both, BARE), Outcome::default());
    assert_eq!(
        pc.journal().adapter_of(IN),
        Some(ADAPTER),
        "the cable is still known"
    );
    pc.run(&both, NAMES);
    assert!(pc.sides.iter().all(|side| side.adapter == ADAPTER));
}

#[test]
fn names_with_no_record_are_vb_cables_own() {
    let both = lanes(Some(IN), Some(IN));
    let mut pc = pc();
    pc.run(&both, BARE);
    pc.disk = None;
    // Another account of this PC: nothing is written, and its journal can put them back.
    assert_eq!(pc.run(&both, BARE).changes, []);
    pc.run(&both, OFF);
    assert_eq!(pc.sides, cable());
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
    assert_eq!(pc.sides, cable());
}

#[test]
fn the_helpers_journal_says_what_a_name_was() {
    let both = lanes(Some(IN), Some(IN));
    let mut pc = pc();
    pc.side(IN).name = "Games".into();
    pc.run(&both, NAMES);
    let helpers = pc.disk.take().expect("a journal");
    let mut journal = Journal::default();
    let steps = plan(&journal, &helpers, &pc.sides, &both, NAMES);
    carry_out(&mut journal, steps, &mut pc);
    pc.run(&both, OFF);
    assert_eq!(pc.name(IN), "Games");
}

#[test]
fn an_endpoint_that_is_away_keeps_its_entry() {
    let both = lanes(Some(IN), Some(IN));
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
        "CrossFX Output 16ch",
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
    let both = lanes(Some(IN), Some(IN));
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
            (OUTPUT, "CABLE Input (VB-Audio Virtual Cable)"),
            (OUTPUT_16CH, "CABLE In 16ch (VB-Audio Virtual Cable)"),
            (INPUT, "CABLE Output (VB-Audio Virtual Cable)"),
        ]
    );
    assert_eq!(told.microphone.as_deref(), Some(INPUT));
    assert_eq!(told.given().map(|side| side.now.as_str()), Some(INPUT));
    // With the speakers alone on the cable, no word of the microphone.
    let told = CableNames::of(&pc.journal(), &pc.sides, &lanes(Some(IN), None));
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
