//! The landing and expired pages (design §8.1, "landing page"; §5.3).

use crossfx_core::i18n::{Catalogue, LANGUAGES};

use super::*;

const URL: &str = "http://127.0.0.1:40000/install/00112233445566778899aabbccddeeff/crossfx.user.js";

fn landing(kind: NonceKind, scriptcat: ManagerStatus, language: &'static str) -> Landing<'static> {
    Landing {
        kind,
        script_url: URL,
        scriptcat,
        language,
    }
}

/// The table of `code`, as the app reads it.
fn table(code: &str) -> Catalogue {
    let language = LANGUAGES.iter().find(|l| l.code == code).unwrap();
    Catalogue::for_language(language)
}

#[test]
fn the_page_renders_in_every_language_with_nothing_left_unfilled() {
    for language in &LANGUAGES {
        let catalogue = Catalogue::for_language(language);
        let lookup = |key: &str| {
            catalogue.get(key).map_or_else(
                || key.to_owned(),
                |text| text.replace(crossfx_core::i18n::BREAK, ""),
            )
        };
        for kind in [NonceKind::Install, NonceKind::Check, NonceKind::Link] {
            let html = render_landing(
                &landing(kind, ManagerStatus::Unchecked, language.code),
                &lookup,
            );
            assert!(
                !html.contains("{{") && !html.contains("}}"),
                "{}",
                language.code
            );
            // Only page.js's own: the manager and revision, and the other manager's name.
            assert_eq!(html.matches("%s").count(), 3, "{}", language.code);
            let lang = format!(
                "<html lang=\"{}\" dir=\"{}\"",
                html_lang(language.code),
                if is_rtl(language.code) { "rtl" } else { "ltr" }
            );
            assert!(html.contains(&lang), "{}: {lang}", language.code);
            assert!(html.contains("<script src=\"page.js\"></script>"));
            assert!(
                !html.replace(URL, "").contains("http://"),
                "{}",
                language.code
            );
        }
        let expired = render_expired(language.code, &lookup);
        assert!(!expired.contains("<script") && expired.contains("<h1>"));
    }
}

#[test]
fn arabic_and_persian_are_right_to_left() {
    for code in ["ar", "fa"] {
        let catalogue = table(code);
        let lookup = |key: &str| {
            catalogue
                .get(key)
                .map_or_else(|| key.to_owned(), str::to_owned)
        };
        let html = render_landing(
            &landing(NonceKind::Install, ManagerStatus::Unchecked, code),
            &lookup,
        );
        assert!(html.contains("dir=\"rtl\""));
        assert!(render_expired(code, &lookup).contains("dir=\"rtl\""));
    }
    let english = |key: &str| key.to_owned();
    assert!(
        render_landing(
            &landing(NonceKind::Install, ManagerStatus::Unchecked, "en"),
            &english
        )
        .contains("<html lang=\"en\" dir=\"ltr\"")
    );
    let catalogue = table("ua");
    let lookup = |key: &str| {
        catalogue
            .get(key)
            .map_or_else(|| key.to_owned(), str::to_owned)
    };
    assert!(
        render_landing(
            &landing(NonceKind::Install, ManagerStatus::Unchecked, "ua"),
            &lookup
        )
        .contains("<html lang=\"uk\"")
    );
}

#[test]
fn every_translated_string_is_escaped() {
    let hostile = |_: &str| "<img src=x onerror=alert(1)> & \"quoted\" 'single'".to_owned();
    let html = render_landing(
        &landing(NonceKind::Link, ManagerStatus::Official, "en"),
        &hostile,
    );
    assert!(!html.contains("<img src=x"));
    assert!(
        html.contains(
            "&lt;img src=x onerror=alert(1)&gt; &amp; &quot;quoted&quot; &#39;single&#39;"
        )
    );
    let expired = render_expired("en", &hostile);
    assert!(!expired.contains("<img src=x"));
    assert_eq!(
        escape("<a href=\"x\">&'"),
        "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
    );
}

#[test]
fn scriptcats_status_sets_the_attribute_and_the_recommended_managers() {
    let english = |key: &str| key.to_owned();
    for status in ManagerStatus::ALL {
        let html = render_landing(&landing(NonceKind::Install, status, "en"), &english);
        assert!(html.contains(&format!(
            "data-crossfx-scriptcat=\"{}\"",
            status.page_value()
        )));
        let official = status == ManagerStatus::Official;
        assert_eq!(
            html.contains("https://scriptcat.org/"),
            official,
            "{status:?}"
        );
        assert_eq!(
            html.contains("use Tampermonkey, Violentmonkey or ScriptCat."),
            official,
            "{status:?}"
        );
        assert_eq!(
            html.contains("use Tampermonkey or Violentmonkey."),
            !official,
            "{status:?}"
        );
        // The "other manager" warning keeps its first `%s` for page.js, the handler's name.
        assert!(html.contains("This manager (%s) is not supported"));
    }
    assert_eq!(
        ManagerStatus::Unchecked.page_value(),
        ManagerStatus::ShouldWork.page_value()
    );
}

#[test]
fn the_install_link_is_the_main_button_only_on_a_copied_link() {
    let english = |key: &str| key.to_owned();
    for (kind, class) in [
        (NonceKind::Install, "class=\"\""),
        (NonceKind::Check, "class=\"\""),
        (NonceKind::Link, "class=\"primary\""),
    ] {
        let html = render_landing(&landing(kind, ManagerStatus::Unchecked, "en"), &english);
        let line = html
            .lines()
            .find(|line| line.contains("id=\"install\""))
            .unwrap();
        assert!(line.contains(class), "{kind:?}: {line}");
        assert!(line.contains("href=\"crossfx.user.js\"") && line.contains("target=\"_blank\""));
    }
}

#[test]
fn the_policies_are_the_designs() {
    for directive in [
        "default-src 'none'",
        "script-src 'self'",
        "style-src 'unsafe-inline'",
        "connect-src 'self'",
        "img-src data:",
        "base-uri 'none'",
        "form-action 'none'",
        "frame-ancestors 'none'",
    ] {
        assert!(LANDING_CSP.contains(directive), "{directive}");
    }
    assert_eq!(
        EXPIRED_CSP,
        LANDING_CSP.replace("script-src 'self'", "script-src 'none'")
    );
    // The page's script writes text only.
    for forbidden in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "eval(",
        "new Function",
        "document.write",
    ] {
        assert!(!PAGE_JS.contains(forbidden), "{forbidden}");
    }
    assert!(
        !TEMPLATE.contains("<script>") && !TEMPLATE.contains("onclick"),
        "no inline script"
    );
}
