//! Keeps Mesa's Vulkan driver for the CPU, lavapipe, from ending the program. It is what a Linux computer without a Vulkan
//! driver of its card draws with.
//!
//! lavapipe makes machine code with LLVM. In a 3D scene, that code or LLVM itself ends the whole program with some versions:
//!
//! | Mesa | LLVM | Vectors | Optimizer | Result |
//! | --- | --- | --- | --- | --- |
//! | 26.3.3 | 23.1.7 | 256 bits | on | "LLVM ERROR: Cannot emit physreg copy instruction" |
//! | 26.3.3 | 23.1.7 | 128 bits | on | drawn |
//! | 25.2.8, of Ubuntu 24.04 | 20.1.2 | 256 bits | on | the same error, or a segmentation fault without mesh shaders |
//! | 25.2.8, of Ubuntu 24.04 | 20.1.2 | 256 bits | off | segmentation fault |
//! | 25.2.8, of Ubuntu 24.04 | 20.1.2 | 128 bits | on | segmentation fault, whatever the renderer does without |
//! | 25.2.8, of Ubuntu 24.04 | 20.1.2 | 128 bits | off | drawn |
//!
//! So both are set, before Mesa is loaded and its version could be known. Only Mesa's renderers for the CPU read the variables, so
//! a graphics card draws as before. With mesh shaders the 25.2.8 leaves out the ground, see [`Caps3D::that_work_on`].
//!
//! [`Caps3D::that_work_on`]: crate::Caps3D::that_work_on
#![allow(unsafe_code)]

use std::ffi::OsString;

/// The width of the vectors in bits, and what LLVM leaves out.
const SETTINGS: [(&str, &str); 2] = [("LP_NATIVE_VECTOR_WIDTH", "128"), ("GALLIVM_PERF", "nopt")];

/// Those to set. One that the user has set stays.
fn missing(set: impl Fn(&str) -> Option<OsString>) -> impl Iterator<Item = (&'static str, &'static str)> {
    SETTINGS.into_iter().filter(move |(name, _)| set(name).is_none())
}

/// To be called first of all in `main`, before there is a second thread. What the program starts gets the setting too.
pub fn limit_vector_width() {
    for (name, value) in missing(|name| std::env::var_os(name)) {
        // SAFETY: Nobody else reads or changes the environment meanwhile, since this is the first line of `main` and there is no
        // other thread. `the_programs_call_it_first` checks that for the programs of the engine.
        unsafe { std::env::set_var(name, value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_user_has_set_stays() {
        let names = |own: &str| missing(|name| (name == own).then(OsString::new)).map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(""), ["LP_NATIVE_VECTOR_WIDTH", "GALLIVM_PERF"]);
        assert_eq!(names("LP_NATIVE_VECTOR_WIDTH"), ["GALLIVM_PERF"]);
        assert_eq!(names("GALLIVM_PERF"), ["LP_NATIVE_VECTOR_WIDTH"]);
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
