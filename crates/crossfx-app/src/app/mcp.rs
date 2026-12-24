//! The controller's side of the assistant (MCP) tools, and the assistant configuration snippet.
//!
//! `App::mcp_call` is called on the GUI thread only, from `Runtime::tick`. Every read and write
//! acts on the output (speakers) lane, whichever lane the window is editing, through the same
//! [`UiAction`] path the window, the command line, D-Bus and the tray use. The governor's
//! envelope is enforced here; `select_preset` and `select_output_device` check the target preset
//! before applying anything and refuse whole rather than clamping it.

use super::*;
use crate::mcp::governor::{Decision, LimitReason, Param, ParamValues, Violation};
use crate::mcp::{McpError, McpErrorCode, McpOp, McpResult, McpSpeedMode, clean_text, round3};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

/// A snapshot of the output lane's editable controls.
struct OutputSnapshot {
    master_gain_db: f32,
    effects: [f32; Effect::COUNT],
    eq_on: bool,
    eq_bands: Vec<EqBand>,
    preset_name: Option<String>,
    preset_modified: bool,
}

impl App {
    /// Run one assistant tool call on the GUI thread and return its structured result.
    pub fn mcp_call(&mut self, op: McpOp) -> McpResult {
        let saved = self.mcp_internal;
        self.mcp_internal = true;
        let result = match self.mcp_call_checked(op) {
            Ok(value) => McpResult::ok(value),
            Err(error) => McpResult::err(error),
        };
        self.mcp_internal = saved;
        result
    }

    /// A non-assistant action on output values made what is there now the user's ceiling for
    /// every governed parameter. Skipped inside an assistant call.
    pub(super) fn note_user_ceilings_all(&mut self) {
        if self.mcp_internal {
            return;
        }
        let values = self.output_param_values();
        self.governor.reset_all(&values);
    }

    /// The same for specific governed parameters.
    pub(super) fn note_user_ceilings_params(&mut self, params: &[Param]) {
        if self.mcp_internal {
            return;
        }
        let values = self.output_param_values();
        self.governor.reset_params(&values, params);
    }

    /// The same for every equalizer band (a band-count change re-reads the curve).
    pub(super) fn note_user_ceilings_bands(&mut self) {
        if self.mcp_internal {
            return;
        }
        let values = self.output_param_values();
        let params: Vec<Param> = (0..values.eq.len()).map(Param::Eq).collect();
        self.governor.reset_params(&values, &params);
    }

    /// The output lane's live band ladder, whether the window edits the speakers or has them
    /// parked while editing the microphone. Mirrors [`App::music_ladder`] for the output lane.
    pub(super) fn output_music_ladder(&self) -> Vec<f32> {
        let compat = self.music_compat();
        let count = (self.settings.num_bands as usize).clamp(1, crossfx_core::eq::MAX_BANDS);
        let bands = if self.state.direction == DeviceDirection::Output {
            Some(self.state.eq_bands.as_slice())
        } else {
            self.lane_controls[lane_index(DeviceDirection::Output)]
                .as_ref()
                .map(|controls| controls.eq_bands.as_slice())
        };
        if let Some(bands) = bands
            && bands.len() == count
        {
            bands.iter().map(|band| band.center_hz).collect()
        } else {
            ladder_in(count, compat)
        }
    }

    fn mcp_call_checked(&mut self, op: McpOp) -> Result<Value, McpError> {
        // The application does not trust the bridge to have validated the operation: a crafted
        // frame could carry any value or omit checks.
        crate::mcp::schema::validate_op(&op)?;
        if !self.settings.mcp_enabled {
            return Err(McpError::new(
                McpErrorCode::Disabled,
                "MCP is turned off in CrossFX. Turn it on in Settings > Assistant (MCP).",
            ));
        }
        let values = self.output_param_values();
        self.governor.sync(&values);
        match op {
            McpOp::GetStatus => Ok(self.mcp_status()),
            McpOp::ListPresets => Ok(self.mcp_list_presets()),
            McpOp::ListDevices => Ok(self.mcp_list_devices()),
            McpOp::ListApps => Ok(self.mcp_list_apps()),
            McpOp::SetPower { on } => self.mcp_set_power(on),
            McpOp::SelectPreset { preset } => self.mcp_select_preset(&preset),
            McpOp::SelectOutputDevice { device } => self.mcp_select_output_device(&device),
            McpOp::SetMasterGain { db } => self.mcp_set_master_gain(db),
            McpOp::SetBass { db } => self.mcp_set_bass(db),
            McpOp::SetEffects {
                clarity,
                ambience,
                surround,
                dynamic_boost,
            } => self.mcp_set_effects(clarity, ambience, surround, dynamic_boost),
            McpOp::SetEqBand { band, gain_db } => self.mcp_set_eq_band(band, gain_db),
            McpOp::SetSpeedMode { mode, rate } => self.mcp_set_speed_mode(mode, rate),
        }
    }

