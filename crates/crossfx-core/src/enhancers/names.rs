//! The names of spatial formats, of the makers of installed effects, and of programs with a
//! virtual device. A wrong match only loses the short name: no finding looks at one.

/// The spatial formats by their GUID, in capitals (`SpatialAudioFormatSubtype`): whole GUIDs and
/// not Windows' own getters, some of which are missing on Windows 10 1809.
pub const SPATIAL_FORMATS: [(&str, &str); 7] = [
    (
        "B53D940C-B846-4831-9F76-D102B9B725A0",
        "Windows Sonic for Headphones",
    ),
    (
        "1459AC38-3875-49BF-BB59-0FE80F4D395D",
        "Dolby Atmos for Headphones",
    ),
    (
        "4C81E564-C8EF-4AD9-9F2C-9EF995533790",
        "Dolby Atmos for Speakers",
    ),
    (
        "A289735D-FA3E-4E35-9D7D-B6F896ACB2E7",
        "Dolby Atmos for home theater",
    ),
    ("4444ACB0-8DC0-4C2C-A0D8-2C76DB470F86", "DTS Headphone:X"),
    ("ADAFD3C6-AC4C-404A-836A-9615E9060564", "DTS:X Ultra"),
    (
        "10201B4A-3322-4967-BF40-2CAA9BAFCA44",
        "DTS:X for home theater",
    ),
];

/// The longest part of a name taken from a file, in characters.
const LONGEST: usize = 40;

/// The file of an installed effect, by its version information.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EffectFile {
    /// Its path.
    pub path: String,
    pub company: String,
    pub product: String,
}

/// Whose effect `file` is, for "installed effects: …": the short name of a maker known here,
/// otherwise the product and the company the file names. `None` for Windows' own effects, and for
/// a file that names neither; nor for CrossFX's own effect, which is on the device in APO mode: a
/// device's own effects are meant.
#[must_use]
pub fn product(file: &EffectFile) -> Option<String> {
    let company = file.company.to_lowercase();
    let product = file.product.to_lowercase();
    let path = file.path.to_lowercase();
    // A whole word, so that a short name is not found inside another.
    let word = |text: &str, word: &str| {
        text.split(|c: char| !(c.is_alphanumeric() || c == '&'))
            .any(|part| part == word)
    };
    if path
        .rsplit(['\\', '/'])
        .next()
        .is_some_and(|name| name == crate::apo::APO_DLL_NAME)
    {
        return None;
    }
    let known = if company.contains("dolby laboratories") {
        "Dolby"
    } else if word(&company, "dts") || word(&company, "xperi") {
        "DTS"
    } else if path.contains("nahimic") || company.contains("a-volute") {
        "Nahimic"
    } else if company.contains("waves audio") {
        "Waves MaxxAudio"
    } else if company.contains("realtek semiconductor") {
        "Realtek"
    } else if product.contains("sonic studio") || product.contains("sonic radar") {
        "ASUS Sonic Studio"
    } else if product.contains("bang & olufsen") || word(&product, "b&o") {
        "B&O Audio"
    } else if company.contains("creative technology") {
        "Creative"
    } else if product.contains("intel") && product.contains("smart sound") {
        "Intel Smart Sound"
    } else if product.contains("amd noise suppression") {
        "AMD Noise Suppression"
    } else if path.contains("equalizerapo") {
        "Equalizer APO"
    } else if company.contains("conexant") || company.contains("synaptics") {
        "Conexant / Synaptics"
    } else if company.contains("microsoft") {
        return None;
    } else {
        return match (clean(&file.product), clean(&file.company)) {
            (Some(product), Some(company)) if product != company => {
                Some(format!("{product} ({company})"))
            }
            (Some(name), _) | (None, Some(name)) => Some(name),
            (None, None) => None,
        };
    };
    Some(known.to_owned())
}

