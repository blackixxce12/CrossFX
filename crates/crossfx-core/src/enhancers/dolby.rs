//! Whether Dolby's volume leveler does anything.
//!
//! Dolby's effect on laptops (DAX3) tells Windows that it levels the volume whenever its leveler is
//! switched on, and in some of its profiles that is with a strength of 0: "Game" on many ASUS
//! laptops. Windows has no word on strengths, so the claim is checked against Dolby's own files: the
//! profile in use and what the user changed in it (`Runtime.xml`), and the maker's tuning of the
//! device, which has every profile's settings. Neither is documented. Whatever does not read as
//! expected is unknown, and the claim stands.

/// The leveler of one profile.
#[derive(Debug, Clone, Copy, Default)]
struct Leveler {
    enabled: Option<i32>,
    amount: Option<i32>,
}

impl Leveler {
    /// Take in the setting `name`, when it is one of the two. `None` for one with no number.
    fn set(&mut self, name: &str, value: Option<&str>) -> Option<()> {
        let setting = match name {
            "volume-leveler-enable" => &mut self.enabled,
            "volume-leveler-amount" => &mut self.amount,
            _ => return Some(()),
        };
        *setting = Some(value?.trim().parse().ok()?);
        Some(())
    }

    /// Whether it changes the sound.
    fn works(self) -> Option<bool> {
        match (self.enabled?, self.amount) {
            (0, _) | (_, Some(0)) => Some(false),
            (_, Some(_)) => Some(true),
            (_, None) => None,
        }
    }
}

/// Whether Dolby levels the volume, by its settings `runtime` and the `tunings` that may be the
/// device's, which have to agree. `None` when that does not follow from them.
#[must_use]
pub fn levels_volume(runtime: &str, tunings: &[String]) -> Option<bool> {
    let setting = |name: &str| {
        elements(runtime)
            .find(|(tag, _)| self::name(tag) == name)
            .and_then(|(tag, _)| attribute(tag, "value"))
    };
    match setting("DolbyEnabled")? {
        "false" => return Some(false),
        "true" => {}
        _ => return None,
    }
    let main = setting("SelectedMainProfile")?;
    // What the user changed in the profile, and which of their own ones it is.
    let mut changed = Leveler::default();
    let mut own = None;
    for (tag, text) in elements(runtime)
        .skip_while(|(tag, _)| {
            name(tag) != "ProfileItem" || attribute(tag, "Name") != Some(main) || is_empty(tag)
        })
        .take_while(|(tag, _)| name(tag) != "/ProfileItem")
    {
        match name(tag) {
            "SelectedSubProfile" => own = Some(text.trim()),
            "Setting" => {
                if let Some(name) = attribute(tag, "Name") {
                    changed.set(name, attribute(tag, "Value"))?;
                }
            }
            _ => {}
        }
    }
    // Which of the user's own profiles a change belongs to is not known.
    if own.is_some() && (changed.enabled.is_some() || changed.amount.is_some()) {
        return None;
    }
    let profile = own.map_or_else(|| main.to_owned(), |own| format!("{main}_{own}"));

    let mut answer = None;
    for tuning in tunings {
        let mut found = false;
        let mut elements = elements(tuning);
        while let Some((tag, _)) = elements.next() {
            if name(tag) != "profile"
                || attribute(tag, "type") != Some(profile.as_str())
                || is_empty(tag)
            {
                continue;
            }
            found = true;
            let mut leveler = Leveler::default();
            for (tag, _) in elements
                .by_ref()
                .take_while(|(tag, _)| name(tag) != "/profile")
            {
                if !tag.starts_with('/') {
                    leveler.set(name(tag), attribute(tag, "value"))?;
                }
            }
            leveler.enabled = changed.enabled.or(leveler.enabled);
            leveler.amount = changed.amount.or(leveler.amount);
            let works = leveler.works()?;
            if answer.replace(works).is_some_and(|before| before != works) {
                return None;
            }
        }
        if !found {
            return None;
        }
    }
    answer
}

