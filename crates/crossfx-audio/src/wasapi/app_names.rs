//! Executable descriptions (`FileDescription`) read off the control thread (item 3.6, design S
//! §2.1): the names worker `crossfx-app-names`.
//!
//! Reading a version resource touches the file, possibly on a slow or network drive, so it never
//! happens on the control thread. Until an answer arrives the caller uses the program's own name
//! without `.exe`, which is enough to match a rule.

use std::collections::HashSet;

use crossbeam_channel::{Receiver, Sender, unbounded};

/// The control thread's end of the names worker.
pub(crate) trait NameReader: Send {
    /// Ask for the description of the executable at `path`; ignored when already asked.
    fn request(&mut self, path: &str);
    /// Answers that arrived since the last poll: the path, and its description when it has one.
    fn poll(&mut self) -> Vec<(String, Option<String>)>;
}

/// The real worker: one thread reading descriptions and a pair of channels.
pub(crate) struct Reader {
    requests: Sender<String>,
    answers: Receiver<(String, Option<String>)>,
    asked: HashSet<String>,
}

impl Reader {
    /// Start the worker thread (`crossfx-app-names`), `None` when no thread can be started.
    pub(crate) fn spawn() -> Option<Self> {
        let (requests, incoming) = unbounded::<String>();
        let (answers_out, answers) = unbounded::<(String, Option<String>)>();
        std::thread::Builder::new()
            .name("crossfx-app-names".to_owned())
            .spawn(move || {
                while let Ok(path) = incoming.recv() {
                    let description = file_description(&path);
                    if answers_out.send((path, description)).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        Some(Self {
            requests,
            answers,
            asked: HashSet::new(),
        })
    }
}

impl NameReader for Reader {
    fn request(&mut self, path: &str) {
        if self.asked.insert(path.to_owned()) {
            let _ = self.requests.send(path.to_owned());
        }
    }

    fn poll(&mut self) -> Vec<(String, Option<String>)> {
        self.answers.try_iter().collect()
    }
}

/// The `FileDescription` version-resource string of the executable at `path`, trimmed; `None`
/// when the file has no version resource, no description, or cannot be read.
#[allow(unsafe_code)]
fn file_description(path: &str) -> Option<String> {
    use std::ffi::c_void;

    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };
    use windows_core::PCWSTR;

    let path_wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `path_wide` is a NUL-terminated wide string alive for the call; the size query
    // writes no buffer. The block is allocated as `u64`s for alignment and is large enough for
    // `size` bytes, as `GetFileVersionInfoW` requires.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path_wide.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0_u64; (size as usize).div_ceil(8).max(1)];
        GetFileVersionInfoW(
            PCWSTR(path_wide.as_ptr()),
            Some(0),
            size,
            block.as_mut_ptr().cast::<c_void>(),
        )
        .ok()?;

        // The first language and code page the resource lists.
        let translation_key: Vec<u16> = "\\VarFileInfo\\Translation"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut pointer: *mut c_void = std::ptr::null_mut();
        let mut length: u32 = 0;
        if !VerQueryValueW(
            block.as_ptr().cast::<c_void>(),
            PCWSTR(translation_key.as_ptr()),
            &raw mut pointer,
            &raw mut length,
        )
        .as_bool()
            || pointer.is_null()
            || length < 4
        {
            return None;
        }
        // SAFETY: `pointer` points to `length` bytes of WORDs inside the version block. Only the
        // first language/code page pair is read.
        let words = std::slice::from_raw_parts(pointer.cast::<u16>(), (length as usize) / 2);
        let language = *words.first()?;
        let code_page = *words.get(1)?;
        let key = format!("\\StringFileInfo\\{language:04x}{code_page:04x}\\FileDescription");
        let key_wide: Vec<u16> = key.encode_utf16().chain(std::iter::once(0)).collect();
        let mut text_pointer: *mut c_void = std::ptr::null_mut();
        let mut text_length: u32 = 0;
        if !VerQueryValueW(
            block.as_ptr().cast::<c_void>(),
            PCWSTR(key_wide.as_ptr()),
            &raw mut text_pointer,
            &raw mut text_length,
        )
        .as_bool()
            || text_pointer.is_null()
            || text_length == 0
        {
            return None;
        }
        // SAFETY: for a string value `VerQueryValueW` returns a pointer to a NUL-terminated
        // UTF-16 string and its length in characters; it lives inside `block`.
        let chars = std::slice::from_raw_parts(text_pointer.cast::<u16>(), text_length as usize);
        let end = chars.iter().position(|&c| c == 0).unwrap_or(chars.len());
        let text = String::from_utf16_lossy(&chars[..end]).trim().to_owned();
        (!text.is_empty()).then_some(text)
    }
}

/// The program's own name without a trailing `.exe` (in any case) — what a key is called until
/// the description arrives, and what it falls back to when the file has none.
#[must_use]
pub(crate) fn program_display_name(binary: &str) -> String {
    let binary = binary.trim();
    let bytes = binary.as_bytes();
    // Check the ASCII suffix on bytes before slicing: slicing at `len - 4` is only a character
    // boundary when those four bytes really are `.exe`.
    if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".exe") {
        binary[..binary.len() - 4].to_owned()
    } else {
        binary.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_name_drops_only_a_trailing_exe() {
        assert_eq!(program_display_name("bf6.exe"), "bf6");
        assert_eq!(program_display_name("BF6.EXE"), "BF6");
        assert_eq!(program_display_name("firefox"), "firefox");
        assert_eq!(program_display_name("exe"), "exe");
        // Non-ASCII names never slice through a character.
        assert_eq!(program_display_name("音乐"), "音乐");
        assert_eq!(program_display_name("aЯbc"), "aЯbc");
        assert_eq!(program_display_name("音乐.exe"), "音乐");
        assert_eq!(program_display_name("aЯ.bin"), "aЯ.bin");
    }
}