    /// The assistant configuration snippet for this executable, as compact JSON with the path
    /// escaped by `serde_json` (backslashes and spaces included).
    #[must_use]
    pub fn mcp_config_snippet(&self) -> String {
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("crossfx"));
        Self::mcp_config_snippet_for_exe(&exe)
    }

    /// The snippet for an explicit executable path, for tests and the window.
    #[must_use]
    pub fn mcp_config_snippet_for_exe(exe: &Path) -> String {
        let command = exe.to_string_lossy();
        let snippet = json!({
            "mcpServers": {
                "crossfx": {
                    "command": command,
                    "args": ["--mcp"],
                }
            }
        });
        serde_json::to_string(&snippet).unwrap_or_else(|_| "{}".to_owned())
    }

    // ---- output-lane snapshots ---------------------------------------------------------------

    fn output_snapshot(&self) -> OutputSnapshot {
        if self.state.direction == DeviceDirection::Output {
            let state = &self.state;
            let (preset_name, preset_modified) = state
                .preset()
                .map_or((None, false), |p| (Some(p.name.clone()), p.modified));
            OutputSnapshot {
                master_gain_db: state.master_gain_db,
                effects: state.effects,
                eq_on: state.eq_on,
                eq_bands: state.eq_bands.clone(),
                preset_name,
                preset_modified,
            }
        } else if let Some(controls) = &self.lane_controls[lane_index(DeviceDirection::Output)] {
            let (preset_name, preset_modified) = controls
                .selected_preset
                .and_then(|index| controls.presets.get(index))
                .map_or((None, false), |p| (Some(p.name.clone()), p.modified));
            OutputSnapshot {
                master_gain_db: controls.master_gain_db,
                effects: controls.effects,
                eq_on: controls.eq_on,
                eq_bands: controls.eq_bands.clone(),
                preset_name,
                preset_modified,
            }
        } else {
            let saved = self.lane_preset(DeviceDirection::Output);
            OutputSnapshot {
                master_gain_db: self.settings.master_gain,
                effects: [0.0; Effect::COUNT],
                eq_on: true,
                eq_bands: crossfx_core::eq::default_bands(),
                preset_name: saved.map(|(name, _)| name.to_owned()),
                preset_modified: saved.is_some_and(|(_, modified)| modified),
            }
        }
    }

    fn output_param_values(&self) -> ParamValues {
        let snapshot = self.output_snapshot();
        let effects = snapshot.effects;
        ParamValues {
            master_gain_db: f64::from(snapshot.master_gain_db),
            bass_db: f64::from(effects[Effect::Bass as usize]) * 1.5,
            effects: [
                f64::from(effects[Effect::Fidelity as usize]),
                f64::from(effects[Effect::Ambience as usize]),
                f64::from(effects[Effect::Surround as usize]),
                f64::from(effects[Effect::DynamicBoost as usize]),
            ],
            eq: snapshot
                .eq_bands
                .iter()
                .map(|band| f64::from(band.boost_db))
                .collect(),
        }
    }

    /// Whether the output lane's controls are currently reachable without loading them from
    /// scratch: either the window edits them, or it has parked them.
    fn output_controls_known(&self) -> bool {
        self.state.direction == DeviceDirection::Output
            || self.lane_controls[lane_index(DeviceDirection::Output)].is_some()
    }

    /// Run output-lane actions through the ordinary controller path while the window keeps the
    /// lane it is editing. An action whose target is already the exact state value is skipped, so
    /// a no-op assistant call does not mark the preset modified, schedule an autosave or dirty the
    /// settings.
    fn mcp_apply_actions(&mut self, actions: &[UiAction]) {
        let snapshot = self.output_controls_known().then(|| self.output_snapshot());
        let effective: Vec<UiAction> = actions
            .iter()
            .filter(|action| {
                let Some(snapshot) = snapshot.as_ref() else {
                    return true;
                };
                match action {
                    UiAction::SetMasterGain(value) => *value != snapshot.master_gain_db,
                    UiAction::SetEffect(effect, value) => snapshot
                        .effects
                        .get(*effect as usize)
                        .is_none_or(|current| *value != *current),
                    UiAction::SetBandGain(band, value) => snapshot
                        .eq_bands
                        .get(*band)
                        .is_none_or(|slot| *value != slot.boost_db),
                    _ => true,
                }
            })
            .cloned()
            .collect();
        if effective.is_empty() {
            return;
        }
        self.in_lane(DeviceDirection::Output, |app| app.handle(&effective));
    }

    // ---- read-only tools ---------------------------------------------------------------------

    fn mcp_status(&self) -> Value {
        let snapshot = self.output_snapshot();
        let values = self.output_param_values();
        let preset = snapshot
            .preset_name
            .as_deref()
            .map(|name| Value::String(clean_text(name)))
            .unwrap_or(Value::Null);
        let labels = output_device_labels(&self.state.devices);
        let output_device = self
            .state
            .selected_output
            .filter(|index| {
                self.state
                    .devices
                    .get(*index)
                    .is_some_and(|device| device.direction == DeviceDirection::Output)
            })
            .and_then(|index| labels.get(index))
            .filter(|label| !label.is_empty())
            .map(|label| Value::String(label.clone()))
            .unwrap_or(Value::Null);
        let output_devices: Vec<Value> = labels
            .iter()
            .filter(|label| !label.is_empty())
            .map(|label| Value::String(label.clone()))
            .collect();
        let effects = json!({
            "clarity": round3(f64::from(snapshot.effects[Effect::Fidelity as usize])),
            "ambience": round3(f64::from(snapshot.effects[Effect::Ambience as usize])),
            "surround": round3(f64::from(snapshot.effects[Effect::Surround as usize])),
            "dynamic_boost": round3(f64::from(snapshot.effects[Effect::DynamicBoost as usize])),
            "bass_db": round3(values.bass_db),
        });
        let eq_bands: Vec<Value> = snapshot
            .eq_bands
            .iter()
            .enumerate()
            .map(|(band, slot)| {
                json!({
                    "band": band,
                    "center_hz": round3(f64::from(slot.center_hz)),
                    "gain_db": round3(f64::from(slot.boost_db)),
                })
            })
            .collect();
        json!({
            "power": self.state.power,
            "preset": preset,
            "preset_modified": snapshot.preset_modified,
            "output_device": output_device,
            "output_devices": output_devices,
            "master_gain_db": round3(values.master_gain_db),
            "effects": effects,
            "eq_on": snapshot.eq_on,
            "eq_bands": eq_bands,
            "limits": self.governor.limits(&values),
            "sound_mode": self.mcp_sound_mode(),
            "speed_mode": self.mcp_speed_mode(),
            "version": crate::crash_test::display_version(),
        })
    }

    /// What carries the output lane now: `apo`, `cable`, `driver` (the FxSound driver, whoever
    /// installed it), or `none` while nothing does — no entry can run, the power or the lane is off,
    /// or it stands aside for another program. `None` on Linux and before the engine has said.
    fn mcp_sound_mode(&self) -> Option<&'static str> {
        use crossfx_core::audio_mode::Entry;
        if !crossfx_core::PLATFORM.audio_modes {
            return None;
        }
        let resolution = self.audio_mode()?;
        // Not `modes_halt`, which is of both lanes: a microphone somebody holds in exclusive mode
        // stops its own lane alone.
        let [held, _] = self.exclusive_hold();
        let runs = self.settings.lane_enabled(DeviceDirection::Output)
            && !self.power_ends_the_lane()
            && held.is_none()
            && self.stands_aside().is_none()
            && !self.waits_for_the_original();
        Some(match resolution.effective.filter(|_| runs) {
            Some(Entry::Apo) => "apo",
            Some(Entry::Cable) => "cable",
            Some(Entry::FxsoundCrossfx | Entry::FxsoundOther) => "driver",
            None => "none",
        })
    }

    /// Why the browser script cannot reach CrossFX, whatever it did before: the server it asks does
    /// not listen. For the assistant, without the ports' numbers; CrossFX keeps trying by itself.
    fn script_cannot_connect(&self) -> Option<&'static str> {
        Some(match self.browser_status().error?.as_str() {
            "ports_busy" => {
                "The CrossFX browser script cannot connect, so the mode would change nothing: \
                 other programs hold every port CrossFX can use for it. CrossFX keeps trying; the \
                 user can free one by closing such a program."
            }
            _ => {
                "The CrossFX browser script cannot connect, so the mode would change nothing: \
                 CrossFX could not start its side of the connection. CrossFX keeps trying; its \
                 log says what went wrong."
            }
        })
    }

    /// The speed mode for the assistant. Never what the user keeps to CrossFX's window or what a
    /// browser would tell of: the rules for sites, not even their number, the server's port, the
    /// script's key and links.
    fn mcp_speed_mode(&self) -> Value {
        let mode = self.speed_mode();
        json!({
            "mode": McpSpeedMode::from(mode).name(),
            "effective": McpSpeedMode::from(self.effective_speed_mode()).name(),
            "rate": self.settings.speed_rates().rate(mode),
            "keep_pitch": self.settings.speed_keep_pitch,
            "hidden": self.speed_modes_hidden(),
            "script_connected": !self.script_never_connected()
                && !self.script_silent()
                && self.script_cannot_connect().is_none(),
        })
    }

    fn mcp_list_presets(&self) -> Value {
        let selected = self
            .lane_preset(DeviceDirection::Output)
            .map(|(name, modified)| (name.to_owned(), modified));
        let presets: Vec<Value> = self
            .presets
            .entries()
            .iter()
            .map(|entry| {
                let chosen = selected
                    .as_ref()
                    .is_some_and(|(name, _)| name == &entry.name);
                json!({
                    "name": clean_text(&entry.name),
                    "built_in": entry.source == crossfx_preset::PresetSource::Factory,
                    "selected": chosen,
                    "modified": entry.modified || (chosen && selected.as_ref().is_some_and(|(_, m)| *m)),
                })
            })
            .collect();
        json!({"presets": presets})
    }

    fn mcp_list_devices(&self) -> Value {
        let selected_name = self
            .state
            .device_for(DeviceDirection::Output)
            .map(|device| device.name.as_str());
        let labels = output_device_labels(&self.state.devices);
        let devices: Vec<Value> = self
            .state
            .devices
            .iter()
            .zip(labels)
            .filter(|(device, _)| device.direction == DeviceDirection::Output)
            .map(|(device, label)| {
                json!({
                    "name": label,
                    "description": label,
                    "default": device.is_default,
                    "selected": selected_name == Some(device.name.as_str()),
                    "present": true,
                })
            })
            .collect();
        json!({"devices": devices})
    }

    fn mcp_list_apps(&self) -> Value {
        let apps: Vec<Value> = crate::app::list_apps(self.app_rules(), self.app_streams())
            .into_iter()
            .filter(|listed| listed.running[0])
            .filter_map(|listed| {
                // Only the application's display name is exposed: never fall back to its binary
                // or Flatpak identifier when the rule has no name.
                let name = clean_text(&listed.rule.key.name);
                if name.is_empty() {
                    return None;
                }
                let preset = listed
                    .rule
                    .has_preset(DeviceDirection::Output)
                    .then(|| clean_text(listed.rule.preset(DeviceDirection::Output)));
                let routed_preset = listed.routed[0].map(clean_text);
                Some(json!({
                    "name": name,
                    "preset": preset,
                    "routed_preset": routed_preset,
                }))
            })
            .collect();
        json!({"apps": apps})
    }

    // ---- writes ------------------------------------------------------------------------------

    fn mcp_set_power(&mut self, on: bool) -> Result<Value, McpError> {
        if on != self.state.power {
            self.handle(&[UiAction::TogglePower]);
            self.notify_power();
        }
        Ok(json!({"power": self.state.power}))
    }

    /// Choose the speed mode, and its rate with it, all or nothing. Unlike the command line, which
    /// leaves it to the notice in the window, a mode that nothing would play at is refused: the
    /// assistant would tell the user it worked.
    ///
    /// No ceiling of the governor's is concerned: the rate changes no level, and the reverb of
    /// `slowed_reverb` is mixed in at the strength the user set, which no tool changes, to a sound
    /// the governed levels have shaped already. It adds some loudness of its own all the same, up
    /// to about 2 dB at the full strength (the hall's dry gain of -1 dB and a wet sound nearly as
    /// loud), and the tool's description says so.
    fn mcp_set_speed_mode(
        &mut self,
        mode: McpSpeedMode,
        rate: Option<f64>,
    ) -> Result<Value, McpError> {
        let mode = crossfx_core::SpeedMode::from(mode);
        if self.speed_modes_hidden() {
            return Err(McpError::refused(SPEED_MODES_HIDDEN));
        }
        if mode.is_rate_mode() && self.script_never_connected() {
            return Err(McpError::refused(
                "The CrossFX browser script has never connected, so the mode would change nothing. \
                 Ask the user to install it in CrossFX: Settings > Browser.",
            ));
        }
        if let Some(why) = (self.script_cannot_connect()).filter(|_| mode.is_rate_mode()) {
            return Err(McpError::refused(why));
        }
        if let Some(rate) = rate {
            self.check_speed_rate(mode, rate)
                .map_err(|refusal| McpError::invalid(refusal.to_string()))?;
        }
        self.set_speed_mode(mode).map_err(McpError::refused)?;
        if let Some(rate) = rate {
            self.set_speed_rate(mode, rate);
        }
        Ok(json!({"speed_mode": self.mcp_speed_mode()}))
    }

    fn mcp_set_master_gain(&mut self, db: f64) -> Result<Value, McpError> {
        let before = self.output_param_values();
        let (actual, decision) = self.apply_mcp_param(&before, Param::Master, db, |value| {
            UiAction::SetMasterGain(value as f32)
        })?;
        let after = self.output_param_values();
        let mut value = single_result(
            "master_gain_db",
            db,
            actual,
            &decision,
            self.governor.limits(&after),
        );
        if let Some(object) = value.as_object_mut() {
            object.insert("master_gain_db".to_owned(), json!(round3(actual)));
        }
        Ok(value)
    }

    fn mcp_set_bass(&mut self, db: f64) -> Result<Value, McpError> {
        let before = self.output_param_values();
        let (actual, decision) = self.apply_mcp_param(&before, Param::Bass, db, |value_db| {
            UiAction::SetEffect(Effect::Bass, (value_db / 1.5) as f32)
        })?;
        let after = self.output_param_values();
        let mut value = single_result(
            "bass_db",
            db,
            actual,
            &decision,
            self.governor.limits(&after),
        );
        if let Some(object) = value.as_object_mut() {
            object.insert("bass_db".to_owned(), json!(round3(actual)));
        }
        Ok(value)
    }

    fn mcp_set_eq_band(&mut self, band: usize, gain_db: f64) -> Result<Value, McpError> {
        let before = self.output_param_values();
        if band >= before.eq.len() {
            return Err(McpError::invalid(format!(
                "Band index {band} is out of range; the equalizer has {} bands (0 to {}).",
                before.eq.len(),
                before.eq.len().saturating_sub(1)
            )));
        }
        let (actual, decision) =
            self.apply_mcp_param(&before, Param::Eq(band), gain_db, |value| {
                UiAction::SetBandGain(band, value as f32)
            })?;
        let after = self.output_param_values();
        let mut value = single_result(
            "eq_band",
            gain_db,
            actual,
            &decision,
            self.governor.limits(&after),
        );
        if let Some(object) = value.as_object_mut() {
            object.insert("band".to_owned(), json!(band));
            object.insert("gain_db".to_owned(), json!(round3(actual)));
        }
        Ok(value)
    }

    fn mcp_set_effects(
        &mut self,
        clarity: Option<f64>,
        ambience: Option<f64>,
        surround: Option<f64>,
        dynamic_boost: Option<f64>,
    ) -> Result<Value, McpError> {
        let fields = [
            ("clarity", clarity, Effect::Fidelity, 0_usize),
            ("ambience", ambience, Effect::Ambience, 1),
            ("surround", surround, Effect::Surround, 2),
            ("dynamic_boost", dynamic_boost, Effect::DynamicBoost, 3),
        ];
        let before = self.output_param_values();
        let mut decisions: Vec<(usize, &str, Effect, f64, Decision)> = Vec::new();
        for (field, requested, effect, index) in fields {
            if let Some(target) = requested {
                let decision = self.governor.decide(&before, Param::Effect(index), target);
                decisions.push((index, field, effect, target, decision));
            }
        }
        if decisions.is_empty() {
            return Err(McpError::invalid(
                "set_effects needs at least one of clarity, ambience, surround or dynamic_boost.",
            ));
        }
        let actions: Vec<UiAction> = decisions
            .iter()
            .map(|(_, _, effect, _, decision)| {
                UiAction::SetEffect(*effect, decision.applied as f32)
            })
            .collect();
        self.mcp_apply_actions(&actions);
        let mut after = self.output_param_values();
        // Fold any quantisation that landed above the allowed value back down.
        let corrective: Vec<UiAction> = decisions
            .iter()
            .filter_map(|(index, _, effect, _, decision)| {
                let actual = after.effects[*index];
                (decision.increasing && actual > decision.allowed + 1e-6)
                    .then_some(UiAction::SetEffect(*effect, decision.allowed as f32))
            })
            .collect();
        if !corrective.is_empty() {
            self.mcp_apply_actions(&corrective);
            after = self.output_param_values();
        }
        let mut requested_map = Map::new();
        let mut applied_map = Map::new();
        let mut limited_by = Map::new();
        let mut limited = false;
        for (index, field, _, target, decision) in &decisions {
            let actual = after.effects[*index];
            self.governor.record_known(Param::Effect(*index), actual);
            requested_map.insert((*field).to_owned(), json!(round3(*target)));
            applied_map.insert((*field).to_owned(), json!(round3(actual)));
            if decision.limited {
                limited = true;
            }
            limited_by.insert((*field).to_owned(), reasons_json(&decision.reasons));
        }
        let limits = self.governor.limits(&after);
        Ok(json!({
            "requested": requested_map,
            "applied": applied_map,
            "limited": limited,
            "limited_by": limited_by,
            "effects": {
                "clarity": round3(after.effects[0]),
                "ambience": round3(after.effects[1]),
                "surround": round3(after.effects[2]),
                "dynamic_boost": round3(after.effects[3]),
                "bass_db": round3(after.bass_db),
            },
            "limits": limits,
        }))
    }

    /// Apply one governed parameter's target, read the actual value back after quantisation,
    /// clamp down if it overshot, and record the outcome in the governor.
    fn apply_mcp_param(
        &mut self,
        before: &ParamValues,
        param: Param,
        target: f64,
        action: impl Fn(f64) -> UiAction,
    ) -> Result<(f64, Decision), McpError> {
        let decision = self.governor.decide(before, param, target);
        self.mcp_apply_actions(&[action(decision.applied)]);
        let mut actual = self
            .output_param_values()
            .get(param)
            .ok_or_else(|| McpError::internal("The controlled value is unavailable."))?;
        if decision.increasing && actual > decision.allowed + 1e-6 {
            for step in 1..=4 {
                if actual <= decision.allowed + 1e-6 {
                    break;
                }
                let next = (decision.allowed - 0.05 * f64::from(step)).max(decision.current);
                self.mcp_apply_actions(&[action(next)]);
                actual = self
                    .output_param_values()
                    .get(param)
                    .ok_or_else(|| McpError::internal("The controlled value is unavailable."))?;
            }
        }
        self.governor.record_known(param, actual);
        Ok((actual, decision))
    }

    fn mcp_select_preset(&mut self, name: &str) -> Result<Value, McpError> {
        if self
            .lane_preset(DeviceDirection::Output)
            .is_some_and(|(_, modified)| modified)
        {
            return Err(McpError::refused(
                "The current preset has unsaved changes; save or undo them in CrossFX first.",
            ));
        }
        // An exact stored name wins. Otherwise the cleaned display name the assistant received
        // from `list_presets` may match one stored name whose raw bytes carry invisible characters;
        // more than one such candidate is ambiguous and refused rather than guessed between.
        let exact = self
            .presets
            .entries()
            .iter()
            .find(|entry| entry.name == name)
            .map(|entry| entry.name.clone());
        let raw_name = if let Some(name) = exact {
            name
        } else {
            let matches: Vec<String> = self
                .presets
                .entries()
                .iter()
                .filter(|entry| clean_text(&entry.name) == name)
                .map(|entry| entry.name.clone())
                .collect();
            match matches.as_slice() {
                [] => {
                    return Err(McpError::not_found(format!(
                        "Preset \"{}\" was not found.",
                        clean_text(name)
                    )));
                }
                [one] => one.clone(),
                _ => {
                    return Err(McpError::refused(format!(
                        "More than one preset matches \"{}\"; rename them in CrossFX first.",
                        clean_text(name)
                    )));
                }
            }
        };
        let display_name = clean_text(&raw_name);
        let (preset, _) = self.presets.load(&raw_name).map_err(|err| {
            log::warn!("mcp: could not load preset {raw_name}: {err}");
            McpError::internal("CrossFX could not load that preset.")
        })?;
        let controls = crossfx_dsp::preset::music_controls(
            &preset,
            &self.output_music_ladder(),
            self.music_compat(),
        );
        let before = self.output_param_values();
        let candidate = candidate_values(&before, &controls);
        self.governor
            .check_candidate(
                &audible(&before, self.output_snapshot().eq_on),
                &audible(&candidate, controls.eq_on),
            )
            .map_err(|violation| {
                violation_error(format!("Preset \"{display_name}\""), violation)
            })?;
        let mut applied = false;
        let chosen_name = raw_name.clone();
        self.in_lane(DeviceDirection::Output, |app| {
            if let Some(index) = app.state.presets.iter().position(|p| p.name == chosen_name) {
                app.handle(&[UiAction::SelectPreset(index)]);
                applied = true;
            }
        });
        if !applied {
            return Err(McpError::not_found(format!(
                "Preset \"{display_name}\" was not found."
            )));
        }
        let after = self.output_param_values();
        self.governor.record_known_all(&after);
        let (actual_name, modified) = self
            .lane_preset(DeviceDirection::Output)
            .map_or((display_name, false), |(n, m)| (clean_text(n), m));
        Ok(json!({
            "preset": actual_name,
            "preset_modified": modified,
            "limited": false,
        }))
    }

    fn mcp_select_output_device(&mut self, device: &str) -> Result<Value, McpError> {
        if device.trim().eq_ignore_ascii_case("off") {
            return Err(McpError::refused(
                "Detaching the output device is not allowed.",
            ));
        }
        if !self.has_seen_devices() {
            return Err(McpError::refused(
                "The device list is not ready yet; try again.",
            ));
        }
        let labels = output_device_labels(&self.state.devices);
        let exact: Vec<usize> = labels
            .iter()
            .enumerate()
            .filter(|(index, label)| {
                !label.is_empty()
                    && self
                        .state
                        .devices
                        .get(*index)
                        .is_some_and(|listed| listed.direction == DeviceDirection::Output)
                    && label.as_str() == device
            })
            .map(|(index, _)| index)
            .collect();
        let index = match exact.as_slice() {
            [index] => *index,
            [] => {
                return Err(McpError::not_found(format!(
                    "No playback device named \"{}\" was found.",
                    clean_text(device)
                )));
            }
            _ => {
                return Err(McpError::refused(format!(
                    "More than one playback device matches \"{}\"; use a name from list_devices.",
                    clean_text(device)
                )));
            }
        };
        let Some(listed) = self.state.devices.get(index) else {
            return Err(McpError::not_found("That playback device is not listed."));
        };
        if listed.direction != DeviceDirection::Output {
            return Err(McpError::not_found("That device is not a playback device."));
        }
        let device_name = listed.name.clone();
        let label = labels
            .get(index)
            .cloned()
            .unwrap_or_else(|| device_label(listed));
        let current_preset = self
            .lane_preset(DeviceDirection::Output)
            .map(|(name, _)| name.to_owned());
        let remembered = self
            .settings
            .preset_for_device(&device_name, DeviceDirection::Output)
            .map(ToOwned::to_owned);
        if let Some(preset_name) = &remembered
            && current_preset.as_deref() != Some(preset_name.as_str())
            && self.presets.index_of(preset_name).is_some()
        {
            let (preset, _) = self.presets.load(preset_name).map_err(|err| {
                log::warn!("mcp: could not load preset {preset_name}: {err}");
                McpError::internal("CrossFX could not load the preset remembered for that device.")
            })?;
            let controls = crossfx_dsp::preset::music_controls(
                &preset,
                &self.output_music_ladder(),
                self.music_compat(),
            );
            let before = self.output_param_values();
            let candidate = candidate_values(&before, &controls);
            self.governor
                .check_candidate(
                    &audible(&before, self.output_snapshot().eq_on),
                    &audible(&candidate, controls.eq_on),
                )
                .map_err(|violation| {
                    violation_error(
                        format!(
                            "Device \"{label}\" (preset \"{}\")",
                            clean_text(preset_name)
                        ),
                        violation,
                    )
                })?;
        }
        self.in_lane(DeviceDirection::Output, |app| {
            app.select_device(index, DeviceDirection::Output);
        });
        // `select_device` marks the settings dirty directly rather than through `handle`.
        self.save_settings_if_dirty();
        let after = self.output_param_values();
        self.governor.record_known_all(&after);
        let preset = self
            .lane_preset(DeviceDirection::Output)
            .map(|(name, _)| Value::String(clean_text(name)))
            .unwrap_or(Value::Null);
        Ok(json!({"device": label, "preset": preset, "selected": true}))
    }
}

