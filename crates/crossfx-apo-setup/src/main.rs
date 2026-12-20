//! `crossfx-apo-setup.exe` (the library's docs). Windows only: elsewhere it says so and exits 1.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    crossfx_apo_setup::main_entry()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("crossfx-apo-setup runs on Windows only");
    std::process::exit(1);
}
