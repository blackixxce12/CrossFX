//! T-U26 (driver design rev 3 §7.1): the place check on the real file system — a scratch "Program
//! Files" with the helper's image in its `CrossFX` folder, a copy of it in another folder, a
//! junction from elsewhere into the place, a place that is itself a junction to elsewhere, an 8.3
//! spelling of the image and of the known folder — and the known folder in a child process whose
//! `ProgramFiles` variable is forged: only the real installed image passes.
//!
//! The scratch tree is rooted at the long spelling of its folder, whatever `TMP` looks like (a
//! profile with a non-ASCII name gets `TEMP=C:\Users\836D~1\…`, GitHub's runners
//! `C:\Users\RUNNER~1\…`), so each row tests the spelling it names; the 8.3 spellings are made
//! on purpose by the rows about them (the gate on wave 2, g1).
//!
//! Everything here reads, or writes inside the test's own scratch folder (under the target
//! directory's `test-tmp` when `TMP` points there): no file of Program Files is touched, and the
//! junctions point only at scratch folders.

#![cfg(windows)]

use std::path::{Path, PathBuf};
use std::process::Command;

use crossfx_core::test_support::ScratchDir;
use crossfx_hardening::place::{
    self, PlaceRefusal, check_place, check_place_in, program_files, verdict,
};

const NAME: &str = "crossfx-driver-setup.exe";

/// The child's switch: set, the child test reports instead of being skipped.
const CHILD: &str = "CROSSFX_HARDENING_PLACE_CHILD";

/// A scratch "Program Files" with `CrossFX\<NAME>` in it, and a user's folder beside it.
struct Tree {
    _scratch: ScratchDir,
    program_files: PathBuf,
    user: PathBuf,
}

impl Tree {
    fn new() -> Self {
        let scratch = ScratchDir::new("hardening-place");
        // The long spelling, so a `TMP` with 8.3 components does not change what a row tests.
        let root = PathBuf::from(place::long_path(scratch.path()).expect("scratch long path"));
        let program_files = root.join("Program Files");
        let user = root.join("user");
        std::fs::create_dir_all(program_files.join("CrossFX")).expect("place folder");
        std::fs::create_dir_all(&user).expect("user folder");
        std::fs::write(
            program_files.join("CrossFX").join(NAME),
            b"MZ not a real image",
        )
        .expect("image");
        Self {
            _scratch: scratch,
            program_files,
            user,
        }
    }

    fn image(&self) -> PathBuf {
        self.program_files.join("CrossFX").join(NAME)
    }
}

