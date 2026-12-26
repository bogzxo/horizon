use super::*;
use horizon_tween::UISpring;

#[derive(Clone, Debug, PartialEq)]
pub enum TabEvent {
    Moved { from: usize, to: usize },
    TearOff { index: usize, position: Vec2 },
    Cancel,
}
/// Live tear-off preview in UI coordinates. A cancel ends the preview, not necessarily the drag.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TabTearEvent {
    Move { index: usize, position: Vec2 },
    Cancel,
    Drop { index: usize, position: Vec2 },
}

impl<T> crate::choices::TabStrip<T> {
    /// Enable live previews. Drain them each update. Disabling discards queued previews.
    /// The ordinary tab event queue still receives the committed drop exactly once.
    pub fn set_tear_off_tracking(&mut self, enabled: bool) {
        if enabled {
            self.drag.preview.get_or_insert_with(Vec::new);
        } else {
            self.drag.preview = None;
        }
    }

    pub fn take_tear_off_events(&mut self) -> Vec<TabTearEvent> {
        self.drag
            .preview
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

#[derive(Clone, Debug)]
struct Grab {
    origin: usize,
    index: usize,
    start: Vec2,
    left: f32,
    x: f32,
    torn: bool,
    moving: bool,
}
#[derive(Clone, Debug, Default)]
pub(crate) struct TabDrag {
    grab: Option<Grab>,
    offsets: Vec<UISpring>,
    pub events: Vec<TabEvent>,
    preview: Option<Vec<TabTearEvent>>,
    /// The way of a swipe over tabs that go by whole.
    pub swipe: horizon_input::SwipeSteps,
}
impl TabDrag {
    pub fn start(&mut self, index: usize, at: Vec2, rect: Rect, ctx: &mut EventCtx) {
        self.grab = Some(Grab {
            origin: index,
            index,
            start: at,
            left: rect.x,
            x: rect.x,
            torn: false,
            moving: false,
        });
        ctx.capture();
    }
    pub fn active(&self) -> bool {
        self.grab.is_some()
    }
    pub fn torn(&self) -> bool {
        self.grab.as_ref().is_some_and(|g| g.torn)
    }
    pub fn click_candidate(&self) -> Option<usize> {
        self.grab.as_ref().filter(|g| !g.moving).map(|g| g.index)
    }
    pub fn display(&self, i: usize, mut r: Rect) -> Rect {
        if let Some(g) = &self.grab
            && g.moving
            && g.index == i
        {
            r.x = g.x;
        } else if let Some(o) = self.offsets.get(i) {
            r.x += o.value();
        }
        r
    }
    pub fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.offsets.is_empty() {
            return;
        }
        let mut moving = false;
        for o in &mut self.offsets {
            moving |= o.step_with(dt, 0.18, 0.88, Appearance::motion_speed(), 0.01);
        }
        if !moving {
            self.offsets.clear();
        }
        ctx.redraw();
    }
    pub fn track(
        &mut self,
        event: &Event,
        rects: &[Rect],
        ctx: &mut EventCtx,
    ) -> Option<(usize, usize)> {
        self.track_in(event, rects, ctx, None)
    }
    pub fn track_strip(
        &mut self,
        event: &Event,
        rects: &[Rect],
        ctx: &mut EventCtx,
    ) -> Option<(usize, usize)> {
        let band = ctx.bounds;
        self.track_in(event, rects, ctx, Some(band))
    }
    fn track_in(
        &mut self,
        event: &Event,
        rects: &[Rect],
        ctx: &mut EventCtx,
        strip: Option<Rect>,
    ) -> Option<(usize, usize)> {
        let g = self.grab.as_mut()?;
        let mut notify = |event| {
            if let Some(queue) = &mut self.preview {
                queue.push(event);
            }
        };
        let Some(rect) = rects.get(g.index).copied() else {
            if g.torn {
                notify(TabTearEvent::Cancel);
            }
            self.grab = None;
            ctx.release();
            return None;
        };
        let mut to = g.index;
        let finish;
        match &event.event {
            InputEvent::Focus(false)
            | InputEvent::Key {
                key: Key::Escape,
                down: true,
                ..
            }
            | InputEvent::Pointer(horizon_input::Pointer {
                phase: Phase::Cancel,
                ..
            }) => {
                if g.torn {
                    notify(TabTearEvent::Cancel);
                }
                self.events.push(TabEvent::Cancel);
                to = g.origin;
                finish = true;
                g.moving = true;
            }
            InputEvent::Pointer(p) if matches!(p.phase, Phase::Move | Phase::Up) => {
                // TabStrip.OnPointerDrag owns the hysteresis. Up uses the last drag
                // state and the release position, even if no final move was sent.
                if p.phase == Phase::Move || strip.is_none() {
                    let band = strip.unwrap_or(rect);
                    let outside = (band.y - p.position.y).max(p.position.y - band.bottom());
                    let was_torn = g.torn;
                    g.torn = outside > if was_torn { 22. } else { 26. };
                    if g.torn {
                        notify(TabTearEvent::Move {
                            index: g.index,
                            position: p.position,
                        });
                    } else if was_torn {
                        notify(TabTearEvent::Cancel);
                    }
                }
                if p.phase == Phase::Move || strip.is_none() {
                    g.moving |= g.torn || (p.position.x - g.start.x).abs() > 4.;
                }
                g.x = g.left + p.position.x - g.start.x;
                finish = p.phase == Phase::Up;
                if g.torn {
                    if finish {
                        notify(TabTearEvent::Drop {
                            index: g.index,
                            position: p.position,
                        });
                        self.events.push(TabEvent::TearOff {
                            index: g.index,
                            position: p.position,
                        });
                        ctx.emit(Action::Custom(format!("tab-tear-off:{}", g.index)));
                    }
                } else if g.moving {
                    // The edge that goes ahead counts, not the middle: past the middle of a neighbour the two change
                    // places, and on the way back they do so again at the same spot, however wide each of them is. A
                    // tab that is brought back to where it was taken is then in its old place.
                    while to + 1 < rects.len() && g.x + rect.width > rects[to + 1].center().x {
                        to += 1;
                    }
                    // Only where it didn't go forth, since its own old slot would count as a neighbour then.
                    while to <= g.index && to > 0 && g.x < rects[to - 1].center().x {
                        to -= 1;
                    }
                }
            }
            _ => return None,
        }
        let from = g.index;
        if finish {
            ctx.release();
        }
        if !g.moving {
            if finish {
                self.grab = None;
            }
            return None;
        }
        ctx.consume();
        ctx.redraw();
        self.offsets.resize(rects.len(), UISpring::new(0.));
        let mut left = rect.x;
        if from != to && to < rects.len() {
            let gap = if rects.len() > 1 {
                rects[1].x - rects[0].right()
            } else {
                0.
            };
            let distance = (rect.width + gap) * if to > from { 1. } else { -1. };
            let spring = self.offsets.remove(from);
            self.offsets.insert(to, spring);
            for i in from.min(to)..=from.max(to) {
                if i != to {
                    let o = &mut self.offsets[i];
                    o.set_value(o.value() + distance);
                    o.set_target(0.);
                }
            }
            left = if to > from {
                rects[to].right() - rect.width
            } else {
                rects[to].x
            };
            g.index = to;
            self.events.push(TabEvent::Moved { from, to });
            ctx.emit(Action::Custom(format!("tab-moved:{from}->{to}")));
        }
        if finish {
            self.offsets[g.index].snap(g.x - left);
            self.offsets[g.index].set_target(0.);
            self.grab = None;
        }
        Some((from, to))
    }
}
