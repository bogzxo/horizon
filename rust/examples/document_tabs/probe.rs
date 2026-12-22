//! Live driver for the real `Desktop` scene, on only when `HORIZON_DOCUMENT_TABS_DIR` names a fresh folder.
//! Scripted events go straight to this process's own UIs (the chrome, a page, a detached window through its
//! queue) and never to the system cursor or keyboard. Documents are written under `HORIZON_DOCUMENT_TABS_ROOT`.
//! Every step is logged to `report.txt` in that folder with the state it read back.
//!
//! Past the single-tab flow it detaches two tabs at once and edits both children independently; closes one by a real
//! OS close request (`WM_CLOSE` posted by `scripts/verify-document-tabs.ps1` to that child window only, found by
//! process id and a randomized window title, read back as `SecondaryCloseReason::UserClose`) and the other by the
//! app (`ProgrammaticClose`); interrupts a detach before its window has opened; and checks identity, order, the
//! active tab, the focus and the unsaved text after every return. The model has no persistence, so a reopen across
//! processes is not claimed. Without `HORIZON_DOCUMENT_TABS_CLOSE_HELPER` the OS-close step is logged as not run.
use super::*;
use horizon::{
    input::{InputEvent, InputState, MouseButton, Phase, Pointer},
    secondary::{SecondaryCloseReason, SecondaryWindowQueue},
    ui::controls::TextBox,
};
use std::{
    collections::VecDeque,
    fs,
    io::Write,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub static FAILED: AtomicBool = AtomicBool::new(false);

enum Target {
    Chrome,
    Page(String),
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    Start,
    Edited,
    Reordered,
    TearCancelled,
    TornOff,
    Opened,
    ChildEdited,
    Reattached,
    Unsupported,
    // Extended coverage
    TwoDetachA,
    TwoOpenedA,
    TwoOpenedB,
    TwoEdited,
    TwoOsCloseA,
    TwoOsCloseWait,
    TwoAClosedRedocked,
    TwoProgrammaticCloseB,
    TwoBClosedRedocked,
    PendingDetachInterrupt,
    PendingDetachSettled,
    Folders,
    Proxy,
    Done,
}

pub struct Probe {
    /// Set by the probe to press F6 in the host, as the sample asks for every detached tab back.
    pub f6: bool,
    dir: PathBuf,
    input: InputState,
    queue: VecDeque<(Target, InputEvent)>,
    step: Step,
    wait: u32,
    waited: u32,
    doc: String,
    order: Vec<String>,
    typed: String,
    child: String,
    // two-child state
    a: String,
    b: String,
    a_title: String,
    b_title: String,
    a_edit: String,
    b_edit: String,
    os_close_helper: Option<PathBuf>,
    nonce: u64,
    /// The running close helper and where it writes what it did.
    helper: Option<(Child, PathBuf)>,
    /// Whether child A's close was asked of the OS and not of the app.
    os_close_asked: bool,
    titles: Vec<String>,
}

impl Probe {
    pub fn new(dir: PathBuf) -> Self {
        fs::create_dir_all(&dir).unwrap();
        fs::File::create_new(dir.join("report.txt")).expect("use a fresh directory");
        let hook = std::panic::take_hook();
        let report = dir.join("report.txt");
        std::panic::set_hook(Box::new(move |info| {
            FAILED.store(true, Ordering::SeqCst);
            let _ = writeln!(
                fs::OpenOptions::new().append(true).open(&report).unwrap(),
                "FAILED {info}"
            );
            hook(info);
        }));
        let report = dir.join("report.txt");
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(150));
            let _ = writeln!(
                fs::OpenOptions::new().append(true).open(report).unwrap(),
                "FAILED host timeout"
            );
            std::process::exit(124)
        });
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64
            ^ ((std::process::id() as u64) << 32);
        let os_close_helper = std::env::var_os("HORIZON_DOCUMENT_TABS_CLOSE_HELPER")
            .map(PathBuf::from)
            .filter(|p| p.is_file());
        Self {
            f6: false,
            dir,
            input: InputState::default(),
            queue: VecDeque::new(),
            step: Step::Start,
            wait: 10,
            waited: 0,
            doc: String::new(),
            order: Vec::new(),
            typed: String::new(),
            child: "child edit \u{03bb}".into(),
            a: String::new(),
            b: String::new(),
            a_title: String::new(),
            b_title: String::new(),
            a_edit: "child A \u{03bb}".into(),
            b_edit: "child B \u{03bb}".into(),
            os_close_helper,
            nonce,
            helper: None,
            os_close_asked: false,
            titles: Vec::new(),
        }
    }
    fn log(&self, line: impl AsRef<str>) {
        let line = line.as_ref();
        println!("{line}");
        let mut file = fs::OpenOptions::new()
            .append(true)
            .open(self.dir.join("report.txt"))
            .unwrap();
        writeln!(file, "{line}").unwrap();
    }
    fn check(&self, ok: bool, what: &str) {
        if ok {
            self.log(format!("ok   {what}"));
        } else {
            FAILED.store(true, Ordering::SeqCst);
            self.log(format!("FAIL {what}"));
        }
    }
    fn ids(d: &Desktop) -> Vec<String> {
        d.chrome
            .get::<TabStrip<String>>(d.tabs)
            .unwrap()
            .tabs()
            .iter()
            .map(|t| t.id.clone())
            .collect()
    }
    fn text(d: &Desktop, id: &str) -> Option<String> {
        let page = &d.pages.docs[id];
        page.ui
            .as_ref()
            .map(|ui| ui.get::<TextBox>(page.editor).unwrap().text().to_owned())
    }
    fn active_text(d: &Desktop, id: &str) -> (Option<String>, Option<WidgetId>) {
        let page = &d.pages.docs[id];
        let Some(ui) = page.ui.as_ref() else {
            return (None, None);
        };
        (
            Some(ui.get::<TextBox>(page.editor).unwrap().text().to_owned()),
            ui.focused(),
        )
    }
    fn tab(d: &Desktop, index: usize) -> Rect {
        let bounds = d.chrome.bounds(d.tabs).expect("tab strip laid out");
        d.chrome
            .get::<TabStrip<String>>(d.tabs)
            .unwrap()
            .tab_bounds(&Font::ui(), bounds, index)
    }
    fn pointer(&mut self, target: Target, phase: Phase, at: Vec2) {
        self.queue.push_back((
            target,
            InputEvent::Pointer(Pointer::mouse(phase, at, MouseButton::Left)),
        ));
    }
    fn drag(&mut self, from: Vec2, through: &[Vec2]) {
        self.pointer(Target::Chrome, Phase::Move, from);
        self.pointer(Target::Chrome, Phase::Down, from);
        for &at in through {
            self.pointer(Target::Chrome, Phase::Move, at);
        }
        self.pointer(
            Target::Chrome,
            Phase::Up,
            through.last().copied().unwrap_or(from),
        );
    }
    fn deliver(
        &mut self,
        ui: &mut Ui,
        mine: impl Fn(&Target) -> bool,
        c: &SceneContext<'_>,
        dt: f32,
    ) {
        if self.queue.front().is_some_and(|(t, _)| mine(t)) {
            let (_, event) = self.queue.pop_front().unwrap();
            self.input.push_at(c.runtime, event);
        }
        ui.set_scales(c.scale_factor, c.scale_factor);
        ui.update(&self.input, c.viewport, dt);
        self.input.end_frame();
    }
    pub fn chrome(&mut self, ui: &mut Ui, c: &SceneContext<'_>, dt: f32) {
        self.deliver(ui, |t| matches!(t, Target::Chrome), c, dt);
    }
    pub fn page(&mut self, id: &str, ui: &mut Ui, c: &SceneContext<'_>, dt: f32) {
        self.deliver(ui, |t| matches!(t, Target::Page(p) if p == id), c, dt);
    }
    fn until(&mut self, ready: bool, limit: u32) -> bool {
        if ready {
            self.waited = 0;
            return true;
        }
        self.waited += 1;
        if self.waited > limit {
            self.check(
                false,
                &format!("{:?} did not complete in {limit} frames", self.step),
            );
            self.step = Step::Done;
            self.waited = 0;
        }
        false
    }
    fn go(&mut self, step: Step, wait: u32) {
        self.step = step;
        self.wait = wait;
    }

    fn window_title(&self, base: &str) -> String {
        format!("{base}-probe-{}-{}", std::process::id(), self.nonce)
    }
    /// Starts the helper that posts one OS close request to the window of this process that has `title`.
    /// It runs beside the host, which keeps pumping, and is read back with `os_close_result`.
    fn ask_os_to_close(&mut self, title: &str) -> bool {
        let Some(script) = self.os_close_helper.clone() else {
            self.log("os close not run: HORIZON_DOCUMENT_TABS_CLOSE_HELPER is not set");
            return false;
        };
        if !cfg!(windows) {
            self.log("os close not run: the helper posts WM_CLOSE and needs Windows");
            return false;
        }
        let result = self.dir.join("os-close-a.json");
        let spawned = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
            ])
            .arg(&script)
            .args(["-Mode", "Close", "-ProcessId"])
            .arg(std::process::id().to_string())
            .args(["-Title", title, "-ResultPath"])
            .arg(&result)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        match spawned {
            Ok(child) => {
                self.log(format!("os close helper started for window '{title}'"));
                self.helper = Some((child, result));
                true
            }
            Err(e) => {
                self.check(false, &format!("the os close helper started: {e}"));
                false
            }
        }
    }
    /// Detaches tab `a` or `b` with its randomized window title, so a helper can find that window and no other.
    fn detach_with_title(&self, d: &mut Desktop, c: &SceneContext<'_>, first: bool) {
        let (id, title) = if first {
            (self.a.clone(), self.a_title.clone())
        } else {
            (self.b.clone(), self.b_title.clone())
        };
        let index = Self::ids(d)
            .iter()
            .position(|i| *i == id)
            .expect("the tab is in the strip");
        d.chrome
            .get_mut::<TabStrip<String>>(d.tabs)
            .unwrap()
            .set_active(index);
        let page = d.pages.docs.get_mut(&id).unwrap();
        page.window_title = Some(title.clone());
        let editor = page.editor;
        page.ui.as_mut().unwrap().set_focus(Some(editor));
        self.log(format!("detach {id} as window {title}"));
        let strip = d.chrome.get_mut::<TabStrip<String>>(d.tabs).unwrap();
        d.pages
            .detach(strip, index, c.resources.get::<SecondaryWindowQueue>());
    }
}
impl Probe {
    pub fn frame(&mut self, d: &mut Desktop, c: &mut SceneContext<'_>) {
        c.commands.request_redraw_after(Duration::from_millis(30));
        if !self.queue.is_empty() {
            return;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        match self.step {
            Step::Start => {
                if let Some(gpu) = c.resources.get::<horizon::graphics::GraphicsDevice>() {
                    let info = gpu.adapter.get_info();
                    self.log(format!("adapter {} {:?}", info.name, info.backend));
                }
                self.order = Self::ids(d);
                self.doc = d.active().expect("an active tab");
                self.log(format!("start tabs {:?} active {}", self.order, self.doc));
                self.check(self.order.len() == 3, "three document tabs");
                let before = Self::text(d, &self.doc).unwrap();
                self.typed = format!("{before}!\u{03bb}");
                self.queue.push_back((
                    Target::Page(self.doc.clone()),
                    InputEvent::Text("!\u{03bb}".into()),
                ));
                self.go(Step::Edited, 3);
            }
            Step::Edited => {
                let now = Self::text(d, &self.doc).unwrap();
                self.log(format!("edit text {now:?}"));
                self.check(
                    now.contains("!\u{03bb}"),
                    "typed text reached the active editor",
                );
                self.typed = now;
                let (a, b) = (Self::tab(d, 1), Self::tab(d, 0));
                self.log(format!("reorder drag tab1 {a:?} over tab0 {b:?}"));
                let from = a.center();
                let to = vec2(b.x + 2.0, from.y);
                self.drag(from, &[from.lerp(to, 0.5), to]);
                self.go(Step::Reordered, 8);
            }
            Step::Reordered => {
                let now = Self::ids(d);
                self.log(format!("reordered {now:?} active {:?}", d.active()));
                self.check(
                    now == [
                        self.order[1].clone(),
                        self.order[0].clone(),
                        self.order[2].clone(),
                    ],
                    "dragging tab 1 over tab 0 swapped them",
                );
                self.order = now;
                self.doc = d.active().expect("active");
                let index = self.order.iter().position(|i| *i == self.doc).unwrap();
                self.typed = Self::text(d, &self.doc).unwrap();
                let r = Self::tab(d, index);
                self.log(format!(
                    "pull {} from slot {index} {r:?} out and back",
                    self.doc
                ));
                let from = r.center();
                d.tear.clear();
                self.drag(
                    from,
                    &[
                        from + vec2(0.0, 12.0),
                        from + vec2(0.0, 50.0),
                        from + vec2(0.0, 70.0),
                        from + vec2(0.0, 4.0),
                    ],
                );
                self.go(Step::TearCancelled, 8);
            }
            Step::TearCancelled => {
                use horizon::ui::panels::TabTearEvent::{Cancel, Drop, Move};
                let seen = std::mem::take(&mut d.tear);
                self.log(format!("tear previews {seen:?}"));
                let slot = self.order.iter().position(|i| *i == self.doc).unwrap();
                self.check(
                    seen.iter()
                        .any(|e| matches!(e, Move { index, .. } if *index == slot)),
                    "pulling the tab out of the strip showed a tear-off preview",
                );
                self.check(
                    seen.last() == Some(&Cancel),
                    "pulling it back in ended the preview with a cancel",
                );
                self.check(
                    !seen.iter().any(|e| matches!(e, Drop { .. })),
                    "and nothing was dropped",
                );
                self.check(Self::ids(d) == self.order, "the strip is as it was");
                self.check(
                    d.pages
                        .docs
                        .values()
                        .all(|p| p.window_id.is_none() && p.ui.is_some()),
                    "no window was made by the cancelled pull",
                );
                self.check(
                    d.pages.notice == "Tear-off cancelled",
                    "the notice says it was cancelled",
                );
                let r = Self::tab(d, slot);
                self.log(format!("tear off {} from slot {slot} {r:?}", self.doc));
                let from = r.center();
                self.drag(
                    from,
                    &[
                        from + vec2(0.0, 12.0),
                        from + vec2(0.0, 50.0),
                        from + vec2(0.0, 70.0),
                    ],
                );
                self.go(Step::TornOff, 6);
            }
            Step::TornOff => {
                if !self.until(d.pages.docs[&self.doc].window_id.is_some(), 400) {
                    return;
                }
                self.log(format!("detached {} tabs {:?}", self.doc, Self::ids(d)));
                {
                    use horizon::ui::panels::TabTearEvent::{Drop, Move};
                    let seen = std::mem::take(&mut d.tear);
                    let slot = self.order.iter().position(|i| *i == self.doc).unwrap();
                    self.log(format!("tear previews {seen:?}"));
                    self.check(
                        seen.iter()
                            .any(|e| matches!(e, Move { index, .. } if *index == slot)),
                        "the pull showed a preview",
                    );
                    self.check(
                        matches!(seen.last(), Some(Drop { index, .. }) if *index == slot),
                        "and ended in one drop of that tab, as the one detach",
                    );
                }
                self.check(
                    d.pages.docs[&self.doc].ui.is_none(),
                    "the UI left the tab with the window",
                );
                self.check(Self::ids(d).len() == 2, "the strip lost the tab");
                self.check(
                    !Self::ids(d).contains(&self.doc),
                    "the torn tab is no longer in the strip",
                );
                self.go(Step::Opened, 20);
            }
            Step::Opened => {
                let id = d.pages.docs[&self.doc].window_id.unwrap();
                let editor = d.pages.docs[&self.doc].editor;
                let child = self.child.clone();
                let q = c.resources.get::<SecondaryWindowQueue>().unwrap().clone();
                q.mutate_ui(id, move |ui| {
                    ui.get_mut::<TextBox>(editor).unwrap().set_text(child);
                });
                q.request_redraw(id);
                self.log("edited the detached window's editor");
                self.go(Step::ChildEdited, 25);
            }
            Step::ChildEdited => {
                let id = self.doc.clone();
                self.log(format!("redock {id}: F6 in the host"));
                self.f6 = true;
                self.go(Step::Reattached, 5);
            }
            Step::Reattached => {
                if !self.until(d.pages.docs[&self.doc].ui.is_some(), 400) {
                    return;
                }
                let now = Self::ids(d);
                self.log(format!(
                    "redocked tabs {now:?} active {:?} notice {:?}",
                    d.active(),
                    d.pages.notice
                ));
                self.check(
                    Self::text(d, &self.doc).as_deref() == Some(self.child.as_str()),
                    "the edit made in the child window survived the redock",
                );
                self.check(now == self.order, "the tab is back in its slot");
                self.check(
                    d.active().as_deref() == Some(self.doc.as_str()),
                    "the redocked tab is active",
                );
                let page = &d.pages.docs[&self.doc];
                self.check(
                    page.ui.as_ref().unwrap().focused() == Some(page.editor),
                    "the editor has the focus again",
                );
                self.check(
                    page.window_id.is_none() && d.pages.notice.contains("Reattached"),
                    "the window is gone and the notice says so",
                );
                self.check(
                    page.last_close == Some(SecondaryCloseReason::ProgrammaticClose),
                    "closing from the app reads back as ProgrammaticClose",
                );
                // preserve original typed text as baseline for later steps
                self.typed = Self::text(d, &self.doc).unwrap_or_else(|| self.typed.clone());
                self.go(Step::Unsupported, 10);
            }
            Step::Unsupported => {
                // No queue is the unsupported-platform path: the tab must come back as it was, edit included.
                let before = self.order.clone();
                let active = d.active();
                let index = before
                    .iter()
                    .position(|i| Some(i) == active.as_ref())
                    .unwrap();
                let strip = d.chrome.get_mut::<TabStrip<String>>(d.tabs).unwrap();
                d.pages.detach(strip, index, None);
                d.pages.pump(strip);
                let now = Self::ids(d);
                self.log(format!(
                    "unsupported rollback {now:?} active {:?} notice {:?}",
                    d.active(),
                    d.pages.notice
                ));
                self.check(
                    now == before,
                    "an unsupported tear-off leaves the strip as it was",
                );
                self.check(d.active() == active, "and the same tab active");
                self.check(
                    Self::text(d, &self.doc).as_deref() == Some(self.child.as_str()),
                    "and the edit",
                );
                self.check(d.pages.notice.contains("unavailable"), "and says why");
                self.go(Step::TwoDetachA, 10);
            }

            // Two children live at once, each edited on its own.
            Step::TwoDetachA => {
                self.a = self.order[0].clone();
                self.b = self.order[1].clone();
                self.a_title = self.window_title("document-tabs-a");
                self.b_title = self.window_title("document-tabs-b");
                self.titles = vec![self.a_title.clone(), self.b_title.clone()];
                self.log(format!(
                    "two children: a={} b={} order {:?}",
                    self.a, self.b, self.order
                ));
                self.detach_with_title(d, c, true);
                self.go(Step::TwoOpenedA, 5);
            }
            Step::TwoOpenedA => {
                if !self.until(d.pages.docs[&self.a].window_id.is_some(), 500) {
                    return;
                }
                self.check(d.pages.docs[&self.a].ui.is_none(), "A left the host UI");
                self.check(!Self::ids(d).contains(&self.a), "A left the strip");
                // B goes while A is still open.
                self.detach_with_title(d, c, false);
                self.go(Step::TwoOpenedB, 5);
            }
            Step::TwoOpenedB => {
                let a = d.pages.docs[&self.a].window_id;
                let b = d.pages.docs[&self.b].window_id;
                if !self.until(a.is_some() && b.is_some(), 500) {
                    return;
                }
                self.log(format!("two children open: a={a:?} b={b:?}"));
                self.check(a != b, "the two children are two different windows");
                self.check(
                    !Self::ids(d).contains(&self.a) && !Self::ids(d).contains(&self.b),
                    "both tabs left the strip",
                );
                self.check(
                    Self::ids(d) == [self.order[2].clone()],
                    "the third tab is alone in the strip",
                );
                self.go(Step::TwoEdited, 10);
            }
            Step::TwoEdited => {
                let q = c.resources.get::<SecondaryWindowQueue>().unwrap().clone();
                for (id, text) in [(&self.a, &self.a_edit), (&self.b, &self.b_edit)] {
                    let page = &d.pages.docs[id];
                    let (window, editor, text) =
                        (page.window_id.unwrap(), page.editor, text.clone());
                    q.mutate_ui(window, move |ui| {
                        ui.get_mut::<TextBox>(editor).unwrap().set_text(text);
                    });
                    q.request_redraw(window);
                }
                self.log("edited both detached children, each with its own text");
                self.go(Step::TwoOsCloseA, 30);
            }
            Step::TwoOsCloseA => {
                // A real OS close request: the window gets WM_CLOSE from outside the app, as its close button would.
                let title = self.a_title.clone();
                self.os_close_asked = self.ask_os_to_close(&title);
                if !self.os_close_asked {
                    self.log("A is closed by the app instead; the OS close route is not exercised");
                    if let Some(id) = d.pages.docs[&self.a].window_id {
                        c.resources.get::<SecondaryWindowQueue>().unwrap().close(id);
                    }
                }
                self.go(
                    if self.os_close_asked {
                        Step::TwoOsCloseWait
                    } else {
                        Step::TwoAClosedRedocked
                    },
                    2,
                );
            }
            Step::TwoOsCloseWait => {
                let Some((mut child, result)) = self.helper.take() else {
                    self.go(Step::TwoAClosedRedocked, 0);
                    return;
                };
                match child.try_wait() {
                    Ok(Some(status)) => {
                        let said = fs::read_to_string(&result).unwrap_or_default();
                        self.log(format!("os close helper exited {status}: {}", said.trim()));
                        self.check(
                            status.success(),
                            "the helper found exactly this process's child window and posted WM_CLOSE",
                        );
                        if !status.success() {
                            self.os_close_asked = false;
                            if let Some(id) = d.pages.docs[&self.a].window_id {
                                c.resources.get::<SecondaryWindowQueue>().unwrap().close(id);
                            }
                        }
                        self.go(Step::TwoAClosedRedocked, 0);
                    }
                    Ok(None) => {
                        self.helper = Some((child, result));
                        if !self.until(false, 1500)
                            && self.step == Step::Done
                            && let Some((mut child, _)) = self.helper.take()
                        {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    }
                    Err(e) => {
                        self.check(
                            false,
                            &format!("the os close helper could be waited on: {e}"),
                        );
                        self.step = Step::Done;
                    }
                }
            }
            Step::TwoAClosedRedocked => {
                if !self.until(d.pages.docs[&self.a].ui.is_some(), 500) {
                    return;
                }
                let now = Self::ids(d);
                let (text, focus) = Self::active_text(d, &self.a);
                let page = &d.pages.docs[&self.a];
                self.log(format!(
                    "A returned tabs {now:?} active {:?} text {text:?} closed by {:?}",
                    d.active(),
                    page.last_close
                ));
                let want = if self.os_close_asked {
                    SecondaryCloseReason::UserClose
                } else {
                    SecondaryCloseReason::ProgrammaticClose
                };
                self.check(
                    page.last_close == Some(want),
                    &format!("A's window closed for the reason {want:?}"),
                );
                self.check(
                    text.as_deref() == Some(self.a_edit.as_str()),
                    "A's own edit survived its close",
                );
                self.check(page.window_id.is_none(), "A's window id is cleared");
                self.check(
                    now == [self.a.clone(), self.order[2].clone()],
                    "A is back in its slot, B still out",
                );
                self.check(
                    d.active().as_deref() == Some(self.a.as_str()),
                    "A is the active tab",
                );
                self.check(focus == Some(page.editor), "A's editor has the focus");
                self.check(
                    d.pages.docs[&self.b].window_id.is_some() && d.pages.docs[&self.b].ui.is_none(),
                    "B is still open in its own window, with its UI",
                );
                self.go(Step::TwoProgrammaticCloseB, 10);
            }
            Step::TwoProgrammaticCloseB => {
                let b = d.pages.docs[&self.b].window_id.expect("B has a window");
                self.log(format!("the app closes B's window {b:?}"));
                c.resources.get::<SecondaryWindowQueue>().unwrap().close(b);
                self.go(Step::TwoBClosedRedocked, 5);
            }
            Step::TwoBClosedRedocked => {
                if !self.until(d.pages.docs[&self.b].ui.is_some(), 500) {
                    return;
                }
                let now = Self::ids(d);
                let (text, focus) = Self::active_text(d, &self.b);
                let page = &d.pages.docs[&self.b];
                self.log(format!(
                    "B returned tabs {now:?} active {:?} text {text:?} closed by {:?}",
                    d.active(),
                    page.last_close
                ));
                self.check(
                    page.last_close == Some(SecondaryCloseReason::ProgrammaticClose),
                    "B's window closed for the reason ProgrammaticClose",
                );
                self.check(
                    text.as_deref() == Some(self.b_edit.as_str()),
                    "B's own edit survived its close",
                );
                self.check(page.window_id.is_none(), "B's window id is cleared");
                self.check(
                    now == self.order,
                    "every tab is back in its original slot, none lost or doubled",
                );
                self.check(
                    d.active().as_deref() == Some(self.b.as_str()),
                    "B is the active tab",
                );
                self.check(focus == Some(page.editor), "B's editor has the focus");
                self.check(
                    Self::text(d, &self.a).as_deref() == Some(self.a_edit.as_str()),
                    "A's edit is untouched by B's return",
                );
                self.go(Step::PendingDetachInterrupt, 10);
            }
            Step::PendingDetachInterrupt => {
                // The close arrives before the window has opened: the host must close it as soon as it exists.
                let id = d.active().expect("active");
                self.order = Self::ids(d);
                self.typed = Self::text(d, &id).unwrap_or_default();
                let index = self.order.iter().position(|i| *i == id).unwrap();
                self.log(format!("detach {id} and close it before it has opened"));
                let strip = d.chrome.get_mut::<TabStrip<String>>(d.tabs).unwrap();
                d.pages
                    .detach(strip, index, c.resources.get::<SecondaryWindowQueue>());
                d.pages.reclaim();
                self.doc = id;
                self.go(Step::PendingDetachSettled, 5);
            }
            Step::PendingDetachSettled => {
                if !self.until(d.pages.docs[&self.doc].ui.is_some(), 500) {
                    return;
                }
                let now = Self::ids(d);
                let (text, focus) = Self::active_text(d, &self.doc);
                let page = &d.pages.docs[&self.doc];
                self.log(format!(
                    "interrupted detach settled tabs {now:?} active {:?} text {text:?} closed by {:?}",
                    d.active(),
                    page.last_close
                ));
                self.check(
                    now == self.order,
                    "the interrupted detach left the strip as it was",
                );
                self.check(
                    d.active().as_deref() == Some(self.doc.as_str()),
                    "and the same tab active",
                );
                self.check(
                    text.as_deref() == Some(self.typed.as_str()),
                    "and the unsaved text",
                );
                self.check(focus == Some(page.editor), "and the focus");
                self.check(
                    page.last_close == Some(SecondaryCloseReason::ProgrammaticClose),
                    "the window that opened late was closed by the app",
                );
                self.check(
                    d.pages
                        .docs
                        .values()
                        .all(|p| p.window_id.is_none() && p.ui.is_some()),
                    "no window is left open and every document has its UI",
                );
                self.go(Step::Folders, 10);
            }

            Step::Folders => {
                let path = d.root.join(&self.doc).display().to_string();
                self.log(format!("folders for {path}"));
                d.folders(&path);
                let (id, paths) = d.folders.clone().expect("the folder list opened");
                let dialog = d.chrome.get::<Dialog>(id).unwrap();
                self.check(
                    dialog.choices().len() == paths.len() + 1,
                    "one choice per ancestor and Cancel",
                );
                self.check(
                    paths.first().is_some_and(|p| {
                        p == &d.root.join(&self.doc).parent().unwrap().to_path_buf()
                    }),
                    "the containing folder comes first",
                );
                let font = Font::ui();
                let rect = dialog.button_rects(&font, d.chrome.bounds(id).unwrap_or(c.viewport))
                    [paths.len()]
                .center();
                self.pointer(Target::Chrome, Phase::Move, rect);
                self.pointer(Target::Chrome, Phase::Down, rect);
                self.pointer(Target::Chrome, Phase::Up, rect);
                self.go(Step::Proxy, 8);
            }
            Step::Proxy => {
                self.check(d.folders.is_none(), "Cancel closed the folder list");
                self.check(
                    !d.pages.notice.starts_with("Opening"),
                    "Cancel opened no folder",
                );
                let bar = d.chrome.bounds(d.bar).unwrap();
                let proxy = d
                    .chrome
                    .get::<TitleBar>(d.bar)
                    .unwrap()
                    .proxy_bounds(&Font::ui(), bar);
                self.log(format!("proxy icon {proxy:?} in bar {bar:?}"));
                self.check(proxy.width > 0.0, "the title bar has a document proxy");
                let from = proxy.center();
                self.drag(from, &[from + vec2(30.0, 40.0), from + vec2(60.0, 90.0)]);
                self.go(Step::Done, 8);
            }
            Step::Done => {
                self.check(
                    d.pages.notice.starts_with("Dropped"),
                    "a proxy drag ends as a drop",
                );
                self.log("NOTE no on-disk persistence/session format exists; same-session redisplay/redock verified, persisted reopen not asserted");
                self.log(if FAILED.load(Ordering::SeqCst) {
                    "RESULT FAIL"
                } else {
                    "RESULT PASS"
                });
                c.exit();
            }
        }
    }
}
