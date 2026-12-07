//! Where Windows looks for the DLLs `crossfx.exe` imports: System32 alone
//! (`/DEPENDENTLOADFLAG:0x800`, `build.rs`), read from the built file as T-B6 reads the driver
//! helper's (`packaging/windows/payload-checks.ps1`). The file is read and never run.

#![cfg(all(windows, target_env = "msvc"))]

use std::path::PathBuf;

/// The parts of a 64-bit PE image the test reads.
struct Image(Vec<u8>);

impl Image {
    fn u16(&self, at: usize) -> u16 {
        u16::from_le_bytes(self.0[at..at + 2].try_into().expect("two bytes"))
    }

    fn u32(&self, at: usize) -> usize {
        u32::from_le_bytes(self.0[at..at + 4].try_into().expect("four bytes")) as usize
    }

    /// The optional header, after the signature and the file header.
    fn optional(&self) -> usize {
        let pe = self.u32(0x3C);
        assert_eq!(&self.0[pe..pe + 4], b"PE\0\0");
        assert_eq!(self.u16(pe + 24), 0x20B, "PE32+");
        pe + 24
    }

    /// The file offset of a relative virtual address.
    fn offset(&self, rva: usize) -> usize {
        let optional = self.optional();
        let sections = optional + usize::from(self.u16(optional - 4));
        (0..usize::from(self.u16(optional - 18)))
            .map(|at| sections + 40 * at)
            .find_map(|header| {
                let start = self.u32(header + 12);
                let size = self.u32(header + 8).max(self.u32(header + 16));
                (start..start + size)
                    .contains(&rva)
                    .then(|| rva - start + self.u32(header + 20))
            })
            .expect("an address in a section")
    }

    /// The file offset of data directory `index`.
    fn directory(&self, index: usize) -> usize {
        self.offset(self.u32(self.optional() + 112 + 8 * index))
    }

    /// `DependentLoadFlags` of the load configuration.
    fn dependent_load_flags(&self) -> u16 {
        let configuration = self.directory(10);
        assert!(self.u32(configuration) >= 80, "the field is there");
        self.u16(configuration + 78)
    }

    /// The DLLs imported statically, in small letters.
    fn imports(&self) -> Vec<String> {
        let first = self.directory(1);
        (0..)
            .map(|at| self.u32(first + 20 * at + 12))
            .take_while(|name| *name != 0)
            .map(|name| {
                let start = self.offset(name);
                let name = self.0[start..].split(|byte| *byte == 0).next();
                String::from_utf8_lossy(name.unwrap_or_default()).to_lowercase()
            })
            .collect()
    }
}

#[test]
fn crossfx_exe_finds_its_dlls_in_system32_alone_and_they_are_all_there() {
    let image = Image(std::fs::read(env!("CARGO_BIN_EXE_crossfx")).expect("crossfx.exe"));
    assert_eq!(image.dependent_load_flags(), 0x800);

    let windows = std::env::var_os("SystemRoot").map(PathBuf::from);
    let system32 = windows.expect("SystemRoot").join("System32");
    let imports = image.imports();
    assert!(imports.contains(&"kernel32.dll".to_owned()), "{imports:?}");
    // The API sets are the loader's own and no files.
    let missing: Vec<_> = imports
        .iter()
        .filter(|dll| !dll.starts_with("api-ms-") && !dll.starts_with("ext-ms-"))
        .filter(|dll| !system32.join(dll).is_file())
        .collect();
    assert!(
        missing.is_empty(),
        "with /DEPENDENTLOADFLAG:0x800 crossfx.exe does not start without {missing:?} in System32"
    );
}
