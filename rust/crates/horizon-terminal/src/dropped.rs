//! Files dropped on a terminal, as the shell in it reads them: each path quoted the way that shell quotes (only when it
//! has to be), a space between them and one after, the way Windows Terminal pastes a drop. A WSL distribution is handed
//! its own `/mnt` path for a Windows one.
//!
//! This is `TerminalDroppedPaths` of the C# terminal. Nothing here types anything: it makes the text, the pane pastes
//! it. The text never ends in a newline, so a drop is put at the prompt and never run.

/// How a shell quotes, worked out from the command its profile starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Quoting {
    /// sh, bash, zsh, fish: single quotes, a quote in one closed and reopened round an escaped one.
    Posix,
    /// WSL from Windows: a POSIX shell given a `/mnt` path for a drive's.
    Wsl,
    /// PowerShell: single quotes, a quote in one doubled.
    PowerShell,
    /// cmd: double quotes, which can't hold one, a quote in a path can't be on Windows anyway.
    Cmd,
}

impl Quoting {
    /// The shell's name for a caption such as "Paste 2 paths into PowerShell".
    #[must_use]
    pub fn shell_name(self) -> &'static str {
        match self {
            Self::Posix => "the shell",
            Self::Wsl => "WSL",
            Self::PowerShell => "PowerShell",
            Self::Cmd => "cmd",
        }
    }
}

/// The quoting of the shell a profile starts, from its id and its command, the system's usual one when the command is
/// empty (PowerShell on Windows, a POSIX shell elsewhere).
#[must_use]
pub fn quoting_of(id: &str, command: &str) -> Quoting {
    quoting_for(id, command, cfg!(windows))
}

/// [`quoting_of`] for a system that is, or is not, Windows, so what it says doesn't depend on where it is run.
#[must_use]
pub fn quoting_for(id: &str, command: &str, windows: bool) -> Quoting {
    let command = command.to_lowercase();
    let id = id.to_lowercase();
    if id.starts_with("wsl") || command.starts_with("wsl") || command.contains("\\wsl.exe") {
        return Quoting::Wsl;
    }
    if command.contains("pwsh") || command.contains("powershell") {
        return Quoting::PowerShell;
    }
    if command.contains("cmd.exe") || command == "cmd" || id == "cmd" {
        return Quoting::Cmd;
    }
    if command.is_empty() && windows {
        return Quoting::PowerShell;
    }
    Quoting::Posix
}

/// What dropping the paths types into the shell, each quoted, a space after every one.
///
/// Empty paths are left out, as in C#. So is a path with a control character in it (a newline, an escape), which no
/// shell can be told safely: a Linux file name can hold one, and typed into a shell that isn't reading a bracketed
/// paste it would be a key press, a line run or a sequence the terminal acts on. This is the one place the text
/// differs from the C# one.
#[must_use]
pub fn typed<S: AsRef<str>>(paths: impl IntoIterator<Item = S>, quoting: Quoting) -> String {
    let mut typed = String::new();
    for path in paths {
        let path = path.as_ref();
        if path.is_empty() || path.chars().any(char::is_control) {
            continue;
        }
        typed.push_str(&quoted(path, quoting));
        typed.push(' ');
    }
    typed
}

/// A path as the shell reads it, quoted only when there's something in it the shell would take apart.
#[must_use]
pub fn quoted(path: &str, quoting: Quoting) -> String {
    let path = if quoting == Quoting::Wsl {
        in_wsl(path)
    } else {
        path.to_owned()
    };
    if !needs_quotes(&path, quoting) {
        return path;
    }
    match quoting {
        Quoting::Cmd => format!("\"{path}\""),
        Quoting::PowerShell => format!("'{}'", path.replace('\'', "''")),
        Quoting::Posix | Quoting::Wsl => format!("'{}'", path.replace('\'', "'\\''")),
    }
}

/// A Windows path as WSL sees it, `C:\Users\me` to `/mnt/c/Users/me`. Anything else as it is.
#[must_use]
pub fn in_wsl(path: &str) -> String {
    let mut chars = path.chars();
    if let (Some(drive), Some(':')) = (chars.next(), chars.next())
        && drive.is_ascii_alphabetic()
    {
        // Both are one byte each, the rest starts at byte 2
        return format!(
            "/mnt/{}{}",
            drive.to_ascii_lowercase(),
            path[2..].replace('\\', "/")
        );
    }
    path.to_owned()
}

