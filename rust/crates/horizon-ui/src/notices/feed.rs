//! A stack of cards in the corner. The newest is at the bottom, each goes by itself after a while or is pushed away to the right,
//! and one under the pointer stays.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_input::{Event, InputEvent, MouseButton, Phase};
use horizon_tween::MotionPolicy;

use super::{Places, Pressed, Shown, Touched, Words};
use crate::look::{Icon, space, text, time};
use crate::theme::{Elevation, Tone};
use crate::{Action, EventCtx, Paint, Widget};

/// One card of a [`NotificationFeed`].
#[derive(Clone, Debug)]
pub struct NotificationCard {
    pub id: u64,
    pub words: Words,
    /// The name of its icon. One that isn't known leaves the place empty.
    pub icon: String,
    pub tone: Tone,
    /// How much is done of what the card is about, from 0 to 1, or `NaN` where nobody knows it.
    pub progress: Option<f32>,
    /// How long it stays, in seconds. With 0 it stays until somebody closes it.
    pub seconds: f32,
    pub actions: Vec<String>,
    pub closed: bool,
    age: f32,
    alpha: f32,
    arrive: f32,
    swipe_offset: f32,
    swipe_velocity: f32,
    swipe_detent_fired: bool,
}

impl NotificationCard {
    /// Its time begins again.
    pub fn renew(&mut self) {
        self.age = 0.0;
        if !self.closed {
            self.alpha = 1.0;
        }
    }

    pub fn close(&mut self) {
        self.closed = true;
    }

    pub fn swipe_offset(&self) -> f32 {
        self.swipe_offset
    }

