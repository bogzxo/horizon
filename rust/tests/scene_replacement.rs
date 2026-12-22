//! Exercise replacement through the same command queue as a running scene.
use horizon::prelude::*;
use std::{cell::RefCell, rc::Rc};
#[derive(Default)]
struct Original(usize);
impl Scene for Original {
    fn update(&mut self, _: &mut SceneContext<'_>, _: f32) {
        self.0 += 1;
    }
}
#[derive(Default)]
struct Candidate {
    reject: bool,
    initialized: usize,
    warmups: usize,
    shown: usize,
}
impl Scene for Candidate {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        assert!(c.commands.is_preparing());
        self.initialized += 1;
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, _: &mut Frame) {
        if c.commands.is_warmup_draw() {
            assert!(c.commands.is_preparing());
            self.warmups += 1;
            if self.reject {
                c.commands.reject_preparation("bad frame");
            } else if self.warmups == 1 {
                c.commands.report_unfinished();
            }
        }
    }
    fn on_shown(&mut self, c: &mut SceneContext<'_>) {
        assert!(!c.commands.is_preparing());
        self.shown += 1;
    }
}
#[test]
fn rejected_draw_and_final_validation_preserve_the_live_scene() {
    let mut engine = GameEngine::default();
    engine.start(Original::default());
    engine.tick(0.016);
    let errors = Rc::new(RefCell::new(Vec::new()));
    for reject in [true, false] {
        let before = engine.scenes.active::<Original>().unwrap().0;
        let dest = errors.clone();
        engine.scenes.commands.set_scene_safely_with(
            Candidate {
                reject,
                ..Default::default()
            },
            |c| {
                assert!(c.commands.is_preparing() && !c.commands.is_warmup_draw());
                Err("validation failed".into())
            },
            move |e| dest.borrow_mut().push(e),
        );
        engine.tick(0.016);
        assert!(engine.scenes.active::<Original>().unwrap().0 > before);
    }
    assert_eq!(&*errors.borrow(), &["bad frame", "validation failed"]);
    engine
        .scenes
        .commands
        .set_scene_safely(Candidate::default(), |e| panic!("{e}"));
    engine.tick(0.016);
    let active = engine.scenes.active::<Candidate>().unwrap();
    assert_eq!(
        (active.initialized, active.warmups, active.shown),
        (1, 2, 1)
    );
    // Depth counts scenes below the active one. Replacement cannot leave
    // the retired original underneath as a pop destination.
    assert_eq!(engine.scenes.depth(), 0);
    assert!(!engine.scenes.can_pop());
}

#[cfg(feature = "tools")]
#[test]
fn bridge_reports_reload_results_and_survives_session_replacement() {
    use horizon::{
        LocalBridge,
        bridge::{BridgeMessage as Msg, MemoryLink},
    };
    let mut engine = GameEngine::default();
    let (game, mut peer) = MemoryLink::pair();
    engine
        .resources
        .insert(LocalBridge::new(game).with_reload(|engine, path| {
            if path != "ui.hor" {
                return Err("unknown asset".into());
            }
            engine.resources.insert(String::from(path));
            Ok(3)
        }));
    for (id, path) in [(7, "ui.hor"), (8, "other.hor")] {
        peer.send(&Msg::ReloadAsset {
            request_id: Some(id),
            path: path.into(),
        })
        .unwrap();
        engine.pump_local_bridge().unwrap();
        let Some(Msg::ReloadResult(r)) = peer.try_read_message().unwrap() else {
            panic!("missing reload reply")
        };
        assert_eq!(r.request_id, Some(id));
        assert_eq!(r.path, path);
        assert_eq!(
            (r.ok, r.reloaded_count),
            if id == 7 { (true, 3) } else { (false, 0) }
        );
        assert_eq!(r.error.as_deref(), (id == 8).then_some("unknown asset"));
    }
    assert_eq!(engine.resources.get::<String>().unwrap(), "ui.hor");
    let (next, mut client) = MemoryLink::pair();
    engine.resources.insert(LocalBridge::new(next));
    client.send(&Msg::Ping { id: Some(19) }).unwrap();
    engine.tick(0.016);
    assert!(matches!(
        client.try_read_message().unwrap(),
        Some(Msg::Pong { id: Some(19) })
    ));
    assert!(engine.resources.remove::<LocalBridge>().is_some());
    engine.pump_local_bridge().unwrap();
    assert!(!engine.resources.contains::<LocalBridge>());
}