/// A name out of a file, for one line of the window: its control and text-direction characters
/// left out, its blanks single, cut to [`LONGEST`] characters. `None` when nothing is left.
fn clean(name: &str) -> Option<String> {
    let name: String = name
        .chars()
        .filter(|c| {
            !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    let cut: String = name.chars().take(LONGEST).collect();
    let cut = cut.trim_end();
    (!cut.is_empty()).then(|| cut.to_owned())
}

/// The program whose virtual device is labelled `label`, for the status.
#[must_use]
pub fn device(label: &str) -> Option<&'static str> {
    const DEVICES: [(&str, &str); 11] = [
        ("nvidia broadcast", "NVIDIA Broadcast"),
        ("krisp", "Krisp"),
        ("amd noise suppression", "AMD Noise Suppression"),
        ("steelseries sonar", "SteelSeries Sonar"),
        ("thx spatial", "Razer THX Spatial Audio"),
        ("boom 3d", "Boom 3D"),
        ("boom audio", "Boom 3D"),
        ("voicemeeter", "Voicemeeter"),
        ("wave link", "Elgato Wave Link"),
        ("elgato virtual audio", "Elgato Wave Link"),
        ("sonic studio virtual mixer", "ASUS virtual mixer"),
    ];
    let label = label.to_lowercase();
    DEVICES
        .iter()
        .find(|(part, _)| label.contains(part))
        .map(|(_, name)| *name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(path: &str, company: &str, product_name: &str) -> Option<String> {
        product(&EffectFile {
            path: path.to_owned(),
            company: company.to_owned(),
            product: product_name.to_owned(),
        })
    }

    #[test]
    fn the_makers_known_here_have_their_short_names() {
        for (path, company, product, shown) in [
            // As the owner's PC has them.
            ("dax3.dll", "Dolby Laboratories", "Dolby DAX", "Dolby"),
            (
                "rltkapo64.dll",
                "Realtek Semiconductor Corp.",
                "Realtek(R) LFX/GFX DSP component",
                "Realtek",
            ),
            ("a.dll", "DTS, Inc.", "", "DTS"),
            ("a.dll", "Xperi Inc.", "", "DTS"),
            (r"C:\x\NahimicAPO4.dll", "", "", "Nahimic"),
            ("a.dll", "A-Volute", "", "Nahimic"),
            ("a.dll", "Waves Audio Ltd.", "", "Waves MaxxAudio"),
            ("a.dll", "ASUSTeK", "Sonic Radar 3", "ASUS Sonic Studio"),
            ("a.dll", "HP", "B&O Audio Control", "B&O Audio"),
            ("a.dll", "CREATIVE TECHNOLOGY LTD", "", "Creative"),
            (
                "a.dll",
                "Intel",
                "Intel(R) Smart Sound Technology",
                "Intel Smart Sound",
            ),
            (
                r"C:\Program Files\EqualizerAPO\EqualizerAPO.dll",
                "",
                "",
                "Equalizer APO",
            ),
            ("a.dll", "Synaptics Inc", "", "Conexant / Synaptics"),
        ] {
            assert_eq!(
                named(path, company, product).as_deref(),
                Some(shown),
                "{company} {product}"
            );
        }
    }

    #[test]
    fn windows_own_effects_are_skipped_and_the_rest_named_by_their_file() {
        assert_eq!(
            named(
                r"C:\Windows\System32\WMALFXGFXDSP.dll",
                "Microsoft Corporation",
                "Microsoft® Windows® Operating System"
            ),
            None
        );
        // In APO mode CrossFX's own effect stands on the very devices looked at.
        assert_eq!(
            named(
                r"C:\Program Files\CrossFX\Crossfx_APO.dll",
                "CrossFX",
                "CrossFX"
            ),
            None
        );
        assert_eq!(named("a.dll", "", " \t"), None);
        assert_eq!(
            named("a.dll", "Foldts", "Echo").as_deref(),
            Some("Echo (Foldts)"),
            "no DTS inside another name"
        );
        assert_eq!(named("a.dll", "Same", "Same").as_deref(), Some("Same"));
        // Odd characters go, and a long name is cut between characters.
        assert_eq!(
            named("a.dll", "", "A\u{202e}B\r\n\0 C").as_deref(),
            Some("AB C")
        );
        let long = "я".repeat(500);
        assert_eq!(
            named("a.dll", "", &long).map(|name| name.chars().count()),
            Some(LONGEST)
        );
    }

    #[test]
    fn programs_with_a_virtual_device_are_told_by_its_name() {
        assert_eq!(
            device("Voicemeeter Input (VB-Audio Voicemeeter VAIO)"),
            Some("Voicemeeter")
        );
        assert_eq!(
            device("Микрофон (NVIDIA Broadcast)"),
            Some("NVIDIA Broadcast")
        );
        assert_eq!(device("Динамики (Realtek(R) Audio)"), None);
    }
}