/// The display label of a playback device: its description with no control characters. Never
/// its endpoint or node name.
fn device_label(device: &AudioDevice) -> String {
    let label = clean_text(&device.description);
    if label.is_empty() {
        "(unnamed device)".to_owned()
    } else {
        label
    }
}

/// Display labels for every device in list order: output devices get their clean description,
/// and later outputs sharing a description are numbered `Name (2)`, `Name (3)`, ... so the names
/// returned by the assistant tools are unique and deterministic. Non-output entries stay empty.
fn output_device_labels(devices: &[AudioDevice]) -> Vec<String> {
    let mut labels = vec![String::new(); devices.len()];
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut seen: std::collections::BTreeMap<String, usize> = std::collections::BTreeMap::new();
    for (index, device) in devices.iter().enumerate() {
        if device.direction != DeviceDirection::Output {
            continue;
        }
        let base = device_label(device);
        let occurrence = {
            let count = seen.entry(base.clone()).or_insert(0);
            *count += 1;
            *count
        };
        let label = if occurrence == 1 && !taken.contains(&base) {
            base.clone()
        } else {
            let mut number = occurrence.max(2);
            loop {
                let candidate = format!("{base} ({number})");
                if !taken.contains(&candidate) {
                    break candidate;
                }
                number += 1;
            }
        };
        taken.insert(label.clone());
        labels[index] = label;
    }
    labels
}

