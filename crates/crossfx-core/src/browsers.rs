//! The web browsers CrossFX knows by their programs: whose sound the browser script's speed modes
//! are about, and whose sound without a word from the script says that the script does not answer.
//! Only who plays is asked, never what.

use crate::AppKey;

/// The programs' names, lower-case, without `.exe`. Opera GX is Opera's, Chromium and Thorium may
/// call themselves Chrome, and Firefox's editions share one name on Windows.
const PROGRAMS: &[&str] = &[
    "arc",
    "brave",
    "brave-browser",
    "browser",
    "chrome",
    "chromium",
    "chromium-browser",
    "firefox",
    "firefox-bin",
    "firefox-devedition",
    "firefox-developer-edition",
    "firefox-esr",
    "firefox-nightly",
    "floorp",
    "floorp-bin",
    "google-chrome",
    "google-chrome-beta",
    "google-chrome-stable",
    "google-chrome-unstable",
    "librewolf",
    "librewolf-bin",
    "microsoft-edge",
    "microsoft-edge-beta",
    "microsoft-edge-dev",
    "microsoft-edge-stable",
    "msedge",
    "mullvad-browser",
    "mullvadbrowser",
    "mullvadbrowser.real",
    "opera",
    "opera-beta",
    "opera-developer",
    "opera-gx",
    "opera-gx-stable",
    "opera-stable",
    "opera_gx",
    "thorium",
    "thorium-browser",
    "vivaldi",
    "vivaldi-bin",
    "vivaldi-stable",
    "waterfox",
    "waterfox-bin",
    "yandex-browser",
    "yandex_browser",
    "zen",
    "zen-bin",
    "zen-browser",
];

/// Whether `program`, a path or a bare file name in any case, is a known browser's. Yandex's
/// `browser.exe` is taken from Yandex's folder alone where the path is known, and Tor Browser, a
/// `firefox.exe` in a folder of its own, is never asked about.
#[must_use]
pub fn is_browser(program: &str) -> bool {
    let path = program.trim().to_lowercase();
    if path.contains("tor browser") || path.contains("tor-browser") {
        return false;
    }
    let (folder, name) = path.rsplit_once(['/', '\\']).unwrap_or(("", &path));
    let name = name.strip_suffix(".exe").unwrap_or(name);
    PROGRAMS.binary_search(&name).is_ok()
        && (name != "browser" || folder.is_empty() || folder.contains("yandex"))
}

/// Whether `app`, an application of PipeWire's graph, is a known browser: by its program, or by
/// its name where it gives no program.
#[must_use]
pub fn is_browser_app(app: &AppKey) -> bool {
    if app.name.to_lowercase().contains("tor browser") {
        return false;
    }
    if app.binary.trim().is_empty() {
        is_browser(&app.name.trim().replace(' ', "-"))
    } else {
        is_browser(&app.binary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_in_order() {
        assert!(PROGRAMS.is_sorted());
    }

    #[test]
    fn browsers_are_known_by_their_programs_on_both_systems() {
        for program in [
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            "MSEDGE.EXE",
            r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
            r"C:\Users\u\AppData\Local\Programs\Opera GX\opera.exe",
            r"C:\Users\u\AppData\Local\Vivaldi\Application\vivaldi.exe",
            r"C:\Users\u\AppData\Local\Yandex\YandexBrowser\Application\browser.exe",
            "Arc.exe",
            "thorium.exe",
            r"C:\Program Files\Firefox Nightly\firefox.exe",
            "/usr/lib/firefox-esr/firefox-esr",
            "librewolf.exe",
            "waterfox.exe",
            "floorp.exe",
            "zen.exe",
            "mullvadbrowser.exe",
            "/usr/lib/chromium/chromium",
            "browser",
        ] {
            assert!(is_browser(program), "{program}");
        }
        for program in [
            "",
            "spotify.exe",
            "Discord.exe",
            r"C:\Program Files\Some App\browser.exe",
            r"C:\Users\u\Desktop\Tor Browser\Browser\firefox.exe",
            "/home/u/tor-browser/Browser/firefox",
            "firefox/plugin.exe",
        ] {
            assert!(!is_browser(program), "{program}");
        }
    }

    #[test]
    fn an_application_without_a_program_is_known_by_its_name() {
        let app = |binary: &str, name: &str| AppKey {
            binary: binary.to_owned(),
            name: name.to_owned(),
            flatpak: String::new(),
        };
        assert!(is_browser_app(&app("firefox-bin", "Firefox")));
        assert!(is_browser_app(&app("", "Google Chrome")));
        assert!(is_browser_app(&app("", "Firefox")));
        assert!(!is_browser_app(&app("firefox", "Tor Browser")));
        assert!(!is_browser_app(&app("mpv", "Firefox")));
    }
}
