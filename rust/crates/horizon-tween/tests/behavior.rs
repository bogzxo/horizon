use horizon_tween::{
    CoroutineStep, Easing, FixedStepClock, LoopMode, TimerScheduler, Tween, TweenContext,
    UICorners, UIDockMagnifier as DockMagnifier, UIRubberBand, UISpring, UISpring2D, ease,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[test]
fn fixed_step_clock_matches_csharp_semantics() {
    let c = FixedStepClock::new(60, 8);
    assert_eq!(c.steps_per_second(), 60);
    assert!((c.step_time() - (1.0 / 60.0)).abs() < 0.000001);
    assert_eq!(c.max_steps_per_update(), 8);

    let mut total = 0i32;
    let mut clock = FixedStepClock::new(60, 8);
    for _ in 0..144 {
        total += clock.advance(1.0 / 144.0);
    }
    assert_eq!(total, 60);
    assert_eq!(clock.dropped(), 0);

    let mut c = FixedStepClock::new(60, 8);
    assert_eq!(c.advance(0.5 / 60.0), 0);
    assert!(c.parts() > 0);
    assert_eq!(c.advance(0.5 / 60.0), 1);

    let mut c = FixedStepClock::new(60, 4);
    let due = c.advance(1.0);
    assert_eq!(due, 4);
    assert_eq!(c.dropped(), 56);
    assert_eq!(c.parts(), 0);

    let mut c = FixedStepClock::new(60, 8);
    assert_eq!(c.advance(-0.1), 0);
    assert_eq!(c.advance(f32::NAN), 0);
    assert_eq!(c.advance(f32::INFINITY), 0);

    c.advance(0.5 / 60.0);
    c.restore(10, 99);
    assert_eq!(c.parts(), 10);
    assert_eq!(c.steps(), 99);
    assert_eq!(c.advance(0.0), 0);
}

#[test]
fn timer_scheduler_after_every_pause_cancel_clear() {
    let mut s = TimerScheduler::new();
    let n = Rc::new(Cell::new(0));
    let n1 = n.clone();
    s.after(0.1, move || n1.set(n1.get() + 1));
    s.update(0.05);
    assert_eq!(n.get(), 0);
    s.update(0.05);
    assert_eq!(n.get(), 1);
    s.update(1.0);
    assert_eq!(n.get(), 1);

    let mut s = TimerScheduler::new();
    let n = Rc::new(Cell::new(0));
    let n1 = n.clone();
    let h = s.every(0.1, move || n1.set(n1.get() + 1), -1);
    s.update(0.35);
    assert_eq!(n.get(), 3);
    assert!(s.set_paused(h, true));
    s.update(1.0);
    assert_eq!(n.get(), 3);
    assert!(s.set_paused(h, false));
    s.update(0.1);
    assert_eq!(n.get(), 4);
    assert!(s.cancel(h));
    s.update(1.0);
    assert_eq!(n.get(), 4);

    let mut s = TimerScheduler::new();
    let n = Rc::new(Cell::new(0));
    let n1 = n.clone();
    s.every(0.1, move || n1.set(n1.get() + 1), 2);
    s.update(0.1);
    s.update(0.1);
    s.update(0.1);
    assert_eq!(n.get(), 2);

    let mut s = TimerScheduler::new();
    let n = Rc::new(Cell::new(0));
    let n1 = n.clone();
    s.every(0.1, move || n1.set(n1.get() + 1), -1);
    s.clear();
    s.update(1.0);
    assert_eq!(n.get(), 0);
}

#[test]
fn coroutine_steps_and_stops() {
    let mut s = TimerScheduler::new();
    let n = Rc::new(Cell::new(0));
    let n1 = n.clone();
    let phase = Rc::new(Cell::new(0));
    let h = s.start_coroutine(move || {
        let p = phase.get();
        if p == 0 {
            phase.set(1);
            return CoroutineStep::Wait(0.1);
        }
        if p == 1 {
            n1.set(n1.get() + 1);
            phase.set(2);
            return CoroutineStep::Wait(0.1);
        }
        n1.set(n1.get() + 1);
        CoroutineStep::Done
    });
    assert!(!h.is_none());
    s.update(0.1);
    assert_eq!(n.get(), 1);
    s.update(0.1);
    assert_eq!(n.get(), 2);
    s.update(1.0);
    assert_eq!(n.get(), 2);
}

#[test]
fn easing_boundaries_and_key_shapes() {
    let all = [
        Easing::Linear,
        Easing::InSine,
        Easing::OutSine,
        Easing::InOutSine,
        Easing::InQuad,
        Easing::OutQuad,
        Easing::InOutQuad,
        Easing::InCubic,
        Easing::OutCubic,
        Easing::InOutCubic,
        Easing::InQuart,
        Easing::OutQuart,
        Easing::InOutQuart,
        Easing::InQuint,
        Easing::OutQuint,
        Easing::InOutQuint,
        Easing::InExpo,
        Easing::OutExpo,
        Easing::InOutExpo,
        Easing::InCirc,
        Easing::OutCirc,
        Easing::InOutCirc,
        Easing::InBack,
        Easing::OutBack,
        Easing::InOutBack,
        Easing::InElastic,
        Easing::OutElastic,
        Easing::InOutElastic,
        Easing::InBounce,
        Easing::OutBounce,
        Easing::InOutBounce,
    ];
    for e in all {
        assert!((ease(e, 0.0) - 0.0).abs() < 1e-4, "{e:?} at 0");
        assert!((ease(e, 1.0) - 1.0).abs() < 1e-4, "{e:?} at 1");
        assert!(ease(e, 0.5).is_finite(), "{e:?} mid finite");
    }
    assert!((ease(Easing::InQuad, 0.5) - 0.25).abs() < 0.001);
    assert!((ease(Easing::OutQuad, 0.5) - 0.75).abs() < 0.001);
    assert!((ease(Easing::InCubic, 0.5) - 0.125).abs() < 0.001);
    assert!((ease(Easing::OutCubic, 0.5) - 0.875).abs() < 0.001);
    assert!(ease(Easing::OutBack, 0.5) > 1.0);
    assert!(ease(Easing::InBack, 0.5) < 0.0);
}

#[test]
fn tween_to_f32_interpolates_delay_and_completes() {
    let value = Rc::new(Cell::new(0.0f32));
    let vget = value.clone();
    let vset = value.clone();
    let mut t = Tween::to_f32(move || vget.get(), move |v| vset.set(v), 10.0, 1.0)
        .set_easing(Easing::Linear)
        .set_delay(0.2);
    t.play();
    t.tick(0.1);
    assert_eq!(value.get(), 0.0);
    t.tick(0.1);
    t.tick(0.5);
    assert!((value.get() - 5.0).abs() < 0.05);
    t.tick(0.5);
    assert!((value.get() - 10.0).abs() < 0.001);
    assert!(t.is_completed());
}

#[test]
fn tween_loops_pingpong_callbacks_and_kill() {
    let value = Rc::new(Cell::new(0.0f32));
    let vget = value.clone();
    let vset = value.clone();
    let starts = Rc::new(Cell::new(0));
    let completes = Rc::new(Cell::new(0));
    let loops = Rc::new(Cell::new(0));
    let killed = Rc::new(Cell::new(0));
    let s = starts.clone();
    let c = completes.clone();
    let l = loops.clone();
    let k = killed.clone();
    let mut t = Tween::to_f32(move || vget.get(), move |v| vset.set(v), 1.0, 1.0)
        .set_loops(2, LoopMode::PingPong)
        .on_start(move || s.set(s.get() + 1))
        .on_complete(move || c.set(c.get() + 1))
        .on_loop(move |_| l.set(l.get() + 1))
        .on_kill(move || k.set(k.get() + 1));
    t.play();
    t.tick(0.5);
    assert_eq!(starts.get(), 1);
    assert!((value.get() - 0.5).abs() < 0.01);
    t.tick(0.5);
    assert_eq!(loops.get(), 1);
    t.tick(1.0);
    assert_eq!(completes.get(), 1);
    assert!(t.is_completed());
    assert!((value.get() - 0.0).abs() < 0.01); // even pingpong ends at start
    assert_eq!(killed.get(), 0);
}

#[test]
fn tween_sequence_works() {
    let v = Rc::new(Cell::new(0.0f32));
    let log: Rc<RefCell<Vec<&'static str>>> = Rc::new(RefCell::new(Vec::new()));
    let v1g = v.clone();
    let v1s = v.clone();
    let v2g = v.clone();
    let v2s = v.clone();
    let log1 = log.clone();
    let log2 = log.clone();
    let seq = Tween::sequence()
        .append(
            Tween::to_f32(move || v1g.get(), move |x| v1s.set(x), 10.0, 1.0)
                .set_easing(Easing::Linear),
        )
        .join_callback(move || log1.borrow_mut().push("join"))
        .append_callback(move || log2.borrow_mut().push("mid"))
        .append(
            Tween::to_f32(move || v2g.get(), move |x| v2s.set(x), 20.0, 1.0)
                .set_easing(Easing::Linear),
        )
        .build();
    let mut ctx = TweenContext::new();
    ctx.play(seq);
    ctx.tick(0.5);
    assert!((v.get() - 5.0).abs() < 0.05);
    ctx.tick(0.5);
    ctx.tick(0.5);
    assert!((v.get() - 15.0).abs() < 0.1);
    ctx.tick(0.5);
    assert!((v.get() - 20.0).abs() < 0.05);
    let got = log.borrow().clone();
    assert!(got.contains(&"join"));
    assert!(got.contains(&"mid"));
}

#[test]
fn context_channel_replacement_kills_old() {
    let a = Rc::new(Cell::new(0.0f32));
    let b = Rc::new(Cell::new(0.0f32));
    let (a1, a2) = (a.clone(), a.clone());
    let (b1, b2) = (b.clone(), b.clone());
    let mut ctx = TweenContext::new();
    ctx.play_on_channel(
        "x",
        Tween::to_f32(move || a1.get(), move |v| a2.set(v), 10.0, 1.0),
    );
    ctx.tick(0.5);
    assert!((a.get() - 5.0).abs() < 0.1);
    ctx.play_on_channel(
        "x",
        Tween::to_f32(move || b1.get(), move |v| b2.set(v), 5.0, 1.0),
    );
    ctx.tick(0.5);
    assert!((a.get() - 5.0).abs() < 0.1);
    assert!((b.get() - 2.5).abs() < 0.1);
}

#[test]
fn ui_spring_converges_snaps_and_retargets() {
    for damping in [0.86f32, 1.0, 1.4] {
        let mut s = UISpring::new(0.0);
        assert!(s.is_settled());
        s.set_target(1.0);
        let mut moving = true;
        let mut steps = 0;
        while moving && steps < 300 {
            moving = s.step(1.0 / 60.0, 0.26, damping);
            steps += 1;
        }
        assert!(!moving);
        assert!(steps > 1 && steps < 300);
        assert!(s.is_settled());
        assert!((s.value() - 1.0).abs() < 0.001);
        assert!(s.velocity().abs() < 0.01);
    }

    let mut spring = UISpring::new(0.0);
    spring.set_target(1.0);
    for _ in 0..4 {
        spring.step(1.0 / 60.0, 0.26, 0.86);
    }
    let value_before = spring.value();
    let vel_before = spring.velocity();
    assert!(vel_before > 0.5);
    spring.set_target(0.0);
    assert!((spring.value() - value_before).abs() < 0.0001);
    assert!((spring.velocity() - vel_before).abs() < 0.0001);
    spring.step_with(0.002, 0.26, 0.86, 1.0, UISpring::POSITION_EPSILON);
    assert!(spring.value() > value_before);
    for _ in 0..240 {
        if !spring.step(1.0 / 60.0, 0.26, 0.86) {
            break;
        }
    }
    assert!(spring.is_settled());
    assert!(spring.value().abs() < 0.001);

    let mut s2 = UISpring::new(0.0);
    s2.set_target(42.0);
    let moving = s2.step_with(1.0 / 60.0, 0.26, 0.86, 0.0, UISpring::POSITION_EPSILON);
    assert!(!moving);
    assert!(s2.is_settled());
    assert!((s2.value() - 42.0).abs() < 0.0001);
    assert_eq!(s2.velocity(), 0.0);
}

#[test]
fn ui_spring2d_and_corners_match_csharp() {
    let mut s = UISpring2D::new(glam::Vec2::ZERO);
    s.set_target(glam::Vec2::new(100.0, -50.0));
    let mut moving = true;
    for _ in 0..300 {
        if !moving {
            break;
        }
        moving = s.step(1.0 / 60.0, 0.22, 0.88);
    }
    assert!(!moving);
    assert!(s.is_settled());
    let v = s.value();
    assert!((v.x - 100.0).abs() < 0.01);
    assert!((v.y + 50.0).abs() < 0.01);

    assert_eq!(UICorners::concentric(0.0, 4.0), 0.0);
    assert_eq!(UICorners::concentric(-2.0, 4.0), 0.0);
    assert_eq!(UICorners::concentric(16.0, 4.0), 12.0);
    assert_eq!(UICorners::concentric(10.0, 8.0), 4.0);
    assert_eq!(UICorners::concentric_min(10.0, 8.0, 2.0), 2.0);
    assert_eq!(UICorners::concentric(16.0, -3.0), 16.0);
}

#[test]
fn rubber_band_clamp_unclamp_and_dock_magnifier() {
    let c = UIRubberBand::clamp(100.0, 200.0, UIRubberBand::DEFAULT_COEFF);
    assert!(c > 0.0 && c < 200.0);
    assert_eq!(
        UIRubberBand::clamp(0.0, 100.0, UIRubberBand::DEFAULT_COEFF),
        0.0
    );
    let back = UIRubberBand::unclamp(c, 200.0, UIRubberBand::DEFAULT_COEFF);
    assert!((back - 100.0).abs() < 0.01);

    assert!((DockMagnifier::scale(0.0) - 1.24).abs() < 0.001);
    assert!((DockMagnifier::scale(34.0) - 1.12).abs() < 0.001);
    assert!((DockMagnifier::scale(-34.0) - 1.12).abs() < 0.001);
    assert!(DockMagnifier::scale(10.0) > DockMagnifier::scale(34.0));
    assert!(DockMagnifier::scale(34.0) > DockMagnifier::scale(60.0));
    assert!(DockMagnifier::scale(60.0) > 1.0);
    assert_eq!(DockMagnifier::scale(68.0), 1.0);
    assert_eq!(DockMagnifier::scale(-68.0), 1.0);
    assert_eq!(DockMagnifier::scale(120.0), 1.0);
    assert_eq!(DockMagnifier::scale_for_distance(0.0, 0.0, 0.24), 1.0);
    assert_eq!(DockMagnifier::scale_for_distance(0.0, 68.0, 0.0), 1.0);
    assert_eq!(DockMagnifier::scale_for_distance(f32::NAN, 68.0, 0.24), 1.0);
    assert!((DockMagnifier::scale_for_distance(0.0, 100.0, 0.5) - 1.5).abs() < 0.001);
    assert!((DockMagnifier::scale_for_distance(50.0, 100.0, 0.5) - 1.25).abs() < 0.001);
    assert_eq!(DockMagnifier::scale_for_distance(100.0, 100.0, 0.5), 1.0);
}
