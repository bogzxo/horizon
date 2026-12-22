// Separate, opt-in run. Only the device created for this process is replaced.
use super::*;
use horizon::{
    Capture, DeviceRecovery, SubmittedFrame2D, SurfaceState, SurfaceStatus,
    secondary::{SecondaryWindowEvent, SecondaryWindowId, SecondaryWindowRequest},
};
use std::{cell::RefCell, sync::mpsc};

#[derive(Default)]
struct Progress {
    ready: [bool; 2],
    requested: bool,
    recovered: [Option<u64>; 2],
    completed: bool,
}

struct View {
    index: usize,
    progress: Rc<RefCell<Progress>>,
    control: DeviceRecovery,
    asset: Image,
    initial: SurfaceStatus,
    before_frame: u64,
    requested: usize,
    received: usize,
    tx: mpsc::Sender<Result<Capture, horizon::CaptureError>>,
    rx: mpsc::Receiver<Result<Capture, horizon::CaptureError>>,
    dir: PathBuf,
}
impl View {
    fn new(
        index: usize,
        progress: Rc<RefCell<Progress>>,
        control: DeviceRecovery,
        initial: SurfaceStatus,
        dir: PathBuf,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            index,
            progress,
            control,
            asset: Image::solid(Color::RED),
            initial,
            before_frame: 0,
            requested: 0,
            received: 0,
            tx,
            rx,
            dir,
        }
    }
    fn capture(&mut self, c: &mut SceneContext<'_>) {
        let tx = self.tx.clone();
        c.commands.capture_pixels(move |image| {
            let _ = tx.send(image);
        });
        self.requested += 1;
    }
    fn observe(&mut self, c: &mut SceneContext<'_>) {
        let status = c.resources.get::<SurfaceStatus>().unwrap().clone();
        let id = self.index;
        let replaced = status.device_id != self.initial.device_id;
        assert_eq!(status.state, SurfaceState::Attached);
        assert_eq!(status.extent, self.initial.extent);
        assert!(status.error.is_none());
        if replaced {
            assert_eq!(
                status
                    .last_device_loss
                    .as_ref()
                    .map(|(id, text)| (*id, text.as_str())),
                Some((self.initial.device_id, "controlled device replacement"))
            );
            assert_eq!(
                self.requested, 2,
                "capture was queued on the old generation"
            );
        }
        if self.requested == 0 {
            self.capture(c);
        }
        if let Some(submitted) = c.resources.get::<SubmittedFrame2D>()
            && submitted.device_id == status.device_id
        {
            assert!(!submitted.offscreen);
            assert_eq!(submitted.stats.output_extent, status.extent);
            assert!(
                submitted.stats.world_draws.draw_calls > 0
                    && submitted.stats.ui_draws.draw_calls > 0
            );
            if !replaced {
                self.before_frame = submitted.frame_id;
            } else {
                assert!(submitted.frame_id > self.before_frame);
            }
            if let Ok(image) = self.rx.try_recv() {
                let image = image.unwrap();
                assert_eq!(self.received, usize::from(replaced));
                assert_eq!([image.width, image.height], status.extent);
                image
                    .save_png(self.dir.join(format!("window-{id}-{}.png", self.received)))
                    .unwrap();
                let px = |x: u32| {
                    let n = ((image.height / 2 * image.width + x) * 4) as usize;
                    &image.rgba[n..n + 3]
                };
                // The white strip is drawn only until the first successful
                // submission on this generation. A later readback cannot satisfy it.
                let first = px(image.width / 16);
                assert!(
                    first.iter().all(|&v| v > 245),
                    "window {id} missed first submission {first:?}"
                );
                let world = px(image.width / 4);
                let ui = px(3 * image.width / 4);
                record(&format!(
                    "window {id} device {} frame {} extent {:?} draws {:?}/{:?} first {first:?} world {world:?} UI {ui:?} loss {:?}",
                    status.device_id,
                    submitted.frame_id,
                    status.extent,
                    submitted.stats.world_draws.draw_calls,
                    submitted.stats.ui_draws.draw_calls,
                    status.last_device_loss
                ));
                assert!(world[0] > 200 && world[1] < 40 && world[2] < 40);
                assert!(
                    ui[if replaced { 1 } else { 2 }] > 200 && ui[if replaced { 2 } else { 1 }] < 40
                );
                self.received += 1;
                if replaced {
                    self.progress.borrow_mut().recovered[id] = Some(status.device_id);
                } else {
                    self.progress.borrow_mut().ready[id] = true;
                }
            }
        }
        if id == 1
            && self.progress.borrow().ready == [true, true]
            && !self.progress.borrow().requested
        {
            // The child sees the signal first and waits for the host to reattach it.
            assert!(self.control.request_replacement());
            assert!(!self.control.request_replacement());
            self.progress.borrow_mut().requested = true;
            record("controlled replacement requested by secondary");
        }
        if !replaced && self.progress.borrow().requested && self.requested == 1 {
            record(&format!(
                "window {id} capture queued before failed presentation"
            ));
            self.capture(c);
        }
        c.commands.request_redraw_after(Duration::from_millis(35));
    }
    fn paint(&self, c: &SceneContext<'_>, f: &mut Frame) {
        let replaced =
            c.resources.get::<SurfaceStatus>().unwrap().device_id != self.initial.device_id;
        f.canvas.image(&self.asset, c.viewport, Color::WHITE);
        let device = c.resources.get::<SurfaceStatus>().unwrap().device_id;
        if c.resources
            .get::<SubmittedFrame2D>()
            .is_none_or(|s| s.device_id != device)
        {
            let mut marker = c.viewport;
            marker.width /= 8.;
            f.ui_canvas.fill_rect(marker, Color::WHITE);
            record(&format!(
                "window {} awaiting first submission on {device}",
                self.index
            ));
        }
        let mut right = c.viewport;
        right.width *= 0.5;
        right.x += right.width;
        f.ui_canvas
            .fill_rect(right, if replaced { Color::GREEN } else { Color::BLUE });
    }
}

