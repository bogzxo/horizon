use super::*;
use std::{
    io,
    path::{Path, PathBuf},
    rc::Rc,
};

/// Pass one router per title bar the events from TitleBar::take_proxy_events.
/// A host drag is attempted only across the top edge (logical, y-down coordinates).
/// Returning true from the host callback cancels internal docking and consumes the
/// matching release. A declined handoff leaves the internal drag untouched.
#[derive(Default)]
pub struct DocumentProxyDrag {
    handed_off: bool,
}
impl DocumentProxyDrag {
    pub fn route(
        &mut self,
        event: crate::ui::panels::ProxyEvent,
        top: f32,
        mut begin_file_drag: impl FnMut(&Path, Vec2) -> bool,
    ) -> Option<crate::ui::panels::ProxyEvent> {
        use crate::ui::panels::ProxyEvent::*;
        match &event {
            Drag(_, _) if self.handed_off => None,
            Drag(path, at)
                if !path.is_empty() && at.y < top && begin_file_drag(Path::new(path), *at) =>
            {
                self.handed_off = true;
                Some(Cancel)
            }
            Drop(..) | Cancel if self.handed_off => {
                self.handed_off = false;
                None
            }
            Menu(_) => {
                self.handed_off = false;
                Some(event)
            }
            _ => Some(event),
        }
    }
}
/// The document's containing folder first, followed by its ancestors through the root.
pub fn document_ancestors(path: impl AsRef<Path>) -> Vec<PathBuf> {
    path.as_ref()
        .ancestors()
        .skip(1)
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_owned)
        .collect()
}

/// Explicit desktop action. Only pass a folder selected by the user.
pub fn open_document_folder(path: &Path) -> io::Result<()> {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let path = path.canonicalize()?;
        if !path.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a folder",
            ));
        }
        #[cfg(windows)]
        let program = "explorer.exe";
        #[cfg(target_os = "macos")]
        let program = "open";
        #[cfg(target_os = "linux")]
        let program = "xdg-open";
        let mut child = std::process::Command::new(program).arg(path).spawn()?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[derive(Default)]
struct Inbox {
    events: Vec<SecondaryWindowEvent>,
    id: Option<SecondaryWindowId>,
    closing: bool,
}
thread_local! {
    static ROUTES: RefCell<HashMap<u64,(SecondaryWindowQueue,std::rc::Weak<RefCell<Inbox>>)>> = RefCell::new(HashMap::new());
}

// A private reply address keeps document actions out of the dock and general queues.
pub(super) fn route(reply: u64, event: SecondaryWindowEvent) -> Option<SecondaryWindowEvent> {
    let terminal = matches!(
        event,
        SecondaryWindowEvent::Closed { .. }
            | SecondaryWindowEvent::OpenFailed { .. }
            | SecondaryWindowEvent::UnsupportedPlatform { .. }
    );
    let route = ROUTES.with(|routes| {
        if terminal {
            routes.borrow_mut().remove(&reply)
        } else {
            routes.borrow().get(&reply).cloned()
        }
    });
    let Some((queue, inbox)) = route else {
        return Some(event);
    };
    let opened = if let SecondaryWindowEvent::Opened { id, .. } = &event {
        Some(*id)
    } else {
        None
    };
    if let Some(inbox) = inbox.upgrade() {
        let mut inbox = inbox.borrow_mut();
        if let Some(id) = opened {
            inbox.id = Some(id);
            if inbox.closing {
                queue.close(id);
            }
        }
        if terminal {
            inbox.id = None;
        }
        inbox.events.push(event);
        queue.nudge();
    } else if let Some(id) = opened {
        queue.close(id);
    }
    None
}