/// The name Dolby's tuning files for the device of hardware ID `id` begin with
/// (`HDAUDIO\FUNC_01&VEN_10EC&DEV_0294&SUBSYS_10431CB2`: `DEV_0294_SUBSYS_10431CB2_`).
#[must_use]
pub fn tuning_file(id: &str) -> Option<String> {
    let part = |key: &str, digits: usize| {
        id.split(['\\', '&'])
            .find_map(|part| part.strip_prefix(key))
            .filter(|value| value.len() == digits && value.bytes().all(|c| c.is_ascii_hexdigit()))
    };
    let (device, maker) = (part("DEV_", 4)?, part("SUBSYS_", 8)?);
    Some(format!("DEV_{device}_SUBSYS_{maker}_"))
}

/// The device Dolby last chose a tuning file for, other than the laptop's speakers: its endpoint's
/// GUID, in braces, and the file.
#[must_use]
pub fn peripheral(runtime: &str) -> Option<(&str, &str)> {
    let text = |name: &str| {
        elements(runtime)
            .find(|(tag, _)| self::name(tag) == name)
            .map(|(_, text)| text.trim())
    };
    let guid = text("EndpointGuid")?.split_inclusive('}').next()?;
    Some((guid, text("TuningFileName")?))
}

/// The tags of `xml`, without their brackets, each with the text up to the next.
fn elements(xml: &str) -> impl Iterator<Item = (&str, &str)> {
    xml.split('<').skip(1).filter_map(|tag| tag.split_once('>'))
}

/// The name of a tag; a closing one's with its slash.
fn name(tag: &str) -> &str {
    let end = tag
        .char_indices()
        .find(|(at, c)| c.is_whitespace() || (*c == '/' && *at > 0))
        .map_or(tag.len(), |(at, _)| at);
    &tag[..end]
}

/// Whether the tag closes itself, with nothing in it.
fn is_empty(tag: &str) -> bool {
    tag.ends_with('/')
}

