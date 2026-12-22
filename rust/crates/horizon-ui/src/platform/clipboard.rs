//! Read native clipboard text on an explicit Paste action.
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn read(program: &str, args: &[&str]) -> Option<String> {
    let output = horizon_tooling::process::hidden(program)
        .args(args)
        .output()
        .ok()?;
    if output.status.success() {
        String::from_utf8(output.stdout).ok()
    } else {
        None
    }
}

#[cfg(target_os = "macos")]
fn read_native_text() -> Option<String> {
    read("/usr/bin/pbpaste", &["-Prefer", "txt"])
}

#[cfg(target_os = "windows")]
fn read_native_text() -> Option<String> {
    read(
        "powershell.exe",
        &[
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Console]::OutputEncoding = [Text.Encoding]::UTF8; [Console]::Write((Get-Clipboard -Raw))",
        ],
    )
}

#[cfg(target_os = "linux")]
fn read_native_text() -> Option<String> {
    read("wl-paste", &["--no-newline"])
        .or_else(|| read("xclip", &["-selection", "clipboard", "-out"]))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn read_native_text() -> Option<String> {
    None
}

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_TEXT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

pub(crate) fn read_text() -> Option<String> {
    #[cfg(test)]
    if let Some(text) = TEST_TEXT.with(|slot| slot.take()) {
        return Some(text);
    }
    read_native_text()
}