/// Keep one per torn-off tab. The caller retains tab identity and restores the returned UI
/// on Closed, OpenFailed or UnsupportedPlatform. Dropping the owner closes the window.
pub struct DocumentWindow {
    queue: Option<SecondaryWindowQueue>,
    inbox: Rc<RefCell<Inbox>>,
}
impl DocumentWindow {
    pub fn open(
        queue: Option<&SecondaryWindowQueue>,
        mut request: SecondaryWindowRequest,
        mut ui: Ui,
    ) -> Self {
        ui.cancel_capture();
        let inbox = Rc::new(RefCell::new(Inbox::default()));
        let reply = NEXT_QUEUE_ID.fetch_add(1, Ordering::Relaxed);
        if let Some(q) = queue.filter(|_| !cfg!(target_arch = "wasm32")) {
            request.close_policy = ClosePolicy::AutoClose;
            ROUTES.with(|routes| {
                routes
                    .borrow_mut()
                    .insert(reply, (q.clone(), Rc::downgrade(&inbox)))
            });
            push_local_command(
                q.queue_id,
                LocalCommand::OpenUi {
                    reply,
                    tag: reply,
                    request,
                    ui,
                },
            );
            q.nudge();
        } else {
            inbox
                .borrow_mut()
                .events
                .push(SecondaryWindowEvent::UnsupportedPlatform {
                    tag: reply,
                    ui: Some(ui),
                });
        }
        Self {
            queue: queue.cloned(),
            inbox,
        }
    }
    pub fn drain_events(&mut self) -> Vec<SecondaryWindowEvent> {
        std::mem::take(&mut self.inbox.borrow_mut().events)
    }
    pub fn close(&mut self) {
        let mut inbox = self.inbox.borrow_mut();
        if !inbox.closing {
            inbox.closing = true;
            if let (Some(q), Some(id)) = (&self.queue, inbox.id) {
                q.close(id);
            }
        }
    }
}
impl Drop for DocumentWindow {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn host_drag_cancels_internal_drop_only_after_acceptance() {
        use crate::ui::panels::ProxyEvent::*;
        let mut router = DocumentProxyDrag::default();
        let at = Vec2::new(20., -4.);
        let drag = || Drag("scene.hor".into(), at);
        let drop = || Drop("scene.hor".into(), at);
        assert_eq!(router.route(drag(), -10., |_, _| panic!()), Some(drag()));
        assert_eq!(router.route(drag(), 0., |_, _| true), Some(Cancel));
        assert_eq!(router.route(drop(), 0., |_, _| panic!()), None);
        assert_eq!(router.route(drag(), 0., |_, _| false), Some(drag()));
        assert_eq!(router.route(drop(), 0., |_, _| panic!()), Some(drop()));
    }
    #[test]
    fn portable_fallback_owns_ui_once() {
        let mut doc = DocumentWindow::open(
            None,
            SecondaryWindowRequest::new("tab", 400, 300),
            Ui::new(),
        );
        assert!(matches!(
            &doc.drain_events()[..],
            [SecondaryWindowEvent::UnsupportedPlatform { ui: Some(_), .. }]
        ));
        assert!(doc.drain_events().is_empty());
        assert_eq!(
            document_ancestors("a/b/file"),
            [PathBuf::from("a/b"), PathBuf::from("a")]
        );
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn shutdown_before_creation_reclaims_once() {
        let q = SecondaryWindowQueue::new();
        let mut doc = DocumentWindow::open(
            Some(&q),
            SecondaryWindowRequest::new("document", 400, 300),
            Ui::new(),
        );
        q.shutdown_local();
        q.shutdown_local();
        assert!(matches!(
            &doc.drain_events()[..],
            [SecondaryWindowEvent::OpenFailed { ui: Some(_), .. }]
        ));
        assert!(doc.drain_events().is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn independent_routes_and_early_close() {
        let q = SecondaryWindowQueue::new();
        let open = || {
            DocumentWindow::open(
                Some(&q),
                SecondaryWindowRequest::new("tab", 400, 300),
                Ui::new(),
            )
        };
        let (mut a, mut b) = (open(), open());
        a.close();
        let mut commands = drain_local_commands(q.queue_id).into_iter();
        let LocalCommand::OpenUi { reply, tag, ui, .. } = commands.next().unwrap() else {
            panic!()
        };
        let id = SecondaryWindowId(9);
        push_local_event(reply, SecondaryWindowEvent::Opened { tag, id });
        assert!(matches!(
            q.commands.lock().unwrap().pop_front(),
            Some(QueuedCommand::Close(_))
        ));
        push_local_event(
            reply,
            SecondaryWindowEvent::Closed {
                tag,
                id,
                ui: Some(ui),
                reason: SecondaryCloseReason::HostShutdown,
            },
        );
        let LocalCommand::OpenUi { reply, tag, ui, .. } = commands.next().unwrap() else {
            panic!()
        };
        push_local_event(
            reply,
            SecondaryWindowEvent::OpenFailed {
                tag,
                ui: Some(ui),
                error: "unavailable".into(),
            },
        );
        push_local_event(q.queue_id, SecondaryWindowEvent::Opened { tag, id });
        assert!(matches!(
            &a.drain_events()[..],
            [
                SecondaryWindowEvent::Opened { .. },
                SecondaryWindowEvent::Closed { ui: Some(_), .. }
            ]
        ));
        assert!(a.drain_events().is_empty());
        assert!(matches!(
            &b.drain_events()[..],
            [SecondaryWindowEvent::OpenFailed { ui: Some(_), .. }]
        ));
        assert_eq!(q.drain_events().len(), 1);
    }
}
