//! The landing page and the "Link expired" page (design §5.3, §2.2).
//!
//! Both are rendered on the server in the interface language from the translation tables, every
//! string HTML-escaped. The landing page loads one small script of its own, `page.js`, served
//! beside it (CrossFX has no SHA-256 for a CSP hash); the expired page runs no script at all.
//! Neither carries anything secret: the landing page holds only its own nonce, already in its
//! address.
//!
//! The strings are literal `tr` calls here, where the translation audit reads them; `tr` is a
//! parameter so that the tests render every table.

use super::NonceKind;
use super::managers::{self, ManagerStatus};
use super::script::{base64, manager_tag};
use crossfx_ui::dialogs::settings::TABS_RELOADED;
use crossfx_ui::state::SCRIPT_FETCHED_NOTICE;

/// The landing page's template.
const TEMPLATE: &str = include_str!("../../../../assets/browser/install.html.in");

/// The landing page's script, served as `/install/<N>/page.js`.
pub const PAGE_JS: &str = include_str!("../../../../assets/browser/page.js");

/// The CrossFX icon shown in the page's header (the 64 px one, drawn at 48 px).
const ICON_64: &[u8] = include_bytes!("../../../../assets/icons/apps/crossfx-64.png");

/// The landing page's Content Security Policy (design §2.2).
pub const LANDING_CSP: &str = "default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; \
                               connect-src 'self'; img-src data:; base-uri 'none'; \
                               form-action 'none'; frame-ancestors 'none'";

/// The expired page's: the landing page's, with no script at all.
pub const EXPIRED_CSP: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline'; \
                               connect-src 'self'; img-src data:; base-uri 'none'; \
                               form-action 'none'; frame-ancestors 'none'";

/// `text` safe inside HTML text and attribute values.
#[must_use]
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// The `lang` attribute for one of the tables' codes (`en` for English).
#[must_use]
pub fn html_lang(code: &str) -> &str {
    manager_tag(code)
}

/// Whether the language is written right to left: Arabic and Persian among the tables.
#[must_use]
pub fn is_rtl(code: &str) -> bool {
    matches!(code, "ar" | "fa")
}

/// Fill the second `%s` of `template` with `value`, leaving the first for `page.js` (the
/// handler's name in the "other manager" warning).
fn fill_second(template: &str, value: &str) -> String {
    let mut parts = template.splitn(3, "%s");
    match (parts.next(), parts.next(), parts.next()) {
        (Some(first), Some(second), Some(rest)) => format!("{first}%s{second}{value}{rest}"),
        _ => template.to_owned(),
    }
}

/// What one landing page shows.
#[derive(Debug, Clone, Copy)]
pub struct Landing<'a> {
    /// The kind of request that made the nonce: its first line, and whether the install link is
    /// the main button.
    pub kind: NonceKind,
    /// `http://127.0.0.1:<port>/install/<N>/crossfx.user.js`, shown for the manager's "Install
    /// from URL".
    pub script_url: &'a str,
    /// ScriptCat's status (normally [`managers::SCRIPTCAT_STATUS`]).
    pub scriptcat: ManagerStatus,
    /// The interface language's table code.
    pub language: &'a str,
}