/// `mklink /J <link> <target>`: a directory junction (no privilege needed).
fn junction(link: &Path, target: &Path) {
    let status = Command::new("cmd")
        .args(["/D", "/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("cmd runs");
    assert!(
        status.status.success(),
        "mklink /J failed: {}",
        String::from_utf8_lossy(&status.stderr)
    );
}

/// `GetShortPathNameW`: the 8.3 spelling of `path`, the same path where the volume keeps none.
#[allow(unsafe_code)]
fn short_path(path: &Path) -> PathBuf {
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows_core::PCWSTR;
    let wide: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut buffer = vec![0_u16; 1024];
    // SAFETY: a NUL-terminated wide string and a writable buffer, both outliving the call.
    let written =
        unsafe { GetShortPathNameW(PCWSTR(wide.as_ptr()), Some(buffer.as_mut_slice())) } as usize;
    assert!(written > 0 && written < buffer.len(), "GetShortPathNameW");
    PathBuf::from(String::from_utf16_lossy(&buffer[..written]))
}

#[test]
fn the_installed_image_passes_and_names_its_final_path() {
    let tree = Tree::new();
    let image = check_place_in(&tree.program_files, &tree.image(), NAME).expect("in place");
    assert!(place::same_path(
        &image.to_string_lossy(),
        &place::normalize(
            &std::fs::canonicalize(tree.image())
                .unwrap()
                .to_string_lossy()
        )
        .unwrap()
    ));
    assert!(!image.to_string_lossy().starts_with(r"\\?\"));
}

#[test]
fn a_copy_in_a_user_writable_folder_is_refused() {
    let tree = Tree::new();
    let copy = tree.user.join(NAME);
    std::fs::copy(tree.image(), &copy).expect("copy");
    assert!(matches!(
        check_place_in(&tree.program_files, &copy, NAME),
        Err(PlaceRefusal::NotInPlace { .. })
    ));
    // Also a copy in a CrossFX folder of the user's own.
    let crossfx = tree.user.join("CrossFX");
    std::fs::create_dir_all(&crossfx).expect("folder");
    std::fs::copy(tree.image(), crossfx.join(NAME)).expect("copy");
    assert!(matches!(
        check_place_in(&tree.program_files, &crossfx.join(NAME), NAME),
        Err(PlaceRefusal::NotInPlace { .. })
    ));
}

#[test]
fn a_junction_from_elsewhere_into_the_place_is_refused() {
    let tree = Tree::new();
    let link = tree.user.join("j");
    junction(&link, &tree.program_files.join("CrossFX"));
    let through = link.join(NAME);
    // The file system does lead to the real image…
    assert_eq!(
        std::fs::canonicalize(&through).unwrap(),
        std::fs::canonicalize(tree.image()).unwrap()
    );
    // …but the process would have been started from the user's folder.
    assert!(matches!(
        check_place_in(&tree.program_files, &through, NAME),
        Err(PlaceRefusal::ThroughReparsePoint { .. })
    ));
}

#[test]
fn a_place_that_is_a_junction_to_elsewhere_is_refused() {
    let tree = Tree::new();
    let elsewhere = tree.user.join("evil");
    std::fs::create_dir_all(&elsewhere).expect("folder");
    std::fs::write(elsewhere.join(NAME), b"MZ the user's").expect("image");
    let other_pf = tree.user.join("pf");
    std::fs::create_dir_all(&other_pf).expect("folder");
    junction(&other_pf.join("CrossFX"), &elsewhere);
    assert!(matches!(
        check_place_in(&other_pf, &other_pf.join("CrossFX").join(NAME), NAME),
        Err(PlaceRefusal::ThroughReparsePoint { .. })
    ));
}

#[test]
fn a_program_files_folder_that_is_itself_a_junction_still_passes() {
    // An administrator who moved Program Files with a junction: only the known folder is
    // resolved on the expected side, so the installed image under it is still in place.
    let tree = Tree::new();
    let moved = tree.user.join("moved-pf");
    junction(&moved, &tree.program_files);
    assert!(check_place_in(&moved, &moved.join("CrossFX").join(NAME), NAME).is_ok());
}

#[test]
fn an_8_3_spelling_of_the_installed_image_passes() {
    let tree = Tree::new();
    let short = short_path(&tree.image());
    if short == tree.image() {
        // The volume keeps no 8.3 names: the row is the verdict's (`place` unit tests).
        eprintln!("no 8.3 names on this volume: {}", short.display());
    } else {
        assert!(short.to_string_lossy().contains('~'), "{}", short.display());
    }
    assert!(check_place_in(&tree.program_files, &short, NAME).is_ok());
    // And an 8.3 spelling of a copy is still a copy.
    let copy = tree.user.join(NAME);
    std::fs::copy(tree.image(), &copy).expect("copy");
    assert!(matches!(
        check_place_in(&tree.program_files, &short_path(&copy), NAME),
        Err(PlaceRefusal::NotInPlace { .. })
    ));
}

/// The 8.3 spelling of `path`, or `None` (said on stderr) where its volume keeps no 8.3 names:
/// there no path has another spelling, so the rows about one have nothing to test.
fn spelt_short(path: &Path) -> Option<PathBuf> {
    let short = short_path(path);
    if short == path {
        eprintln!("no 8.3 name on this volume: {}", short.display());
        return None;
    }
    assert!(short.to_string_lossy().contains('~'), "{}", short.display());
    Some(short)
}

#[test]
fn a_known_folder_spelt_in_8_3_judges_as_its_long_spelling() {
    // g1: the known folder's 8.3 components are expanded like the started path's. Without that, a
    // correct place was refused as a reparse point, and a junction to elsewhere read as a copy.
    let tree = Tree::new();
    let Some(known) = spelt_short(&tree.program_files) else {
        return;
    };
    let facts = place::resolve(&known, &tree.image()).expect("resolved");
    assert!(
        place::same_path(
            &place::normalize(&facts.known_folder).unwrap(),
            &tree.program_files.to_string_lossy()
        ),
        "{facts:?}"
    );
    // The installed image passes, started by its long spelling or its 8.3 one.
    check_place_in(&known, &tree.image(), NAME).expect("long started path");
    check_place_in(&known, &short_path(&tree.image()), NAME).expect("8.3 started path");
    // A copy is still a copy.
    let copy = tree.user.join(NAME);
    std::fs::copy(tree.image(), &copy).expect("copy");
    assert!(matches!(
        check_place_in(&known, &copy, NAME),
        Err(PlaceRefusal::NotInPlace { .. })
    ));
    // A junction from elsewhere into the place is still refused as one.
    let link = tree.user.join("j");
    junction(&link, &tree.program_files.join("CrossFX"));
    assert!(matches!(
        check_place_in(&known, &link.join(NAME), NAME),
        Err(PlaceRefusal::ThroughReparsePoint { .. })
    ));
    // And a place that is a junction to elsewhere, its known folder spelt in 8.3.
    let elsewhere = tree.user.join("evil");
    std::fs::create_dir_all(&elsewhere).expect("folder");
    std::fs::write(elsewhere.join(NAME), b"MZ the user's").expect("image");
    let other_pf = tree.user.join("other program files");
    std::fs::create_dir_all(&other_pf).expect("folder");
    junction(&other_pf.join("CrossFX"), &elsewhere);
    if let Some(other_known) = spelt_short(&other_pf) {
        assert!(matches!(
            check_place_in(&other_known, &other_pf.join("CrossFX").join(NAME), NAME),
            Err(PlaceRefusal::ThroughReparsePoint { .. })
        ));
    }
}

#[test]
fn the_real_known_folder_spelt_in_8_3_is_long_named_by_resolve() {
    // The same on this machine's real Program Files, which the system volume names in 8.3 too
    // (`PROGRA~1`) wherever it keeps 8.3 names — whatever the scratch folder's volume does. Only
    // read: the folder's attributes and its final path.
    let real = program_files().expect("known folder");
    let Some(known) = spelt_short(&real) else {
        return;
    };
    let exe = std::env::current_exe().expect("test binary");
    let facts = place::resolve(&known, &exe).expect("resolved");
    assert!(
        place::same_path(
            &place::normalize(&facts.known_folder).unwrap(),
            &place::normalize(&place::long_path(&real).unwrap()).unwrap()
        ),
        "{facts:?}"
    );
    // This test binary is a copy, judged so through either spelling.
    assert!(matches!(
        check_place_in(&known, &exe, NAME),
        Err(PlaceRefusal::NotInPlace { .. })
    ));
}

#[test]
fn a_missing_image_is_unresolved() {
    let tree = Tree::new();
    assert!(matches!(
        check_place_in(&tree.program_files, &tree.user.join(NAME), NAME),
        Err(PlaceRefusal::Unresolved { .. })
    ));
}

#[test]
fn this_test_binary_is_not_in_its_place() {
    // The real check on the running image: a test binary in the target directory is a copy.
    assert!(matches!(
        check_place(NAME),
        Err(PlaceRefusal::NotInPlace { .. })
    ));
}

#[test]
fn the_known_folder_ignores_a_forged_program_files_variable() {
    let tree = Tree::new();
    let forged = tree.user.join("forged-pf");
    std::fs::create_dir_all(forged.join("CrossFX")).expect("folder");
    std::fs::write(forged.join("CrossFX").join(NAME), b"MZ the user's").expect("image");
    let real = program_files().expect("known folder");
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "child_reports_the_known_folder",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, forged.join("CrossFX").join(NAME))
        .env("ProgramFiles", &forged)
        .env("ProgramW6432", &forged)
        .env("ProgramFiles(x86)", &forged)
        .env("CommonProgramFiles", &forged)
        .env("CommonProgramW6432", &forged)
        .output()
        .expect("child runs");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "child failed:\n{stdout}");
    let known = stdout
        .lines()
        .find_map(|line| line.split_once("KNOWN=").map(|(_, known)| known))
        .expect("the child reported");
    let variable = stdout
        .lines()
        .find_map(|line| line.split_once("VARIABLE=").map(|(_, value)| value))
        .expect("the child reported");
    // The child did see the forged variable…
    assert!(
        place::same_path(variable, &forged.to_string_lossy()),
        "{variable}"
    );
    // …and the known folder did not follow it.
    assert_eq!(Path::new(known), real.as_path());
    assert!(!place::same_path(known, &forged.to_string_lossy()));
    assert!(stdout.contains("REFUSED=not in place"), "{stdout}");
}

/// The child of the test above: skipped unless [`CHILD`] is set.
#[test]
fn child_reports_the_known_folder() {
    let Some(image) = std::env::var_os(CHILD) else {
        return;
    };
    let known = program_files().expect("known folder");
    println!("KNOWN={}", known.display());
    println!(
        "VARIABLE={}",
        std::env::var("ProgramFiles").unwrap_or_default()
    );
    // An image under the forged folder, judged against the known folder: a copy.
    let image = PathBuf::from(image);
    let facts = place::resolve(&known, &image).expect("resolved");
    match verdict(&facts, NAME) {
        Err(PlaceRefusal::NotInPlace { .. }) => println!("REFUSED=not in place"),
        other => println!("REFUSED=unexpected {other:?}"),
    }
}
