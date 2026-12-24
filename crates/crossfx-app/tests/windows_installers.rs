//! The Windows installers and their smoke test, held against the names the code goes by
//! (`crossfx_core::identity`), on every system: `packaging/windows/crossfx.iss`, `crossfx.wxs`,
//! `build-windows.ps1` and `smoke-test.ps1` are read here as they lie in the tree, and
//! `packaging/build-tarball.sh` for the notices the Linux packages carry.
//!
//! Three things are held. The names CrossFX installs, registers and deletes are CrossFX's own: the
//! product, the publisher, the folders, the program, the "Run at startup" value, the
//! AppUserModelID of its notifications, and the setup program's AppId and the package's
//! UpgradeCode, each with the mirror the other installer keeps of it. None of `crossfx.iss`,
//! `crossfx.wxs` and `smoke-test.ps1` names a registry value, key or folder of the original
//! FxSound by FxSound LLC — its Run value, its keys under `HKCU\Software`, its AppUserModelID, its
//! folders in the application data — not to write it, not to read it, not to assert it untouched,
//! not in a comment: they are the original's whatever their case, since Windows does not tell one
//! spelling from another. And the Windows packages carry every notice the Linux ones do, whatever
//! the tree holds: the build once went on without Manrope's, with a warning, where the tree did
//! not have it.

use std::fs;
use std::path::{Path, PathBuf};

use crossfx_core::identity::{APP_ID, BINARY, DIR_NAME, PRODUCT};

/// The setup program's AppId, fixed for good.
const SETUP_APP_ID: &str = "50CFC36F-E858-4CEB-832E-3ED2BC72D008";
/// The package's UpgradeCode, fixed for good.
const MSI_UPGRADE_CODE: &str = "02B08DA0-2631-41C0-8125-7D6D5CFDF025";

/// The repository this test binary was built from.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("the repository root exists")
}

/// A file of `packaging/windows` as text, its lines ending in LF whatever the checkout made of
/// them.
fn text(name: &str) -> String {
    let path = repo().join("packaging/windows").join(name);
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", path.display()))
        .replace("\r\n", "\n")
}

/// The value of `#define <name> "<value>"` in an Inno Setup script.
fn define<'a>(iss: &'a str, name: &str) -> &'a str {
    iss.lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix("#define")?.trim_start();
            let rest = rest.strip_prefix(name)?;
            if !rest.starts_with(char::is_whitespace) {
                return None;
            }
            rest.trim().strip_prefix('"')?.strip_suffix('"')
        })
        .unwrap_or_else(|| panic!("crossfx.iss has no #define {name} \"…\""))
}

/// Every opening tag of `element` in `xml`, attributes and all.
fn tags<'a>(xml: &'a str, element: &str) -> Vec<&'a str> {
    let open = format!("<{element}");
    xml.match_indices(&open)
        .filter(|(at, _)| {
            xml[at + open.len()..]
                .chars()
                .next()
                .is_some_and(char::is_whitespace)
        })
        .map(|(at, _)| {
            let tag = &xml[at..];
            &tag[..tag.find('>').expect("the tag ends")]
        })
        .collect()
}

/// The value of `attribute` in `tag`, a whole attribute name.
fn attribute<'a>(tag: &'a str, attribute: &str) -> Option<&'a str> {
    let key = format!("{attribute}=\"");
    let at = tag
        .match_indices(&key)
        .find(|(at, _)| tag[..*at].ends_with(char::is_whitespace))
        .map(|(at, _)| at + key.len())?;
    let value = &tag[at..];
    Some(&value[..value.find('"')?])
}

/// The one tag of `element` whose `id_attribute` is `id`.
fn tag_with<'a>(xml: &'a str, element: &str, id_attribute: &str, id: &str) -> &'a str {
    let found: Vec<&str> = tags(xml, element)
        .into_iter()
        .filter(|tag| attribute(tag, id_attribute) == Some(id))
        .collect();
    let [tag] = found.as_slice() else {
        panic!(
            "crossfx.wxs has {} <{element} {id_attribute}=\"{id}\">",
            found.len()
        );
    };
    tag
}

/// The value a PowerShell script assigns to `$<name>` with a single-quoted string.
fn assigned<'a>(ps1: &'a str, name: &str) -> &'a str {
    ps1.lines()
        .find_map(|line| {
            let rest = line.trim().strip_prefix('$')?.strip_prefix(name)?;
            let rest = rest.trim_start().strip_prefix('=')?.trim();
            rest.strip_prefix('\'')?.strip_suffix('\'')
        })
        .unwrap_or_else(|| panic!("smoke-test.ps1 assigns no ${name} = '…'"))
}

#[test]
fn the_setup_program_installs_crossfx_under_crossfx_names() {
    let iss = text("crossfx.iss");
    assert_eq!(define(&iss, "AppName"), PRODUCT);
    // The folder in Program Files and in %LOCALAPPDATA%: CrossFX's on Windows, where the code
    // calls it `identity::DIR_NAME`.
    assert_eq!(define(&iss, "AppDirName"), "CrossFX");
    assert!(define(&iss, "AppDirName").eq_ignore_ascii_case(DIR_NAME));
    assert_eq!(
        define(&iss, "AppPublisher"),
        format!("{PRODUCT} contributors")
    );
    assert_eq!(
        define(&iss, "AppURL"),
        "https://github.com/blackixxce12/CrossFX"
    );
    assert_eq!(define(&iss, "AppExeName"), format!("{BINARY}.exe"));
    // What `win::autostart` and `win::toast` write: the Run value and the AppUserModelID.
    assert_eq!(define(&iss, "AutostartValue"), PRODUCT);
    assert_eq!(define(&iss, "AppUserModelId"), APP_ID);
    assert!(
        iss.lines()
            .any(|line| line.trim() == format!("AppId={{{{{SETUP_APP_ID}}}")),
        "crossfx.iss has no AppId={{{{{SETUP_APP_ID}}}"
    );
    // The mirror of the package's UpgradeCode, by which the setup program tells that the .msi is
    // installed.
    assert!(
        iss.contains(&format!("'{{{MSI_UPGRADE_CODE}}}'")),
        "crossfx.iss does not name the .msi's UpgradeCode {MSI_UPGRADE_CODE}"
    );
    // The local folder the uninstaller cleans up is CrossFX's own, and no other.
    let local: Vec<&str> = iss
        .match_indices("{localappdata}\\")
        .map(|(at, _)| &iss[at..])
        .collect();
    assert!(!local.is_empty(), "crossfx.iss names no local folder");
    for path in local {
        assert!(
            path.starts_with("{localappdata}\\{#AppDirName}"),
            "crossfx.iss names a local folder that is not CrossFX's: {}",
            path.lines().next().unwrap_or_default()
        );
    }
}

#[test]
fn the_package_installs_crossfx_under_crossfx_names() {
    let wxs = text("crossfx.wxs");
    let package = tags(&wxs, "Package");
    let [package] = package.as_slice() else {
        panic!("crossfx.wxs has {} <Package> tags", package.len());
    };
    assert_eq!(attribute(package, "Name"), Some(PRODUCT));
    assert_eq!(
        attribute(package, "Manufacturer"),
        Some(format!("{PRODUCT} contributors").as_str())
    );
    assert_eq!(attribute(package, "UpgradeCode"), Some(MSI_UPGRADE_CODE));
    for folder in ["INSTALLFOLDER", "NotificationIconFolder"] {
        assert_eq!(
            attribute(tag_with(&wxs, "Directory", "Id", folder), "Name"),
            Some("CrossFX"),
            "{folder}"
        );
    }
    let program = tags(&wxs, "File")
        .into_iter()
        .filter_map(|tag| attribute(tag, "Source"))
        .find(|source| source.ends_with(&format!("\\{BINARY}.exe")));
    assert!(program.is_some(), "crossfx.wxs installs no {BINARY}.exe");
    for wanted in [
        // Where the package keeps its own per-user state.
        format!(r"Software\{PRODUCT}\Installer"),
        // The registration `win::toast` writes, removed by the uninstall.
        format!(r"Software\Classes\AppUserModelId\{APP_ID}"),
        // The Run value `win::autostart` writes, deleted by name.
        format!("/v &quot;{PRODUCT}&quot; /f"),
        // The mirror of the setup program's AppId, by which the package tells that it is
        // installed.
        format!(r"Uninstall\{{{SETUP_APP_ID}}}_is1"),
    ] {
        assert!(wxs.contains(&wanted), "crossfx.wxs has no {wanted}");
    }
}

#[test]
fn the_smoke_test_looks_for_crossfx_and_installs_only_on_a_throw_away_runner() {
    let ps1 = text("smoke-test.ps1");
    assert_eq!(assigned(&ps1, "product"), PRODUCT);
    assert_eq!(
        assigned(&ps1, "publisher"),
        format!("{PRODUCT} contributors")
    );
    assert_eq!(assigned(&ps1, "appUserModelId"), APP_ID);
    assert!(ps1.contains(&format!("{BINARY}.exe")));
    assert!(
        ps1.contains("$env:GITHUB_ACTIONS -eq 'true'"),
        "smoke-test.ps1 does not keep -InstallOnThisMachine to GitHub Actions"
    );
    assert!(
        ps1.contains(
            "this mode installs and uninstalls CrossFX; it runs only on a throw-away GitHub \
             Actions runner"
        ),
        "smoke-test.ps1 does not say why -InstallOnThisMachine refuses"
    );
}

/// The notices `packaging/build-tarball.sh` installs beside `LICENSE`, the ones every Linux
/// package carries (`tests/licences.rs` reads them the same way), as (name, source): its
/// `install -Dm644 <source> "${pkg}/share/doc/crossfx/<name>"` lines.
fn tarball_notices() -> Vec<(String, String)> {
    let path = repo().join("packaging/build-tarball.sh");
    fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} could not be read: {error}", path.display()))
        .lines()
        .filter_map(|line| {
            let mut words = line.strip_prefix("install -Dm644 ")?.split_whitespace();
            let source = words.next()?;
            let name = words
                .next()?
                .trim_matches('"')
                .strip_prefix("${pkg}/share/doc/crossfx/")?;
            Some((name.to_owned(), source.to_owned()))
        })
        .collect()
}

/// Every notice the Linux packages carry beside `LICENSE` is one `build-windows.ps1` stages under
/// the same name from the same file, as an entry of the table it copies them by, not added to it
/// on a condition; and one `smoke-test.ps1` expects in every tree it checks, on a line of the
/// script's own, outside any block. A notice the tree lacks then fails the build, rather than
/// leaving the packages without it.
#[test]
fn the_windows_packages_carry_every_notice_the_linux_ones_do() {
    let notices = tarball_notices();
    assert!(
        notices.iter().any(|(name, _)| name == "OFL.manrope"),
        "packaging/build-tarball.sh no longer installs OFL.manrope the way this test reads it: \
         {notices:?}"
    );
    for expected in ["UFL.ubuntu", "MIT.hack", "MIT.emoji-icons"] {
        assert!(
            notices.iter().any(|(name, _)| name == expected),
            "packaging/build-tarball.sh no longer installs {expected}, the notice of a face egui \
             compiles into the binary, the way this test reads it: {notices:?}"
        );
    }
    let build = text("build-windows.ps1");
    let staged: Vec<&str> = build
        .lines()
        .skip_while(|line| line.trim() != "$notices = [ordered]@{")
        .skip(1)
        .take_while(|line| line.trim() != "}")
        .map(str::trim)
        .collect();
    assert!(
        !staged.is_empty(),
        "build-windows.ps1 has no $notices = [ordered]@{{ … }} table"
    );
    let smoke = text("smoke-test.ps1");
    for (name, source) in &notices {
        let source = source.replace('/', "\\");
        assert!(
            staged.contains(&format!("'{name}' = '{source}'").as_str()),
            "build-windows.ps1's $notices does not stage {source} as {name}: {staged:?}"
        );
        let expected = format!("$expected['{name}'] = Join-Path $root '{source}'");
        assert!(
            smoke.lines().any(|line| line == expected),
            "smoke-test.ps1 does not expect {name} in every tree (no line `{expected}`)"
        );
    }
}

