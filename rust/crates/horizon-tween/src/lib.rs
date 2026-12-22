mod dock;
mod easing;
mod motion_lease;
mod rubber_band;
mod spring;
mod timing;
mod tween;

pub use dock::UIDockMagnifier;
pub use easing::{Easing, ease};
pub use motion_lease::{FrameDemand, MotionClock, MotionLease, MotionPolicy};
pub use rubber_band::UIRubberBand;
pub use spring::{UICorners, UISpring, UISpring2D, UISpringPreset};
pub use timing::{
    CoroutineHandle, CoroutineStep, FixedStepClock, MAX_FIRES_PER_UPDATE, TimerCommands,
    TimerHandle, TimerScheduler,
};
pub use tween::{
    LoopMode, MAX_LOOPS_PER_TICK, Tween, TweenChannel, TweenCommands, TweenContext,
    TweenDoneFuture, TweenEvent, TweenEventKind, TweenHandle, TweenSequenceBuilder,
};