struct Child(View);
impl Scene for Child {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        let status = c.resources.get::<SurfaceStatus>().unwrap().clone();
        assert_eq!(status.device_id, self.0.initial.device_id);
        self.0.initial = status;
    }
    fn update(&mut self, c: &mut SceneContext<'_>, _: f32) {
        self.0.observe(c);
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        self.0.paint(c, f);
    }
}
struct Primary {
    dir: PathBuf,
    progress: Rc<RefCell<Progress>>,
    view: Option<View>,
    child: Option<SecondaryWindowId>,
    closing: bool,
}
impl Scene for Primary {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        assert!(self.view.is_none());
        let control = c.resources.get::<DeviceRecovery>().unwrap().clone();
        let initial = c.resources.get::<SurfaceStatus>().unwrap().clone();
        self.view = Some(View::new(
            0,
            self.progress.clone(),
            control.clone(),
            initial.clone(),
            self.dir.clone(),
        ));
        let progress = self.progress.clone();
        let dir = self.dir.clone();
        c.resources
            .get::<SecondaryWindowQueue>()
            .unwrap()
            .open_tagged(
                17,
                SecondaryWindowRequest::new("Recovery child", 320, 240).with_position(100, 120),
                move || Child(View::new(1, progress, control, initial, dir)),
            );
    }
    fn update(&mut self, c: &mut SceneContext<'_>, _: f32) {
        let q = c.resources.get::<SecondaryWindowQueue>().unwrap().clone();
        for event in q.drain_events() {
            match event {
                SecondaryWindowEvent::Opened { id, .. } => {
                    assert!(self.child.replace(id).is_none());
                }
                SecondaryWindowEvent::Closed { id, reason, .. } => {
                    assert!(self.closing && self.child == Some(id));
                    assert_eq!(
                        reason,
                        horizon::secondary::SecondaryCloseReason::ProgrammaticClose
                    );
                    self.progress.borrow_mut().completed = true;
                    c.commands.close();
                    return;
                }
                SecondaryWindowEvent::OpenFailed { error, .. } => panic!("{error}"),
                _ => {}
            }
        }
        let view = self.view.as_mut().unwrap();
        view.observe(c);
        if !self.closing
            && let [Some(a), Some(b)] = self.progress.borrow().recovered
        {
            assert_eq!(a, b);
            assert_eq!(view.received, 2);
            assert_ne!(a, view.initial.device_id);
            assert!(!view.control.request_replacement());
            self.closing = true;
            q.close(self.child.unwrap());
        }
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        self.view.as_ref().unwrap().paint(c, f);
    }
}
pub(super) fn run(dir: PathBuf) {
    let progress = Rc::new(RefCell::new(Progress::default()));
    GameEngine::new(EngineConfig::new("Recovery primary", 480, 320).application())
        .run(Primary {
            dir,
            progress: progress.clone(),
            view: None,
            child: None,
            closing: false,
        })
        .unwrap();
    assert!(progress.borrow().completed);
    record("both windows recovered and closed");
}
