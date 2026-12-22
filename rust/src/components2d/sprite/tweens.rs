//! The sprite tweens of `SpriteTweens.cs`: tint, opacity, offset, scale and rotation moves, a
//! flash, pop in and out, a punch and a shake.
//!
//! The C# tweens move the sprite's own size and position. A Rust sprite takes its size and
//! position from its entity, so these move the visual state of the renderer instead, `offset`
//! and `scale`, and leave the entity alone. Tween the entity's transform with
//! [`crate::tween`] when it is the entity that has to move.
//!
//! As in C#, every property has a channel, and a tween started on it replaces the one that was
//! moving the same property. The tweens tick in the component's `update`.

use std::cell::Cell;
use std::rc::Rc;

use glam::{Vec2, Vec4};

use crate::core::Color;
use crate::tween::{Easing, Tween, TweenChannel, TweenContext};

use super::SpriteRenderer;

const OFFSET: u8 = 1;
const SCALE: u8 = 2;
const ROTATION: u8 = 4;
const TINT: u8 = 8;
const FLASH: u8 = 16;

const CHANNEL_OFFSET: i64 = 1;
const CHANNEL_SCALE: i64 = 2;
const CHANNEL_ROTATION: i64 = 3;
const CHANNEL_TINT: i64 = 4;
const CHANNEL_FLASH: i64 = 5;

/// The visual state a tween reads and writes. A tween holds a clone of the `Rc` and cannot
/// borrow the renderer, so the renderer mirrors itself into the cells before a tick and takes
/// back what the tick changed.
struct Shared {
    offset: Cell<Vec2>,
    scale: Cell<Vec2>,
    rotation: Cell<f32>,
    tint: Cell<Color>,
    flash: Cell<f32>,
    changed: Cell<u8>,
}

pub(super) struct Tweens {
    context: TweenContext,
    shared: Rc<Shared>,
    shakes: u32,
}

impl Tweens {
    fn new() -> Self {
        Self {
            context: TweenContext::new(),
            shared: Rc::new(Shared {
                offset: Cell::new(Vec2::ZERO),
                scale: Cell::new(Vec2::ONE),
                rotation: Cell::new(0.0),
                tint: Cell::new(Color::WHITE),
                flash: Cell::new(0.0),
                changed: Cell::new(0),
            }),
            shakes: 0,
        }
    }

    pub(super) fn is_active(&self) -> bool {
        self.context.count() > 0
    }

    fn play_on_channel(&mut self, channel: TweenChannel, tween: Tween) {
        self.context.play_on_channel(channel, tween);
    }
}

fn vec2_tween(
    shared: &Rc<Shared>,
    cell: fn(&Shared) -> &Cell<Vec2>,
    bit: u8,
    to: Vec2,
    duration: f32,
) -> Tween {
    let getter = shared.clone();
    let setter = shared.clone();
    Tween::to_vec2(
        move || cell(&getter).get(),
        move |value| {
            cell(&setter).set(value);
            setter.changed.set(setter.changed.get() | bit);
        },
        to,
        duration,
    )
}

fn f32_tween(
    shared: &Rc<Shared>,
    cell: fn(&Shared) -> &Cell<f32>,
    bit: u8,
    to: f32,
    duration: f32,
) -> Tween {
    let getter = shared.clone();
    let setter = shared.clone();
    Tween::to_f32(
        move || cell(&getter).get(),
        move |value| {
            cell(&setter).set(value);
            setter.changed.set(setter.changed.get() | bit);
        },
        to,
        duration,
    )
}

fn color_to_vec4(color: Color) -> Vec4 {
    Vec4::new(color.r, color.g, color.b, color.a)
}

impl SpriteRenderer {
    /// Whether any tween is still moving this sprite.
    pub fn is_tweening(&self) -> bool {
        self.tweening()
    }

    /// Stops every tween where it is.
    pub fn kill_tweens(&mut self) {
        if let Some(tweens) = &mut self.tweens {
            tweens.context.kill_all();
        }
    }

