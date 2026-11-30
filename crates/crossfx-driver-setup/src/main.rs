//! `crossfx-driver-setup.exe` (the library's docs). Windows only: elsewhere it says so and exits.

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    crossfx_driver_setup::main_entry()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("crossfx-driver-setup runs on Windows only");
    std::process::exit(1);
}
