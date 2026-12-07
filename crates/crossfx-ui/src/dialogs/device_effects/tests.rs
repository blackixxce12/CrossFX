use super::*;
use crate::dialogs::settings::{NavIcons, SettingsDialog, SettingsState, WINDOW_SIZE};
use crossfx_core::enhancers::{
    EffectLanes, Kind, MicrophoneFacts, Processing, findings, findings_at,
};
use crossfx_core::{Platform, Settings, ThemeMode};
use egui::{Event, PointerButton, Pos2};

const REAL: &str = "Speakers (Realtek(R) Audio)";
const VIRTUAL: &str = "FxSound Speakers";
const SONIC: Option<Spatial> = Some(Spatial::On(Some("Windows Sonic for Headphones")));
const ON: Processing = Processing {
    power: true,
    noise_reduction: true,
};

/// The owner's PC as it was read on 2026-12-07, the endpoints' IDs standing for themselves.
fn this_pc() -> DeviceEffects {
    let output = |id: &str, label: &str, kinds: &[i32], products: &[&str]| OutputFacts {
        id: id.to_owned(),
        label: label.to_owned(),
        spatial: Some(Spatial::Off),
        kinds: Some(kinds.iter().copied().map(Kind::of).collect()),
        products: products.iter().map(|&name| name.to_owned()).collect(),
        ..OutputFacts::default()
    };
    DeviceEffects {
        answers: 0,
        facts: Some(EffectFacts {
            outputs: vec![
                output("r", REAL, &[7, 9, 15], &["Dolby", "Realtek"]),
                output("v", VIRTUAL, &[6], &["Somebody"]),
            ],
            microphones: vec![MicrophoneFacts {
                id: "m".to_owned(),
                label: "Microphone (fifine)".to_owned(),
                voice_clarity: Some(VoiceClarity::Enabled),
                program: None,
            }],
        }),
        lanes: EffectLanes {
            output_runs: true,
            real: Some("r".to_owned()),
            virtual_output: Some("v".to_owned()),
            virtual_channels: Some(2),
            input_runs: true,
            microphone: Some("m".to_owned()),
            raw: Some(true),
            cable: None,
        },
    }
}

fn pane(effects: DeviceEffects, found: Vec<Finding>) -> DeviceEffectsPane {
    DeviceEffectsPane {
        effects,
        findings: found
            .into_iter()
            .map(|finding| ShownFinding {
                finding,
                kept: false,
            })
            .collect(),
        own_page: true,
    }
}

fn found(effects: DeviceEffects) -> DeviceEffectsPane {
    let found = findings(&effects, ON);
    pane(effects, found)
}

/// Both notices: spatial sound on at both devices, and the microphone not taken RAW.
fn both_findings() -> DeviceEffectsPane {
    let mut effects = this_pc();
    for output in &mut effects.facts.as_mut().expect("facts").outputs {
        output.spatial = SONIC;
    }
    effects.lanes.raw = Some(false);
    found(effects)
}

#[test]
fn this_pc_reads_as_facts_and_a_remark_without_a_button() {
    let text = |text: &str| Block::Text(text.to_owned());
    let device = |text: &str| Block::Device(text.to_owned());
    assert_eq!(
        found(this_pc()).blocks(),
        [
            Block::Rule(
                "Switch spatial sound on at Speakers (Realtek(R) Audio) and leave it off at \
                 FxSound Speakers."
                    .to_owned()
            ),
            text(
                "Games and films in 5.1 or 7.1 then reach you as stereo. If that matters to you, \
                 try switching it on only at FxSound Speakers."
            ),
            device(
                "Speakers (Realtek(R) Audio): spatial sound off; working now: volume levelling, \
                 virtual surround; installed effects: Dolby, Realtek"
            ),
            text(DEVICE_EFFECTS_REMARK),
            device("FxSound Speakers: spatial sound off"),
            device(
                "Microphone (fifine): Voice Clarity is on for other programs; CrossFX takes this \
                 microphone without it"
            ),
        ]
    );
}

#[test]
fn the_two_notices_have_their_buttons_until_they_are_kept() {
    let mut pane = both_findings();
    let buttons = |pane: &DeviceEffectsPane| -> Vec<(FindingId, String, String)> {
        pane.blocks()
            .into_iter()
            .filter_map(|block| match block {
                Block::Buttons(finding, there) => Some((finding.id, finding.change, there)),
                _ => None,
            })
            .collect()
    };
    assert_eq!(
        buttons(&pane),
        [
            (
                FindingId::SpatialTwice,
                "v".to_owned(),
                SWITCH_SPATIAL_OFF.to_owned()
            ),
            (
                FindingId::VoiceTwice,
                "m".to_owned(),
                SWITCH_CLARITY_OFF.to_owned()
            ),
        ]
    );
    let said = "Spatial sound is on at both Speakers (Realtek(R) Audio) and FxSound Speakers. \
                Switch it off at FxSound Speakers.";
    assert!(pane.blocks().contains(&Block::Text(said.to_owned())));
    // Where the list of devices opens, the device's name goes before what to do.
    pane.own_page = false;
    assert_eq!(
        buttons(&pane)[0].2,
        format!("{VIRTUAL}. {SWITCH_SPATIAL_OFF}")
    );
    for finding in &mut pane.findings {
        finding.kept = true;
    }
    assert!(buttons(&pane).is_empty());
    assert!(pane.blocks().contains(&Block::Text(said.to_owned())));
}