    /// Moves the sprite's `offset`. A new move replaces the one running.
    pub fn tween_offset(&mut self, to: Vec2, duration: f32) {
        let (shared, tweens) = self.start();
        let tween = vec2_tween(&shared, |s| &s.offset, OFFSET, to, duration);
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_OFFSET), tween);
    }

    /// Scales the sprite about its pivot, 1 being the size the entity gives it.
    pub fn tween_scale(&mut self, to: Vec2, duration: f32) {
        let (shared, tweens) = self.start();
        let tween = vec2_tween(&shared, |s| &s.scale, SCALE, to, duration);
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_SCALE), tween);
    }

    /// Turns the sprite, in degrees.
    pub fn tween_rotation(&mut self, to: f32, duration: f32) {
        let (shared, tweens) = self.start();
        let tween = f32_tween(&shared, |s| &s.rotation, ROTATION, to, duration);
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_ROTATION), tween);
    }

    /// Changes the colour the sprite is multiplied with, alpha included.
    pub fn tween_tint(&mut self, to: Color, duration: f32) {
        let (shared, tweens) = self.start();
        let getter = shared.clone();
        let setter = shared.clone();
        let tween = Tween::to_vec4(
            move || color_to_vec4(getter.tint.get()),
            move |value| {
                setter
                    .tint
                    .set(Color::rgba(value.x, value.y, value.z, value.w));
                setter.changed.set(setter.changed.get() | TINT);
            },
            color_to_vec4(to),
            duration,
        );
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_TINT), tween);
    }

    /// Changes how see-through the sprite is and leaves its colour alone, 0 being invisible.
    /// It shares a channel with [`tween_tint`](Self::tween_tint), the later one wins.
    pub fn tween_opacity(&mut self, to: f32, duration: f32) {
        let (shared, tweens) = self.start();
        let getter = shared.clone();
        let setter = shared.clone();
        let tween = Tween::to_f32(
            move || getter.tint.get().a,
            move |value| {
                setter.tint.set(setter.tint.get().with_alpha(value));
                setter.changed.set(setter.changed.get() | TINT);
            },
            to,
            duration,
        );
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_TINT), tween);
    }

    /// Lights the sprite up in a colour and lets it fade back to how it was, for something
    /// that just got hit. `amount` is how much of the colour there is to begin with.
    pub fn flash(&mut self, color: Color, duration: f32, amount: f32) {
        self.flash_color = color;
        self.flash_amount = amount;
        let (shared, tweens) = self.start();
        let tween =
            f32_tween(&shared, |s| &s.flash, FLASH, 0.0, duration).set_easing(Easing::OutQuad);
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_FLASH), tween);
    }

    /// Makes the sprite appear by growing out of nothing to the scale it has now, a little too
    /// far and back. It is hidden from the moment this is called, also while it waits out `delay`.
    pub fn pop_in(&mut self, duration: f32, delay: f32) {
        let to = self.scale;
        self.scale = Vec2::ZERO;
        let (shared, tweens) = self.start();
        let tween = vec2_tween(&shared, |s| &s.scale, SCALE, to, duration)
            .set_easing(Easing::OutBack)
            .set_delay(delay);
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_SCALE), tween);
    }

    /// Makes the sprite disappear by shrinking to nothing.
    pub fn pop_out(&mut self, duration: f32, delay: f32) {
        let (shared, tweens) = self.start();
        let tween = vec2_tween(&shared, |s| &s.scale, SCALE, Vec2::ZERO, duration)
            .set_easing(Easing::InBack)
            .set_delay(delay);
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_SCALE), tween);
    }

    /// A quick bump in scale that settles back to the scale the sprite has now. `amount` is how
    /// much bigger it gets at most, 0.1 a tenth, negative squeezes it.
    pub fn punch(&mut self, amount: f32, duration: f32) {
        // Whatever was scaling it is cut short, so it settles back to the scale it has right now.
        let rest = self.scale;
        let (shared, tweens) = self.start();
        let out = vec2_tween(
            &shared,
            |s| &s.scale,
            SCALE,
            rest * (1.0 + amount),
            duration * 0.3,
        )
        .set_easing(Easing::OutQuad);
        let back = vec2_tween(&shared, |s| &s.scale, SCALE, rest, duration * 0.7)
            .set_easing(Easing::OutBack);
        let tween = Tween::sequence().append(out).append(back).build();
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_SCALE), tween);
    }

    /// Rattles the sprite about where its offset is now, dying down until it is back there.
    /// `strength` is how far it gets thrown at most.
    pub fn shake(&mut self, strength: f32, duration: f32) {
        let home = self.offset;
        let (shared, tweens) = self.start();
        tweens.shakes = tweens.shakes.wrapping_add(1);
        let mut state = tweens.shakes.wrapping_mul(0x9E37_79B9) | 1;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state as f32 / u32::MAX as f32) * 2.0 - 1.0
        };
        let setter = shared.clone();
        let tween = Tween::to_f32(
            || 0.0,
            move |progress| {
                let left = 1.0 - progress;
                let kick = Vec2::new(next(), next()) * (strength * left);
                setter.offset.set(home + kick);
                setter.changed.set(setter.changed.get() | OFFSET);
            },
            1.0,
            duration,
        );
        tweens.play_on_channel(TweenChannel::from_key(CHANNEL_OFFSET), tween);
    }

    /// The tween state with the visual state mirrored into it, ready to start a tween.
    fn start(&mut self) -> (Rc<Shared>, &mut Tweens) {
        let tweens = self.tweens.get_or_insert_with(|| Box::new(Tweens::new()));
        tweens.shared.load(
            self.offset,
            self.scale,
            self.rotation,
            self.tint,
            self.flash_amount,
        );
        (tweens.shared.clone(), &mut **tweens)
    }

    /// Moves the tweens along and takes over what they changed.
    pub(super) fn tick_tweens(&mut self, dt: f32) {
        let Some(tweens) = self.tweens.as_mut() else {
            return;
        };
        if tweens.context.count() == 0 {
            return;
        }
        tweens.shared.load(
            self.offset,
            self.scale,
            self.rotation,
            self.tint,
            self.flash_amount,
        );
        tweens.shared.changed.set(0);
        tweens.context.tick(dt);
        let shared = &tweens.shared;
        let changed = shared.changed.get();
        if changed & OFFSET != 0 {
            self.offset = shared.offset.get();
        }
        if changed & SCALE != 0 {
            self.scale = shared.scale.get();
        }
        if changed & ROTATION != 0 {
            self.rotation = shared.rotation.get();
        }
        if changed & TINT != 0 {
            self.tint = shared.tint.get();
        }
        if changed & FLASH != 0 {
            self.flash_amount = shared.flash.get();
        }
    }
}

impl Shared {
    fn load(&self, offset: Vec2, scale: Vec2, rotation: f32, tint: Color, flash: f32) {
        self.offset.set(offset);
        self.scale.set(scale);
        self.rotation.set(rotation);
        self.tint.set(tint);
        self.flash.set(flash);
    }
}