/// The repository's `NOTICE` is staged as `NOTICE.txt`, so it is in all three Windows files, and
/// `smoke-test.ps1` expects it in every tree. The driver's notice has the same name, and the
/// setup program's driver page extracts it by that name: `ExtractTemporaryFile` takes the first
/// `[Files]` entry of a name, so the driver's has to come before the staged tree.
#[test]
fn the_windows_packages_carry_notice_txt_and_the_driver_page_shows_the_drivers_own() {
    let build = text("build-windows.ps1");
    for line in [
        "$noticeText = [System.IO.File]::ReadAllText((Join-Path $root 'NOTICE'), [System.Text.Encoding]::UTF8)",
        "[System.IO.File]::WriteAllText((Join-Path $stage 'NOTICE.txt'), $noticeText, (New-Object System.Text.UTF8Encoding $true))",
    ] {
        assert!(
            build.lines().any(|have| have == line),
            "build-windows.ps1 does not stage NOTICE as NOTICE.txt (no line `{line}`)"
        );
    }
    let smoke = text("smoke-test.ps1");
    assert!(
        smoke
            .lines()
            .any(|line| line.starts_with("$expected = [ordered]@{")
                && line.contains("'NOTICE.txt' =")),
        "smoke-test.ps1 does not expect NOTICE.txt in every tree"
    );
    let iss = text("crossfx.iss");
    let entry = |start: &str| {
        iss.lines()
            .position(|line| line.starts_with(start))
            .unwrap_or_else(|| panic!("crossfx.iss has no line starting `{start}`"))
    };
    assert!(
        entry(r#"Source: "{#FxvadDir}\NOTICE.txt"; Flags: dontcopy"#)
            < entry(r#"Source: "{#StageDir}\*""#),
        "crossfx.iss packs the stage, with CrossFX's NOTICE.txt, before the driver's: the driver \
         page would show the wrong one"
    );
}

#[test]
fn no_installer_names_a_value_key_or_folder_of_the_original_fxsound() {
    for name in ["crossfx.iss", "crossfx.wxs", "smoke-test.ps1"] {
        // Windows does not tell `fxsound` from `FxSound`, so neither does this.
        let file = text(name).to_lowercase();
        let mut wrong = Vec::new();
        for quoted in ["'fxsound'", "\"fxsound\"", "&quot;fxsound&quot;"] {
            if file.contains(quoted) {
                wrong.push(format!("the quoted name {quoted}"));
            }
        }
        for key in [r"software\fxsound", r"appusermodelid\fxsound"] {
            if file.contains(key) {
                wrong.push(format!("the key {key}"));
            }
        }
        for folder in [
            "{localappdata}",
            "{userappdata}",
            "[localappdatafolder]",
            "[appdatafolder]",
            "%localappdata%",
            "%appdata%",
            "$env:localappdata",
            "$env:appdata",
        ] {
            for joined in [format!(r"{folder}\fxsound"), format!("{folder}fxsound")] {
                if file.contains(&joined) {
                    wrong.push(format!("the folder {joined}"));
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{name} names the original FxSound's {}",
            wrong.join(", ")
        );
    }
}

/// The .msi is built with WiX 7.0.1, which builds only with the Open Source Maintenance Fee EULA
/// accepted: the script and the workflow that builds the release agree on the version, and every
/// `wix` command passes `-acceptEula wix7`, or WiX 7 stops with error WIX7015.
#[test]
fn the_msi_is_built_with_wix_7_and_every_wix_command_accepts_its_eula() {
    let build = text("build-windows.ps1");
    let workflow = fs::read_to_string(repo().join(".github/workflows/packages.yml"))
        .expect("the packages workflow is read")
        .replace("\r\n", "\n");
    assert!(
        workflow.contains("WIX_VERSION: '7.0.1'"),
        "the packages workflow does not pin WiX 7.0.1"
    );
    assert!(
        workflow.contains(
            "extension add -g -acceptEula wix7 \"WixToolset.UI.wixext/$env:WIX_VERSION\""
        ),
        "the packages workflow does not add the UI extension with the EULA accepted"
    );
    assert!(
        build.contains(r"-notmatch '^7\.0\.'") && build.contains(r"wixext 7\.0\."),
        "build-windows.ps1's Find-Wix does not hold wix and its UI extension to 7.0.x"
    );
    for stale in ["5.0.2", "WiX 6 and 7 build only", "not accepted"] {
        assert!(
            !build.contains(stale) && !text("crossfx.wxs").contains(stale),
            "the packaging still speaks of WiX 5: {stale}"
        );
    }
    // The three kinds of call the script makes: `extension list`, `build` and `msi validate`.
    assert!(
        build.contains("extension list -g -acceptEula wix7"),
        "Find-Wix lists the extensions without accepting the EULA"
    );
    assert_eq!(
        build.matches("Invoke-Tool $wix.Path @(").count(),
        build.matches("'-acceptEula', 'wix7',").count(),
        "a wix command of build-windows.ps1 does not pass -acceptEula wix7"
    );
    // The Util extension (driver design rev 3, section 3.5 item 5): QueryNativeMachine and the
    // helper's custom actions. Required by Find-Wix, passed to the build, added by CI.
    assert!(
        workflow.contains(
            "extension add -g -acceptEula wix7 \"WixToolset.Util.wixext/$env:WIX_VERSION\""
        ),
        "the packages workflow does not add the Util extension with the EULA accepted"
    );
    assert!(
        build.contains(r"'WixToolset\.Util\.wixext 7\.0\.\d+(\s|$)'")
            && build.contains("'-ext', 'WixToolset.Util.wixext',"),
        "build-windows.ps1 does not require and pass the WiX Util extension"
    );
}

/// The lines of `crossfx.wxs` outside every `<?ifdef Fxvad?> … <?endif?>` (with its `<?else?>`
/// half): what a package without the driver compiles too.
fn outside_wix_fxvad(wxs: &str) -> String {
    let mut depth: Vec<bool> = Vec::new();
    let mut kept = String::new();
    for line in wxs.lines() {
        let directive = line.trim();
        if let Some(rest) = directive.strip_prefix("<?if") {
            depth.push(rest.starts_with("def Fxvad?>"));
            continue;
        }
        if directive == "<?else?>" {
            if let Some(top) = depth.last_mut() {
                *top = false;
            }
            continue;
        }
        if directive == "<?endif?>" {
            depth.pop();
            continue;
        }
        if !depth.iter().any(|&fxvad| fxvad) {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

/// The .msi's driver (driver design rev 3, section 3.5; 1.2.1): the child feature FxvadDriver
/// chooses whether the driver itself is installed and has no files of its own; the package's
/// three files are in the main feature CrossFX, only in the driver-bearing form and not on ARM64,
/// so a copy installed without the driver can install it later with "Install driver". The feature
/// carries one registry-only marker component (FxvadDriverState) so Windows Installer publishes
/// its state and keeps it across maintenance runs. Its levels
/// (the silent opt-in, and not offered while the original FxSound is installed, on a server, on
/// ARM64 - never for memory integrity, OD23); its description, whole in the wizard's box; no
/// ConfigurableDirectory; the edition values and the record read under crossfx-core's names; the
/// record never deleted.
#[test]
fn the_packages_driver_feature_is_1_1_0s() {
    use crossfx_core::fxvad;
    let wxs = text("crossfx.wxs");
    let feature = tag_with(&wxs, "Feature", "Id", "FxvadDriver");
    let feature_block = &wxs[wxs
        .find("<Feature Id=\"FxvadDriver\"")
        .expect("FxvadDriver start")..];
    let feature_block =
        &feature_block[..feature_block.find("</Feature>").expect("FxvadDriver end")];
    assert!(
        feature_block.contains("<ComponentRef Id=\"FxvadDriverState\" />"),
        "FxvadDriver has no state marker component"
    );
    let marker = tag_with(&wxs, "Component", "Id", "FxvadDriverState");
    assert_eq!(attribute(marker, "Directory"), Some("INSTALLFOLDER"));
    let marker_block = &wxs[wxs
        .find("<Component Id=\"FxvadDriverState\"")
        .expect("marker start")..];
    let marker_block = &marker_block[..marker_block.find("</Component>").expect("marker end")];
    assert!(
        marker_block.contains("Name=\"FxvadDriverFeature\""),
        "FxvadDriverState carries no state marker value"
    );
    let marker_value = tag_with(&wxs, "RegistryValue", "Name", "FxvadDriverFeature");
    assert_eq!(attribute(marker_value, "Root"), Some("HKLM"));
    assert_eq!(attribute(marker_value, "Key"), Some(fxvad::INSTALL_KEY));
    assert_eq!(attribute(marker_value, "Type"), Some("integer"));
    assert_eq!(attribute(marker_value, "Value"), Some("1"));
    assert_eq!(attribute(marker_value, "KeyPath"), Some("yes"));
    assert_eq!(
        attribute(feature, "Title"),
        Some("FxSound Audio Enhancer driver (by FxSound LLC)")
    );
    assert_eq!(attribute(feature, "Level"), Some("1"));
    let description = attribute(feature, "Description").expect("the feature's description");
    // The wizard's box shows five lines of some 35 characters and cuts the rest (the check of
    // 2026-12-07): its longest line there was "attestation-signed through Microsoft;".
    let mut lines = vec![String::new()];
    for word in description.split(' ') {
        let line = lines.last_mut().expect("a line");
        if line.is_empty() {
            line.push_str(word);
        } else if line.chars().count() + 1 + word.chars().count() <= 37 {
            line.push(' ');
            line.push_str(word);
        } else {
            lines.push(word.to_owned());
        }
    }
    assert!(lines.len() <= 5, "{lines:#?}");
    assert!(description.chars().count() <= 150, "{description}");
    for wanted in [
        "FxSound LLC's driver",
        "unmodified",
        "attestation-signed through Microsoft",
        "only if CrossFX installed it and FxSound is absent",
    ] {
        assert!(
            description.contains(wanted),
            "the description lacks {wanted}"
        );
    }
    let levels = tags(&wxs, "Level");
    let level = |value: &str| -> Vec<&str> {
        levels
            .iter()
            .filter(|tag| attribute(tag, "Value") == Some(value))
            .map(|tag| attribute(tag, "Condition").expect("a Level has a Condition"))
            .collect()
    };
    let hidden = level("0");
    assert_eq!(
        hidden.len(),
        2,
        "the server build's condition and the release one's"
    );
    // The 101 rows exclude the 0 rows of their own form (pb2): the Condition table orders no two
    // true rows.
    let silent: Vec<String> = hidden
        .iter()
        .map(|zero| format!("UILevel &lt; 5 AND NOT ({zero})"))
        .collect();
    assert_eq!(level("101"), silent);
    for condition in &hidden {
        assert!(condition.starts_with("NOT Installed AND ("), "{condition}");
        assert!(condition.contains("FXSOUNDINSTALLED"), "{condition}");
        assert!(
            condition.contains("WIX_NATIVE_MACHINE = 43620"),
            "{condition}"
        );
        assert!(
            condition.contains("(FXVADDECLINED = &quot;#1&quot; AND WIX_UPGRADE_DETECTED)"),
            "an upgrade after a removal or decline leaves the feature off: {condition}"
        );
    }
    // The decline marker (1.2.0): read from HKLM\\SOFTWARE\\CrossFX as FXVADDECLINED and
    // recorded by the deferred FxvadDeclineNote when the feature is offered and left out.
    // WiX has no `integer` RegistrySearch type (WIX0021); `raw` returns a DWORD 1 as "#1".
    let declined = tag_with(&wxs, "Property", "Id", "FXVADDECLINED");
    assert_eq!(attribute(declined, "Secure"), Some("yes"));
    let declined_search = tag_with(&wxs, "RegistrySearch", "Id", "FxvadDeclinedValue");
    assert_eq!(attribute(declined_search, "Root"), Some("HKLM"));
    assert_eq!(attribute(declined_search, "Key"), Some(fxvad::INSTALL_KEY));
    assert_eq!(
        attribute(declined_search, "Name"),
        Some(fxvad::FXVAD_DECLINED)
    );
    assert_eq!(attribute(declined_search, "Type"), Some("raw"));
    assert_eq!(attribute(declined_search, "Bitness"), Some("always64"));
    let handled = tag_with(&wxs, "Property", "Id", "FXVADDECLINEDHANDLED");
    assert_eq!(attribute(handled, "Secure"), Some("yes"));
    let note = tag_with(&wxs, "CustomAction", "Id", "FxvadDeclineNote");
    assert_eq!(attribute(note, "BinaryRef"), Some("CrossFxMsiActions"));
    assert_eq!(attribute(note, "DllEntry"), Some("FxvadDeclineNote"));
    assert_eq!(attribute(note, "Execute"), Some("deferred"));
    assert_eq!(attribute(note, "Impersonate"), Some("no"));
    assert_eq!(attribute(note, "Return"), Some("ignore"));
    let scheduled: Vec<String> = tags(&wxs, "Custom")
        .into_iter()
        .filter(|tag| attribute(tag, "Action") == Some("FxvadDeclineNote"))
        .map(|tag| attribute(tag, "Condition").unwrap_or("").to_owned())
        .collect();
    assert_eq!(
        scheduled,
        [
            "(NOT REMOVE OR (NOT Installed AND NOT REMOVE~=&quot;ALL&quot;)) AND NOT (&amp;FxvadDriver=3) AND !FxvadDriver=2 AND NOT FXSOUNDINSTALLED AND WIX_NATIVE_MACHINE &lt;&gt; 43620 AND MsiNTProductType = 1"
        ]
    );
    let scheduled_tag = tags(&wxs, "Custom")
        .into_iter()
        .find(|tag| attribute(tag, "Action") == Some("FxvadDeclineNote"))
        .expect("FxvadDeclineNote is scheduled");
    assert_eq!(attribute(scheduled_tag, "Before"), Some("InstallFinalize"));
    // The post-migration guard: an immediate action after MigrateFeatureStates in both
    // sequences, so a removed/declined feature is not restored by feature migration (Level 0 is
    // evaluated before migration), unless ADDLOCAL names the driver or ALL (the CA checks it).
    let state = tag_with(&wxs, "CustomAction", "Id", "FxvadDeclinedState");
    assert_eq!(attribute(state, "BinaryRef"), Some("CrossFxMsiActions"));
    assert_eq!(attribute(state, "DllEntry"), Some("FxvadDeclinedState"));
    assert_eq!(attribute(state, "Execute"), Some("immediate"));
    assert_eq!(attribute(state, "Return"), Some("ignore"));
    let state_scheduled: Vec<(&str, &str)> = tags(&wxs, "Custom")
        .into_iter()
        .filter(|tag| attribute(tag, "Action") == Some("FxvadDeclinedState"))
        .map(|tag| {
            (
                attribute(tag, "After").unwrap_or(""),
                attribute(tag, "Condition").unwrap_or(""),
            )
        })
        .collect();
    assert_eq!(
        state_scheduled,
        [
            (
                "MigrateFeatureStates",
                "WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED"
            ),
            (
                "MigrateFeatureStates",
                "WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED"
            )
        ],
        "one in InstallUISequence, one in InstallExecuteSequence"
    );
    assert!(wxs.contains("<InstallUISequence>"));
    assert!(wxs.contains("After=\"MigrateFeatureStates\""));
    assert_eq!(
        hidden
            .iter()
            .filter(|condition| condition.contains("MsiNTProductType &lt;&gt; 1"))
            .count(),
        1,
        "only CI's server build drops the workstation condition"
    );
    assert!(
        !wxs.contains("ConfigurableDirectory=\""),
        "a feature of crossfx.wxs has a ConfigurableDirectory"
    );
    assert!(
        !wxs.to_lowercase().contains("hvci"),
        "crossfx.wxs speaks of HVCI"
    );
    for tag in &levels {
        let condition = attribute(tag, "Condition").unwrap_or("").to_lowercase();
        assert!(
            !condition.contains("hvci") && !condition.contains("integrity"),
            "a Level condition is memory integrity's: {condition}"
        );
    }
    // The original FxSound, detected only, by crossfx-core's upgrade code.
    let upgrade = tag_with(&wxs, "Upgrade", "Id", fxvad::FXSOUND_UPGRADE_CODE);
    assert!(!upgrade.is_empty());
    let detect = tag_with(&wxs, "UpgradeVersion", "Property", "FXSOUNDINSTALLED");
    assert_eq!(attribute(detect, "OnlyDetect"), Some("yes"));
    assert_eq!(attribute(detect, "Minimum"), Some("0.0.0"));
    assert!(wxs.contains("<util:QueryNativeMachine />"));
    // The record, read and never written or deleted.
    let search = tag_with(&wxs, "RegistrySearch", "Id", "FxvadRecordId");
    assert_eq!(attribute(search, "Root"), Some("HKLM"));
    assert_eq!(attribute(search, "Key"), Some(fxvad::RECORD_KEY));
    assert_eq!(attribute(search, "Name"), Some(fxvad::value::RECORD_ID));
    assert_eq!(attribute(search, "Bitness"), Some("always64"));
    assert!(
        !tags(&wxs, "RemoveRegistryKey")
            .iter()
            .any(|tag| attribute(tag, "Root") == Some("HKLM")),
        "crossfx.wxs deletes a key under HKLM"
    );
    // The edition values (D18), in every form.
    let common = outside_wix_fxvad(&wxs);
    for (name, value) in [
        (fxvad::EDITION, "msi"),
        (fxvad::FXVAD_BUNDLED, "$(var.FxvadBundled)"),
    ] {
        let tag = tag_with(&common, "RegistryValue", "Name", name);
        assert_eq!(attribute(tag, "Root"), Some("HKLM"));
        assert_eq!(attribute(tag, "Key"), Some(fxvad::INSTALL_KEY));
        assert_eq!(attribute(tag, "Value"), Some(value));
    }
    // The driver's package only in the driver-bearing form, and only by name (F1).
    let common_sources: Vec<&str> = tags(&common, "File")
        .into_iter()
        .filter_map(|tag| attribute(tag, "Source"))
        .collect();
    for file in ["fxvad.inf", "fxvad.sys", "fxvadntamd64.cat"] {
        assert!(
            !common_sources.iter().any(|source| source.ends_with(file)),
            "crossfx.wxs packs {file} outside <?ifdef Fxvad?>"
        );
        assert_eq!(
            wxs.matches(&format!(r"\drivers\fxvad\x64\{file}")).count(),
            1,
            "crossfx.wxs names {file} more than once"
        );
    }
    assert!(!common.contains("<Feature Id=\"FxvadDriver\""));
    assert!(!common.contains("FxvadDriverState"));
    assert!(!common.contains("FxvadDriverFeature"));
}

/// The .msi's driver steps (driver design rev 3, section 3.5 items 5 to 7): the helper in every
/// form; FxvadInstallRollback, FxvadInstall and FxvadRemove as deferred, unimpersonated WixQuietExec
/// actions that never fail the installation, in their places; the install with this run's id only
/// in the driver-bearing form, the removal in every form and never in a major upgrade's removal of
/// the old version; the run's id and the restart from crossfx_msi_actions.dll; the upgrade's
/// feature states carried over; the exit texts; the licence page's sentence. The 1.2.0 APO
/// actions and files are held by `the_installers_carry_the_apo_files_and_actions` below (R4-D43).
/// (The helper's own test `msi_lines` parses each command line.)
#[test]
fn the_packages_driver_steps_are_1_1_0s() {
    let wxs = text("crossfx.wxs");
    let common = outside_wix_fxvad(&wxs);
    // The helper, in every form, by name.
    let helper = tag_with(&common, "File", "Id", "CrossFxDriverSetup");
    assert_eq!(attribute(helper, "Source"), Some("$(var.HelperFile)"));
    assert_eq!(attribute(helper, "Name"), Some("crossfx-driver-setup.exe"));
    // The three steps: WiX's WixQuietExec, as LocalSystem, never failing the installation.
    for (id, execute) in [
        ("FxvadInstallRollback", "rollback"),
        ("FxvadInstall", "deferred"),
        ("FxvadRemove", "deferred"),
    ] {
        let action = tag_with(&wxs, "CustomAction", "Id", id);
        assert_eq!(
            attribute(action, "BinaryRef"),
            Some("Wix4UtilCA_$(sys.BUILDARCHSHORT)"),
            "{id}"
        );
        assert_eq!(attribute(action, "DllEntry"), Some("WixQuietExec"), "{id}");
        assert_eq!(attribute(action, "Execute"), Some(execute), "{id}");
        assert_eq!(attribute(action, "Impersonate"), Some("no"), "{id}");
        assert_eq!(attribute(action, "Return"), Some("ignore"), "{id}");
    }
    for id in ["FxvadRunInit", "FxvadRestartCheck"] {
        let action = tag_with(&wxs, "CustomAction", "Id", id);
        assert_eq!(attribute(action, "BinaryRef"), Some("CrossFxMsiActions"));
        assert_eq!(attribute(action, "DllEntry"), Some(id));
        assert_eq!(attribute(action, "Execute"), Some("immediate"));
        assert_eq!(attribute(action, "Return"), Some("ignore"));
    }
    // R2: the failure of a helper that left no outcome is recorded by a deferred DLL action as
    // LocalSystem, right after the install.
    let ensure = tag_with(&wxs, "CustomAction", "Id", "FxvadOutcomeEnsure");
    assert_eq!(attribute(ensure, "BinaryRef"), Some("CrossFxMsiActions"));
    assert_eq!(attribute(ensure, "DllEntry"), Some("FxvadOutcomeEnsure"));
    assert_eq!(attribute(ensure, "Execute"), Some("deferred"));
    assert_eq!(attribute(ensure, "Impersonate"), Some("no"));
    assert_eq!(attribute(ensure, "Return"), Some("ignore"));
    let binary = tag_with(&wxs, "Binary", "Id", "CrossFxMsiActions");
    assert_eq!(
        attribute(binary, "SourceFile"),
        Some("$(var.MsiActionsFile)")
    );
    // The install only where the package is; the removal in every form.
    for id in [
        "FxvadInstall",
        "FxvadInstallRollback",
        "FxvadRunInit",
        "FxvadRestartCheck",
        "FxvadOutcomeEnsure",
    ] {
        assert!(
            !common.contains(&format!("\"{id}\"")),
            "{id} outside <?ifdef Fxvad?>"
        );
    }
    tag_with(&common, "CustomAction", "Id", "FxvadRemove");
    // Their places: the rollback before the install, the install before InstallFinalize, the
    // removal before RemoveFiles, the restart after InstallFinalize, the run's id before the
    // script.
    let custom = |action: &str| -> Vec<&str> {
        tags(&wxs, "Custom")
            .into_iter()
            .filter(|tag| attribute(tag, "Action") == Some(action))
            .collect()
    };
    let place = |action: &str, side: &str, of: &str| {
        let found = custom(action);
        assert!(!found.is_empty(), "{action} is not scheduled");
        for tag in found {
            assert_eq!(attribute(tag, side), Some(of), "{action}");
        }
    };
    place("FxvadInstallRollback", "Before", "FxvadInstall");
    place("FxvadInstall", "Before", "InstallFinalize");
    place("FxvadRemove", "Before", "RemoveFiles");
    place("FxvadRestartCheck", "After", "InstallFinalize");
    place("FxvadRunInit", "Before", "InstallInitialize");
    place("FxvadOutcomeEnsure", "After", "FxvadInstall");
    let condition = |tag: &str| attribute(tag, "Condition").unwrap_or("").to_owned();
    // "install" for the feature chosen in this run, never in a repair, which the record governs
    // with "install --owned-only" (section 3.5 item 6; pb8).
    let new_device = "&amp;FxvadDriver=3 AND NOT (REINSTALL AND !FxvadDriver=3)";
    let owned = "NOT REMOVE AND !FxvadDriver=3 AND (REINSTALL OR (FXVADRECORD AND NOT (&amp;FxvadDriver=3) AND NOT (&amp;FxvadDriver=2)))";
    for action in ["FxvadInstall", "FxvadRunInit", "FxvadOutcomeEnsure"] {
        assert_eq!(
            condition(custom(action)[0]),
            format!("({new_device}) OR ({owned})"),
            "{action}"
        );
    }
    assert_eq!(
        condition(custom("FxvadInstallRollback")[0]),
        format!("{new_device} AND FXVADRUNID")
    );
    let set_condition = |action: &str| -> String {
        let tag = tags(&wxs, "SetProperty")
            .into_iter()
            .find(|tag| {
                attribute(tag, "Action") == Some(action)
                    || (attribute(tag, "Action").is_none()
                        && attribute(tag, "Id").map(|id| format!("Set{id}")).as_deref()
                            == Some(action))
            })
            .unwrap_or_else(|| panic!("no SetProperty {action}"));
        attribute(tag, "Condition").unwrap_or("").to_owned()
    };
    assert_eq!(
        set_condition("SetFxvadInstallNew"),
        format!("{new_device} AND FXVADRUNID")
    );
    assert_eq!(
        set_condition("SetFxvadInstallNewNoId"),
        format!("{new_device} AND NOT FXVADRUNID")
    );
    assert_eq!(set_condition("SetFxvadInstallOwned"), owned);
    assert_eq!(
        set_condition("SetFxvadInstallRollback"),
        format!("{new_device} AND FXVADRUNID")
    );
    // The stage never brings the driver tree or the helper into the main feature (F1; pb7, pc5):
    // its top without crossfx.exe and the helper, and presets\, and nothing else of it.
    let includes: Vec<&str> = tags(&wxs, "Files")
        .into_iter()
        .filter_map(|tag| attribute(tag, "Include"))
        .collect();
    assert_eq!(
        includes,
        [r"$(var.StageDir)\*", r"$(var.StageDir)\presets\**"]
    );
    let presets = tag_with(&wxs, "Files", "Include", r"$(var.StageDir)\presets\**");
    assert_eq!(attribute(presets, "Subdirectory"), Some("presets"));
    let top = &wxs[wxs
        .find("<Files Include=\"$(var.StageDir)\\*\">")
        .expect("<Files> of the stage's top")..];
    let top = &top[..top.find("</Files>").expect("</Files>")];
    for excluded in [
        r"$(var.StageDir)\crossfx.exe",
        r"$(var.StageDir)\crossfx-driver-setup.exe",
    ] {
        assert!(
            top.contains(&format!("<Exclude Files=\"{excluded}\" />")),
            "the stage's wildcard does not exclude {excluded}"
        );
    }
    let removal: Vec<String> = custom("FxvadRemove").into_iter().map(condition).collect();
    assert_eq!(
        removal,
        [
            "NOT UPGRADINGPRODUCTCODE AND (REMOVE~=&quot;ALL&quot; OR (!FxvadDriver=3 AND &amp;FxvadDriver=2))",
            "REMOVE~=&quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE",
        ],
        "the driver-bearing form's, then the other's"
    );
    // The command lines: the install with this run's id and the account the setup ran for, the
    // repair, the rollback of this run only, and the uninstall's silent defaults (rev 2 section
    // 3.4.3): remove on 0 and 3, forget on 4, nothing else.
    let set = |action: &str| -> String {
        let tag = tags(&wxs, "SetProperty")
            .into_iter()
            .find(|tag| {
                attribute(tag, "Action") == Some(action)
                    || (attribute(tag, "Action").is_none()
                        && attribute(tag, "Id").map(|id| format!("Set{id}")).as_deref()
                            == Some(action))
            })
            .unwrap_or_else(|| panic!("no SetProperty {action}"));
        assert_eq!(attribute(tag, "Sequence"), Some("execute"), "{action}");
        attribute(tag, "Value").expect("a value").to_owned()
    };
    let helper = "&quot;[INSTALLFOLDER]crossfx-driver-setup.exe&quot;";
    assert_eq!(
        set("SetFxvadInstallNew"),
        format!("{helper} install --record-id [FXVADRUNID] --msi-user &quot;[UserSID]&quot;")
    );
    assert_eq!(
        set("SetFxvadInstallOwned"),
        format!("{helper} install --owned-only --msi-user &quot;[UserSID]&quot;")
    );
    assert_eq!(
        set("SetFxvadInstallRollback"),
        format!("{helper} rollback --record-id [FXVADRUNID]")
    );
    // The deferred action's data: this run's start, which it compares the helper's outcome with.
    assert_eq!(set("SetFxvadOutcomeEnsure"), "[FXVADRUNSTART]");
    let remove = set("SetFxvadRemove");
    assert!(
        remove.starts_with("&quot;[System64Folder]cmd.exe&quot; /d /s /v:on /c &quot;"),
        "{remove}"
    );
    let branches = [
        format!("for %h in ({helper}) do @("),
        "%h remove --dry-run &amp; set e=!errorlevel!&amp; ".to_owned(),
        "if !e!==0 (%h remove) ".to_owned(),
        "else if !e!==3 (%h remove) ".to_owned(),
        "else if !e!==4 (%h forget) ".to_owned(),
        "else if !e!==15 (%h forget))&quot;".to_owned(),
    ];
    assert_eq!(
        remove,
        format!(
            "&quot;[System64Folder]cmd.exe&quot; /d /s /v:on /c &quot;{}",
            branches.concat()
        )
    );
    // Within the CustomAction table's Target column (ICE03), as Windows Installer stores it.
    for action in [
        "SetFxvadRemove",
        "SetFxvadForgetOutcome",
        "SetFxvadInstallNew",
    ] {
        let stored = set(action)
            .replace("&quot;", "\"")
            .replace("&amp;", "&")
            .replace("&gt;", ">");
        assert!(stored.len() <= 255, "{action} is {} long", stored.len());
    }
    // The helper's outcome values go on a real uninstall, in every form; nothing else of CrossFX's
    // key, and never the record (section 3.2 item 8).
    {
        use crossfx_core::fxvad;
        let forget = tag_with(&common, "CustomAction", "Id", "FxvadForgetOutcome");
        assert_eq!(attribute(forget, "Execute"), Some("deferred"));
        assert_eq!(attribute(forget, "Impersonate"), Some("no"));
        assert_eq!(attribute(forget, "Return"), Some("ignore"));
        place("FxvadForgetOutcome", "After", "FxvadRemove");
        assert_eq!(
            condition(custom("FxvadForgetOutcome")[0]),
            "REMOVE~=&quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE"
        );
        let value = set("SetFxvadForgetOutcome");
        // One reg.exe delete per value through cmd's for, so the stored data stays within the
        // CustomAction table's 255 characters.
        assert!(
            value.starts_with("&quot;[System64Folder]cmd.exe&quot; /d /s /c &quot;for %v in ("),
            "{value}"
        );
        assert!(
            value.contains(") do @[System64Folder]reg.exe delete "),
            "{value}"
        );
        assert!(
            value.contains("(FxvadOutcome FxvadOutcomeTime FxvadDeclined)"),
            "{value}"
        );
        for name in [
            fxvad::FXVAD_OUTCOME,
            fxvad::FXVAD_OUTCOME_TIME,
            fxvad::FXVAD_DECLINED,
        ] {
            assert!(value.contains(name), "{name} in {value}");
        }
        assert_eq!(value.matches("reg.exe delete ").count(), 1, "{value}");
        assert!(
            value.contains(&format!(
                "delete HKLM\\{} /v %v /f /reg:64&quot;",
                fxvad::INSTALL_KEY
            )),
            "{value}"
        );
        assert!(!value.contains(fxvad::RECORD_KEY));
    }
    // 1.2.0 carries the APO actions in every form (R4-D43); the dedicated test below checks them.
    for id in [
        "ApoRunInit",
        "ApoRegister",
        "ApoRegisterRollback",
        "ApoUnhook",
    ] {
        assert!(wxs.contains(&format!("Id=\"{id}\"")), "{id}");
    }
    assert!(
        !wxs.contains("ApoOutcomeInit"),
        "the immediate ApoOutcomeInit action is gone (SEC-A1)"
    );
    // The upgrade (section 3.5 item 6): every later version replaces every earlier one and the
    // same one itself, early (WiX's default schedule), the features' states carried over.
    let upgrade = tags(&wxs, "MajorUpgrade");
    let [upgrade] = upgrade.as_slice() else {
        panic!("crossfx.wxs has {} MajorUpgrade", upgrade.len());
    };
    assert_eq!(attribute(upgrade, "AllowSameVersionUpgrades"), Some("yes"));
    assert_eq!(attribute(upgrade, "MigrateFeatures"), Some("yes"));
    assert_eq!(attribute(upgrade, "Schedule"), None);
    // The exit texts (section 3.5 item 7): with the driver, what holds either way; without it,
    // 1.0's.
    let exit_texts: Vec<&str> = tags(&wxs, "Property")
        .into_iter()
        .filter(|tag| attribute(tag, "Id") == Some("WIXUI_EXITDIALOGOPTIONALTEXT"))
        .filter_map(|tag| attribute(tag, "Value"))
        .collect();
    assert_eq!(exit_texts.len(), 2);
    assert!(
        exit_texts[0].starts_with(
            "If you chose FxSound LLC's driver, CrossFX plays through it; if it could not be installed, CrossFX says why when it starts."
        ),
        "{}",
        exit_texts[0]
    );
    assert!(exit_texts[1].contains("which it does not install"));
    // The original FxSound's driver, where the feature is not offered because it is installed
    // (pb1).
    assert!(exit_texts[0].contains(
        "Otherwise it plays through the original FxSound's driver, if the original is installed, or a virtual cable"
    ));
    assert!(common.contains(exit_texts[1]) && !common.contains(exit_texts[0]));
    for text in &exit_texts {
        assert!(text.contains("https://vb-audio.com/Cable/"));
        // The APO's box was just before it (N6-4). The page cannot say whether the effect was set up.
        assert!(text.ends_with(
            " A playback device with CrossFX's audio effect (APO) needs no driver or virtual cable."
        ));
        // WixUI's ExitDialog cuts off what is longer (220 by 80 units, measured at 96 to 192 dpi).
        assert!(text.len() <= 445, "{}", text.len());
    }
    // The licence page's sentence in a build with the driver (section 3.5 item 4), and the
    // helper passed to every build.
    let build = text("build-windows.ps1");
    assert!(build.contains("function ConvertTo-Rtf([string]$text, [string]$lead = '') {"));
    let lead = build
        .lines()
        .find_map(|line| line.strip_prefix("$MsiDriverLicenceLead = \""))
        .and_then(|rest| rest.strip_suffix('"'))
        .expect("build-windows.ps1 has $MsiDriverLicenceLead");
    for wanted in [
        "FxSound LLC's FxSound Audio Enhancer driver",
        "a separate program under its own licences",
        "drivers\\fxvad\\LICENSE",
        // Only where the feature is offered (pb9): Level 0 hides it.
        "Where this computer can use the driver, the page after this one lets you leave it out.",
    ] {
        assert!(lead.contains(wanted), "{lead}");
    }
    // The source by tag and commit, as the setup program's driver page has it (section 12.4; the
    // feature's description has no room for it): crossfx.iss's two defines, which
    // fxvad_manifest.rs holds to manifest.toml.
    let iss = text("crossfx.iss");
    let source = format!(
        "Its source as published by FxSound LLC: \
         https://github.com/fxsound2/fxsound-driver/tree/{} (commit {}); the shipped binary was \
         built by FxSound LLC in 2021 and predates that tag.",
        define(&iss, "FxvadSourceTag"),
        define(&iss, "FxvadSourceCommit")
    );
    assert!(lead.contains(&source), "{lead}");
    assert!(build.contains("'-d', \"HelperFile=$helper\","));
}

#[path = "windows_installers/tree_safety.rs"]
mod tree_safety;

/// The value of the Pascal constant `<name> = '<value>';` in `crossfx.iss`'s `[Code]`.
fn pascal_const<'a>(iss: &'a str, name: &str) -> &'a str {
    iss.lines()
        .find_map(|line| {
            let rest = line
                .trim()
                .strip_prefix(name)?
                .trim_start()
                .strip_prefix('=')?;
            rest.trim().strip_prefix('\'')?.strip_suffix("';")
        })
        .unwrap_or_else(|| panic!("crossfx.iss has no {name} = '…';"))
}

/// The lines of `crossfx.iss` outside every `#ifdef Fxvad … #endif` (with its `#else` half): what
/// a setup program without the driver compiles too.
fn outside_fxvad(iss: &str) -> String {
    let mut depth: Vec<bool> = Vec::new();
    let mut kept = String::new();
    for line in iss.lines() {
        let directive = line.trim();
        if let Some(rest) = directive.strip_prefix("#if") {
            depth.push(rest.trim() == "def Fxvad" || rest.starts_with("def Fxvad"));
            continue;
        }
        if directive == "#else" {
            if let Some(top) = depth.last_mut() {
                *top = false;
            }
            continue;
        }
        if directive == "#endif" {
            depth.pop();
            continue;
        }
        if !depth.iter().any(|&fxvad| fxvad) {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

/// The setup program's driver step on its uninstall side (driver design rev 3, section 3.4; rev 2,
/// section 3.4.3), in every setup program, the one without the driver too (D18): it closes CrossFX,
/// then asks the helper, before any file goes; no `[UninstallRun]` row; the helper's outcome values
/// are deleted and its record never; the names are crossfx-core's.
#[test]
fn every_setup_program_runs_the_drivers_uninstall_step() {
    use crossfx_core::fxvad;
    let iss = text("crossfx.iss");
    assert_eq!(pascal_const(&iss, "CrossFxKey"), fxvad::INSTALL_KEY);
    assert_eq!(pascal_const(&iss, "FxvadRecordKey"), fxvad::RECORD_KEY);
    assert_eq!(
        pascal_const(&iss, "FxsoundUpgradeCode"),
        fxvad::FXSOUND_UPGRADE_CODE
    );
    let common = outside_fxvad(&iss);
    for wanted in [
        "procedure DriverUninstallStep;",
        "function UninstallNeedRestart: Boolean;",
        "RunHelper('remove --dry-run', Code, Lines)",
        &format!(
            "RegDeleteValue(HKLM64, CrossFxKey, '{}');",
            fxvad::FXVAD_OUTCOME
        ),
        &format!(
            "RegDeleteValue(HKLM64, CrossFxKey, '{}');",
            fxvad::FXVAD_OUTCOME_TIME
        ),
        "RegDeleteValue(HKLM64, CrossFxKey, FxvadDeclinedValue);",
        "UninstallLogging=yes",
        "english.FxvadRemoveQuestion=",
        "russian.FxvadRemoveQuestion=",
    ] {
        assert!(
            common.contains(wanted),
            "crossfx.iss lacks {wanted} outside #ifdef Fxvad"
        );
    }
    // CloseRunningProgram first, then the driver step, in usUninstall.
    let step = &iss[iss.find("    usUninstall:").expect("usUninstall")..];
    let close = step
        .find("CloseRunningProgram;")
        .expect("CloseRunningProgram");
    let driver = step
        .find("DriverUninstallStep;")
        .expect("DriverUninstallStep");
    assert!(
        close < driver,
        "the driver step runs before CrossFX is closed"
    );
    assert!(
        !iss.lines().any(|line| line.trim() == "[UninstallRun]"),
        "crossfx.iss has an [UninstallRun] section"
    );
    // The record is the helper's alone (rev 3 section 3.2 item 1).
    assert!(
        !iss.contains("RegDeleteKeyIncludingSubkeys(HKLM64"),
        "crossfx.iss deletes a key under HKLM"
    );
    // The edition values (D18).
    for value in [fxvad::EDITION, fxvad::FXVAD_BUNDLED] {
        assert!(
            iss.contains(&format!(
                "Root: HKLM64; Subkey: \"{}\"; ValueType: ",
                fxvad::INSTALL_KEY
            )) && iss.contains(&format!("ValueName: \"{value}\"")),
            "crossfx.iss does not record {value}"
        );
    }
}

/// Both uninstallers lower what a run left raised before they remove anything (1.1.5; the owner's
/// «Деинсталлятор должен сам опускать устройство»): `crossfx.exe --uninstalling`, the flag the
/// program reads (`crossfx_app::guard::UNINSTALLING_FLAG`), in every form of each, the ones without
/// the driver too. The setup program runs it in `usUninstall` after `CloseRunningProgram` and
/// before `DriverUninstallStep`, from `{app}`, hidden, waiting for it and logging its lines and
/// exit code; the `.msi` as a deferred WixQuietExec as the uninstalling user, never failing the
/// uninstall, before `FxvadRemove` (itself before `RemoveFiles`), on a real uninstall only.
#[test]
fn the_uninstallers_lower_what_a_run_left_raised_before_removing_anything() {
    let flag = crossfx_app::guard::UNINSTALLING_FLAG;
    assert_eq!(flag, "--uninstalling");

    let iss = text("crossfx.iss");
    let common = outside_fxvad(&iss);
    let repair = routine(&common, "procedure RepairBeforeUninstall;");
    assert!(
        repair.contains("Exe := ExpandConstant('{app}\\{#AppExeName}');"),
        "{repair}"
    );
    assert_eq!(define(&iss, "AppExeName"), format!("{BINARY}.exe"));
    assert!(
        repair.contains(&format!(
            "ExecAndCaptureOutput(Exe, '{flag}', ExpandConstant('{{app}}'), SW_HIDE,\n      ewWaitUntilTerminated, Code, Output)"
        )),
        "{repair}"
    );
    assert!(
        repair
            .contains("Log('crossfx.exe --uninstalling ended with exit code ' + IntToStr(Code));")
    );
    // Nothing of what it says decides anything: no Abort, no question, no exit of the uninstaller.
    for never in ["Abort", "MsgBox", "RaiseException"] {
        assert!(
            !code_lines(repair).any(|line| line.contains(never)),
            "RepairBeforeUninstall has {never}"
        );
    }
    let step = &iss[iss.find("    usUninstall:").expect("usUninstall")..];
    let step = &step[..step.find("    usPostUninstall:").expect("usPostUninstall")];
    let at = |call: &str| {
        step.find(call)
            .unwrap_or_else(|| panic!("usUninstall has no {call}"))
    };
    assert!(
        at("CloseRunningProgram;") < at("RepairBeforeUninstall;"),
        "the repair runs before CrossFX is closed"
    );
    assert!(
        at("RepairBeforeUninstall;") < at("DriverUninstallStep;"),
        "the repair runs after the driver step"
    );
    assert_eq!(
        iss.matches("RepairBeforeUninstall;").count(),
        2,
        "declared once, called once"
    );

    let wxs = text("crossfx.wxs");
    let common = outside_wix_fxvad(&wxs);
    let action = tag_with(&common, "CustomAction", "Id", "UninstallRepair");
    assert_eq!(
        attribute(action, "BinaryRef"),
        Some("Wix4UtilCA_$(sys.BUILDARCHSHORT)")
    );
    assert_eq!(attribute(action, "DllEntry"), Some("WixQuietExec"));
    assert_eq!(attribute(action, "Execute"), Some("deferred"));
    assert_eq!(attribute(action, "Impersonate"), Some("yes"));
    assert_eq!(attribute(action, "Return"), Some("ignore"));
    let data = tag_with(&common, "SetProperty", "Id", "UninstallRepair");
    assert_eq!(attribute(data, "Sequence"), Some("execute"));
    assert_eq!(attribute(data, "Before"), Some("UninstallRepair"));
    assert_eq!(
        attribute(data, "Value"),
        Some(format!("&quot;[INSTALLFOLDER]{BINARY}.exe&quot; {flag}").as_str())
    );
    let sequenced = tag_with(&common, "Custom", "Action", "UninstallRepair");
    assert_eq!(attribute(sequenced, "Before"), Some("FxvadRemove"));
    assert_eq!(
        attribute(sequenced, "Condition"),
        Some("REMOVE~=&quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE")
    );
    // FxvadRemove, which it goes before, goes before RemoveFiles in every form.
    let removals: Vec<&str> = tags(&wxs, "Custom")
        .into_iter()
        .filter(|tag| attribute(tag, "Action") == Some("FxvadRemove"))
        .collect();
    assert!(!removals.is_empty());
    for removal in removals {
        assert_eq!(attribute(removal, "Before"), Some("RemoveFiles"));
    }
}

/// Both uninstallers have the elevated helper put back the virtual cable's names the user's own
/// repair was not let change (1.3.0): after `--uninstalling`, before the driver step, on a real
/// uninstall only, and with no say in whether it goes on.
#[test]
fn the_uninstallers_give_the_virtual_cable_its_names_back() {
    let iss = text("crossfx.iss");
    let common = outside_fxvad(&iss);
    let names = routine(&common, "procedure CableNamesUninstallStep;");
    assert!(
        names.contains("RunHelper('cable-names --restore', Code, Lines);"),
        "{names}"
    );
    for never in ["Abort", "MsgBox", "RaiseException"] {
        assert!(!names.contains(never), "{never}");
    }
    let step = &iss[iss.find("    usUninstall:").expect("usUninstall")..];
    let at = |call: &str| step.find(call).unwrap_or_else(|| panic!("no {call}"));
    assert!(at("RepairBeforeUninstall;") < at("CableNamesUninstallStep;"));
    assert!(at("CableNamesUninstallStep;") < at("DriverUninstallStep;"));

    let wxs = text("crossfx.wxs");
    let common = outside_wix_fxvad(&wxs);
    let action = tag_with(&common, "CustomAction", "Id", "CableNamesRestore");
    assert_eq!(attribute(action, "Execute"), Some("deferred"));
    assert_eq!(attribute(action, "Impersonate"), Some("no"));
    assert_eq!(attribute(action, "Return"), Some("ignore"));
    let data = tag_with(&common, "SetProperty", "Id", "CableNamesRestore");
    assert_eq!(
        attribute(data, "Value"),
        Some("&quot;[INSTALLFOLDER]crossfx-driver-setup.exe&quot; cable-names --restore")
    );
    let sequenced = tag_with(&common, "Custom", "Action", "CableNamesRestore");
    assert_eq!(attribute(sequenced, "After"), Some("UninstallRepair"));
    assert_eq!(
        attribute(sequenced, "Condition"),
        Some("REMOVE~=&quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE")
    );
}

/// The setup program's texts in 1.2.0: no `[Run]` row runs either helper, the driver sentences
/// stay 1.1.0's, and the APO's own progress/uninstall sentences are present in both languages
/// (R4-D43); Smart App Control is named as a limitation of the unsigned 1.x (section 3.4.6).
#[test]
fn the_setup_programs_texts_are_1_2_0s() {
    let iss = text("crossfx.iss");
    let texts: Vec<&str> = iss
        .lines()
        .filter(|line| line.starts_with("english.") || line.starts_with("russian."))
        .collect();
    for line in &texts {
        assert!(
            !line.to_lowercase().contains("own effect"),
            "a 1.2.0 text speaks of an own effect: {line}"
        );
    }
    let run = &iss[iss.find("\n[Run]").expect("[Run]")..];
    let run = &run[..run.find("\n[Code]").expect("[Code] after [Run]")];
    assert!(
        !run.contains("crossfx-driver-setup"),
        "a [Run] row runs the driver helper"
    );
    assert!(
        !run.contains("crossfx-apo-setup"),
        "a [Run] row runs the APO helper"
    );
    assert!(texts.contains(
        &"english.FxvadCable=CrossFX then uses a virtual cable: Settings > Experimental > Audio output."
    ));
    assert!(
        texts
            .iter()
            .any(|line| line.starts_with("english.FxvadSmartAppControl=")
                && line.ends_with("a known limitation of the unsigned CrossFX 1.x.")),
        "the Smart App Control sentence is not 1.x's"
    );
    for wanted in [
        "english.ApoInstalling=Installing CrossFX's audio effect (APO)...",
        "russian.ApoInstalling=",
        "english.ApoRemoving=Removing CrossFX's audio effect (APO)...",
        "russian.ApoRemoving=",
        "english.ApoNotRemoved=CrossFX's effect could not be removed from Windows' audio; run CrossFX's setup again and uninstall, or see the README.",
        "russian.ApoNotRemoved=",
    ] {
        assert!(
            texts.iter().any(|line| line.starts_with(wanted)),
            "crossfx.iss lacks {wanted}"
        );
    }
    // Both languages say every text.
    let names = |lang: &str| -> Vec<String> {
        texts
            .iter()
            .filter_map(|line| line.strip_prefix(lang))
            .filter_map(|rest| rest.split_once('=').map(|(name, _)| name.to_owned()))
            .collect()
    };
    assert_eq!(names("english."), names("russian."));
}

/// 1.2.0's APO in both installers and the custom-action DLL (R4-D43, R4-D41; T-A13): the files
/// are staged for both x64 installers and never in the stage/.zip; the Inno step registers with
/// `--from-installer --driver-outcome=... --record-id=...` right after the driver step and
/// unhooks with `--restart-audio` first on uninstall, removing its files only after a finished
/// unhook (exit 0/2), a mapped DLL under another name at the next restart, and leaving them
/// loadable with a pending message on exit 3; the .msi has the matching permanent x64-only
/// components,
/// ApoRunInit/ApoRegister/ApoRegisterRollback/ApoUnhook/ApoRestartCheck actions (no immediate
/// ApoOutcomeInit:
/// deferred ApoRegister passes `--run-start=[APORUNSTART]` and the helper reads the deferred
/// driver step's outcome at execution time, or `--driver-outcome=not_run` without the driver),
/// runs deferred ApoRegister after FxvadOutcomeEnsure, has the same ARM64 exclusion,
/// WixQuietExec commands for register and rollback, and no `--dll`; no installer script names
/// `--dll`.
#[test]
fn the_installers_carry_the_apo_files_and_actions() {
    use crossfx_core::apo;
    let iss = text("crossfx.iss");
    let wxs = text("crossfx.wxs");
    let actions = fs::read_to_string(repo().join("crates/crossfx-msi-actions/src/msi.rs"))
        .expect("the custom action DLL's source");
    for wanted in [
        "#ifndef ApoDllFile",
        "#ifndef ApoHelperFile",
        "Source: \"{#ApoHelperFile}\"; DestDir: \"{app}\"; DestName: \"crossfx-apo-setup.exe\"; Check: ApoFilesWanted; Flags: ignoreversion uninsneveruninstall",
        "Source: \"{#ApoDllFile}\"; DestDir: \"{app}\"; DestName: \"crossfx_apo.dll.new\"; Check: ApoFilesWanted; Flags: ignoreversion uninsneveruninstall",
        "function ApoFilesWanted: Boolean;",
        "Result := not IsArm64;",
        "procedure ApoInstallStep;",
        "Params := 'register --from-installer --driver-outcome=' + DriverStepOutcomeArg +",
        "' --record-id=' + RunId;",
        "procedure ApoUninstallStep;",
        "RunApoHelper('unhook --restart-audio', Code, Lines)",
        "if Code = 3 then",
        "ApoUninstallNote := CustomMessage('ApoPendingFinish');",
        "english.ApoPendingFinish=",
        "russian.ApoPendingFinish=",
        "RemoveApoFile(ExpandConstant('{app}\\crossfx_apo.dll'));",
        "RemoveApoFile(ExpandConstant('{app}\\crossfx_apo.dll.new'));",
        "RemoveApoFile(ExpandConstant('{app}\\crossfx_apo.dll.old'));",
        "RemoveApoFile(ExpandConstant('{app}\\crossfx_apo.dll.old.prev'));",
        "RemoveApoFile(ExpandConstant('{app}\\crossfx-apo-setup.exe'));",
    ] {
        assert!(iss.contains(wanted), "crossfx.iss lacks {wanted}");
    }
    // Both uninstallers ask for a restart by one rule: the helper left the removal pending,
    // whatever its exit code, or a file in use waits for its removal.
    assert!(routine(&iss, "procedure ApoUninstallStep;").contains(
        "if RegQueryDWordValue(HKLM64, CrossFxKey + '\\EngineState', 'PendingRemoval', Pending) and\n    (Pending = 1) then\n    UninstallRestart := True;"
    ));
    assert_eq!(apo::APO_STATE_KEY, r"SOFTWARE\CrossFX\EngineState");
    assert!(routine(&iss, "procedure RemoveApoFile(").contains("UninstallRestart := True;"));
    assert!(actions.contains("if restart_for_the_apo(pending, set_aside) {"));
    // A file in use is renamed before its removal at the next Windows start is queued: queued
    // under its own name it would take the file of a CrossFX installed again before that start.
    let remove_file = routine(&iss, "procedure RemoveApoFile(");
    let rename = remove_file
        .find("if not RenameFile(Path, Aside) then")
        .expect("the rename");
    let queue = remove_file
        .find("RestartReplace(Aside, '');")
        .expect("the queued removal");
    assert!(rename < queue);
    assert!(remove_file[rename..queue].contains("Exit;"));
    assert!(!iss.contains("RestartReplace(Path"));
    // Exit 3 (pending removal) never removes the helper or DLL; only 0/2 do (SEC-A2).
    let uninstall_routine = routine(&iss, "procedure ApoUninstallStep;");
    assert!(uninstall_routine.contains("Success := (Code = 0) or (Code = 2);"));
    let code3 = uninstall_routine
        .find("if Code = 3 then")
        .expect("pending branch");
    let files = uninstall_routine
        .find("RemoveApoFile(ExpandConstant('{app}\\crossfx_apo.dll'));")
        .expect("file removal");
    assert!(code3 < files);
    assert!(uninstall_routine[..files].contains("ApoPendingFinish"));
    assert!(uninstall_routine[..files].contains("UninstallRestart := True;"));
    assert!(
        iss.contains("else\n    Result := 'not_run';\n#endif")
            || iss.contains("Result := 'not_run';"),
        "DriverStepOutcomeArg has no not_run"
    );
    let step = &iss[iss.find("    usUninstall:").expect("usUninstall")..];
    let step = &step[..step.find("    usPostUninstall:").expect("usPostUninstall")];
    let at = |call: &str| {
        step.find(call)
            .unwrap_or_else(|| panic!("usUninstall has no {call}"))
    };
    assert!(
        at("CloseRunningProgram;") < at("ApoUninstallStep;"),
        "the APO unhook runs before CrossFX is closed"
    );
    assert!(
        at("ApoUninstallStep;") < at("DriverUninstallStep;"),
        "the APO unhook runs after the driver's remove"
    );
    let post = &iss[iss
        .find("if CurStep = ssPostInstall then")
        .expect("ssPostInstall")..];
    let driver = post.find("DriverStep;").expect("DriverStep");
    let apo = post.find("ApoInstallStep;").expect("ApoInstallStep");
    assert!(driver < apo, "the APO step runs before the driver step");
    assert!(
        iss.matches("ApoInstallStep;").count() == 2,
        "ApoInstallStep declared once, called once"
    );

    // The .msi.
    for wanted in [
        "ApoDllFile",
        "ApoHelperFile",
        "Component Id=\"ApoHelper\"",
        "Component Id=\"ApoDll\"",
        "Permanent=\"yes\"",
        "Name=\"crossfx-apo-setup.exe\"",
        "Name=\"crossfx_apo.dll.new\"",
        "WIX_NATIVE_MACHINE &lt;&gt; 43620",
        "DllEntry=\"ApoRunInit\"",
        "DllEntry=\"ApoUnhook\"",
        "register --from-installer --run-start=[APORUNSTART] --record-id [APORUNID][ApoSwitch]",
        "register --from-installer --driver-outcome=not_run --record-id [APORUNID][ApoSwitch]",
        "unhook --record-id [APORUNID]",
        "unhook --restart-audio",
    ] {
        assert!(wxs.contains(wanted), "crossfx.wxs lacks {wanted}");
    }
    assert!(!wxs.contains("ApoOutcomeInit"));
    assert!(!wxs.contains("APODRIVEROUTCOME"));
    // The APO components/actions, FxvadDeclineNote's client-Windows condition (1.2.0), and the
    // three driver package components (1.2.1: never installed on ARM64); ApoRemove's two (1.3.0).
    assert_eq!(wxs.matches("WIX_NATIVE_MACHINE &lt;&gt; 43620").count(), 21);
    // A pending removal asks for a restart in an immediate action after InstallFinalize: a
    // deferred one (ApoUnhook) may not set a run mode.
    let restart = tags(&wxs, "Custom")
        .into_iter()
        .find(|tag| attribute(tag, "Action") == Some("ApoRestartCheck"))
        .expect("ApoRestartCheck sequence entry");
    assert_eq!(attribute(restart, "After"), Some("InstallFinalize"));
    assert_eq!(
        attribute(restart, "Condition"),
        Some(
            "((REMOVE~=&quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE) OR ApoStep = &quot;remove&quot;) AND WIX_NATIVE_MACHINE &lt;&gt; 43620"
        )
    );
    let unhook_code = &actions[actions
        .find("pub extern \"system\" fn ApoUnhook(")
        .expect("ApoUnhook")..];
    let unhook_code = &unhook_code[..unhook_code.find("\n}\n").expect("its end")];
    assert!(!unhook_code.contains("MsiSetMode"));
    // The deferred ApoRegister runs after the deferred FxvadOutcomeEnsure in the execution script,
    // not only after a SetProperty (SEC-A1); its SetProperty is before the action.
    let deferred_register = tags(&wxs, "Custom")
        .into_iter()
        .find(|tag| attribute(tag, "Action") == Some("ApoRegister"))
        .expect("ApoRegister sequence entry");
    assert_eq!(
        attribute(deferred_register, "After"),
        Some("FxvadOutcomeEnsure")
    );
    assert_eq!(
        attribute(deferred_register, "Condition"),
        Some(
            "ApoStep = &quot;register&quot; AND NOT REMOVE~=&quot;ALL&quot; AND WIX_NATIVE_MACHINE &lt;&gt; 43620"
        )
    );
    let set_registers: Vec<&str> = tags(&wxs, "SetProperty")
        .into_iter()
        .filter(|tag| attribute(tag, "Action") == Some("SetApoRegister"))
        .collect();
    assert_eq!(set_registers.len(), 2, "driver and non-driver forms");
    for tag in &set_registers {
        assert_eq!(attribute(tag, "Before"), Some("ApoRegister"));
    }
    assert_eq!(
        attribute(set_registers[0], "Value"),
        Some(
            "&quot;[INSTALLFOLDER]crossfx-apo-setup.exe&quot; register --from-installer --run-start=[APORUNSTART] --record-id [APORUNID][ApoSwitch]"
        )
    );
    assert_eq!(
        attribute(set_registers[1], "Value"),
        Some(
            "&quot;[INSTALLFOLDER]crossfx-apo-setup.exe&quot; register --from-installer --driver-outcome=not_run --record-id [APORUNID][ApoSwitch]"
        )
    );
    let apo_helper = tag_with(&wxs, "Component", "Id", "ApoHelper");
    assert_eq!(attribute(apo_helper, "Permanent"), Some("yes"));
    assert_eq!(
        attribute(apo_helper, "Condition"),
        Some("WIX_NATIVE_MACHINE &lt;&gt; 43620")
    );
    let apo_dll = tag_with(&wxs, "Component", "Id", "ApoDll");
    assert_eq!(attribute(apo_dll, "Permanent"), Some("yes"));
    for tag in &set_registers {
        assert_eq!(
            attribute(tag, "Condition"),
            Some(
                "ApoStep = &quot;register&quot; AND NOT REMOVE~=&quot;ALL&quot; AND WIX_NATIVE_MACHINE &lt;&gt; 43620 AND APORUNID"
            )
        );
    }
    let rollback_cmd = tags(&wxs, "SetProperty")
        .into_iter()
        .find(|tag| attribute(tag, "Action") == Some("SetApoRegisterRollback"))
        .expect("SetApoRegisterRollback");
    assert_eq!(
        attribute(rollback_cmd, "Value"),
        Some("&quot;[INSTALLFOLDER]crossfx-apo-setup.exe&quot; unhook --record-id [APORUNID]")
    );
    let unhook_cmd = tags(&wxs, "SetProperty")
        .into_iter()
        .find(|tag| attribute(tag, "Id") == Some("ApoUnhook"))
        .expect("ApoUnhook SetProperty");
    assert_eq!(
        attribute(unhook_cmd, "Value"),
        Some("&quot;[INSTALLFOLDER]crossfx-apo-setup.exe&quot; unhook --restart-audio")
    );
    for (id, execute, impersonate) in [
        ("ApoCommandLine", "immediate", None),
        ("ApoOffer", "immediate", None),
        ("ApoAnswer", "immediate", None),
        ("ApoDecide", "immediate", None),
        ("ApoRemove", "deferred", Some("no")),
        ("ApoRunInit", "immediate", None),
        ("ApoRestartCheck", "immediate", None),
        ("ApoRegister", "deferred", Some("no")),
        ("ApoRegisterRollback", "rollback", Some("no")),
        ("ApoUnhook", "deferred", Some("no")),
    ] {
        let action = tag_with(&wxs, "CustomAction", "Id", id);
        assert_eq!(attribute(action, "Execute"), Some(execute), "{id}");
        assert_eq!(attribute(action, "Return"), Some("ignore"), "{id}");
        assert_eq!(attribute(action, "Impersonate"), impersonate, "{id}");
    }
    let binary = tag_with(&wxs, "Binary", "Id", "CrossFxMsiActions");
    assert_eq!(
        attribute(binary, "SourceFile"),
        Some("$(var.MsiActionsFile)")
    );
    for id in ["ApoRegister", "ApoRegisterRollback", "ApoUnhook"] {
        let action = tag_with(&wxs, "CustomAction", "Id", id);
        assert_eq!(attribute(action, "Return"), Some("ignore"), "{id}");
    }
    assert!(
        !wxs.contains("--dll") && !iss.contains("--dll"),
        "an installer script names --dll"
    );
    assert!(wxs.contains(
        "DllEntry=\"WixQuietExec\" Execute=\"deferred\" Impersonate=\"no\" Return=\"ignore\" />"
    ));
    assert!(actions.contains("ApoRunInit"));
    assert!(!actions.contains("ApoOutcomeInit"));
    assert!(actions.contains("APO_EXIT_PENDING_REMOVAL"));
    assert!(actions.contains("removal finishes after Windows restart"));
    assert!(actions.contains("ApoUnhook"));
    assert!(actions.contains("MOVEFILE_DELAY_UNTIL_REBOOT"));
    assert!(actions.contains(apo::APO_DLL_NAME));
    assert!(actions.contains(apo::APO_SETUP_EXE));
    // The stage and the .zip carry neither APO file (T-B4/T-B7).
    let build = text("build-windows.ps1");
    assert!(build.contains("Assert-NoApoFiles 'the stage' $stagedRelative"));
    assert!(!build.contains("T-B7   no APO in any build"));
}

/// The body of the Pascal routine `<head>` in `crossfx.iss`, up to its `end;` at the margin.
fn routine<'a>(iss: &'a str, head: &str) -> &'a str {
    let start = iss
        .find(head)
        .unwrap_or_else(|| panic!("crossfx.iss has no {head}"));
    let body = &iss[start..];
    &body[..body.find("\nend;").expect("the routine's end")]
}

/// The setup program's driver step as fix round 1 of wave 3a left it: the plan's elevated
/// fallback runs only a copy extracted again, held against writes, with the packed helper's
/// SHA-256, and only where the run as the original user could not start or write its output (pa1);
/// CrossFX's device found by the plan, a tagged one without a record too, gets "install
/// --owned-only" and its package files (pa2); "nothing of CrossFX's" is not "up to date" (pa3); a
/// task switch on the command line stands (pa6); an earlier outcome is not left to stand for a
/// helper that does not start (pa7); Smart App Control under its Russian name (pa4).
#[test]
fn the_setup_programs_driver_step_holds() {
    let iss = text("crossfx.iss");
    assert!(iss.contains("#define HelperSha256 GetSHA256OfFile(HelperFile)"));
    assert!(iss.contains("  HelperSha256 = '{#HelperSha256}';"));
    assert!(iss.contains("#define ApoHelperSha256 GetSHA256OfFile(ApoHelperFile)"));
    assert!(iss.contains("  ApoHelperSha256 = '{#ApoHelperSha256}';"));
    let elevated = routine(&iss, "function RunPlanElevated(");
    for wanted in [
        "DeleteFile(Helper);",
        "ExtractTemporaryFile(Exe);",
        "TFileStream.Create(Helper, fmOpenRead or fmShareDenyWrite);",
        "Hash := GetSHA256OfStream(Stream);",
        "if CompareText(Hash, Sha256) <> 0 then",
        "ExecAndCaptureOutput(Helper, Params, ExpandConstant('{tmp}')",
        "Stream.Free;",
    ] {
        assert!(elevated.contains(wanted), "RunPlanElevated lacks {wanted}");
    }
    assert_eq!(
        iss.matches("ExecAndCaptureOutput(Helper, Params, ExpandConstant('{tmp}')")
            .count(),
        1,
        "the plan runs elevated outside RunPlanElevated"
    );
    let plan = routine(&iss, "function RunPlan(");
    assert!(plan.contains("if Started and FileExists(OutFile) then"));
    assert!(plan.contains("Result := RunPlanElevated(Exe, Sha256, Who, Params, Code, Lines);"));
    let owned = routine(&iss, "function OwnedOnlyWanted: Boolean;");
    assert!(owned.contains(
        "(PlanRan and ((PlanCode = 2) or (PlanCode = 7) or (PlanCode = 8) or (PlanCode = 30)))"
    ));
    assert!(owned.contains("CrossFxRecordExists"));
    let files = routine(&iss, "function DriverPackageWanted: Boolean;");
    assert!(files.contains("Result := not IsArm64;"));
    assert!(!iss.contains("DriverFilesWanted"));
    let step = routine(&iss, "procedure DriverStep;");
    assert!(step.contains("else if OwnedOnlyWanted then"));
    // R2: a helper that left no outcome for its run (never started, or refused before its place
    // check) is recorded as the helper's own "failed, nothing left" by the setup program, after
    // the run, so that entry 3 shows install_failed.
    {
        use crossfx_core::fxvad;
        let record = routine(&iss, "procedure RecordFailureIfUnrecorded;");
        let exists = record
            .find(&format!(
                "if RegValueExists(HKLM64, CrossFxKey, '{}') then\n    Exit;",
                fxvad::FXVAD_OUTCOME
            ))
            .expect("RecordFailureIfUnrecorded looks for the helper's own outcome first");
        let write = record
            .find(&format!(
                "RegWriteDWordValue(HKLM64, CrossFxKey, '{}', {})",
                fxvad::FXVAD_OUTCOME,
                fxvad::OUTCOME_INSTALLER_FAILED
            ))
            .expect("RecordFailureIfUnrecorded records the helper's failed code");
        assert!(exists < write);
        let run = step.find("RunHelper(Params").expect("RunHelper");
        assert!(
            run < step
                .find("RecordFailureIfUnrecorded;")
                .expect("the record step")
        );
        assert!(
            !record.contains("FxvadOutcomeTime"),
            "Inno cannot write a QWORD"
        );
    }
    let forget = step
        .find("RegDeleteValue(HKLM64, CrossFxKey, 'FxvadOutcome');")
        .expect("DriverStep forgets the earlier outcome");
    assert!(step.contains("RegDeleteValue(HKLM64, CrossFxKey, 'FxvadOutcomeTime');"));
    assert!(forget < step.find("RunHelper(Params").expect("RunHelper"));
    // The helper's word for row 11 (crossfx_driver_setup::json::SETUP_ACTION_NONE).
    let outcome = routine(&iss, "function DriverOutcome: String;");
    assert!(outcome.contains("(PlanValue(DriverLines, 'action', 'any') = 'none')"));
    // The task is ticked unless an earlier setup was told otherwise, and what the command line says
    // of it stands.
    assert!(iss.contains(
        "\"{cm:FxvadTask}\"; GroupDescription: \"{cm:FxvadGroup}\"; Check: DriverOffered\n"
    ));
    let default = routine(&iss, "procedure SetTaskDefaults;");
    assert!(default.contains(
        "  if DriverOffered and ((EarlierDriver = 'no') or DriverDeclined) and (TaskSwitch('fxvad') = -1) then\n"
    ));
    assert!(!default.contains("WizardSelectTasks('fxvad')"));
    // The silent opt-in is the driver's own name on the command line and nothing else.
    assert!(
        routine(&iss, "function SilentAsksDriver: Boolean;")
            .contains("Result := TaskSwitch('fxvad') = 1;")
    );
    // The silent install that does not ask for the driver still runs the read-only plan.
    let decide = routine(&iss, "procedure DecidePlan;");
    let plan_at = decide
        .find("RunPlan('crossfx-driver-setup.exe', HelperSha256, 'driver', 'plan --summary', Code, Lines)")
        .expect("RunPlan");
    assert!(
        decide
            .find("if not Asked then\n    Exit;")
            .expect("not asked")
            > plan_at
    );
    for line in iss.lines().filter(|line| line.starts_with("russian.")) {
        if line.contains("Smart App Control") {
            assert!(
                line.contains("Интеллектуальное управление приложениями (Smart App Control)"),
                "{line}"
            );
        }
        assert!(!line.contains("подписан через Microsoft"), "{line}");
    }
}

/// The setup program's own choices (the owner, 2026-12-07), in every setup program, with the
/// driver or without it: the Start menu shortcut ticked, the desktop shortcut and the automatic
/// start not; the shortcuts per machine; the automatic start written by the program itself, as the
/// user who started the setup; and no task taken over from the installation before, so that an
/// upgrade neither drops the Start menu shortcut nor repeats an automatic start switched off since.
#[test]
fn the_setup_programs_own_choices_only_ever_add() {
    let iss = text("crossfx.iss");
    let common = outside_fxvad(&iss);
    let row = |section: &str, start: &str| -> String {
        let body = &common[common.find(&format!("\n{section}\n")).expect(section) + 1..];
        let body = &body[..body[1..].find("\n[").map_or(body.len(), |at| at + 1)];
        let rows: Vec<&str> = body
            .lines()
            .filter(|line| line.starts_with(start))
            .collect();
        let [row] = rows.as_slice() else {
            panic!("{section} has {} rows {start}", rows.len());
        };
        (*row).to_owned()
    };
    assert!(common.contains("\nUsePreviousTasks=no\n"));
    for (task, text, flags) in [
        ("startmenuicon", "StartMenuTask", ""),
        ("desktopicon", "DesktopTask", "; Flags: unchecked"),
        ("autostart", "AutostartTask", "; Flags: unchecked"),
    ] {
        assert_eq!(
            row("[Tasks]", &format!("Name: \"{task}\";")),
            format!(
                "Name: \"{task}\"; Description: \"{{cm:{text}}}\"; GroupDescription: \
                 \"{{code:ShortcutsGroup}}\"{flags}"
            )
        );
    }
    let menu = row("[Icons]", "Name: \"{autoprograms}\\{#AppName}\";");
    assert!(
        menu.ends_with("; Tasks: startmenuicon; Check: StartMenuWanted"),
        "{menu}"
    );
    let desktop = row("[Icons]", "Name: \"{autodesktop}\\{#AppName}\";");
    assert!(desktop.ends_with("; Tasks: desktopicon"), "{desktop}");
    // {auto...} is the machine's folder only in an administrative install.
    assert!(common.contains("\nPrivilegesRequired=admin\n"));
    assert!(!common.contains("PrivilegesRequiredOverridesAllowed"));

    // The program's own option, which does nothing else, as the original user; and the setup itself
    // writes no Run value, which crossfx.iss names only to delete it at an uninstall.
    let option = "--launch-on-startup";
    assert!(
        iss.contains(&format!(
            "Filename: \"{{app}}\\{{#AppExeName}}\"; Parameters: \"{option}\"; Flags: \
             runasoriginaluser; Tasks: autostart\n"
        )),
        "no [Run] row starts crossfx.exe {option} as the original user for the task autostart"
    );
    {
        use clap::Parser as _;
        let cli = crossfx_app::cli::Cli::try_parse_from([BINARY, option]).expect(option);
        assert_eq!(cli.launch_on_startup, Some(true));
    }
    let run_values: Vec<&str> = iss
        .lines()
        .filter(|line| !line.trim_start().starts_with([';', '/']))
        .filter(|line| line.contains("CurrentVersion\\Run"))
        .collect();
    let [only] = run_values.as_slice() else {
        panic!("crossfx.iss names the Run key in {run_values:#?}");
    };
    assert!(only.contains("RegDeleteValue(HKEY_CURRENT_USER"), "{only}");

    // A declined Start menu shortcut is remembered by the script, from before Setup replaces the
    // key it is kept in; nothing is known of 1.0, so over it the shortcut is made.
    let wizard = routine(&iss, "procedure InitializeWizard;");
    assert!(wizard.contains("EarlierStartMenu := GetPreviousData('StartMenuTask', '');"));
    assert!(wizard.contains("EarlierDriver := GetPreviousData('FxvadTask', '');"));
    assert_eq!(iss.matches(":= GetPreviousData(").count(), 2);
    assert!(
        routine(&iss, "function StartMenuDeclined: Boolean;")
            .contains("(EarlierStartMenu = 'no') and (TaskSwitch('startmenuicon') = -1)")
    );
    assert!(!iss.contains("WizardSelectTasks('desktopicon"));
    assert!(!iss.contains("WizardSelectTasks('autostart"));

    // The smoke test installs with the two names and sees an upgrade leave them alone.
    let smoke = text("smoke-test.ps1");
    assert!(smoke.contains("/MERGETASKS=`\"desktopicon,autostart`\""));
    for wanted in [
        "Assert-Extras 'the .msi' $false $false",
        "Assert-Extras 'a silent install' $false $false",
        "Assert-Extras 'the upgrade after it' $true $true",
        "Assert-Extras 'the upgrade after the automatic start was switched off' $true $false",
    ] {
        assert!(smoke.contains(wanted), "smoke-test.ps1 lacks {wanted}");
    }
    // The .msi stays as it was: the Start menu shortcut and no other.
    let wxs = text("crossfx.wxs");
    assert_eq!(tags(&wxs, "Shortcut").len(), 1);
    assert!(!wxs.contains("DesktopFolder"));
    assert!(!wxs.contains(option));
}

/// Every label the setup program fills once the wizard is up is made as high as its text: a label
/// keeps the height of the text it was created with (the page that says why the driver is not
/// offered showed only the first line of its reason; the check of 2026-12-07).
#[test]
fn the_labels_filled_at_run_time_get_the_height_of_their_text() {
    let iss = text("crossfx.iss");
    let mut filled = 0;
    let lines: Vec<&str> = iss.lines().map(str::trim).collect();
    for (at, line) in lines.iter().enumerate() {
        let Some((label, _)) = line.split_once(".Caption := ") else {
            continue;
        };
        // The progress pages' one-line status, which Setup itself rewrites as it goes.
        if label.ends_with("StatusLabel") {
            continue;
        }
        filled += 1;
        assert!(
            lines[at + 1].ends_with(&format!("{label}.AdjustHeight;")),
            "{label} is filled at line {} and its height is not adjusted",
            at + 1
        );
    }
    assert_eq!(filled, 3, "the reason, the tasks' text and the last page");
}

/// The CI-only legs (T-C3, T-C4) look for what crossfx-core names and run only on a throw-away
/// GitHub-hosted runner.
#[test]
fn the_driver_legs_look_for_crossfx_cores_names_and_run_only_on_a_hosted_runner() {
    use crossfx_core::fxvad;
    let legs = text("driver-legs.ps1");
    assert_eq!(assigned(&legs, "hardwareId"), fxvad::HARDWARE_ID);
    assert_eq!(
        assigned(&legs, "fxsoundUpgradeCode"),
        fxvad::FXSOUND_UPGRADE_CODE
    );
    assert_eq!(assigned(&legs, "recordKey"), fxvad::RECORD_KEY);
    assert_eq!(assigned(&legs, "crossFxKey"), fxvad::INSTALL_KEY);
    assert_eq!(assigned(&legs, "product"), PRODUCT);
    assert!(legs.contains(
        "if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {"
    ));
    assert!(legs.contains("/MERGETASKS=`\"fxvad`\""));
    // The silent install of the CI-only build without the switch, which proves the opt-in.
    assert!(legs.contains("Test-SilentWithoutSwitch $CiServerSetup 'T-C3-ci-server'"));
    // T-C4 proves the plan's unelevated path (pa5): crossfx.iss's own log line.
    let iss = text("crossfx.iss");
    assert!(
        legs.contains("$text.Contains('The driver plan ran as the original user: exit code 0')")
    );
    assert!(iss.contains(
        "Log('The ' + Who + ' plan ran as the original user: exit code ' + IntToStr(Code));"
    ));
    assert!(legs.contains("-not $text.Contains('The driver plan ran elevated')"));
    assert!(iss.contains("Log('The ' + Who + ' plan ran elevated: exit code ' + IntToStr(Code));"));
    // The .msi's legs (W3m): T-C2 without ADDLOCAL, T-C4m and T-C10m with ADDLOCAL=ALL, T-C4r
    // with the CI-only build's failing action, whose property the package names.
    assert!(legs.contains(
        "[ValidateSet('T-C0', 'T-C2', 'T-C3', 'T-C4', 'T-C4m', 'T-C4r', 'T-C5', 'T-C6', 'T-C10m', 'T-C13', 'T-C14', 'T-C15')]"
    ));
    // The CI-only helper's legs (wave 5, v2-1): T-C0's probe picks the branch from the helper's
    // line, T-C5 walks the crash points the helper has (ci::FaultPoint), T-C6 uses the tool.
    assert!(legs.contains("$probe = Invoke-HelperLines 'install --ci-probe'"));
    assert!(legs.contains("$result = Get-ProbeBranch $probe.Lines $probe.Code"));
    assert!(legs.contains("foreach ($point in $CiFaultPoints) {"));
    assert!(legs.contains("Invoke-HelperLines \"install --ci-fault-after $point\""));
    // In branch none a fault fires only before T-C0's refusal point (fix round 1 of wave 5, pa1).
    assert!(legs.contains("if (-not (Test-FaultFires $RefusedAt $point)) {"));
    assert!(legs.contains("$RefusedAt = $result.Refused"));
    assert!(legs.contains("-Value \"refused=$($result.Refused)\""));
    assert!(legs.contains("Invoke-ForeignTool \"create `\"$recordFile`\"\""));
    assert!(legs.contains(". (Join-Path $PSScriptRoot 'payload-checks.ps1')"));
    // T-C13 (fix round 1 of wave 3b, pb1): both installers over a running CrossFX, Restart
    // Manager's list logged, no restart asked, nothing left; T-C14: the published helper beside
    // the decoys, a control that shows a load would be seen.
    assert!(legs.contains("Assert ($text.Contains('Need to restart Windows? No'))"));
    assert!(legs.contains("REINSTALL=ALL REINSTALLMODE=amus"));
    assert!(legs.contains("return [CrossFxLegs.Rm]::List($file)"));
    assert!(legs.contains(
        "$decoyNames = @('newdev.dll', 'cfgmgr32.dll', 'msi.dll', 'bcryptprimitives.dll')"
    ));
    assert!(legs.contains("Assert (Test-Path -LiteralPath \"$control.loaded\" -PathType Leaf)"));
    // T-C15's long CLI call is --watch alone: `--status --watch` answers --status once and ends
    // (cli.rs, `commands`), which the leg would take for a crash (CI run 47729926541).
    assert!(
        legs.contains("$watch = Start-Process -FilePath $exe -ArgumentList '--watch' -PassThru")
    );
    assert!(!legs.contains("'--status', '--watch'"));
    let decoy = text("decoy-dll.rs");
    assert!(decoy.contains("pub unsafe extern \"system\" fn DllMain("));
    assert!(decoy.contains("b'.' as u16,"));
    assert!(legs.contains("$code = Install-Msi $PublishedMsi '' $log"));
    assert!(legs.contains("Install-Msi $CiServerMsi 'ADDLOCAL=ALL' $log"));
    // The old version's FxvadRemove is looked for as an op that ran (pb4), never as a "Skipping
    // action" line, which the new version's own sequence logs too.
    assert!(!legs.contains("Skipping action: FxvadRemove"));
    assert_eq!(
        legs.matches("Assert (-not (Test-ActionRan $upgradeText 'FxvadRemove'))")
            .count(),
        2
    );
    // T-C4r proves the rollback ran by the helper's own rollback lines (pb5).
    let engine = fs::read_to_string(repo().join("crates/crossfx-driver-setup/src/engine.rs"))
        .expect("the helper's engine");
    assert!(legs.contains("$text.Contains('no record: nothing of that run to undo')"));
    assert!(engine.contains("run.say(\"no record: nothing of that run to undo\");"));
    assert!(legs.contains("$text.Contains(\"rollback of the run $runId\")"));
    assert!(engine.contains("run.say(format!(\"rollback of the run {id}\"));"));
    // T-C4m runs the maintenance branches (pb6, pb8): a maintenance run, a repair, and Modify
    // removing the driver feature.
    assert!(legs.contains("@('repair', 'REINSTALL=ALL REINSTALLMODE=omus')"));
    assert!(legs.contains("Install-Msi $CiServerMsi 'REMOVE=FxvadDriver' $modifyLog"));
    assert!(legs.contains("'ADDLOCAL=ALL CROSSFXCIFAILAFTERDRIVER=1'"));
    let wxs = text("crossfx.wxs");
    let fail = tags(&wxs, "Custom")
        .into_iter()
        .find(|tag| attribute(tag, "Action") == Some("CiFailAfterFxvadInstall"))
        .expect("the CI-only failing action");
    // After the outcome action, which is itself after FxvadInstall: two actions "After" the same
    // one would leave their order to WiX.
    assert_eq!(attribute(fail, "After"), Some("FxvadOutcomeEnsure"));
    assert_eq!(
        attribute(fail, "Condition"),
        Some("CROSSFXCIFAILAFTERDRIVER = 1 AND &amp;FxvadDriver=3")
    );
    assert!(
        !outside_wix_fxvad(&wxs).contains("CiFailAfterFxvadInstall"),
        "the failing action outside the driver-bearing form"
    );
    let ci_only = wxs
        .split("<?ifdef CiServerDriverTest?>")
        .skip(1)
        .any(|rest| {
            rest.split("<?endif?>")
                .next()
                .is_some_and(|block| block.contains("<CustomAction Id=\"CiFailAfterFxvadInstall\""))
        });
    assert!(ci_only, "the failing action is only in CI's server build");
}

/// `crossfx.iss` without the lines between `#ifdef CiServerDriverTest` and its `#endif`: what a
/// published setup program compiles (`#ifndef CiServerDriverTest` blocks are the published
/// form's, and stay).
fn outside_ci_only_iss(iss: &str) -> String {
    let mut inside = false;
    let mut kept = String::new();
    for line in iss.lines() {
        let directive = line.trim();
        if directive == "#ifdef CiServerDriverTest" {
            inside = true;
            continue;
        }
        if inside && directive == "#endif" {
            inside = false;
            continue;
        }
        if !inside {
            kept.push_str(line);
            kept.push('\n');
        }
    }
    kept
}

/// Fix round 2 of wave 3a, R3 and R2: the legs that run the setup's elevated plan fallback, the
/// adoption of a device with only its tag, and a helper that does not start, for the setup program
/// and the `.msi`. Each goes through a switch only the CI-only build has (never uploaded), which no
/// published build carries; every string a leg looks for is one the installer or the helper logs.
#[test]
fn the_legs_run_the_elevated_plan_the_adoption_and_a_helper_that_does_not_start() {
    use crossfx_core::fxvad;
    let iss = text("crossfx.iss");
    let legs = text("driver-legs.ps1");
    let wxs = text("crossfx.wxs");
    let engine = fs::read_to_string(repo().join("crates/crossfx-driver-setup/src/engine.rs"))
        .expect("the helper's engine");
    // The setup program's two switches, only in CI's server build.
    let published = outside_ci_only_iss(&iss);
    for switch in ["CIFORCEELEVATEDPLAN", "CIHELPERNOTSTART"] {
        let param = format!("{{param:{switch}|0}}");
        assert_eq!(iss.matches(&param).count(), 1, "{switch}");
        assert!(!published.contains(&param), "{switch} in a published build");
        assert!(
            legs.contains(&format!("/{switch}=1")),
            "no leg passes /{switch}=1"
        );
    }
    assert!(!published.contains("crossfx-driver-setup-ci-missing.exe"));
    // R3: the plan forced to its elevated fallback, in both CI-only passes of T-C3; the log lines
    // the leg asserts are the ones RunPlan and RunPlanElevated write.
    assert!(legs.contains(
        "Test-SilentWithoutSwitch $CiServerSetup 'T-C3-ci-server-elevated-plan' '/CIFORCEELEVATEDPLAN=1' -ElevatedPlan"
    ));
    for line in [
        "'The ' + Who + ' plan did not start as the original user; running it elevated'",
        "'The ' + Who + ' plan ran elevated: exit code '",
        "is not the one this setup carries",
    ] {
        assert!(iss.contains(line), "crossfx.iss does not log {line}");
    }
    for line in [
        "The driver plan did not start as the original user; running it elevated",
        "The driver plan ran elevated: exit code 0",
        "is not the one this setup carries",
        "The driver plan ran as the original user",
    ] {
        assert!(legs.contains(line), "no leg looks for {line}");
    }
    // R3: the adoption of a tag-only device (pa2): the helper's own "forget", then a silent setup
    // with no task switch, which has to run owned-only and rebuild the record from the tag.
    assert!(legs.contains("Invoke-Helper 'forget'"));
    assert!(legs.contains(
        "$adoptText.Contains('The driver step: crossfx-driver-setup.exe install --owned-only')"
    ));
    assert!(legs.contains("$adoptText.Contains('row 4: the record is rebuilt from')"));
    assert!(engine.contains("\"row 4: the record is rebuilt from {instance}'s tag\""));
    assert!(iss.contains("Params := 'install --owned-only';"));
    // R2: the setup program records the failure itself, and the leg looks for its log line and for
    // the helper's own code.
    assert!(legs.contains(
        "$text.Contains('The helper left no FxvadOutcome for this run: 20 (failed) is recorded')"
    ));
    assert!(iss.contains("Log('The helper left no FxvadOutcome for this run: 20 (failed) is recorded for CrossFX''s first start')"));
    assert!(legs.contains(&format!(
        "(Get-HklmValue $crossFxKey 'FxvadOutcome') -eq {}",
        fxvad::OUTCOME_INSTALLER_FAILED
    )));
    assert!(iss.contains("Log('The driver helper is not there: ' + Helper);"));
    assert!(legs.contains("$text.Contains('The driver helper is not there')"));
    // The .msi: CROSSFXCIHELPERNOTSTART=1 hides the helper right before FxvadInstall, in CI's
    // server build only; FxvadOutcomeEnsure then records the failure, and the leg looks for its
    // log line and for the helper's code.
    let hide = tags(&wxs, "Custom")
        .into_iter()
        .find(|tag| attribute(tag, "Action") == Some("CiHideFxvadHelper"))
        .expect("the CI-only action that hides the helper");
    assert_eq!(attribute(hide, "Before"), Some("FxvadInstall"));
    assert_eq!(
        attribute(hide, "Condition"),
        Some("CROSSFXCIHELPERNOTSTART = 1 AND FXVADRUNSTART")
    );
    let action = tag_with(&wxs, "CustomAction", "Id", "CiHideFxvadHelper");
    assert_eq!(attribute(action, "Execute"), Some("deferred"));
    assert_eq!(attribute(action, "Impersonate"), Some("no"));
    assert!(
        wxs.split("<?ifdef CiServerDriverTest?>")
            .skip(1)
            .any(|rest| rest
                .split("<?endif?>")
                .next()
                .is_some_and(|block| block.contains("<CustomAction Id=\"CiHideFxvadHelper\""))),
        "the hiding action is only in CI's server build"
    );
    assert!(!outside_wix_fxvad(&wxs).contains("CiHideFxvadHelper"));
    assert!(legs.contains("'ADDLOCAL=ALL CROSSFXCIHELPERNOTSTART=1'"));
    // The name the package gives the hidden helper is the one the leg renames back.
    assert!(legs.contains("$hiddenPath = \"$helperPath.ci-hidden\""));
    assert!(wxs.contains("crossfx-driver-setup.exe.ci-hidden"));
    assert!(legs.contains(
        "$text.Contains('FxvadOutcomeEnsure: the helper recorded no outcome for this run')"
    ));
    let actions = fs::read_to_string(repo().join("crates/crossfx-msi-actions/src/msi.rs"))
        .expect("the DLL's source");
    assert!(actions.contains("FxvadOutcomeEnsure: the helper recorded no outcome for this run"));
    assert!(actions.contains("fxvad::OUTCOME_INSTALLER_FAILED"));
}

/// The files CrossFX writes into `%LOCALAPPDATA%\CrossFX` (`Settings::local_dir()`), each with the
/// constant that names it in the code, and what a real uninstall does with it (wave 5,
/// uninstall-local-files): CrossFX's own files go, the files that record the user's choices stay.
const LOCAL_REMOVED: [(&str, &str); 9] = [
    ("notification.png", "crates/crossfx-app/src/win/toast.rs"),
    ("guard-restart.toml", "crates/crossfx-app/src/guard.rs"),
    ("guard.log", "crates/crossfx-app/src/guard.rs"),
    ("guard.old.log", "crates/crossfx-app/src/guard.rs"),
    ("last-panic.txt", "crates/crossfx-app/src/panic_file.rs"),
    (
        "last-panic-guard.txt",
        "crates/crossfx-app/src/panic_file.rs",
    ),
    ("update-check.toml", "crates/crossfx-app/src/updates.rs"),
    ("opra.jsonl", "crates/crossfx-app/src/catalogue.rs"),
    ("opra.toml", "crates/crossfx-app/src/catalogue.rs"),
];
/// What stays: the files that record the user's own choices, and (review C, e15-1)
/// `fxsound-level.toml`: since 1.1.2 its `levelled` table is the only record by which a real device
/// that a run left raised (a power cut, a guard that ended with it) is lowered — by the
/// uninstallers' `crossfx.exe --uninstalling` since 1.1.5, and by the next start where that could
/// not (another account's files, a device unplugged then) — and the user's choice of levelling.
/// Deleted, a reinstall would find no record of such a device and leave it up for good.
const LOCAL_KEPT: [(&str, &str); 5] = [
    ("browser.toml", "crates/crossfx-app/src/browser/secrets.rs"),
    (
        "claimed-defaults.toml",
        "crates/crossfx-audio/src/wasapi/record.rs",
    ),
    (
        "fxvad-defaults-done.toml",
        "crates/crossfx-audio/src/wasapi/first_defaults.rs",
    ),
    // Gone by itself once every name is put back; kept while one is not.
    ("cable-names.toml", "crates/crossfx-core/src/cable_names.rs"),
    (
        "fxsound-level.toml",
        "crates/crossfx-audio/src/wasapi/level.rs",
    ),
];
/// CrossFX's scratch files in the same folder (fix round 1 of wave 5, pa2): a write that is killed
/// between the write and the rename leaves `<name>.toml.tmp` (`with_extension("toml.tmp")`) or
/// `crossfx_core::atomic`'s `.<name>.<pid>.<n>.tmp`; each with the source that makes it and the text
/// that makes it there. Both uninstallers remove them all as `*.tmp`; the smoke test writes these.
const LOCAL_SCRATCH: [(&str, &str, &str); 5] = [
    (
        "guard-restart.toml.tmp",
        "crates/crossfx-app/src/guard.rs",
        "with_extension(\"toml.tmp\")",
    ),
    (
        ".fxsound-level.toml.4242.0.tmp",
        "crates/crossfx-core/src/atomic.rs",
        "\".{stem}.{}.{}.tmp\"",
    ),
    (
        "claimed-defaults.toml.tmp",
        "crates/crossfx-audio/src/wasapi/record.rs",
        "with_extension(\"toml.tmp\")",
    ),
    (
        "fxvad-defaults-done.toml.tmp",
        "crates/crossfx-audio/src/wasapi/first_defaults.rs",
        "with_extension(\"toml.tmp\")",
    ),
    (
        ".browser.toml.4242.0.tmp",
        "crates/crossfx-core/src/atomic.rs",
        "\".{stem}.{}.{}.tmp\"",
    ),
];

/// The APO's task: shown by every setup program on every computer, and what it may do there is the
/// helper's word alone (`crossfx-apo-setup offer`; its lines, reasons and `--apo` words are pinned in
/// that crate, `offer.rs` and `cli.rs`), which the script asks in the one way it asks a helper before anything is installed.
#[test]
fn the_setup_programs_apo_task_is_the_helpers_to_offer() {
    let iss = text("crossfx.iss");
    let common = outside_fxvad(&iss);
    assert!(common.contains(
        "\nName: \"apo\"; Description: \"{code:ApoTaskText}\"; GroupDescription: \
         \"{cm:ApoGroup}\"; Flags: unchecked\n"
    ));
    assert!(iss.find("\nName: \"fxvad\";") < iss.find("\nName: \"apo\";"));
    assert!(common.contains(
        "\nSource: \"{#ApoHelperFile}\"; DestName: \"crossfx-apo-setup.exe\"; Flags: dontcopy \
         noencryption\n"
    ));

    // The keys the script reads are the ones the helper writes, about the item of the task's name.
    let ask = routine(&common, "procedure AskOffer(");
    assert!(ask.contains("RunPlan(Exe, Sha256, Who, 'offer', Code, Lines) and (Code = 0)"));
    for key in ["offered", "reason", "installed", "default"] {
        assert!(
            ask.contains(&format!("PlanValue(Lines, Offer.Item + '.{key}', 'any')")),
            "AskOffer does not read {key}"
        );
    }
    assert!(routine(&common, "function ApoTaskText(").contains(
        "Apo.Item := 'apo';\n    AskOffer('crossfx-apo-setup.exe', ApoHelperSha256, 'APO', Apo);"
    ));
    // Every reason has its words, and the script has no condition of its own.
    let reason = routine(&common, "function OfferTaskText(");
    for code in [
        "windows_10",
        "arm64",
        "not_x64",
        "smart_app_control",
        "console_sid_missing",
        "no_device",
    ] {
        assert!(
            reason.contains(&format!("Offer.Reason = '{code}'")),
            "{code}"
        );
    }
    assert!(!iss.contains("22000"));

    // Refused: empty and grey each time the page comes up, whatever ticked it before.
    let show = routine(&common, "procedure ShowOffer(");
    let empty = show
        .find("TasksList.Checked[I] := Ticked and Offer.Offered;")
        .expect("the box");
    let grey = show
        .find("TasksList.ItemEnabled[I] := Offer.Offered;")
        .expect("the item");
    assert!(empty < grey);
    let page = routine(&common, "procedure ShowTasksPage;");
    assert!(page.ends_with("  end;\n  ShowApoTask;"), "{page}");
    assert!(
        routine(&common, "procedure CurPageChanged(")
            .contains("    SetTaskDefaults;\n    if not WizardSilent then\n      ShowTasksPage;\n")
    );

    // The choice goes to the helper in its own words, and nothing where nothing was said.
    let choice = routine(&common, "function ApoChoice: String;");
    for word in ["on", "off", "keep"] {
        assert!(choice.contains(&format!("' --apo={word}'")), "{word}");
    }
    assert!(choice.contains("begin\n  Result := '';\n  if WizardSilent then"));
    assert!(choice.contains("else if not Apo.Offered then\n    Result := ' --apo=keep'"));
    assert!(
        routine(&common, "procedure ApoInstallStep;").contains("Params := Params + ApoChoice;")
    );
    assert!(
        iss.contains("The effect for a microphone is turned on separately, in CrossFX's Settings."),
        "the task does not say that the microphone effect is Settings' own"
    );
    // What follows that sentence names the effect it means: "it" would be the microphone's.
    for named in [
        "\nenglish.ApoStays=The audio effect is installed already;",
        "\nrussian.ApoStays=Звуковой эффект уже установлен;",
        "the setup installs the audio effect instead, unless",
        "вместо него будет установлен звуковой эффект, если",
    ] {
        assert!(iss.contains(named), "{named}");
    }
}

/// The .msi's APO item: a hidden feature for the command line, in every form, off unless something
/// names it; the box on a page of its own, after the features, that Windows Installer greys out by
/// the helper's answer alone; the choice taken before the installation's own actions; the removal
/// only in a change of an installed CrossFX. (What the words lead to: crossfx-msi-actions' tests.)
#[test]
fn the_packages_apo_item_is_the_helpers_to_offer() {
    let wxs = text("crossfx.wxs");
    let common = outside_wix_fxvad(&wxs);
    let feature = tag_with(&common, "Feature", "Id", "ApoEffect");
    assert_eq!(attribute(feature, "Level"), Some("101"));
    assert_eq!(attribute(feature, "Display"), Some("hidden"));
    let block = &common[common.find("<Feature Id=\"ApoEffect\"").expect("ApoEffect")..];
    let block = &block[..block.find("</Feature>").expect("its end")];
    assert!(block.contains("<ComponentRef Id=\"ApoEffectState\" />"));
    // No condition of the package's own: neither a level nor a Windows version.
    assert!(!block.contains("<Level"));
    assert!(!wxs.contains("22000"));
    let marker = tag_with(&common, "RegistryValue", "Name", "ApoEffectFeature");
    assert_eq!(attribute(marker, "Root"), Some("HKLM"));
    assert_eq!(attribute(marker, "KeyPath"), Some("yes"));

    let custom = |action: &str| -> &str {
        let found: Vec<&str> = tags(&common, "Custom")
            .into_iter()
            .filter(|tag| attribute(tag, "Action") == Some(action))
            .collect();
        assert_eq!(found.len(), 1, "{action}");
        found[0]
    };
    // The first in the wizard's sequence, the second in the installation's.
    for (action, sequence, condition) in [
        ("ApoCommandLine", "<InstallUISequence>", None),
        (
            "ApoDecide",
            "<InstallExecuteSequence>",
            Some("NOT REMOVE~=&quot;ALL&quot;"),
        ),
    ] {
        let tag = custom(action);
        assert_eq!(attribute(tag, "After"), Some("MigrateFeatureStates"));
        assert_eq!(attribute(tag, "Condition"), condition);
        let before = &common[..common
            .find(&format!("<Custom Action=\"{action}\""))
            .expect("scheduled")];
        let open = before.rfind("<Install").expect("a sequence");
        assert!(before[open..].starts_with(sequence), "{action}");
    }
    let removal = "ApoStep = &quot;remove&quot; AND NOT REMOVE~=&quot;ALL&quot; AND WIX_NATIVE_MACHINE &lt;&gt; 43620";
    let remove = custom("ApoRemove");
    assert_eq!(attribute(remove, "Before"), Some("InstallFinalize"));
    assert_eq!(attribute(remove, "Condition"), Some(removal));
    let set = tag_with(&common, "SetProperty", "Id", "ApoRemove");
    assert_eq!(attribute(set, "Condition"), Some(removal));
    assert_eq!(
        attribute(set, "Value"),
        Some(
            "&quot;[INSTALLFOLDER]crossfx-apo-setup.exe&quot; remove --render-only --restart-audio"
        )
    );

    // The page, in every form, between the features and the last one; Repair passes it by.
    assert_eq!(tags(&common, "ui:WixUI").len(), 1);
    tag_with(&common, "ui:WixUI", "Id", "WixUI_FeatureTree");
    let events: Vec<[&str; 6]> = tags(&common, "Publish")
        .into_iter()
        .map(|tag| {
            ["Dialog", "Control", "Event", "Value", "Order", "Condition"]
                .map(|name| attribute(tag, name).unwrap_or(""))
        })
        .filter(|event| matches!(event[0], "CustomizeDlg" | "VerifyReadyDlg"))
        .collect();
    assert_eq!(
        events,
        [
            ["CustomizeDlg", "Next", "DoAction", "ApoOffer", "10", ""],
            ["CustomizeDlg", "Next", "NewDialog", "ApoDlg", "11", ""],
            [
                "VerifyReadyDlg",
                "Back",
                "NewDialog",
                "ApoDlg",
                "12",
                "NOT Installed OR WixUI_InstallMode = &quot;Change&quot;"
            ],
        ]
    );
    // An answer given on the page does not reach a repair chosen after going back from it (N6-3),
    // and the command line's word does, where the page was not opened.
    let repair: Vec<&str> = tags(&common, "Publish")
        .into_iter()
        .filter(|tag| attribute(tag, "Dialog") == Some("MaintenanceTypeDlg"))
        .collect();
    assert_eq!(repair.len(), 1);
    for (name, value) in [
        ("Control", "RepairButton"),
        ("Property", "APOCHOICE"),
        ("Value", "auto"),
        // Before the standard NewDialog, whose Order is 1.
        ("Order", "0"),
        ("Condition", "ApoAsked"),
    ] {
        assert_eq!(attribute(repair[0], name), Some(value));
    }
    let page = &common[common.find("<Dialog Id=\"ApoDlg\"").expect("ApoDlg")..];
    let page = &page[..page.find("</Dialog>").expect("its end")];
    let answer = page
        .find("Value=\"ApoAnswer\" Order=\"1\"")
        .expect("ApoAnswer");
    let leave = page
        .find("Value=\"VerifyReadyDlg\" Order=\"2\"")
        .expect("the last page");
    assert!(answer < leave);
    let control = tag_with(page, "Control", "Id", "Install");
    assert_eq!(attribute(control, "Type"), Some("CheckBox"));
    assert_eq!(attribute(control, "EnableCondition"), Some("ApoOffered"));
    assert_eq!(
        attribute(control, "DisableCondition"),
        Some("NOT ApoOffered")
    );
    // The setup program's sentence about the microphone.
    assert!(
        page.contains(
            "The effect for a microphone is turned on separately, in CrossFX's Settings."
        )
    );
}

/// Both installers remove exactly CrossFX's own local files on a real uninstall, keep the user's,
/// and remove the folder only when that leaves it empty; the smoke test checks the same lists; and
/// every place of the code that writes into the local folder is one of the files above, so that a
/// new file cannot slip past the policy.
#[test]
fn an_uninstall_removes_crossfxs_own_local_files_and_keeps_the_users() {
    let source = |path: &str| {
        fs::read_to_string(repo().join(path))
            .unwrap_or_else(|e| panic!("{path}: {e}"))
            .replace("\r\n", "\n")
    };
    for (name, path) in LOCAL_REMOVED.iter().chain(LOCAL_KEPT.iter()) {
        assert!(
            source(path).contains(&format!("\"{name}\"")),
            "{path} no longer names {name}: update the uninstall policy"
        );
    }
    for (name, path, needle) in LOCAL_SCRATCH {
        assert!(
            source(path).contains(needle) && name.ends_with(".tmp"),
            "{path} no longer writes {name} through {needle}: update the uninstall policy"
        );
    }
    // Every source file that reaches the local folder is one of the files above (or the place
    // that defines it, or its tests).
    let mut writers = std::collections::BTreeSet::new();
    for krate in ["crossfx-app", "crossfx-audio", "crossfx-core", "crossfx-ui"] {
        let mut stack = vec![repo().join("crates").join(krate).join("src")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "rs")
                    && fs::read_to_string(&path)
                        .unwrap()
                        .contains("Settings::local_dir()")
                {
                    let relative = path.strip_prefix(repo()).unwrap();
                    writers.insert(relative.to_string_lossy().replace('\\', "/"));
                }
            }
        }
    }
    let mut known: std::collections::BTreeSet<String> = LOCAL_REMOVED
        .iter()
        .chain(LOCAL_KEPT.iter())
        .map(|(_, path)| (*path).to_owned())
        .collect();
    for other in [
        // Where local_dir() is defined, and its callers that pass it on to the files above.
        "crates/crossfx-core/src/settings.rs",
        "crates/crossfx-app/src/main.rs",
        "crates/crossfx-app/src/win/guard.rs",
        "crates/crossfx-app/src/app/driver.rs",
        "crates/crossfx-app/src/guard/tests.rs",
        // Its test proves N11's line does NOT go to local_dir() in tests (wave 5 fix 1, pb13).
        "crates/crossfx-app/src/app/driver/tests.rs",
    ] {
        known.insert(other.to_owned());
    }
    let unknown: Vec<&String> = writers.difference(&known).collect();
    assert!(
        unknown.is_empty(),
        "these reach Settings::local_dir() and are in no uninstall policy: {unknown:?}"
    );

    // The setup program: one DeleteFile per own file, none for the user's, then RemoveDir.
    let iss = text("crossfx.iss");
    let post = &iss[iss.find("    usPostUninstall:").expect("usPostUninstall")..];
    let post = &post[..post.find("        RemoveDir(").expect("RemoveDir")];
    let deleted: Vec<&str> = post
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("DeleteFile(ExpandConstant('{localappdata}\\{#AppDirName}\\")?
                .strip_suffix("'));")
        })
        .collect();
    let mut want: Vec<&str> = LOCAL_REMOVED
        .iter()
        .map(|(name, _)| {
            if *name == "notification.png" {
                "{#NotificationIcon}"
            } else {
                name
            }
        })
        .collect();
    assert_eq!(deleted, want, "crossfx.iss's usPostUninstall");
    assert_eq!(define(&iss, "NotificationIcon"), "notification.png");
    assert!(
        post.contains(
            "        DelTree(ExpandConstant('{localappdata}\\{#AppDirName}\\*.tmp'), False, True, False);\n"
        ),
        "crossfx.iss's usPostUninstall removes no scratch file (*.tmp)"
    );
    for (name, _) in LOCAL_KEPT {
        assert!(
            !code_lines(&iss).any(|l| l.contains(name)),
            "crossfx.iss deletes {name}, the user's own"
        );
    }

    // The .msi: the icon with StartMenuShortcut, the rest by ForgetLocalFiles on a real uninstall
    // only, as the user, after ForgetAutostart; the folder by rd without /s.
    let wxs = text("crossfx.wxs");
    let icon = tag_with(&wxs, "RemoveFile", "Id", "NotificationIcon");
    assert_eq!(attribute(icon, "Name"), Some("notification.png"));
    let scratch = tag_with(&wxs, "RemoveFile", "Id", "LocalScratchFiles");
    assert_eq!(attribute(scratch, "Name"), Some("*.tmp"));
    assert_eq!(
        attribute(scratch, "Directory"),
        Some("NotificationIconFolder")
    );
    assert_eq!(attribute(scratch, "On"), Some("uninstall"));
    let forget = tag_with(&wxs, "CustomAction", "Id", "ForgetLocalFiles");
    assert_eq!(attribute(forget, "Execute"), Some("immediate"));
    assert_eq!(attribute(forget, "Return"), Some("ignore"));
    assert_eq!(attribute(forget, "Impersonate"), None);
    let command = attribute(forget, "ExeCommand").unwrap();
    want.retain(|n| *n != "{#NotificationIcon}");
    assert_eq!(
        command,
        format!(
            "&quot;[System64Folder]cmd.exe&quot; /d /s /c &quot;(for %f in ({}) do @del /f /q \
             &quot;[LocalAppDataFolder]CrossFX\\%f&quot;) &amp; rd \
             &quot;[LocalAppDataFolder]CrossFX&quot;&quot;",
            want.join(" ")
        )
    );
    let stored = command.replace("&quot;", "\"").replace("&amp;", "&");
    assert!(
        stored.len() <= 255,
        "ForgetLocalFiles is {} long",
        stored.len()
    );
    assert!(!command.contains("/s \"") && !command.contains("rd /s"));
    let sequenced = tag_with(&wxs, "Custom", "Action", "ForgetLocalFiles");
    assert_eq!(attribute(sequenced, "After"), Some("ForgetAutostart"));
    assert_eq!(
        attribute(sequenced, "Condition"),
        Some("REMOVE~=&quot;ALL&quot; AND NOT UPGRADINGPRODUCTCODE")
    );
    for (name, _) in LOCAL_KEPT {
        assert!(!command.contains(name), "crossfx.wxs deletes {name}");
    }

    // The smoke test holds both installers to the same lists.
    let smoke = text("smoke-test.ps1");
    let list = |names: &[(&str, &str)]| {
        names
            .iter()
            .map(|(n, _)| format!("'{n}'"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    assert!(smoke.contains(&format!("$localRemoved = @({})\n", list(&LOCAL_REMOVED))));
    assert!(smoke.contains(&format!("$localKept = @({})\n", list(&LOCAL_KEPT))));
    let scratch: Vec<String> = LOCAL_SCRATCH
        .iter()
        .map(|(n, _, _)| format!("'{n}'"))
        .collect();
    assert!(smoke.contains(&format!(
        "$localScratch = @({})\n$localRemoved += $localScratch\n",
        scratch.join(", ")
    )));
    assert!(smoke.contains("Assert-Uninstalled 'the .msi' -Kept\n"));
    assert!(smoke.contains("Assert-Uninstalled 'the setup program'\n"));
}

/// The lines of `text` outside Pascal `//` comments.
fn code_lines(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| !l.trim_start().starts_with("//"))
}

/// The smoke test's last leg, the setup program's uninstall while CrossFX runs (fix round 1
/// after wave 5, smoke-guardlog-running): CI's run 47648934265 stopped on it, as the running
/// CrossFX's crash guard holds guard.log open for appending and .NET's WriteAllText (read-only
/// sharing) cannot write a file another process writes. The files the uninstall removes are
/// written before CrossFX starts and only the registry after; whatever CrossFX took away at its
/// start is written again; the guard is seen running, and after the uninstall no process runs
/// the installation's crossfx.exe, the guard and any restart included; every assertion of the leg
/// stays.
#[test]
fn the_running_leg_seeds_before_crossfx_starts_and_sees_its_guard_end() {
    let smoke = text("smoke-test.ps1");
    let leg = &smoke[smoke
        .find("# Uninstalled while CrossFX runs, as it usually is")
        .expect("the leg")..];
    let seed = leg
        .find("Write-LocalFiles $localRemoved\n")
        .expect("the removed files written");
    let start = leg
        .find("$running = Start-Process -FilePath (Join-Path $installDir 'crossfx.exe') -ArgumentList '--hide' -PassThru")
        .expect("CrossFX started");
    assert!(seed < start, "the files are written before CrossFX starts");
    let after = &leg[start..];
    assert!(after.contains("Set-UserData -NoLocalFiles\n"));
    assert!(
        !after.contains("Set-UserData\n") && !after.contains("Set-UserData -Kept"),
        "no local file written while CrossFX runs but the ones it took away"
    );
    assert!(after.contains(
        "$taken = @($localRemoved | Where-Object { -not (Test-Path -LiteralPath (Join-Path $notificationDir $_)) })"
    ));
    assert!(after.contains("    Write-LocalFiles $taken\n"));
    assert!(after.contains("$_.CommandLine -like '*--guard*'"));
    assert!(after.contains("runs without its crash guard"));
    let uninstall = after.find("unins000.exe").expect("the uninstall");
    let checks = &after[uninstall..];
    for line in [
        "Assert ($running.WaitForExit(30000)) \"the uninstaller left CrossFX (process $($running.Id)) running\"",
        "Assert ($left.Count -eq 0) \"the uninstaller left CrossFX running:",
        "Assert-Uninstalled 'the setup program'\n",
        "Assert-NoEditionValues 'the setup program'",
    ] {
        assert!(checks.contains(line), "{line}");
    }
    // The helper the leg counts with: this installation's crossfx.exe, by its path.
    assert!(smoke.contains("function Get-CrossFxProcesses {"));
    assert!(
        smoke.contains("Get-CimInstance -ClassName Win32_Process -Filter \"Name = 'crossfx.exe'\"")
    );
    // Set-UserData writes the local files unless told not to.
    assert!(smoke.contains("function Set-UserData([switch]$Kept, [switch]$NoLocalFiles) {"));
    assert!(
        smoke.contains("    if (-not $NoLocalFiles) {\n        Write-LocalFiles ($localRemoved")
    );
}

/// The APO release gate record (APO design rev 4 R4-D45; review corrections SEC-13/TECH-20,
/// TECH-19), parsed by the same strict rules as packaging/check-apo-gate.sh and
/// packaging/windows/payload-checks.ps1: `packaging/windows/apo/release-gate.toml` names the rows
/// P1', P4', P5', P11', P12', P10' and L11; the candidate build carries the APO files with
/// APO_SHIPPED and APO_DEFAULT_ON true while the live rows are pending. A release build
/// (CROSSFX_RELEASE_BUILD=1) admits the tag only when the shipped rows are passed, P10' has at
/// least one credited attempt and 0 counted failures in 1..3 attempts, L11 is passed or failed
/// with default_on matching it, APO_SHIPPED is true and APO_DEFAULT_ON equals default_on.
/// Non-release builds check the schema only.
#[derive(Debug, Clone)]
struct ApoGateCheck {
    id: String,
    result: String,
    evidence: String,
    attempts: Option<u32>,
    credited: Option<u32>,
    failures: Option<u32>,
    max_attempts: Option<u32>,
}

#[derive(Debug, Clone)]
struct ApoGate {
    default_on: bool,
    evidence_root: String,
    mic_apo: String,
    ref_role: String,
    browser_raw: String,
    checks: Vec<ApoGateCheck>,
}

fn parse_apo_gate(text: &str) -> Result<ApoGate, String> {
    let mut schema: Option<i64> = None;
    let mut default_on: Option<bool> = None;
    let mut evidence_root: Option<String> = None;
    let mut mic_apo: Option<String> = None;
    let mut ref_role: Option<String> = None;
    let mut browser_raw: Option<String> = None;
    let mut checks: Vec<ApoGateCheck> = Vec::new();
    let mut current: Option<ApoGateCheck> = None;
    let finish = |current: &mut Option<ApoGateCheck>, checks: &mut Vec<ApoGateCheck>| {
        if let Some(row) = current.take() {
            checks.push(row);
        }
    };
    for (index, raw) in text.lines().enumerate() {
        let line_no = index + 1;
        let t = raw.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if t == "[[check]]" {
            finish(&mut current, &mut checks);
            current = Some(ApoGateCheck {
                id: String::new(),
                result: String::new(),
                evidence: String::new(),
                attempts: None,
                credited: None,
                failures: None,
                max_attempts: None,
            });
            continue;
        }
        if t.starts_with('[') {
            return Err(format!("line {line_no}: unknown table {t}"));
        }
        let (key, value) = t
            .split_once('=')
            .map(|(k, v)| (k.trim(), v.trim()))
            .ok_or_else(|| format!("line {line_no}: not key = value: {t}"))?;
        let parsed: String = if value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2
        {
            let inner = &value[1..value.len() - 1];
            if inner.contains('\'') {
                return Err(format!("line {line_no}: bad literal string"));
            }
            inner.to_owned()
        } else if value.starts_with('"') && value.ends_with('"') && value.len() >= 2 {
            let inner = &value[1..value.len() - 1];
            if inner.contains('"') || inner.contains('\\') {
                return Err(format!("line {line_no}: unsupported quoted string"));
            }
            inner.to_owned()
        } else if (value == "true" || value == "false")
            || (!value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()))
        {
            value.to_owned()
        } else {
            return Err(format!("line {line_no}: unsupported value {value}"));
        };
        let is_bool = |v: &str| v == "true" || v == "false";
        let is_int = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
        if let Some(row) = current.as_mut() {
            let slot_str = |slot: &mut String, name: &str| -> Result<(), String> {
                if !slot.is_empty() {
                    return Err(format!("line {line_no}: duplicate {name} in a [[check]]"));
                }
                *slot = parsed.clone();
                Ok(())
            };
            let int_slot = |slot: &mut Option<u32>, name: &str| -> Result<(), String> {
                if slot.is_some() {
                    return Err(format!("line {line_no}: duplicate {name} in a [[check]]"));
                }
                if !is_int(&parsed) {
                    return Err(format!("line {line_no}: {name} not an integer"));
                }
                *slot = Some(
                    parsed
                        .parse()
                        .map_err(|_| format!("line {line_no}: bad {name}"))?,
                );
                Ok(())
            };
            match key {
                "id" => slot_str(&mut row.id, "id")?,
                "result" => slot_str(&mut row.result, "result")?,
                "evidence" => slot_str(&mut row.evidence, "evidence")?,
                "notes" => {}
                "attempts" => int_slot(&mut row.attempts, "attempts")?,
                "credited" => int_slot(&mut row.credited, "credited")?,
                "failures" => int_slot(&mut row.failures, "failures")?,
                "max_attempts" => int_slot(&mut row.max_attempts, "max_attempts")?,
                other => return Err(format!("line {line_no}: unknown check key {other}")),
            }
        } else {
            match key {
                "schema" => {
                    if schema.is_some() {
                        return Err(format!("line {line_no}: duplicate schema"));
                    }
                    if !is_int(&parsed) {
                        return Err("schema is not 1".into());
                    }
                    schema = Some(parsed.parse().map_err(|_| "schema is not 1")?);
                }
                "default_on" => {
                    if default_on.is_some() {
                        return Err(format!("line {line_no}: duplicate default_on"));
                    }
                    if !is_bool(&parsed) {
                        return Err("default_on is not true or false".into());
                    }
                    default_on = Some(parsed == "true");
                }
                "evidence_root" => {
                    if evidence_root.is_some() {
                        return Err(format!("line {line_no}: duplicate evidence_root"));
                    }
                    evidence_root = Some(parsed);
                }
                "mic_apo" => {
                    if mic_apo.is_some() {
                        return Err(format!("line {line_no}: duplicate mic_apo"));
                    }
                    if !["default", "communications_only", "none"].contains(&parsed.as_str()) {
                        return Err(format!(
                            "mic_apo '{parsed}' is not default, communications_only or none"
                        ));
                    }
                    mic_apo = Some(parsed);
                }
                "ref_role" => {
                    if ref_role.is_some() {
                        return Err(format!("line {line_no}: duplicate ref_role"));
                    }
                    if !["console", "communications", "unknown"].contains(&parsed.as_str()) {
                        return Err(format!(
                            "ref_role '{parsed}' is not console, communications or unknown"
                        ));
                    }
                    ref_role = Some(parsed);
                }
                "browser_raw" => {
                    if browser_raw.is_some() {
                        return Err(format!("line {line_no}: duplicate browser_raw"));
                    }
                    if !["true", "false", "unknown"].contains(&parsed.as_str()) {
                        return Err(format!(
                            "browser_raw '{parsed}' is not true, false or unknown"
                        ));
                    }
                    browser_raw = Some(parsed);
                }
                other => return Err(format!("line {line_no}: unknown top-level key {other}")),
            }
        }
    }
    finish(&mut current, &mut checks);
    if schema != Some(1) {
        return Err("release-gate.toml schema is not 1".into());
    }
    let default_on = default_on.ok_or("release-gate.toml has no default_on")?;
    let evidence_root = evidence_root.ok_or("release-gate.toml has no evidence_root")?;
    let mic_apo = mic_apo.ok_or("release-gate.toml has no mic_apo")?;
    let ref_role = ref_role.ok_or("release-gate.toml has no ref_role")?;
    let browser_raw = browser_raw.ok_or("release-gate.toml has no browser_raw")?;
    if evidence_root != "crossfx-research\\v1.2\\e1b" {
        return Err(format!(
            "evidence_root '{evidence_root}' is not the exact crossfx-research\\v1.2\\e1b"
        ));
    }
    if checks.len() != 12 {
        return Err(format!(
            "release-gate.toml has {} [[check]] rows, not 12",
            checks.len()
        ));
    }
    let want = [
        "P1'", "P4'", "P5'", "P10'", "P11'", "P12'", "L11", "M1", "M4", "M7", "M8", "M9",
    ];
    let mut seen: Vec<&str> = Vec::new();
    for row in &checks {
        if !want.contains(&row.id.as_str()) {
            return Err(format!("unknown check id '{}'", row.id));
        }
        if seen.contains(&row.id.as_str()) {
            return Err(format!("check {} appears twice", row.id));
        }
        seen.push(row.id.as_str());
        if row.result.is_empty() || row.evidence.is_empty() {
            return Err("a [[check]] row lacks result or evidence".into());
        }
        if !["pending", "passed", "failed", "not_performed"].contains(&row.result.as_str()) {
            return Err(format!("{} has result '{}'", row.id, row.result));
        }
        if !row.evidence.starts_with(&format!("{evidence_root}\\")) {
            return Err(format!(
                "{} evidence '{}' is not under {evidence_root}\\",
                row.id, row.evidence
            ));
        }
        let remainder = &row.evidence[evidence_root.len() + 1..];
        if remainder.is_empty()
            || row.evidence.contains(':')
            || row.evidence.contains('/')
            || remainder
                .split('\\')
                .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(format!(
                "{} evidence '{}' is not a plain relative path below {evidence_root}",
                row.id, row.evidence
            ));
        }
        if row.id == "P10'" {
            if row.attempts.is_none() || row.credited.is_none() || row.failures.is_none() {
                return Err("P10' lacks attempts, credited or failures".into());
            }
            if row.max_attempts.is_none() {
                return Err("P10' lacks max_attempts".into());
            }
            if row.max_attempts.is_some_and(|v| v != 3) {
                return Err("P10' max_attempts is not 3".into());
            }
        } else if row.attempts.is_some()
            || row.credited.is_some()
            || row.failures.is_some()
            || row.max_attempts.is_some()
        {
            return Err(format!("{} has P10' counters", row.id));
        }
    }
    for id in want {
        if !seen.contains(&id) {
            return Err(format!("missing check row {id}"));
        }
    }
    Ok(ApoGate {
        default_on,
        evidence_root,
        mic_apo,
        ref_role,
        browser_raw,
        checks,
    })
}

fn apo_gate_check<'a>(gate: &'a ApoGate, id: &str) -> &'a ApoGateCheck {
    gate.checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no {id}"))
}

