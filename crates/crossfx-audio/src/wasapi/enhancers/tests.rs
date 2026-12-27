use std::cell::Cell;

use super::*;

#[derive(Default)]
struct Source {
    asked_packs: Cell<usize>,
    no_pack: bool,
    /// The products whose settings say whether they level the volume.
    levels: Vec<(&'static str, bool)>,
}

fn file(path: &str, company: &str) -> names::EffectFile {
    names::EffectFile {
        path: path.to_owned(),
        company: company.to_owned(),
        product: String::new(),
    }
}

/// The owner's PC in short: `real` with its maker's effects, a headphone output with Dolby Atmos,
/// and a device Windows does not answer for.
impl EffectsSource for Source {
    fn spatial(&self, path: &str) -> Option<(bool, String)> {
        assert!(path.starts_with(r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}."));
        if path.contains("real") {
            Some((true, "{00000000-0000-0000-0000-000000000000}".to_owned()))
        } else if path.contains("atmos") {
            Some((true, "{1459AC38-3875-49BF-BB59-0FE80F4D395D}".to_owned()))
        } else {
            None
        }
    }

    fn kinds(&self, path: &str) -> Option<Vec<i32>> {
        path.contains("real").then(|| vec![7, 9, 15])
    }

    fn installed(&self, id: &str) -> Vec<names::EffectFile> {
        if id.contains("real") {
            vec![
                file("a", "Dolby Laboratories"),
                file("b", "Realtek Semiconductor Corp."),
                file("c", "Dolby Laboratories"),
                file("d", "Microsoft Corporation"),
            ]
        } else {
            Vec::new()
        }
    }

    fn levels_volume(&self, _: &str, product: &str) -> Option<bool> {
        let known = self.levels.iter().find(|(name, _)| *name == product);
        known.map(|(_, levels)| *levels)
    }

    fn enhancements_disabled(&self, _: &str) -> Option<bool> {
        None
    }

    fn voice_clarity_pack(&self) -> Option<String> {
        self.asked_packs.set(self.asked_packs.get() + 1);
        (!self.no_pack).then(|| "pack".to_owned())
    }

    fn pack_status(&self, pack: &str, path: &str) -> Option<i32> {
        assert_eq!(pack, "pack");
        assert!(path.ends_with(CAPTURE_CLASS));
        path.contains("fifine").then_some(1)
    }
}

fn wanted(id: &str, direction: DeviceDirection) -> Wanted {
    Wanted {
        id: id.to_owned(),
        label: id.to_uppercase(),
        direction,
    }
}

#[test]
fn the_interface_path_is_the_endpoint_s_in_its_own_class() {
    assert_eq!(
        interface_path("{0.0.0.00000000}.{a}", DeviceDirection::Output),
        r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{a}#{e6327cad-dcec-4949-ae8a-991e976a79d2}"
    );
    assert_eq!(
        interface_path("{0.0.1.00000000}.{b}", DeviceDirection::Input),
        r"\\?\SWD#MMDEVAPI#{0.0.1.00000000}.{b}#{2eef81be-33fa-4800-9670-1cd474972c3f}"
    );
}

#[test]
fn a_read_turns_the_answers_into_facts_and_no_answer_into_nothing_known() {
    use DeviceDirection::{Input, Output};
    let devices = [
        wanted("{0.0.0.00000000}.{real}", Output),
        wanted("{0.0.0.00000000}.{atmos}", Output),
        wanted("{0.0.0.00000000}.{mute}", Output),
        wanted("{0.0.1.00000000}.{fifine}", Input),
        wanted("{0.0.1.00000000}.{other}", Input),
    ];
    let source = Source::default();
    let facts = read(&source, &devices);
    assert_eq!(source.asked_packs.get(), 1, "once for all microphones");
    let [real, atmos, mute] = &facts.outputs[..] else {
        panic!("{facts:?}");
    };
    assert_eq!(real.label, "{0.0.0.00000000}.{REAL}");
    assert_eq!(real.spatial, Some(Spatial::Off));
    assert_eq!(real.products, ["Dolby", "Realtek"]);
    let kinds: Option<Vec<_>> = real
        .kinds
        .as_ref()
        .map(|kinds| kinds.iter().map(|kind| kind.key()).collect());
    assert_eq!(
        kinds,
        Some(vec![
            "loudness_equalizer",
            "virtual_surround",
            "speaker_protection"
        ])
    );
    assert_eq!(
        atmos.spatial.map(Spatial::key),
        Some("Dolby Atmos for Headphones")
    );
    assert_eq!((mute.spatial, mute.kinds.as_ref()), (None, None));
    let clarity: Vec<_> = facts
        .microphones
        .iter()
        .map(|microphone| microphone.voice_clarity)
        .collect();
    assert_eq!(clarity, [Some(VoiceClarity::Enabled), None]);
    // A Windows without the pack.
    let facts = read(
        &Source {
            no_pack: true,
            ..Source::default()
        },
        &devices,
    );
    assert!(
        facts
            .microphones
            .iter()
            .all(|microphone| microphone.voice_clarity.is_none())
    );
}

/// Dolby's effect declares a leveler of no strength as one that runs ("Game" on the owner's laptop).
#[test]
fn a_declared_levelling_goes_only_when_every_maker_says_nothing_is_levelled() {
    let levelling = |levels: &[(&'static str, bool)]| {
        let source = Source {
            levels: levels.to_vec(),
            ..Source::default()
        };
        let facts = read(
            &source,
            &[wanted("{0.0.0.00000000}.{real}", DeviceDirection::Output)],
        );
        let kinds = facts.outputs[0].kinds.clone().expect("known");
        assert!(kinds.contains(&Kind::VirtualSurround), "the others stay");
        kinds.contains(&Kind::LoudnessEqualizer)
    };
    assert!(!levelling(&[("Dolby", false), ("Realtek", false)]));
    assert!(levelling(&[("Dolby", true), ("Realtek", false)]));
    assert!(levelling(&[("Dolby", false), ("Realtek", true)]));
    // Unknown is not "off".
    assert!(levelling(&[("Dolby", false)]));
    assert!(levelling(&[]));
}
