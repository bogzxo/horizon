//! Optional host policy for a live pane. Restoring data never starts a shell.
use super::*;
use horizon_terminal::output_rules::{
    DIM_MIX, OutputColouring, OutputHighlighter, OutputInk, UNDERLINE, plain_output_ink,
};
use horizon_terminal::problems::links::TerminalLink;
use horizon_terminal::problems::{Problem, ProblemReader};
use horizon_terminal::profiles::TerminalProfile;
use horizon_terminal::sessions::SessionPane;
use std::cell::RefCell;

#[derive(Default)]
pub(super) struct Hosting {
    profile: Option<String>,
    folder: Option<String>,
    name: Option<String>,
    pub(super) on_file: Option<Box<dyn FnMut(TerminalLink)>>,
    pub(super) exists: Option<Box<dyn Fn(&str) -> bool>>,
    on_lines: Option<Box<dyn FnMut(&str)>>,
    on_right_click: Option<Box<dyn FnMut()>>,
    on_menu: Option<Box<dyn FnMut(Vec2)>>,
    pub(super) asks_before_lines: bool,
    pub(super) right_click_pastes: bool,
    reader: Option<(ProblemReader, Box<dyn FnMut(Problem)>)>,
    pub(super) rules: Option<OutputHighlighter>,
    pub(super) colouring: RefCell<OutputColouring>,
}

impl SessionPane for TerminalWidget {
    fn profile_id(&self) -> Option<&str> {
        self.hosting.profile.as_deref()
    }
    fn pane_name(&self) -> Option<&str> {
        self.hosting.name.as_deref()
    }
    fn working_directory(&self) -> Option<&str> {
        self.emulator()
            .and_then(|e| e.terminal().working_directory())
            .filter(|p| !p.is_empty())
            .or(self.hosting.folder.as_deref())
    }
}

impl TerminalWidget {
    /// Associate a host-approved profile with this pane, including dropped-file quoting.
    /// The profile's command is never interpreted by session restoration.
    pub fn set_profile(&mut self, profile: Option<&TerminalProfile>, folder: Option<&str>) {
        self.hosting.profile = profile.map(|p| p.id.clone());
        self.hosting.folder = folder
            .or_else(|| profile.and_then(|p| p.working_directory.as_deref()))
            .map(str::to_owned);
        if let Some(p) = profile {
            self.set_shell_command(&p.id, &p.command);
        }
    }
    pub fn set_pane_name(&mut self, name: Option<String>) {
        self.hosting.name = name.filter(|n| !n.is_empty());
    }
    /// Receive a resolved file, line and column on a primary click. The host
    /// decides how to open it. OSC 8 targets retain their normal link action.
    pub fn set_on_file_link(&mut self, callback: impl FnMut(TerminalLink) + 'static) {
        self.hosting.on_file = Some(Box::new(callback));
    }
    /// Called with a text of several lines instead of pasting it, when the shell would run each line at once. The host
    /// asks somebody and hands it to [`paste`](Self::paste).
    pub fn set_on_paste_of_lines(&mut self, callback: impl FnMut(&str) + 'static) {
        self.hosting.on_lines = Some(Box::new(callback));
    }
    pub fn set_asks_before_lines(&mut self, asks: bool) {
        self.hosting.asks_before_lines = asks;
    }
    /// Called on a right click with nothing selected, for the host to paste what the clipboard holds.
    pub fn set_on_right_click_paste(&mut self, callback: impl FnMut() + 'static) {
        self.hosting.on_right_click = Some(Box::new(callback));
    }
    pub fn set_right_click_pastes(&mut self, pastes: bool) {
        self.hosting.right_click_pastes = pastes;
    }
    /// Called with the place of a right click, for the host to show a menu there. With
    /// [`set_right_click_pastes`](Self::set_right_click_pastes) a right click copies and pastes instead.
    pub fn set_on_menu(&mut self, callback: impl FnMut(Vec2) + 'static) {
        self.hosting.on_menu = Some(Box::new(callback));
    }
    pub(super) fn right_click_opens_menu(&mut self, at: Vec2) -> bool {
        if self.hosting.right_click_pastes {
            return false;
        }
        self.hosting.on_menu.as_mut().map(|callback| callback(at)).is_some()
    }
    pub(super) fn right_click_without_selection(&mut self) {
        if self.hosting.right_click_pastes
            && let Some(callback) = &mut self.hosting.on_right_click
        {
            callback();
        }
    }
    /// Pastes `text`, or leaves it to the host to ask first. Whether it was pasted.
    pub fn paste_or_ask(&mut self, text: &str) -> bool {
        // One line with its end is what somebody copied to run it. A program over the whole screen is no shell.
        let modes = self.source.modes();
        let has_lines = text.trim_end_matches(['\r', '\n']).contains(['\r', '\n']);
        if has_lines
            && self.hosting.asks_before_lines
            && !modes.bracketed_paste
            && !modes.alternate_screen
            && let Some(callback) = &mut self.hosting.on_lines
        {
            callback(text);
            return false;
        }
        self.paste(text);
        true
    }
    /// Supply a workspace file lookup instead of the local filesystem.
    pub fn set_link_file_exists(&mut self, exists: impl Fn(&str) -> bool + 'static) {
        self.hosting.exists = Some(Box::new(exists));
    }
    pub fn set_problem_reader(
        &mut self,
        reader: ProblemReader,
        callback: impl FnMut(Problem) + 'static,
    ) {
        self.hosting.reader = Some((reader, Box::new(callback)));
    }
    pub fn clear_problem_reader(&mut self) {
        self.hosting.reader = None;
    }
    pub(super) fn read_problems(&mut self, bytes: &[u8]) {
        if let Some((reader, callback)) = &mut self.hosting.reader {
            reader.set_columns(self.source.columns());
            for mut problem in reader.feed(bytes) {
                let live = self.source.working_directory();
                let folder = live
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .or(self.hosting.folder.as_deref());
                if let Some(file) = horizon_terminal::problems::links::resolve(
                    &problem.file,
                    folder,
                    self.hosting.exists.as_deref(),
                ) {
                    problem.file = file;
                }
                callback(problem);
            }
        }
    }
    pub fn set_output_highlighter(&mut self, rules: Option<OutputHighlighter>) {
        self.hosting.rules = rules;
        self.hosting.colouring.get_mut().invalidate();
    }
    pub fn output_highlighter_mut(&mut self) -> Option<&mut OutputHighlighter> {
        self.hosting.rules.as_mut()
    }