/// The R4-D45 release rule: empty when the record admits a release with these build constants.
fn apo_gate_release_refusals(gate: &ApoGate, shipped: bool, build_default_on: bool) -> Vec<String> {
    let mut problems = Vec::new();
    for id in ["P1'", "P4'", "P5'", "P11'", "P12'", "P10'"] {
        let row = apo_gate_check(gate, id);
        if row.result != "passed" {
            problems.push(format!("{id} is {}, not passed", row.result));
        }
    }
    let p10 = apo_gate_check(gate, "P10'");
    let attempts = p10.attempts.unwrap_or(0);
    let credited = p10.credited.unwrap_or(0);
    let failures = p10.failures.unwrap_or(0);
    if credited < 1 {
        problems.push(format!(
            "P10' has no credited attempt ({credited} credited of {attempts})"
        ));
    }
    if failures != 0 {
        problems.push(format!(
            "P10' counted {failures} failure(s); none may be counted"
        ));
    }
    if !(1..=3).contains(&attempts) {
        problems.push(format!("P10' has {attempts} attempts; it allows 1 to 3"));
    }
    if credited > attempts {
        problems.push(format!("P10' credits {credited} attempts of {attempts}"));
    }
    let l11 = apo_gate_check(gate, "L11");
    match l11.result.as_str() {
        "passed" => {
            if !gate.default_on {
                problems.push("L11 passed but default_on is false".into());
            }
        }
        "failed" => {
            if gate.default_on {
                problems.push("L11 failed but default_on is true; it must be false".into());
            }
        }
        other => problems.push(format!("L11 is {other}, not passed or failed")),
    }
    if !shipped {
        problems.push(
            "APO_SHIPPED is false; this packaging cannot build a release without the APO files (every x64 installer requires them, R4-D43)".into(),
        );
    }
    if build_default_on != gate.default_on {
        problems.push(format!(
            "APO_DEFAULT_ON is {build_default_on} but release-gate.toml default_on is {}",
            gate.default_on
        ));
    }
    if gate.mic_apo != crossfx_core::apo::MIC_APO.key() {
        problems.push(format!(
            "MIC_APO is {} but release-gate.toml mic_apo is {}",
            crossfx_core::apo::MIC_APO.key(),
            gate.mic_apo
        ));
    }
    if gate.ref_role != crossfx_core::apo::REF_ROLE.key() {
        problems.push(format!(
            "REF_ROLE is {} but release-gate.toml ref_role is {}",
            crossfx_core::apo::REF_ROLE.key(),
            gate.ref_role
        ));
    }
    if gate.browser_raw != crossfx_core::apo::BROWSER_RAW.key() {
        problems.push(format!(
            "BROWSER_RAW is {} but release-gate.toml browser_raw is {}",
            crossfx_core::apo::BROWSER_RAW.key(),
            gate.browser_raw
        ));
    }
    if gate.mic_apo != "none" {
        for id in ["M1", "M4", "M7", "M8", "M9"] {
            let row = apo_gate_check(gate, id);
            if row.result != "passed" {
                problems.push(format!(
                    "{id} is {}, not passed (capture APO mic_apo = {} requires M1, M4, M7, M8, M9)",
                    row.result, gate.mic_apo
                ));
            }
        }
    }
    problems
}