/// `values` as they are heard: an equalizer that is off keeps its gains, and plays flat. For the
/// check of a whole preset only, which is about the step the listener hears; what the tools report
/// and the user's ceilings stay the gains as set.
fn audible(values: &ParamValues, eq_on: bool) -> ParamValues {
    let mut heard = values.clone();
    if !eq_on {
        heard.eq.fill(0.0);
    }
    heard
}

fn candidate_values(
    before: &ParamValues,
    controls: &crossfx_dsp::preset::MusicControls,
) -> ParamValues {
    let mut candidate = before.clone();
    let effects = controls.effects;
    candidate.effects = [
        f64::from(effects[Effect::Fidelity as usize]),
        f64::from(effects[Effect::Ambience as usize]),
        f64::from(effects[Effect::Surround as usize]),
        f64::from(effects[Effect::DynamicBoost as usize]),
    ];
    candidate.bass_db = f64::from(effects[Effect::Bass as usize]) * 1.5;
    candidate.eq = controls
        .eq_bands
        .iter()
        .map(|band| f64::from(band.boost_db))
        .collect();
    candidate
}

fn reasons_json(reasons: &[LimitReason]) -> Value {
    Value::Array(
        reasons
            .iter()
            .map(|reason| Value::String(reason.as_str().to_owned()))
            .collect(),
    )
}

fn single_result(
    _field: &str,
    requested: f64,
    actual: f64,
    decision: &Decision,
    limits: Value,
) -> Value {
    json!({
        "requested": round3(requested),
        "applied": round3(actual),
        "limited": decision.limited,
        "limited_by": reasons_json(&decision.reasons),
        "limits": limits,
    })
}

fn violation_error(subject: String, violation: Violation) -> McpError {
    let param = violation.param.describe();
    McpError::refused(format!(
        "{subject} would raise {param} above the assistant limit ({} > {}); choose it in \
         CrossFX yourself.",
        round3(violation.requested),
        round3(violation.allowed)
    ))
    .with_data(json!({
        "param": param,
        "current": round3(violation.current),
        "requested": round3(violation.requested),
        "allowed": round3(violation.allowed),
    }))
}
