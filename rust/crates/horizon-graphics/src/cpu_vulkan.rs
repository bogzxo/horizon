//! Keeps Mesa's Vulkan driver for the CPU, lavapipe, from ending the program. It is what a Linux computer without a Vulkan
//! driver of its card draws with.
//!
//! lavapipe makes machine code with LLVM, for vectors as wide as the processor has them. With 256 bits, LLVM ends the whole
//! program at the first 3D scene with "LLVM ERROR: Cannot emit physreg copy instruction". That was seen with Mesa 26.3.3 and
//! LLVM 23.1.7. With 128 bits the same scene is drawn. Only Mesa's renderers for the CPU read the variable, so a graphics card
//! draws as before.
#![allow(unsafe_code)]

use std::ffi::{OsStr, OsString};

const SETTING: &str = "LP_NATIVE_VECTOR_WIDTH";

/// The width to set, or `None` where the user has set one.
fn width(set: Option<OsString>) -> Option<&'static OsStr> {
    set.is_none().then_some(OsStr::new("128"))
}

/// To be called first of all in `main`, before there is a second thread. What the program starts gets the setting too.
pub fn limit_vector_width() {
    if let Some(width) = width(std::env::var_os(SETTING)) {
        // SAFETY: Nobody else reads or changes the environment meanwhile, since this is the first line of `main` and there is no
        // other thread. `the_programs_call_it_first` checks that for the programs of the engine.
        unsafe { std::env::set_var(SETTING, width) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vectors_have_128_bits_unless_the_user_says_otherwise() {
        assert_eq!(width(None), Some(OsStr::new("128")));
        for own in ["256", "128", ""] {
            assert_eq!(width(Some(own.into())), None, "{own:?}");
        }
    }

    #[test]
    fn the_programs_call_it_first() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for program in ["src/bin/horizon_player.rs", "crates/horizon-app/src/main.rs"] {
            let text = std::fs::read_to_string(root.join(program)).unwrap();
            let main = text.split_once("\nfn main() -> ExitCode {").unwrap().1;
            let mut lines = main.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with("//"));
            assert_eq!(lines.next(), Some("#[cfg(target_os = \"linux\")]"), "{program}");
            assert_eq!(lines.next(), Some("horizon::graphics::cpu_vulkan::limit_vector_width();"), "{program}");
        }
    }
}