    fn touched(&self, hit: Option<FeedHit>) -> (Option<Pressed>, bool) {
        match hit {
            Some(FeedHit::Close(id)) if id == self.id => (Some(Pressed::Closed), true),
            Some(FeedHit::Action(id, index)) if id == self.id => {
                (Some(Pressed::Choice(index)), true)
            }
            Some(FeedHit::Card(id)) if id == self.id => (None, true),
            _ => (None, false),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedHit {
    Close(u64),
    Action(u64, usize),
    Card(u64),
}

/// The cards. A press is an [`Action::Custom`] of `notify:<id>:close`, `notify:<id>:dismiss` for one that was pushed away, or
/// `notify:<id>:action:<number>`.
pub struct NotificationFeed {
    cards: Vec<NotificationCard>,
    next_id: u64,
    pub width: f32,
    pub max_shown: usize,
    pub font_size: f32,
    text_scale: f32,
    sweep: f32,
    hovered_hit: Option<FeedHit>,
    drag_hit: Option<FeedHit>,
    drag_start_x: f32,
    drag_swiping: bool,
}

impl Default for NotificationFeed {
    fn default() -> Self {
        Self::new()
    }
}

impl NotificationFeed {
    const GAP: f32 = space::INNER;
    const SWEEP_SECONDS: f32 = 1.4;
    const SLIDE: f32 = space::APART;
    const SWIPE_START: f32 = 5.0;
    const SWIPE_DISMISS: f32 = 88.0;
    const SWIPE_FADE: f32 = 160.0;

    pub fn new() -> Self {
        Self {
            cards: Vec::new(),
            next_id: 1,
            width: 380.0,
            max_shown: 4,
            font_size: text::NAME,
            text_scale: 0.0,
            sweep: 0.0,
            hovered_hit: None,
            drag_hit: None,
            drag_start_x: 0.0,
            drag_swiping: false,
        }
    }

    /// The size of its text as a share of the usual one, 0 for that one itself.
    pub fn set_text_scale(&mut self, ratio: f32) {
        self.text_scale = if ratio.is_finite() && ratio > 0.0 {
            ratio
        } else {
            0.0
        };
    }

    pub fn text_scale(&self) -> f32 {
        self.text_scale
    }

    fn text_pixels(&self) -> f32 {
        if self.text_scale > 0.0 {
            text::NAME * self.text_scale
        } else {
            self.font_size.max(8.0)
        }
    }

    pub fn cards(&self) -> &[NotificationCard] {
        &self.cards
    }

    pub fn card_mut(&mut self, id: u64) -> Option<&mut NotificationCard> {
        self.cards.iter_mut().find(|c| c.id == id)
    }

    /// Shows a card. The first line of `text` is its title, or the first sentence where it has several, and what follows is the
    /// reason. It begins with a capital letter in any case.
    pub fn show(
        &mut self,
        text: impl Into<String>,
        icon: impl Into<String>,
        tone: Tone,
        seconds: f32,
        actions: Vec<String>,
    ) -> u64 {
        let mut said = text.into();
        if let Some(first) = said.chars().next().filter(|first| first.is_lowercase()) {
            said = first.to_uppercase().chain(said.chars().skip(1)).collect();
        }
        let id = self.next_id;
        self.next_id += 1;
        self.cards.push(NotificationCard {
            id,
            words: Words::of(&said),
            icon: icon.into(),
            tone,
            progress: None,
            seconds: seconds.max(0.0),
            actions,
            closed: false,
            age: 0.0,
            alpha: 1.0,
            arrive: 0.0,
            swipe_offset: 0.0,
            swipe_velocity: 0.0,
            swipe_detent_fired: false,
        });
        let keep = self.max_shown.max(1);
        if self.cards.len() > keep {
            let drop = self.cards.len() - keep;
            self.cards.drain(0..drop);
        }
        id
    }

    pub fn close(&mut self, id: u64) {
        if let Some(c) = self.card_mut(id) {
            c.close();
        }
    }

    pub fn renew(&mut self, id: u64) {
        if let Some(c) = self.card_mut(id) {
            c.renew();
        }
    }

    fn card_width(&self, room: f32) -> f32 {
        if room > 1.0 {
            self.width.min(room)
        } else {
            self.width
        }
    }

    fn shown<'a>(&self, card: &'a NotificationCard) -> Shown<'a> {
        Shown {
            words: &card.words,
            sign: Icon::named(&card.icon),
            tone: card.tone,
            choices: &card.actions,
            asks: false,
            has_cross: true,
            keyboard: None,
            progress: card.progress,
            most_lines: super::LINES,
            px: self.text_pixels(),
        }
    }

    /// Where each card is and what is where on it.
    fn placed(&self, bounds: Rect, font: &Font) -> Vec<(Rect, Places)> {
        let width = self.card_width(bounds.width);
        let mut y = bounds.bottom();
        let mut placed: Vec<_> = self
            .cards
            .iter()
            .rev()
            .map(|card| {
                let places = self.shown(card).places(font, width);
                y -= places.height;
                let slide = (1.0 - card.alpha) * Self::SLIDE + card.swipe_offset;
                let area = Rect::new(bounds.right() - width + slide, y, width, places.height);
                y -= Self::GAP * card.alpha;
                (area, places)
            })
            .collect();
        placed.reverse();
        placed
    }

    fn hit_at(&self, bounds: Rect, font: &Font, point: Vec2) -> Option<FeedHit> {
        let placed = self.placed(bounds, font);
        let (card, (area, places)) = self
            .cards
            .iter()
            .zip(&placed)
            .rev()
            .find(|(card, (area, _))| !card.closed && area.contains(point))?;
        Some(match self.shown(card).hit(places, point - area.min()) {
            Some(Pressed::Closed) => FeedHit::Close(card.id),
            Some(Pressed::Choice(index)) => FeedHit::Action(card.id, index),
            None => FeedHit::Card(card.id),
        })
    }
}

impl Widget for NotificationFeed {
    fn visual_outset(&self) -> f32 {
        Elevation::E2.outset()
    }

    fn hit_test_visible(&self) -> bool {
        self.cards.iter().any(|card| !card.closed)
    }

