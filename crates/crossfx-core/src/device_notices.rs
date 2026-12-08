//! What CrossFX already told of a device, once: [`crate::Settings::device_notices`].
//!
//! One list for every such notice: that a real device is silent ([`crate::silent_output`]) or
//! low ([`crate::quiet_output`]), and the findings about the devices' effects ([`crate::enhancers`]). An entry is
//! `<id>:<device label>`. The label and not the endpoint's ID: Windows gives a device a new ID
//! when its driver is installed again. Entries of ids this version does not know are kept.

/// The most entries kept; the oldest go first.
pub const MOST: usize = 64;

fn entry(id: &str, label: &str) -> String {
    format!("{id}:{label}")
}

/// Whether the notice `id` was told of the device labelled `label`.
#[must_use]
pub fn contains(notices: &[String], id: &str, label: &str) -> bool {
    notices.contains(&entry(id, label))
}

/// The notice `id` was told of the device labelled `label`. Whether the list changed.
pub fn add(notices: &mut Vec<String>, id: &str, label: &str) -> bool {
    if contains(notices, id, label) {
        return false;
    }
    notices.push(entry(id, label));
    tidy(notices);
    true
}

/// Forget that the notice `id` was told of the device labelled `label`. Whether the list changed.
pub fn remove(notices: &mut Vec<String>, id: &str, label: &str) -> bool {
    let entry = entry(id, label);
    let before = notices.len();
    notices.retain(|kept| *kept != entry);
    notices.len() != before
}

/// Hold the list to one entry each, none empty, and [`MOST`] in all, the newest kept.
pub fn tidy(notices: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    notices.retain(|kept| !kept.is_empty() && seen.insert(kept.clone()));
    let over = notices.len().saturating_sub(MOST);
    notices.drain(..over);
}

/// `device_notices` or `quiet_devices` as the settings file gives it, read without ever failing: the strings of an
/// array as they are written; anything else costs that value, never the file.
pub(crate) fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    use serde::Deserialize as _;

    Ok(match toml::Value::deserialize(d)? {
        toml::Value::Array(items) => items
            .iter()
            .filter_map(toml::Value::as_str)
            .map(str::to_owned)
            .collect(),
        other => {
            log::warn!("settings.toml: {other} stands where a list of texts belongs");
            Vec::new()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_told_once_and_forgotten_by_its_own_name() {
        let mut notices = vec!["later_notice:Speakers".to_owned()];
        assert!(add(&mut notices, "silent", "Speakers"));
        assert!(!add(&mut notices, "silent", "Speakers"), "there already");
        assert!(contains(&notices, "silent", "Speakers"));
        assert!(!contains(&notices, "silent", "Headphones"));
        assert!(remove(&mut notices, "silent", "Speakers"));
        assert!(!remove(&mut notices, "silent", "Speakers"));
        assert_eq!(notices, ["later_notice:Speakers"], "an unknown id is kept");
    }

    #[test]
    fn the_oldest_go_past_the_most_there_may_be() {
        let mut notices = Vec::new();
        for at in 0..MOST + 3 {
            assert!(add(&mut notices, "silent", &at.to_string()));
        }
        assert_eq!(notices.len(), MOST);
        assert_eq!(notices.first().map(String::as_str), Some("silent:3"));
        notices.insert(0, notices[5].clone());
        notices.insert(0, String::new());
        tidy(&mut notices);
        assert_eq!(notices.len(), MOST);
    }
}