fn needs_quotes(path: &str, quoting: Quoting) -> bool {
    if path.is_empty() {
        return true;
    }
    // What each shell takes apart outside quotes. cmd's set is the one Windows Terminal quotes for
    let special = match quoting {
        Quoting::Cmd => " &()[]{}^=;!'+,`~",
        Quoting::PowerShell => " &()[]{}@$;'`\",#|<>",
        Quoting::Posix | Quoting::Wsl => " &()[]{}$;'`\"\\|<>*?!#~",
    };
    path.chars()
        .any(|c| c.is_whitespace() || special.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shell_is_known_by_the_command_its_profile_starts() {
        for (command, expected) in [
            ("pwsh.exe -NoLogo", Quoting::PowerShell),
            (
                "C:\\Windows\\System32\\WindowsPowerShell\\v1.0\\powershell.exe",
                Quoting::PowerShell,
            ),
            ("C:\\Windows\\System32\\cmd.exe", Quoting::Cmd),
            ("wsl.exe -d Ubuntu", Quoting::Wsl),
            (
                "C:\\Program Files\\Git\\bin\\bash.exe --login -i",
                Quoting::Posix,
            ),
            ("/bin/zsh -l", Quoting::Posix),
        ] {
            assert_eq!(quoting_for("shell", command, true), expected, "{command}");
            assert_eq!(quoting_for("shell", command, false), expected, "{command}");
        }
    }

    #[test]
    fn a_profile_without_a_command_is_the_systems_usual_shell() {
        assert_eq!(quoting_for("shell", "", true), Quoting::PowerShell);
        assert_eq!(quoting_for("shell", "", false), Quoting::Posix);
        assert_eq!(quoting_for("wsl-ubuntu", "", false), Quoting::Wsl);
        assert_eq!(quoting_for("cmd", "", false), Quoting::Cmd);
    }

    #[test]
    fn a_path_with_nothing_special_in_it_is_typed_as_it_is() {
        assert_eq!(
            quoted("C:\\code\\main.cs", Quoting::PowerShell),
            "C:\\code\\main.cs"
        );
        assert_eq!(
            quoted("C:\\code\\main.cs", Quoting::Cmd),
            "C:\\code\\main.cs"
        );
        assert_eq!(
            quoted("/home/me/main.cs", Quoting::Posix),
            "/home/me/main.cs"
        );
    }

    #[test]
    fn a_path_with_a_space_is_quoted_the_way_each_shell_quotes() {
        assert_eq!(
            quoted("C:\\my code\\a.cs", Quoting::Cmd),
            "\"C:\\my code\\a.cs\""
        );
        assert_eq!(
            quoted("C:\\my code\\a.cs", Quoting::PowerShell),
            "'C:\\my code\\a.cs'"
        );
        assert_eq!(
            quoted("/home/me/my code", Quoting::Posix),
            "'/home/me/my code'"
        );
    }

    #[test]
    fn a_quote_in_a_path_is_escaped_inside_the_quotes() {
        assert_eq!(
            quoted("C:\\it's\\a.cs", Quoting::PowerShell),
            "'C:\\it''s\\a.cs'"
        );
        assert_eq!(quoted("/tmp/it's", Quoting::Posix), "'/tmp/it'\\''s'");
    }

    #[test]
    fn wsl_is_handed_the_mnt_path_of_a_windows_one() {
        assert_eq!(
            quoted("C:\\Users\\me\\a.cs", Quoting::Wsl),
            "/mnt/c/Users/me/a.cs"
        );
        assert_eq!(
            quoted("D:\\my files\\a.cs", Quoting::Wsl),
            "'/mnt/d/my files/a.cs'"
        );
        // What isn't a drive's is as it is
        assert_eq!(in_wsl("/home/me"), "/home/me");
        assert_eq!(in_wsl("é:\\x"), "é:\\x");
        assert_eq!(in_wsl("C"), "C");
    }

    #[test]
    fn several_paths_are_typed_with_a_space_after_each() {
        assert_eq!(
            typed(["C:\\a.cs", "C:\\b c.cs", ""], Quoting::PowerShell),
            "C:\\a.cs 'C:\\b c.cs' "
        );
    }

    #[test]
    fn a_path_a_shell_cannot_be_told_safely_is_left_out() {
        let typed = typed(["a\nb", "esc\u{1b}[31m", "ok", "tab\there"], Quoting::Posix);
        assert_eq!(typed, "ok ");
        assert!(!typed.contains('\n') && !typed.contains('\r'));
    }

    #[test]
    fn unicode_and_every_special_character_are_kept_whole() {
        assert_eq!(
            quoted("/tmp/日本語/ファイル", Quoting::Posix),
            "/tmp/日本語/ファイル"
        );
        assert_eq!(quoted("/tmp/日本 語", Quoting::Posix), "'/tmp/日本 語'");
        for special in "&()[]{}$;`\"\\|<>*?!#~".chars() {
            let path = format!("/tmp/a{special}b");
            assert_eq!(
                quoted(&path, Quoting::Posix),
                format!("'{path}'"),
                "{special}"
            );
        }
        // A tilde is the shell's home only at the start of a word, and still quoted in the middle, as C# does
        assert_eq!(quoted("~/x", Quoting::Posix), "'~/x'");
    }
}
