//! Turns the captured state of a crashed app into text without private details.

use anyhow::{Context, Result};
use minidump::{Minidump, MinidumpModuleList, MinidumpSystemInfo, Module};
use minidump_unwind::{StackFrame, debuginfo::DebugInfoSymbolProvider};
use object::{Object, SymbolMap, SymbolMapName};
use std::{fmt::Write as _, fs, path::Path};

/// A crash from endless recursion has thousands, which all look the same.
const MAX_FRAMES: usize = 64;

/// Describes why the app crashed and where. Only has the reason, and the names of functions and
/// modules with offsets: the state itself can hold anything that was in the app's memory.
pub fn describe(state: Vec<u8>) -> Result<String> {
    let state = Minidump::read(state).context("We couldn't read the crashed app's state")?;
    let system = state.get_stream::<MinidumpSystemInfo>()?;
    let modules = state.get_stream::<MinidumpModuleList>()?;
    let crash = futures_executor::block_on(async {
        let unwinder = DebugInfoSymbolProvider::new(&system, &modules).await;
        minidump_processor::process_minidump(&state, &unwinder).await
    })?;
    let reason = crash
        .exception_info
        .map_or_else(|| "unknown".to_owned(), |it| it.reason.to_string());
    let thread = crash
        .requesting_thread
        .and_then(|thread| crash.threads.get(thread))
        .context("The crashed app's state doesn't say which thread crashed")?;

    // Only the app itself can have names. Without them, the offsets are still useful.
    let app_path = std::env::current_exe()?;
    let app = fs::read(&app_path)?;
    let app = object::File::parse(&*app)?;
    let names = Names {
        path: &app_path,
        base: app.relative_address_base(),
        functions: app.symbol_map(),
    };

    let mut text = format!("Crash: {reason}\n\n");
    for (number, frame) in thread.frames.iter().take(MAX_FRAMES).enumerate() {
        writeln!(text, "{number:>4}: {}", names.describe(frame))?;
    }
    if thread.frames.len() > MAX_FRAMES {
        writeln!(text, "      and {} more", thread.frames.len() - MAX_FRAMES)?;
    }
    Ok(text)
}

/// The app's own functions.
struct Names<'a> {
    path: &'a Path,
    /// The address that offsets in the file count from.
    base: u64,
    functions: SymbolMap<SymbolMapName<'a>>,
}

impl Names<'_> {
    fn describe(&self, frame: &StackFrame) -> String {
        let Some(module) = &frame.module else {
            return "unknown".to_owned();
        };
        let path = module.code_file();
        // The folders can have the user's name. These paths are always from this computer.
        let file = path.rsplit(['/', '\\']).next().unwrap_or_default();
        let offset = frame.instruction.saturating_sub(module.base_address());
        let function = (Path::new(&*path) == self.path)
            .then(|| self.functions.before(self.base + offset))
            .flatten()
            .map(|function| demangle(function.name()));
        match function {
            Some(function) => format!("{file}+{offset:#x} {function}"),
            None => format!("{file}+{offset:#x}"),
        }
    }
}

/// Turns the name that a compiler gave a function back into the one in the code.
fn demangle(name: &str) -> String {
    // macOS adds an underscore to every name.
    let names = [name, name.strip_prefix('_').unwrap_or(name)];
    for name in names {
        if let Ok(rust) = rustc_demangle::try_demangle(name) {
            return format!("{rust:#}");
        }
        if let Ok(cpp) = cpp_demangle::Symbol::new(name)
            && let Ok(cpp) = cpp.demangle()
        {
            return cpp;
        }
    }
    name.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_functions_like_the_code_does() {
        for (name, expected) in [
            (
                "_ZN11rbittorrent7Session5pauseEl",
                "rbittorrent::Session::pause(long)",
            ),
            (
                "__ZN11rbittorrent7Session5pauseEl",
                "rbittorrent::Session::pause(long)",
            ),
            (
                "_ZN3std2io5stdio6_print17h0123456789abcdefE",
                "std::io::stdio::_print",
            ),
            ("main", "main"),
        ] {
            assert_eq!(demangle(name), expected);
        }
    }

    #[test]
    fn refuses_a_damaged_state() {
        assert!(describe(vec![0; 100]).is_err());
    }
}