    fn contains_hit_point(&self, bounds: Rect, font: &Font, point: Vec2) -> bool {
        self.hit_at(bounds, font, point).is_some()
    }

    fn measure(&self, font: &Font, available: Vec2) -> Vec2 {
        let width = if available.x.is_finite() {
            self.card_width(available.x)
        } else {
            self.width
        };
        let height: f32 = self
            .cards
            .iter()
            .map(|card| self.shown(card).places(font, width).height + Self::GAP)
            .sum();
        Vec2::new(width, (height - Self::GAP).max(0.0))
    }

    fn tick(&mut self, ctx: &mut EventCtx, dt: f32) {
        if self.cards.is_empty() {
            return;
        }
        self.sweep = (self.sweep + dt / Self::SWEEP_SECONDS) % 1.0;
        let hovered_card = match self.hovered_hit {
            Some(FeedHit::Close(id) | FeedHit::Action(id, _) | FeedHit::Card(id)) => Some(id),
            None => None,
        };
        let reduced_motion = MotionPolicy::reduced_motion();
        let step = if reduced_motion { 1.0 } else { dt / time::CALM };
        let mut need_redraw = false;

        for card in &mut self.cards {
            if !card.closed && !(self.drag_swiping && self.drag_hit == Some(FeedHit::Card(card.id)))
            {
                if card.swipe_offset.abs() > 0.2 || card.swipe_velocity.abs() > 0.5 {
                    if reduced_motion {
                        card.swipe_offset = 0.0;
                        card.swipe_velocity = 0.0;
                    } else {
                        let accel = -180.0 * card.swipe_offset - 22.0 * card.swipe_velocity;
                        card.swipe_velocity += accel * dt;
                        card.swipe_offset += card.swipe_velocity * dt;
                    }
                    need_redraw = true;
                } else {
                    card.swipe_offset = 0.0;
                    card.swipe_velocity = 0.0;
                }
            }
            let held = hovered_card == Some(card.id);
            if !held && !card.closed && card.seconds > 0.0 {
                card.age += dt;
            }
            card.arrive = (card.arrive + step).min(1.0);
            let before = card.alpha;
            card.alpha = if card.closed {
                (card.alpha - step).max(0.0)
            } else {
                let left = if card.seconds > 0.0 {
                    ((card.seconds - card.age) / time::CALM).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                left.min(1.0 - (1.0 - card.arrive).powi(3))
            };
            if card.progress.is_some_and(f32::is_nan) || card.alpha != before {
                need_redraw = true;
            }
        }
        let before = self.cards.len();
        self.cards.retain(|c| c.alpha > 0.001);
        if self.cards.len() != before || need_redraw {
            ctx.redraw();
        }
    }

    fn paint(&self, ctx: &mut Paint<'_>) {
        if self.cards.is_empty() || ctx.bounds.is_empty() {
            return;
        }
        let (theme, font) = (ctx.theme, ctx.font);
        for (card, (area, places)) in self.cards.iter().zip(self.placed(ctx.bounds, font)) {
            let (over, is_over_card) = card.touched(self.hovered_hit);
            let touched = Touched {
                over,
                down: card.touched(self.drag_hit).0,
                is_over_card,
            };
            let pushed = (1.0 - card.swipe_offset / Self::SWIPE_FADE).clamp(0.25, 1.0);
            ctx.canvas.with_opacity(card.alpha * pushed, |canvas| {
                self.shown(card)
                    .paint(canvas, theme, font, area, &places, touched, self.sweep);
            });
        }
    }

    fn event(&mut self, ctx: &mut EventCtx, event: &Event) {
        if !ctx.enabled || self.cards.is_empty() {
            return;
        }
        if let InputEvent::Pointer(p) = &event.event {
            match p.phase {
                Phase::Move => {
                    if self.drag_hit.is_some() {
                        let delta = p.position.x - self.drag_start_x;
                        if !self.drag_swiping && delta.abs() >= Self::SWIPE_START {
                            self.drag_swiping = true;
                        }
                        if self.drag_swiping
                            && let Some(
                                FeedHit::Card(id) | FeedHit::Close(id) | FeedHit::Action(id, _),
                            ) = self.drag_hit
                        {
                            let reached_dismiss = if let Some(card) = self.card_mut(id) {
                                let reached = delta >= Self::SWIPE_DISMISS
                                    && card.swipe_offset < Self::SWIPE_DISMISS
                                    && !card.swipe_detent_fired;
                                card.swipe_offset = if delta >= 0.0 { delta } else { delta * 0.22 };
                                if reached {
                                    card.swipe_detent_fired = true;
                                } else if delta < Self::SWIPE_DISMISS {
                                    card.swipe_detent_fired = false;
                                }
                                reached
                            } else {
                                false
                            };
                            if reached_dismiss {
                                // Domain event only; host maps to platform haptic if desired.
                                ctx.emit(Action::Custom(format!("notify:{id}:haptic:alignment")));
                            }
                            ctx.redraw();
                            ctx.consume();
                        }
                    } else {
                        let hit = self.hit_at(ctx.bounds, &ctx.font, p.position);
                        if hit != self.hovered_hit {
                            self.hovered_hit = hit;
                            ctx.redraw();
                        }
                    }
                }
                Phase::Down if p.button == MouseButton::Left => {
                    if let Some(hit) = self.hit_at(ctx.bounds, &ctx.font, p.position) {
                        self.drag_hit = Some(hit);
                        self.drag_start_x = p.position.x;
                        self.drag_swiping = false;
                        ctx.capture();
                        ctx.consume();
                    }
                }
                Phase::Up if p.button == MouseButton::Left => {
                    let started = self.drag_hit.take();
                    let swiped = self.drag_swiping;
                    self.drag_swiping = false;
                    ctx.release();
                    let Some(hit) = started else {
                        return;
                    };
                    if swiped {
                        if let FeedHit::Card(id) | FeedHit::Close(id) | FeedHit::Action(id, _) = hit
                            && let Some(card) = self.card_mut(id)
                        {
                            card.swipe_detent_fired = false;
                            if card.swipe_offset >= Self::SWIPE_DISMISS {
                                card.close();
                                ctx.emit(Action::Custom(format!("notify:{id}:dismiss")));
                            } else if MotionPolicy::reduced_motion() {
                                card.swipe_offset = 0.0;
                                card.swipe_velocity = 0.0;
                            }
                            // Non-dismissed non-reduced-motion release snaps back via tick spring.
                        }
                        ctx.redraw();
                        ctx.consume();
                        return;
                    }
                    if self.hit_at(ctx.bounds, &ctx.font, p.position) == Some(hit) {
                        match hit {
                            FeedHit::Close(id) => {
                                self.close(id);
                                ctx.emit(Action::Custom(format!("notify:{id}:close")));
                            }
                            FeedHit::Action(id, idx) => {
                                self.close(id);
                                ctx.emit(Action::Custom(format!("notify:{id}:action:{idx}")));
                            }
                            FeedHit::Card(_) => {}
                        }
                        ctx.redraw();
                        ctx.consume();
                    }
                }
                Phase::Cancel => {
                    let started = self.drag_hit.take();
                    let swiped = self.drag_swiping;
                    self.drag_swiping = false;
                    ctx.release();
                    if swiped
                        && let Some(FeedHit::Card(id) | FeedHit::Close(id) | FeedHit::Action(id, _)) =
                            started
                        && let Some(card) = self.card_mut(id)
                    {
                        card.swipe_detent_fired = false;
                        if card.swipe_offset >= Self::SWIPE_DISMISS {
                            card.close();
                            ctx.emit(Action::Custom(format!("notify:{id}:dismiss")));
                        } else {
                            card.swipe_offset = 0.0;
                            card.swipe_velocity = 0.0;
                        }
                        ctx.redraw();
                    }
                }
                _ => {}
            }
        }
    }
}
