//! Exercise the main presenter's real detach, offscreen, resize and reattach paths.
use super::{CheckTally, GalleryScene, report::TestChecks};
use horizon::{
    Capture, CaptureError, SubmittedFrame2D, SurfaceCommand::*, SurfaceState, SurfaceStatus,
    prelude::*,
};
use std::sync::mpsc::{self, Receiver, TryRecvError};
#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Window,
    Offline,
    RepeatDetach,
    Resized,
    Restored,
    RepeatAttach,
}
use Phase::*;
pub struct Surface {
    checks: TestChecks,
    round: usize,
    phase: Phase,
    request: u64,
    device: Option<u64>,
    start: [u32; 2],
    after: u64,
    before: u64,
    age: f32,
    pending: Option<Receiver<Result<Capture, CaptureError>>>,
    done: bool,
    probe: Image,
}
impl Surface {
    pub fn new() -> Self {
        Self {
            checks: TestChecks::new("Surface"),
            round: 0,
            phase: Window,
            request: 0,
            device: None,
            start: [0; 2],
            after: 0,
            before: 0,
            age: 0.,
            pending: None,
            done: false,
            probe: Image::from_rgba(
                1,
                1,
                [44, 178, 233, 255],
                horizon::graphics::Filter::Nearest,
            )
            .expect("one texel"),
        }
    }
    fn fail(&mut self, c: &mut Scene2DContext<'_>, reason: &str) {
        self.checks.check(
            &format!("cycle {} {:?} {reason}", self.round + 1, self.phase),
            false,
        );
        c.commands.surface(Reattach);
        self.done = true;
        self.checks.report();
    }
    fn detached(&self) -> bool {
        matches!(self.phase, Offline | RepeatDetach | Resized)
    }
    fn extent(&self) -> [u32; 2] {
        if self.phase == Resized {
            [
                self.start[0].saturating_sub(17).max(32),
                self.start[1].saturating_sub(13).max(32),
            ]
        } else {
            self.start
        }
    }
    fn channel(&self) -> usize {
        (self.round + self.phase as usize) % 3
    }
}
impl GalleryScene for Surface {
    fn update(&mut self, c: &mut Scene2DContext<'_>, dt: f32, _: bool) {
        if self.done {
            return;
        }
        c.request_redraw();
        self.age += dt;
        if self.age > 6. {
            self.fail(c, "request, submission or capture timed out");
            return;
        }
        let Some(status) = c.world.resources.get::<SurfaceStatus>().cloned() else {
            return;
        };
        let Some(frame) = c.world.resources.get::<SubmittedFrame2D>().cloned() else {
            return;
        };
        if self.device.is_none() {
            self.device = Some(status.device_id);
            self.start = status.extent;
            self.after = frame.frame_id;
            return;
        }
        if status.state == SurfaceState::DeviceLost || Some(status.device_id) != self.device {
            self.fail(c, "presentation device changed");
            return;
        }
        if self.request != 0 {
            if status.last_request != self.request {
                return;
            }
            if let Some(e) = &status.error {
                self.fail(c, e);
                return;
            }
        }
        if frame.frame_id <= self.after {
            return;
        }
        if self.phase == Offline && status.offscreen_frames < self.before + 5 {
            return;
        }
        let size = self.extent();
        let attached = if self.detached() {
            SurfaceState::Detached
        } else {
            SurfaceState::Attached
        };
        if status.state != attached
            || frame.device_id != status.device_id
            || frame.offscreen != self.detached()
            || status.extent != size
            || frame.stats.output_extent != size
        {
            self.fail(
                c,
                &format!(
                    "unexpected host state {status:?}, submitted extent {:?}",
                    frame.stats.output_extent
                ),
            );
            return;
        }
        let Some(rx) = &self.pending else {
            let (tx, rx) = mpsc::channel();
            c.commands.capture_pixels(move |r| {
                let _ = tx.send(r);
            });
            self.pending = Some(rx);
            self.after = frame.frame_id;
            return;
        };
        let shot = match rx.try_recv() {
            Ok(Ok(s)) => s,
            Ok(Err(e)) => {
                self.fail(c, &e.to_string());
                return;
            }
            Err(TryRecvError::Empty) => return,
            Err(_) => {
                self.fail(c, "readback disconnected");
                return;
            }
        };
        let label = format!("cycle {} {:?}", self.round + 1, self.phase);
        if [shot.width, shot.height] != size
            || shot.rgba.len() != shot.width as usize * shot.height as usize * 4
            || size.contains(&0)
        {
            self.fail(c, "wrong captured extent");
            return;
        }
        self.checks.check(
            &format!("{label} device, state and target"),
            status.device_id == frame.device_id
                && frame.frame_id > self.after
                && status.state == attached
                && frame.stats.output_extent == size,
        );
        if self.phase == Offline {
            self.checks.check(
                &format!("{label} five offscreen submissions"),
                status.offscreen_frames >= self.before + 5,
            );
        }
        let pixel = |x: u32| {
            let i = ((shot.height / 2 * shot.width + x) * 4) as usize;
            &shot.rgba[i..i + 4]
        };
        let p = pixel(shot.width / 2);
        let channel = self.channel();
        self.checks.check(
            &format!("{label} fresh opaque colour"),
            p[3] == 255 && p[channel] > 235 && (0..3).filter(|&i| i != channel).all(|i| p[i] < 20),
        );
        let texel = pixel(shot.width / 4);
        self.checks.check(
            &format!("{label} original image still draws"),
            texel[3] == 255 && texel[2] > texel[1] && texel[1] > texel[0] && texel[2] > 200,
        );
        self.pending = None;
        self.age = 0.;
        self.after = frame.frame_id;
        let command = match self.phase {
            Window => {
                self.before = status.offscreen_frames;
                self.phase = Offline;
                Detach
            }
            Offline => {
                self.phase = RepeatDetach;
                Detach
            }
            RepeatDetach => {
                self.phase = Resized;
                ResizeDetached(self.extent())
            }
            Resized => {
                self.phase = Restored;
                Reattach
            }
            Restored => {
                self.phase = RepeatAttach;
                Reattach
            }
            RepeatAttach => {
                self.round += 1;
                if self.round == 3 {
                    self.done = true;
                    self.checks.report();
                }
                self.phase = Window;
                self.request = 0;
                return;
            }
        };
        self.request = c.commands.surface(command);
    }
    fn render_world(&mut self, c: &mut Scene2DContext<'_>, f: &mut Frame) {
        let v = c.viewport;
        f.canvas.fill_rect(
            v,
            [
                Color::rgb(1., 0., 0.),
                Color::rgb(0., 1., 0.),
                Color::rgb(0., 0., 1.),
            ][self.channel()],
        );
        f.canvas.image(
            &self.probe,
            Rect::new(v.width * 0.2, v.height * 0.4, v.width * 0.1, v.height * 0.2),
            Color::WHITE,
        );
    }
    fn render_ui(&mut self, _: &mut Scene2DContext<'_>, f: &mut Frame, _: bool) {
        let _ = f.ui_canvas.text(
            &Font::ui(),
            &format!(
                "Surface    {} of 3 cycles complete    {:?}    {} failures",
                self.round,
                self.phase,
                self.checks.failed()
            ),
            vec2(24., 85.),
            18.,
            Color::WHITE,
        );
    }
    fn tally(&self) -> Option<CheckTally> {
        Some(self.checks.tally(self.done))
    }
}