fn repo_apo_gate() -> (String, ApoGate) {
    let path = repo().join("packaging/windows/apo/release-gate.toml");
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let gate = parse_apo_gate(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    (text, gate)
}

#[test]
fn the_apo_release_gate_record_has_the_1_2_0_schema_and_candidate_constants() {
    let (text, gate) = repo_apo_gate();
    assert_eq!(gate.checks.len(), 12);
    assert_eq!(gate.evidence_root, "crossfx-research\\v1.2\\e1b");
    assert_eq!(gate.mic_apo, crossfx_core::apo::MIC_APO.key());
    assert_eq!(gate.ref_role, crossfx_core::apo::REF_ROLE.key());
    assert_eq!(gate.browser_raw, crossfx_core::apo::BROWSER_RAW.key());
    assert!(text.contains("evidence = 'crossfx-research\\v1.2\\e1b\\"));
    // The APO files travel and the live gate rows are recorded as passed; the constants match.
    assert!(
        std::hint::black_box(crossfx_core::apo::APO_SHIPPED),
        "1.2.0 APO_SHIPPED"
    );
    assert_eq!(
        gate.default_on,
        crossfx_core::apo::APO_DEFAULT_ON,
        "the record's default_on matches the build's APO_DEFAULT_ON"
    );
    // Non-release builds check the schema only, but the record's shape is strict.
    let mut bad = text.clone();
    bad.push_str("\nunknown = 1\n");
    assert!(parse_apo_gate(&bad).is_err());
    for (from, to) in [
        ("result = \"passed\"", "result = \"maybe\""),
        ("max_attempts = 3", "max_attempts = 4"),
        ("default_on = true", "default_on = yes"),
        ("mic_apo = \"default\"", "mic_apo = \"undecided\""),
        ("ref_role = \"unknown\"", "ref_role = \"other\""),
        ("browser_raw = \"true\"", "browser_raw = \"maybe\""),
    ] {
        let broken = text.replace(from, to);
        assert_ne!(broken, text);
        assert!(parse_apo_gate(&broken).is_err(), "{from} -> {to} accepted");
    }
    let bad_evidence = text.replace(
        "crossfx-research\\v1.2\\e1b\\P1-load-and-process",
        "elsewhere\\P1",
    );
    assert!(parse_apo_gate(&bad_evidence).is_err());
    // SEC-A11: the evidence root is exact, evidence paths may not traverse or escape, and P10'
    // requires max_attempts = 3.
    for (from, to, why) in [
        (
            "evidence_root = 'crossfx-research\\v1.2\\e1b'",
            "evidence_root = 'crossfx-research\\v1.2\\e1b_other'",
            "prefixed evidence_root",
        ),
        (
            "crossfx-research\\v1.2\\e1b\\P1-load-and-process",
            "crossfx-research\\v1.2\\e1b\\..\\..\\elsewhere",
            ".. traversal",
        ),
        (
            "crossfx-research\\v1.2\\e1b\\P1-load-and-process",
            "crossfx-research\\v1.2\\e1b\\\\P1-load-and-process",
            "duplicate separator",
        ),
        (
            "crossfx-research\\v1.2\\e1b\\P1-load-and-process",
            "crossfx-research\\v1.2\\e1b\\P1-load-and-process\\",
            "trailing separator",
        ),
        (
            "crossfx-research\\v1.2\\e1b\\P1-load-and-process",
            "crossfx-research\\v1.2\\e1b/P1-load-and-process",
            "forward slash",
        ),
        (
            "crossfx-research\\v1.2\\e1b\\P1-load-and-process",
            "crossfx-research\\v1.2\\e1b\\C:\\P1-load-and-process",
            "drive colon",
        ),
        ("max_attempts = 3", "", "missing max_attempts"),
    ] {
        let broken = text.replace(from, to);
        assert_ne!(broken, text, "{why}: fixture did not change");
        assert!(parse_apo_gate(&broken).is_err(), "{why} accepted");
    }
}

#[test]
fn the_apo_release_gate_rule_refuses_pending_failed_and_bad_p10() {
    let (_, committed) = repo_apo_gate();
    let mut pending = committed.clone();
    for row in &mut pending.checks {
        row.result = "pending".into();
    }
    let refusals = apo_gate_release_refusals(&pending, true, true);
    assert!(
        refusals.iter().any(|r| r.contains("P1' is pending")),
        "{refusals:#?}"
    );
    assert!(
        refusals.iter().any(|r| r.contains("L11 is pending")),
        "{refusals:#?}"
    );
    let mut passed = committed.clone();
    for row in &mut passed.checks {
        row.result = "passed".into();
    }
    let p10 = passed
        .checks
        .iter_mut()
        .find(|c| c.id == "P10'")
        .expect("P10'");
    p10.attempts = Some(1);
    p10.credited = Some(1);
    p10.failures = Some(0);
    assert!(apo_gate_release_refusals(&passed, true, true).is_empty());
    // Explicit-choice release after L11 failed: default_on false matches.
    let mut explicit = passed.clone();
    explicit
        .checks
        .iter_mut()
        .find(|c| c.id == "L11")
        .unwrap()
        .result = "failed".into();
    explicit.default_on = false;
    assert!(apo_gate_release_refusals(&explicit, true, false).is_empty());
    let mut wrong = explicit.clone();
    wrong.default_on = true;
    assert!(
        apo_gate_release_refusals(&wrong, true, true)
            .iter()
            .any(|r| r.contains("L11 failed but default_on is true"))
    );
    let mut bad_p10 = passed.clone();
    bad_p10
        .checks
        .iter_mut()
        .find(|c| c.id == "P10'")
        .unwrap()
        .failures = Some(1);
    assert!(
        apo_gate_release_refusals(&bad_p10, true, true)
            .iter()
            .any(|r| r.contains("counted 1 failure"))
    );
    let mut no_credit = passed.clone();
    no_credit
        .checks
        .iter_mut()
        .find(|c| c.id == "P10'")
        .unwrap()
        .credited = Some(0);
    assert!(
        apo_gate_release_refusals(&no_credit, true, true)
            .iter()
            .any(|r| r.contains("no credited attempt"))
    );
    let mut too_many = passed.clone();
    too_many
        .checks
        .iter_mut()
        .find(|c| c.id == "P10'")
        .unwrap()
        .attempts = Some(4);
    assert!(
        apo_gate_release_refusals(&too_many, true, true)
            .iter()
            .any(|r| r.contains("1 to 3"))
    );
    let mut p11_pending = passed.clone();
    p11_pending
        .checks
        .iter_mut()
        .find(|c| c.id == "P11'")
        .unwrap()
        .result = "pending".into();
    assert!(
        apo_gate_release_refusals(&p11_pending, true, true)
            .iter()
            .any(|r| r.contains("P11' is pending"))
    );
    assert!(
        apo_gate_release_refusals(&passed, false, true)
            .iter()
            .any(|r| r.contains("APO_SHIPPED is false"))
    );
    assert!(
        apo_gate_release_refusals(&passed, true, false)
            .iter()
            .any(|r| r.contains("APO_DEFAULT_ON"))
    );
}

/// The release entry (R4-D45; SEC-13/TECH-20), the mirror of the driver's T-R8 entry: under
/// CROSSFX_RELEASE_BUILD=1 (release.yml's verify job) the committed record and build constants
/// must admit the release; otherwise only its schema is checked (the candidate build's pending
/// rows are green locally and in non-release CI).
#[test]
fn the_apo_release_gate_admits_this_release() {
    let (_, gate) = repo_apo_gate();
    if std::env::var("CROSSFX_RELEASE_BUILD").as_deref() == Ok("1") {
        let refusals = apo_gate_release_refusals(
            &gate,
            crossfx_core::apo::APO_SHIPPED,
            crossfx_core::apo::APO_DEFAULT_ON,
        );
        assert!(
            refusals.is_empty(),
            "Apo gate: release-gate.toml does not admit this release: {}",
            refusals.join("; ")
        );
        println!("Apo gate: release-gate.toml admits this release");
    } else {
        println!("Apo gate: schema ok; not a release build, the release rule is not checked");
    }
}

/// The durable driver choice (1.2.0): the installers read `FxvadDeclined = 1` under
/// `HKLM\SOFTWARE\CrossFX` so an upgrade after a removal or a decline does not restore the driver
/// (the wizard leaves the task unticked unless the command line names it; the .msi leaves the
/// feature off unless explicitly chosen), record an explicit decline, never un-check a fresh
/// wizard's default, and the uninstallers delete the marker so a fresh install starts at its
/// defaults.
#[test]
fn the_driver_decline_marker_is_read_written_and_removed() {
    use crossfx_core::fxvad;
    let iss = text("crossfx.iss");
    assert_eq!(
        pascal_const(&iss, "FxvadDeclinedValue"),
        fxvad::FXVAD_DECLINED
    );
    let init = routine(&iss, "procedure InitializeWizard;");
    assert!(init.contains(
        "RegQueryDWordValue(HKLM64, CrossFxKey, FxvadDeclinedValue, DriverDeclinedDword)"
    ));
    assert!(init.contains("DriverDeclined := DriverDeclinedDword <> 0;"));
    // Read before CreateDriverPages/SetTaskDefaults; the wizard's fresh default stays ticked.
    let read = init.find("DriverDeclinedDword").expect("marker read");
    assert!(read < init.find("CreateDriverPages;").expect("pages"));
    let defaults = routine(&iss, "procedure SetTaskDefaults;");
    assert!(defaults.contains(
        "if DriverOffered and ((EarlierDriver = 'no') or DriverDeclined) and (TaskSwitch('fxvad') = -1) then"
    ));
    assert!(!defaults.contains("WizardSelectTasks('fxvad')"));
    // An explicit decline in the wizard (offered and left unticked) records the marker.
    let step = &iss[iss
        .find("procedure CurStepChanged(")
        .expect("CurStepChanged")..];
    let decline = step
        .find("if PlanOffered and not WizardIsTaskSelected('fxvad') then")
        .expect("explicit decline branch");
    let write = step
        .find("RegWriteDWordValue(HKLM64, CrossFxKey, FxvadDeclinedValue, 1)")
        .expect("marker write");
    assert!(decline < write);
    // The write is read back and a failure is logged as such.
    assert!(step.contains(
        "RegQueryDWordValue(HKLM64, CrossFxKey, FxvadDeclinedValue, DriverDeclinedDword) and"
    ));
    assert!(step.contains("(DriverDeclinedDword = 1) then"));
    assert!(step.contains("the declined marker did not read back as 1"));
    // A real uninstall removes it (outside <?ifdef Fxvad?>: every setup program).
    let common = outside_fxvad(&iss);
    assert!(common.contains("RegDeleteValue(HKLM64, CrossFxKey, FxvadDeclinedValue);"));
    // Exit 15 (another session) is kept without a question, in the dry run and after remove.
    let uninstall = routine(&common, "procedure DriverUninstallStep;");
    for wanted in [
        "0, 4:",
        "15:",
        "Log('CrossFX runs in a session nobody is at: the device is kept');",
        "Verb := 'forget';",
    ] {
        assert!(
            uninstall.contains(wanted),
            "DriverUninstallStep lacks {wanted}"
        );
    }
    let verb_done = routine(
        &common,
        "function DriverVerbDone(const Verb: String; Code: Integer; const Lines: TArrayOfString): Boolean;",
    );
    assert!(verb_done.contains("15:\n      // R2d: CrossFX runs in a session nobody is at; the device is kept.\n      UninstallNote := CustomMessage('FxvadKeptElsewhere');"));
    // The .msi and setup both distinguish exit 4 (foreign driver: question) from 15 (unattended).
    let wxs = text("crossfx.wxs");
    assert!(wxs.contains("else if !e!==15 (%h forget)"));
}

/// The CI legs (driver-legs.ps1) also exercise the declined marker: after removing the feature the
/// marker must be 1, a same-version upgrade must not restore the driver or lose the marker, and a
/// real uninstall must remove it with the other installer values.
#[test]
fn the_driver_legs_check_the_declined_marker_after_removal_upgrade_and_uninstall() {
    let legs = text("driver-legs.ps1");
    for wanted in [
        "'FxvadOutcomeTime', 'FxvadDeclined'",
        "$name's Modify did not record the declined marker",
        "Assert (-not (Test-ActionRan $declinedText 'FxvadInstall'))",
        "$name's upgrade after the removal lost the declined marker",
        "Install-Msi $firstCiServerMsi '' $declinedLog",
    ] {
        assert!(legs.contains(wanted), "driver-legs.ps1 lacks {wanted}");
    }
}