#[test]
fn with_spatial_sound_at_the_virtual_device_the_rule_and_the_findings_turn_round() {
    let mut effects = this_pc();
    effects.facts.as_mut().expect("facts").outputs[0].spatial = SONIC;
    let found = findings_at(SpatialPlace::Virtual, &effects, ON);
    assert_eq!(found[0].id, FindingId::SpatialOtherPlace);
    assert_eq!(
        finding_text_at(SpatialPlace::Virtual, &effects, &found[0]).as_deref(),
        Some(
            "Spatial sound is on at Speakers (Realtek(R) Audio). If you don't like the sound, \
             switch it off there and on at FxSound Speakers."
        )
    );
    let blocks = pane(effects, found).blocks_at(SpatialPlace::Virtual);
    assert_eq!(
        blocks[0],
        Block::Rule(tr_args(SPATIAL_RULE, &[VIRTUAL, REAL]))
    );
    assert!(
        matches!(&blocks[1], Block::Device(_)),
        "the price is the real device's alone: {blocks:?}"
    );
}

#[test]
fn what_is_unknown_is_left_out_and_nothing_at_all_says_so() {
    let nothing = [Block::Text(NOTHING_KNOWN.to_owned())];
    assert_eq!(DeviceEffectsPane::default().blocks(), nothing);
    // The lanes switched off.
    let mut effects = this_pc();
    effects.lanes = EffectLanes::default();
    assert_eq!(found(effects).blocks(), nothing);
    // A Windows without the spatial classes: no rule, and no word on it.
    let mut effects = this_pc();
    for output in &mut effects.facts.as_mut().expect("facts").outputs {
        output.spatial = None;
    }
    effects.facts.as_mut().expect("facts").microphones[0].voice_clarity = None;
    assert_eq!(
        found(effects).blocks(),
        [
            Block::Device(
                "Speakers (Realtek(R) Audio): working now: volume levelling, virtual surround; \
                 installed effects: Dolby, Realtek"
                    .to_owned()
            ),
            Block::Text(DEVICE_EFFECTS_REMARK.to_owned()),
        ]
    );
    // A cable of eight channels loses nothing.
    let mut effects = this_pc();
    effects.lanes.virtual_channels = Some(8);
    assert!(matches!(found(effects).blocks()[1], Block::Device(_)));
}

struct Window {
    ctx: egui::Context,
    assets: AssetCache,
    icons: NavIcons,
}

impl Window {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .drop_without_applying_deltas();
        Self {
            ctx,
            assets: AssetCache::new(),
            icons: NavIcons::new(),
        }
    }

    fn frame(
        &mut self,
        state: &SettingsState,
        events: Vec<Event>,
    ) -> (Vec<SettingsAction>, Vec<(String, Rect)>) {
        let outer = Rect::from_min_size(Pos2::ZERO, WINDOW_SIZE);
        let input = egui::RawInput {
            screen_rect: Some(outer),
            events,
            ..Default::default()
        };
        let mut actions = Vec::new();
        let mut output = self.ctx.run_ui(input, |ui| {
            let palette = Palette::new(ThemeMode::Dark);
            let shown = SettingsDialog::new(state).show(
                ui,
                outer,
                palette,
                &mut self.assets,
                &mut self.icons,
            );
            actions.extend(shown.actions);
        });
        let texts = crate::views::testing::texts(&std::mem::take(&mut output.shapes))
            .into_iter()
            .map(|(text, rect, _)| (text, rect))
            .collect();
        output.drop_without_applying_deltas();
        (actions, texts)
    }

    /// Click the last text `label` painted: the topmost.
    fn click(&mut self, state: &SettingsState, label: &str) -> Vec<SettingsAction> {
        let (_, texts) = self.frame(state, Vec::new());
        let pos = texts
            .iter()
            .rfind(|(text, _)| text == label)
            .unwrap_or_else(|| panic!("{label} in {texts:?}"))
            .1
            .center();
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        let mut all = Vec::new();
        for events in [
            vec![Event::PointerMoved(pos)],
            vec![press(true)],
            vec![press(false)],
        ] {
            all.extend(self.frame(state, events).0);
        }
        all
    }
}

#[test]
fn settings_audio_opens_the_dialog_on_windows_and_its_buttons_ask_for_what_they_say() {
    let mut state = SettingsState::new(Settings::default());
    let mut window = Window::new();
    state.platform = Platform::LINUX;
    let (_, texts) = window.frame(&state, Vec::new());
    assert!(texts.iter().all(|(text, _)| text != "Device effects…"));

    state.platform = Platform::WINDOWS;
    assert_eq!(
        window.click(&state, "Device effects…"),
        [SettingsAction::ShowDeviceEffects]
    );
    state.device_effects = both_findings();
    state.device_effects_open = true;
    let voice = state.device_effects.findings[1].finding.clone();
    // The microphone's buttons are the lower ones.
    assert_eq!(
        window.click(&state, OPEN_WINDOWS_SETTINGS),
        [SettingsAction::OpenWindowsSettings(
            "m".to_owned(),
            DeviceDirection::Input
        )]
    );
    assert_eq!(
        window.click(&state, KEEP),
        [SettingsAction::KeepDeviceEffect(voice)]
    );
    let escape = Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    assert_eq!(
        window.frame(&state, vec![escape]).0,
        [SettingsAction::CloseDeviceEffects],
        "Settings stays open"
    );
}
