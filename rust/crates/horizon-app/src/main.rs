//! Runs HIDL programs that have a window.
//!
//! It does all that `hidl` does, with the same command line, and shows the windows that a program asks for with `ui.run`. `hidl run`
//! starts it by itself for such a program. A program that was published is this one with the scripts behind it, so it needs nothing
//! else.
//!
//! The program has the thread, and lends it to the [`desk`] whenever it waits. The machine of the scripts goes along, see
//! [`lent`], so what somebody does in the window calls the scripts at once and is on the screen in the same frame.

mod asks;
mod desk;
mod lent;
mod look;
mod saves;
mod steps;
mod tree;
mod window;

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    horizon::graphics::cpu_vulkan::limit_vector_width();
    horizon::core::allow_many_open_files();
    hidl_std::ui::set_host(Some(Box::new(desk::Desk::new())));
    let code = match hidl_cli::run_bundled_self() {
        Some(Ok(code)) => code,
        Some(Err(why)) => {
            eprintln!("{why}");
            asks::tell_failure(&why);
            1
        }
        None => hidl_cli::run_cli_args(std::env::args_os().skip(1)),
    };
    hidl_std::ui::set_host(None);
    ExitCode::from(code.clamp(0, 255) as u8)
}