/// The landing page, in the language `tr` translates into.
#[must_use]
pub fn render_landing(page: &Landing<'_>, tr: &dyn Fn(&str) -> String) -> String {
    let list = managers::recommended(page.scriptcat, tr);
    let lead = match page.kind {
        NonceKind::Install => {
            tr("CrossFX opened the script in the next tab: press “Install” there.")
        }
        NonceKind::Link => {
            tr("Press “Install the script” below, then “Install” in the script manager.")
        }
        NonceKind::Check => tr("Checking whether the browser script answers in this browser…"),
    };
    // No ScriptCat step while ScriptCat is not supported: the page warns against it then.
    let firefox_permission =
        if managers::FIREFOX_PERMISSION_STEP && page.scriptcat != ManagerStatus::Unsupported {
            format!(
                "<li data-family=\"firefox\">{}</li>",
                escape(&tr(
                    "Firefox with ScriptCat: if the manager asks for it, allow its user scripts \
                 permission once in about:addons > the manager > Permissions."
                ))
            )
        } else {
            String::new()
        };
    let scriptcat_link = if page.scriptcat.recommended() {
        ",\n<a href=\"https://scriptcat.org/\" target=\"_blank\" rel=\"noopener noreferrer\">\
         ScriptCat</a>"
            .to_owned()
    } else {
        String::new()
    };
    let escaped: Vec<(&str, String)> = vec![
        ("title", tr("CrossFX browser script")),
        ("lead", lead),
        ("install", tr("Install the script")),
        // Every enabled manager takes the `.user.js` link, and each opens a page of its own (b7).
        (
            "several",
            tr(
                "Several install pages opened? Every manager in this browser shows its own: \
                install the script in one and close the others.",
            ),
        ),
        ("waiting", tr("Waiting for the script…")),
        (
            "check_head",
            tr("The script has not answered in this browser yet. Check:"),
        ),
        (
            "check_switch",
            tr("the browser's “Allow User Scripts” switch for the manager (see the steps below);"),
        ),
        (
            "check_access",
            tr("the manager's site access: “On all sites”;"),
        ),
        (
            "check_enabled",
            tr("the script is turned on in the manager;"),
        ),
        ("check_private", tr("this is not a private window;")),
        ("check_reload", tr(TABS_RELOADED)),
        ("steps_title", tr("Set up the browser")),
        (
            "step_chrome",
            tr(
                "Chrome, Vivaldi and other Chromium browsers: install the manager from the Chrome \
                Web Store, then in chrome://extensions open its Details and turn on “Allow User \
                Scripts”.",
            ),
        ),
        (
            "step_edge",
            tr(
                "Microsoft Edge: install the manager from Edge Add-ons, then in edge://extensions \
                open its Details and turn on “Allow User Scripts”.",
            ),
        ),
        (
            "step_brave",
            tr(
                "Brave: install the manager from the Chrome Web Store, then in brave://extensions \
                open its Details and turn on “Allow User Scripts”.",
            ),
        ),
        (
            "step_opera",
            tr(
                "Opera: install the manager, then in opera://extensions turn on Developer mode \
                and the manager's “Allow user scripts”; Opera may need a restart.",
            ),
        ),
        (
            "step_yandex",
            tr(
                "Yandex Browser: install the manager, then in browser://extensions allow it to \
                run user scripts.",
            ),
        ),
        (
            "step_firefox",
            tr(
                "Firefox: install the manager from addons.mozilla.org; Tampermonkey and \
                Violentmonkey need nothing more.",
            ),
        ),
        ("managers_label", tr("Script managers:")),
        (
            "fallback",
            tr(
                "If you see the script's text instead of an install page: in the script manager \
                choose “Import from URL” or “Install from URL” and paste this link:",
            ),
        ),
        ("script_url", page.script_url.to_owned()),
        ("copy", tr("Copy link")),
        ("copied", tr("Link copied")),
        (
            "removal",
            tr("To remove the script later, delete “CrossFX speed modes” in the manager."),
        ),
        ("expires", tr("This link expires in 10 minutes.")),
        (
            "installed",
            tr(
                "The script works (%s, revision %s). Reload the tabs with players (F5). You can \
                close this page.",
            ),
        ),
        ("fetched", tr(SCRIPT_FETCHED_NOTICE)),
        (
            "expiring",
            tr(
                "This link is about to expire, or has expired: press “Install the browser \
                script” in CrossFX again.",
            ),
        ),
        (
            "greasemonkey",
            tr("Greasemonkey is not supported: remove the script there and use %s.")
                .replacen("%s", &list, 1),
        ),
        (
            "other",
            fill_second(
                &tr(
                    "This manager (%s) is not supported and may update the script over plain \
                     HTTP from 127.0.0.1: remove the script there and use %s.",
                ),
                &list,
            ),
        ),
        (
            "duplicate",
            tr("The script is installed in more than one manager: keep it in one."),
        ),
        (
            "scriptcat_note",
            tr(
                "ScriptCat is not officially supported: it should work, but not every CrossFX \
                check has confirmed it (see the README). More reliable: %s.",
            )
            .replacen("%s", &list, 1),
        ),
    ];
    let mut html = TEMPLATE.replace("\r\n", "\n");
    for (name, value) in &escaped {
        html = html.replace(&format!("{{{{{name}}}}}"), &escape(value));
    }
    // Markup and fixed values, already safe.
    let install_class = match page.kind {
        NonceKind::Link => "primary",
        NonceKind::Install | NonceKind::Check => "",
    };
    for (name, value) in [
        ("lang", html_lang(page.language)),
        ("dir", if is_rtl(page.language) { "rtl" } else { "ltr" }),
        ("kind", page.kind.key()),
        ("scriptcat", page.scriptcat.page_value()),
        ("install_class", install_class),
        ("step_firefox_permission", &firefox_permission),
        ("scriptcat_link", &scriptcat_link),
        ("icon", icon_base64()),
    ] {
        html = html.replace(&format!("{{{{{name}}}}}"), value);
    }
    html
}

/// The "Link expired" page (`410`): no script, nothing secret.
#[must_use]
pub fn render_expired(language: &str, tr: &dyn Fn(&str) -> String) -> String {
    let title = escape(&tr("Link expired"));
    let text = escape(&tr(
        "This link has expired. Press “Install the browser script” in CrossFX again, or copy a \
         new link there with “Copy link”.",
    ));
    let lang = html_lang(language);
    let dir = if is_rtl(language) { "rtl" } else { "ltr" };
    format!(
        "<!doctype html>\n<html lang=\"{lang}\" dir=\"{dir}\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n<title>{title}</title>\n<style>\n\
         :root {{ color-scheme: light dark; }}\n\
         body {{ margin: 0; font: 16px/1.5 system-ui, -apple-system, \"Segoe UI\", Roboto, sans-serif; }}\n\
         main {{ max-width: 640px; margin: 0 auto; padding: 48px 16px; }}\n\
         </style>\n</head>\n<body>\n<main>\n<h1>{title}</h1>\n<p>{text}</p>\n</main>\n</body>\n</html>\n"
    )
}

/// The notice of design §2.2 when the port CrossFX prefers is held by another program, for the
/// window and Settings ▸ Browser: «Порт 27463 занят другой программой. CrossFX работает на порту
/// 21463.» Plain text (the window draws it; nothing here is HTML).
#[must_use]
pub fn port_notice(preferred: u16, port: u16, tr: &dyn Fn(&str) -> String) -> String {
    tr("Port %s is in use by another program. CrossFX is running on port %s.")
        .replacen("%s", &preferred.to_string(), 1)
        .replacen("%s", &port.to_string(), 1)
}

/// The page's icon in base64, made once.
fn icon_base64() -> &'static str {
    static ICON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ICON.get_or_init(|| base64(ICON_64))
}

#[cfg(test)]
mod tests;