#[cfg(feature = "assets")]
#[test]
fn invalid_asset_keeps_the_scene_then_catalog_installs_a_valid_scene() {
    use horizon::{
        assets2d::{Assets2D, GameSceneCatalog, Registry},
        content::{ContentStore, MemorySource},
    };
    use std::sync::Arc;
    let files = MemorySource::from_embedded(&[
        ("bad.hor", b"let scene = {" as &[u8]),
        ("room.hor", br#"let scene={name:"room",entities:[{name:"sign",type:"Text2D",properties:{Text:"Room"}}]};"#),
    ])
    .unwrap();
    let mut engine = GameEngine::default();
    engine
        .resources
        .insert(Assets2D::new(Arc::new(ContentStore::new(Arc::new(files)))));
    engine.start(Original::default());
    engine.tick(0.016);
    let errors = Rc::new(RefCell::new(Vec::new()));
    let out = errors.clone();
    engine.replace_asset_scene("bad.hor", Registry::standard(), None, true, move |e| {
        out.borrow_mut().push(e)
    });
    engine.tick(0.016);
    assert_eq!(errors.borrow().len(), 1);
    assert!(!errors.borrow()[0].is_empty());
    assert!(engine.scenes.active::<Original>().is_some());
    let catalog = GameSceneCatalog::parse(
        r#"let scenes=[{id:"room",title:"Room",scene:"room.hor"}];"#,
        None,
    )
    .unwrap();
    engine.replace_catalog_scene(&catalog, "room", Registry::standard(), false, |e| {
        panic!("{e}")
    });
    engine.tick(0.016);
    assert!(engine.scenes.active::<Original>().is_none());
    let world = engine.scenes.world().unwrap();
    let sign = world.find("sign").expect("authored sign");
    assert_eq!(
        world
            .get::<horizon::components2d::Text2D>(sign)
            .unwrap()
            .text,
        "Room"
    );
    assert!(!engine.tick(0.016).is_empty());
}

#[test]
fn idle_application_uses_the_cli_deadline_instead_of_the_environment_default() {
    let capture = horizon::CaptureOptions::default()
        .quit_after(10.)
        .with_args(["--theme", "dark", "--quit-after", "2.5"]);
    let mut engine =
        GameEngine::new(EngineConfig::new("idle", 640, 480).application()).with_capture(capture);
    engine.start(Original::default());
    assert_eq!(engine.capture_deadline(), Some(2.5));
    engine.tick(2.);
    assert!(!engine.exiting());
    engine.tick(0.5);
    assert!(engine.exiting());
    assert_eq!(engine.capture_deadline(), None);
}

#[test]
fn loading_screen_yields_to_first_draw_and_held_scene_can_fail_safely() {
    use horizon::loading::{Load, LoadState, LoadingExt};
    let mut engine = GameEngine::default();
    let service = engine.loading();
    service.show_screen();
    assert!(service.screen_visible());
    engine.start(Original::default());
    engine.tick(0.016);
    assert!(!service.screen_visible());
    let handle = service.start(
        Load::new("room")
            .build(|(), _| {
                Ok(Candidate {
                    reject: true,
                    ..Default::default()
                })
            })
            .hold(),
    );
    for _ in 0..8 {
        engine.tick(0.016);
        if handle.state() == LoadState::Ready {
            break;
        }
    }
    assert_eq!(handle.state(), LoadState::Ready);
    assert!(!service.activate_safely::<Original>(
        &handle,
        &mut engine.scenes.commands,
        |_| panic!("wrong type")
    ));
    assert_eq!(handle.state(), LoadState::Ready);
    let failure = Rc::new(RefCell::new(None));
    let copy = failure.clone();
    assert!(service.activate_safely::<Candidate>(
        &handle,
        &mut engine.scenes.commands,
        move |error| *copy.borrow_mut() = Some(error)
    ));
    assert_eq!(handle.state(), LoadState::Activated);
    assert!(service.held().is_none());
    engine.tick(0.016);
    assert_eq!(failure.borrow().as_deref(), Some("bad frame"));
    assert!(engine.scenes.active::<Original>().is_some());
}