/// The value of a tag's attribute `key`.
fn attribute<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let (before, after) = rest.split_once("=\"")?;
        let (value, next) = after.split_once('"')?;
        if before.split_whitespace().next_back() == Some(key) {
            return Some(value);
        }
        rest = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Runtime.xml` as the owner's laptop has it, in short.
    fn runtime(enabled: &str, main: &str, items: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<RuntimeConfig>
  <DolbyEnabled value="{enabled}"/>
  <SelectedMainProfile value="{main}"/>
  <SelectedPeripheral>
    <EndpointGuid>{{73CA9FE5-1336-4BD0-B0A4-149E64ACF557}}__3</EndpointGuid>
    <TuningFileName>C:\WINDOWS\a\Headphone_Default.xml</TuningFileName>
  </SelectedPeripheral>
  <ProfileList>
    <ProfileItem Name="movie">
      <TuneList><Setting Name="ieq-enable" Value="1"/></TuneList>
    </ProfileItem>
    {items}
    <ProfileItem Name="personalize">
      <SelectedSubProfile>user1</SelectedSubProfile>
    </ProfileItem>
  </ProfileList>
</RuntimeConfig>"#
        )
    }

    fn tuning(profiles: &[(&str, i32, i32)]) -> String {
        profiles
            .iter()
            .map(|(profile, enabled, amount)| {
                format!(
                    "<profile type=\"{profile}\" name=\"x\">\n<volume-leveler-enable \
                     value=\"{enabled}\"/>\n<volume-leveler-amount value=\"{amount}\"/>\n\
                     </profile>\n"
                )
            })
            .collect()
    }

    fn laptop() -> Vec<String> {
        vec![tuning(&[
            ("movie", 1, 6),
            ("music", 0, 4),
            ("game", 1, 0),
            ("personalize_user1", 1, 6),
        ])]
    }

    #[test]
    fn a_leveler_that_is_on_with_no_strength_does_not_level() {
        let levels = |main: &str| levels_volume(&runtime("true", main, ""), &laptop());
        assert_eq!(levels("game"), Some(false));
        assert_eq!(levels("music"), Some(false));
        assert_eq!(levels("movie"), Some(true));
        assert_eq!(levels("personalize"), Some(true));
        assert_eq!(levels("dynamic"), None, "a profile the tuning lacks");
        let off = runtime("false", "movie", "");
        assert_eq!(levels_volume(&off, &laptop()), Some(false));
    }

    #[test]
    fn what_the_user_changed_goes_before_the_makers_tuning() {
        let changed = |main: &str, name: &str, value: i32| {
            let item = format!(
                r#"<ProfileItem Name="game"><TuneList><Setting Name="{name}" Value="{value}"/></TuneList></ProfileItem>"#
            );
            levels_volume(&runtime("true", main, &item), &laptop())
        };
        assert_eq!(changed("game", "volume-leveler-amount", 3), Some(true));
        assert_eq!(changed("game", "volume-leveler-enable", 0), Some(false));
        // Another profile's change is not this one's.
        assert_eq!(changed("music", "volume-leveler-enable", 1), Some(false));
    }

    #[test]
    fn what_does_not_read_as_expected_is_unknown() {
        let game = runtime("true", "game", "");
        assert_eq!(levels_volume(&game, &[]), None);
        assert_eq!(levels_volume("", &laptop()), None);
        assert_eq!(levels_volume("<DolbyEnabled value=\"true", &laptop()), None);
        assert_eq!(
            levels_volume(&game, &["<profile type=\"game\">".to_owned()]),
            None
        );
        // Two tunings that may be the device's, and do not agree.
        let two = [laptop(), vec![tuning(&[("game", 1, 5)])]].concat();
        assert_eq!(levels_volume(&game, &two), None);
        let two = [laptop(), vec![tuning(&[("music", 1, 5)])]].concat();
        assert_eq!(levels_volume(&game, &two), None);
    }

    #[test]
    fn a_profile_answers_for_itself_alone() {
        let item = |text: &str| levels_volume(&runtime("true", "game", text), &laptop());
        // Settings that are no numbers.
        for value in [r#" Value="true""#, r#" Value="""#, ""] {
            let setting = format!(r#"<Setting Name="volume-leveler-amount"{value}/>"#);
            let text = format!(r#"<ProfileItem Name="game">{setting}</ProfileItem>"#);
            assert_eq!(item(&text), None, "{value}");
        }
        // An item with nothing in it, and the next one's changes.
        let next = r#"<Setting Name="volume-leveler-amount" Value="5"/>"#;
        let text =
            format!(r#"<ProfileItem Name="game"/><ProfileItem Name="music">{next}</ProfileItem>"#);
        assert_eq!(item(&text), Some(false));
        let empty = [format!(
            "<profile type=\"game\"/>{}",
            tuning(&[("music", 0, 0)])
        )];
        assert_eq!(levels_volume(&runtime("true", "game", ""), &empty), None);
        // A change in one of the user's own profiles, and which one is not known.
        let own = runtime("true", "personalize", "").replace(
            "<SelectedSubProfile>",
            r#"<Setting Name="volume-leveler-enable" Value="0"/><SelectedSubProfile>"#,
        );
        assert_eq!(levels_volume(&own, &laptop()), None);
    }

    #[test]
    fn the_tuning_file_is_named_after_the_device() {
        assert_eq!(
            tuning_file(r"HDAUDIO\FUNC_01&VEN_10EC&DEV_0294&SUBSYS_10431CB2").as_deref(),
            Some("DEV_0294_SUBSYS_10431CB2_")
        );
        for id in [
            "",
            r"USB\VID_0C76&PID_161F",
            r"HDAUDIO\DEV_0294",
            r"A\DEV_..\.&SUBSYS_10431CB2",
        ] {
            assert_eq!(tuning_file(id), None, "{id}");
        }
        assert_eq!(
            peripheral(&runtime("true", "game", "")),
            Some((
                "{73CA9FE5-1336-4BD0-B0A4-149E64ACF557}",
                r"C:\WINDOWS\a\Headphone_Default.xml"
            ))
        );
    }
}