    pub(super) fn output_chars(row: &TermRow) -> impl Iterator<Item = char> + '_ {
        let used = row
            .cells
            .iter()
            .rposition(|c| {
                c.ch != ' ' || !c.combining.is_empty() || c.is_continuation() || c.is_wide()
            })
            .map_or(0, |last| last + 1);
        row.cells[..used].iter().map(|c| {
            if c.is_continuation() {
                'W'
            } else if c.ch != '\0' && u32::from(c.ch) < 0x10000 {
                c.ch
            } else {
                ' '
            }
        })
    }

    /// Colors a cell by the rules for what programs write. A palette is chosen for its ground, and still has reds and blues
    /// that are too dark on it.
    pub(super) fn apply_output_code(
        &self,
        face: &mut Face,
        code: u8,
        cell: &TermCell,
        ground: Color,
        palette: &TerminalPalette,
    ) {
        let default = cell.style.fg == TermColor::Default;
        face.ink = match plain_output_ink(code, default && !cell.style.has(TermAttrs::INVERSE)) {
            OutputInk::Keep => face.ink,
            OutputInk::Ansi(i) => self.readable(palette.ansi[i as usize], ground, READABLE_CONTRAST),
            OutputInk::Dim => {
                let dim = towards(face.ink, palette.background, DIM_MIX);
                self.readable(dim, ground, DIM_CONTRAST)
            }
        };
        if default && code & UNDERLINE != 0 && face.underline == UnderlineKind::None {
            face.underline = UnderlineKind::Single;
            face.underline_color = face.ink;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl TerminalWidget {
    /// Explicitly launch a trusted shell profile, using the pane's current grid.
    /// An invalid profile leaves the old pane attached.
    pub fn spawn_profile(
        &mut self,
        profile: &TerminalProfile,
        folder: Option<&str>,
    ) -> std::io::Result<()> {
        self.spawn_process(profile.process_config(folder)?);
        self.set_profile(Some(profile), folder);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use horizon_terminal::profiles::{ProfileKind, ProfileSet};
    use horizon_terminal::sessions::{PanePlan, Session, SplitPlan};
    use horizon_terminal::split_tree::SplitOrientation;

    #[test]
    fn restore_split_panes_without_starting_profiles_and_capture_live_cwd() {
        let mut profiles = ProfileSet::new();
        profiles.add(TerminalProfile::new("Shell", "unused").with_working_directory("/home"));
        profiles.add(TerminalProfile::new("Notes", "").with_kind(ProfileKind::Embedded));
        let plan = SplitPlan::Split {
            orientation: SplitOrientation::Horizontal,
            ratio: 0.65,
            first: Box::new(SplitPlan::Pane(PanePlan {
                profile: Some("shell".into()),
                name: Some("left".into()),
                folder: None,
            })),
            second: Box::new(SplitPlan::Pane(PanePlan {
                profile: Some("notes".into()),
                name: None,
                folder: Some("/workspace".into()),
            })),
        };
        let mut tab = TerminalSplits::from_plan(&plan, &profiles, 80, 24);
        assert_eq!(tab.pane_count(), 2);
        assert!(!tab.active_pane().unwrap().transport_attached());
        let capture = Session::capture(Some(0), [tab.session_view(Some("build"))]);
        assert!(capture.matches(Some(0), [tab.session_view(Some("build"))]));
        let restored = capture
            .restoration(
                &|s| profiles.profile_called(s).map(|p| p.id.clone()),
                &|_| true,
            )
            .unwrap();
        assert_eq!(restored.tabs[0].title.as_deref(), Some("build"));
        let SplitPlan::Split {
            ratio,
            first,
            second,
            ..
        } = &restored.tabs[0].tree
        else {
            panic!()
        };
        assert_eq!(*ratio, 0.65);
        let SplitPlan::Pane(left) = first.as_ref() else {
            panic!()
        };
        assert_eq!(left.folder.as_deref(), Some("/home"));
        assert_eq!(left.name.as_deref(), Some("left"));
        let SplitPlan::Pane(right) = second.as_ref() else {
            panic!()
        };
        assert_eq!(right.profile.as_deref(), Some("notes"));
        tab.active_pane_mut()
            .unwrap()
            .feed(b"\x1b]7;file:///changed\x07");
        assert!(!capture.matches(Some(0), [tab.session_view(Some("build"))]));
    }

    #[test]
    fn output_rules_keep_explicit_ansi_and_colour_plain_cells() {
        let palette = TerminalPalette::default();
        let mut pane = TerminalWidget::new(40, 4);
        pane.set_output_highlighter(Some(OutputHighlighter::new()));
        pane.feed(b"error \x1b[34merror\x1b[0m");
        let row = pane.source.row(0).unwrap();
        let rules = pane.hosting.rules.as_ref().unwrap();
        let mut cache = pane.hosting.colouring.borrow_mut();
        cache.begin_view(4, 40, 0, rules);
        let codes = cache.colour_row(0, TerminalWidget::output_chars(&row), rules);
        assert_eq!(
            pane.line_face(&row.cell(0), 0, 0, codes, &palette, false, true)
                .ink,
            ensure_contrast(palette.ansi[1], palette.background, READABLE_CONTRAST)
        );
        assert_eq!(
            pane.line_face(&row.cell(6), 0, 6, codes, &palette, false, true)
                .ink,
            // Blue on black is too dark to read, so it is made lighter.
            ensure_contrast(palette.ansi[4], palette.background, READABLE_CONTRAST)
        );
    }

    #[test]
    fn problems_follow_split_reads_without_replacing_the_output_callback() {
        use std::rc::Rc;
        let problems = Rc::new(RefCell::new(Vec::new()));
        let received = problems.clone();
        let bytes = Rc::new(StdCell::new(0));
        let count = bytes.clone();
        let mut pane = TerminalWidget::new(100, 5);
        pane.set_profile(None, Some("/repo"));
        pane.set_link_file_exists(|p| p.replace('\\', "/").ends_with("/repo/src/Program.cs"));
        pane.set_on_output(move |data| count.set(count.get() + data.len()));
        pane.set_problem_reader(ProblemReader::shipped(), move |p| {
            received.borrow_mut().push(p)
        });
        let data = b"src/Program.cs(42,7): error CS1002: ; expected\r\n";
        for part in data.chunks(5) {
            pane.feed(part);
        }
        assert_eq!(bytes.get(), data.len());
        let found = problems.borrow();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].column), (42, 7));
        assert!(
            found[0]
                .file
                .replace('\\', "/")
                .ends_with("/repo/src/Program.cs")
        );
    }

    #[test]
    fn compiler_links_use_cell_columns_after_wide_and_combining_characters() {
        let mut pane = TerminalWidget::new(80, 4);
        pane.set_profile(None, Some("/repo"));
        pane.set_link_file_exists(|p| p.replace('\\', "/").ends_with("/repo/src/Program.cs"));
        pane.feed("\u{65e5}e\u{301} src/Program.cs(42,7): error CS1002".as_bytes());
        let (span, link) = pane.link_target_at(7, 0).expect("compiler location");
        assert_eq!(span.from, 4);
        assert_eq!((link.line, link.column), (42, 7));
        assert!(link.file.unwrap().ends_with("Program.cs"));
        pane.set_link_file_exists(|_| false);
        assert!(pane.link_target_at(7, 0).is_none());
    }
}
