//! Explicit session for a trusted local editor. No endpoint is opened automatically.
use super::*;
use crate::bridge::{
    self, BridgeControlAction as Control, BridgeMessage as Msg, MemoryLink, Metrics, StateMessage,
};

mod authoring;
pub use authoring::AddedToScene;

type Reload = Box<dyn FnMut(&mut GameEngine, &str) -> Result<usize, String>>;
type TimeTravelHandler =
    Box<dyn FnMut(&mut GameEngine, &str, &bridge::json::Value) -> Result<bridge::json::Value, String>>;

/// Whether what the scripts draw is to be seen.
type Drawings = Box<dyn FnMut(&mut GameEngine, bool)>;
type News = Box<dyn FnMut(&mut GameEngine) -> Vec<Msg>>;

/// Plays the game from outside. Also asked without a [`Drive`] in every frame, for the answers that took their time.
type Driver = Box<dyn FnMut(&mut GameEngine, Option<(i64, bridge::drive::Drive)>) -> Vec<bridge::drive::Driven>>;

type Debugger = Box<dyn FnMut(&mut GameEngine, Option<&bridge::json::Value>) -> Vec<bridge::json::Value>>;

/// Install in engine resources. Native callers may pass the link returned by
/// bridge::spawn_io_pump. Keep the application in charge of endpoints and reload permissions.
pub struct LocalBridge {
    link: MemoryLink,
    reload: Option<Reload>,
    time_travel: Option<TimeTravelHandler>,
    debugger: Option<Debugger>,
    driver: Option<Driver>,
    drawings: Option<Drawings>,
    news: Option<News>,
    authoring: Option<authoring::Authoring>,
    /// The scene the editor knows the game is in.
    scene: Option<String>,
    #[cfg(feature = "audio")]
    unmute: Option<(Arc<horizon_audio::AudioMixer>, f32)>,
}
impl LocalBridge {
    pub fn new(link: MemoryLink) -> Self {
        Self {
            link,
            reload: None,
            time_travel: None,
            debugger: None,
            driver: None,
            drawings: None,
            news: None,
            authoring: None,
            scene: None,
            #[cfg(feature = "audio")]
            unmute: None,
        }
    }
    /// Handles [`Msg::TimeTravel`] commands (pause, resume, step, rewind, heatmap, reload, fix_and_resume).
    pub fn with_time_travel(
        mut self,
        handler: impl FnMut(&mut GameEngine, &str, &bridge::json::Value) -> Result<bridge::json::Value, String>
            + 'static,
    ) -> Self {
        self.time_travel = Some(Box::new(handler));
        self
    }
    /// Takes what a debugger sends (see [`bridge::debug`]), and gives what there is to tell it. Also called
    /// without a message every frame, for what happened by itself.
    pub fn with_debugger(
        mut self,
        handler: impl FnMut(&mut GameEngine, Option<&bridge::json::Value>) -> Vec<bridge::json::Value> + 'static,
    ) -> Self {
        self.debugger = Some(Box::new(handler));
        self
    }
    /// Lets somebody play the game from outside, see [`bridge::drive`].
    pub fn with_driver(
        mut self,
        handler: impl FnMut(&mut GameEngine, Option<(i64, bridge::drive::Drive)>) -> Vec<bridge::drive::Driven> + 'static,
    ) -> Self {
        self.driver = Some(Box::new(handler));
        self
    }
    /// Shows or hides what the scripts draw to see what they do ([`Msg::ScriptDrawings`]).
    pub fn with_drawings(mut self, handler: impl FnMut(&mut GameEngine, bool) + 'static) -> Self {
        self.drawings = Some(Box::new(handler));
        self
    }
    /// Asks in every frame what the game has to tell the editor by itself.
    pub fn with_news(mut self, handler: impl FnMut(&mut GameEngine) -> Vec<Msg> + 'static) -> Self {
        self.news = Some(Box::new(handler));
        self
    }
    /// Enables live world edits for a trusted local editor.
    pub fn with_authoring(mut self) -> Self {
        self.authoring = Some(authoring::Authoring::default());
        self
    }
    /// Lets an editor's new entities and components be made with the registry of the game, which knows its scripts and
    /// the names of its layers. `lend` calls what it gets with it.
    #[cfg(feature = "assets")]
    pub fn with_registry(mut self, lend: impl Fn(&mut dyn FnMut(&crate::assets2d::Registry)) + 'static) -> Self {
        if let Some(authoring) = &mut self.authoring {
            authoring.of_the_game = Some(Box::new(lend));
        }
        self
    }
    pub fn with_reload(
        mut self,
        handler: impl FnMut(&mut GameEngine, &str) -> Result<usize, String> + 'static,
    ) -> Self {
        self.reload = Some(Box::new(handler));
        self
    }
    fn state(&self, engine: &GameEngine) -> StateMessage {
        #[cfg(feature = "audio")]
        let muted = self.unmute.is_some();
        #[cfg(not(feature = "audio"))]
        let muted = false;
        StateMessage {
            paused: engine.scenes.paused,
            time_scale: engine.time_scale,
            scene_name: scene_name(engine).to_owned(),
            muted,
            scene_generation: Some(engine.scenes.generation as i64),
            agent_command_count: None,
        }
    }
    fn pump(&mut self, engine: &mut GameEngine) -> Result<(), bridge::BridgeMessageError> {
        if let Some(authoring) = &mut self.authoring {
            authoring.observe(engine);
        }
        // Going to another scene is the game's own doing, so nobody asks for it.
        if !engine.scenes.layers.is_empty()
            && self.scene.as_deref() != Some(scene_name(engine))
            && self.scene.replace(scene_name(engine).to_owned()).is_some()
        {
            self.link.send(&Msg::State(self.state(engine)))?;
        }
        self.answer(engine)?;
        for message in self.news.as_mut().map(|news| news(engine)).unwrap_or_default() {
            self.link.send(&message)?;
        }
        self.debug(engine, None)?;
        self.drive(engine, None)
    }
    fn drive(&mut self, engine: &mut GameEngine, asked: Option<(i64, bridge::drive::Drive)>) -> Result<(), bridge::BridgeMessageError> {
        let answers = match (&mut self.driver, asked) {
            (Some(driver), asked) => driver(engine, asked),
            (None, Some((request_id, _))) => {
                vec![bridge::drive::Driven { request_id, result: Err("this game can't be controlled remotely".into()) }]
            }
            (None, None) => return Ok(()),
        };
        answers.into_iter().try_for_each(|answer| self.link.send(&Msg::Driven(answer)))
    }
    fn debug(
        &mut self,
        engine: &mut GameEngine,
        message: Option<&bridge::json::Value>,
    ) -> Result<(), bridge::BridgeMessageError> {
        let Some(debugger) = &mut self.debugger else {
            return Ok(());
        };
        // A browser has no debugger link.
        #[cfg(not(target_arch = "wasm32"))]
        for packet in debugger(engine, message) {
            self.link.send(&bridge::debug::message(packet))?;
        }
        Ok(())
    }
    fn answer(&mut self, engine: &mut GameEngine) -> Result<(), bridge::BridgeMessageError> {
        for _ in 0..64 {
            if self.link.pending_outbound() >= 128 {
                return Ok(());
            }
            let Some(msg) = self.link.try_read_message()? else {
                return Ok(());
            };
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(packet) = bridge::debug::packet(&msg) {
                self.debug(engine, Some(packet))?;
                continue;
            }
            if let Msg::Drive { request_id, what } = msg {
                self.drive(engine, Some((request_id, what)))?;
                continue;
            }
            if let Some(reply) = self.respond(engine, msg) {
                self.link.send(&reply)?;
            }
        }
        // A bounded batch that may have more work. A sleeping peer wakes the host on arrival.
        engine.scenes.commands.request_frame();
        Ok(())
    }
    fn respond(&mut self, engine: &mut GameEngine, msg: Msg) -> Option<Msg> {
        let reply = match msg {
            Msg::Ping { id } => Msg::Pong { id },
            Msg::Input { events } => {
                bridge::apply_bridge_events_to_input_state(&mut engine.input, &events);
                return None;
            }
            Msg::Focus { focused } => {
                engine.input.push(InputEvent::Focus(focused));
                return None;
            }
            Msg::Resize { width, height, .. } if width > 0 && height > 0 => {
                engine
                    .scenes
                    .commands
                    .request_inner_size(WindowSize::Physical([width as u32, height as u32]));
                return None;
            }
            Msg::Control { action, value } => {
                match action {
                    Control::Pause => engine.scenes.paused = true,
                    Control::Resume => engine.scenes.paused = false,
                    Control::Step => engine.scenes.step(),
                    Control::TimeScale => {
                        if let Some(scale) = value
                            .and_then(|v| v.as_f64())
                            .map(|s| s as f32)
                            .filter(|s| s.is_finite() && *s >= 0.)
                        {
                            engine.time_scale = scale;
                        }
                    }
                    // Like the button of the window, so a game that has something left to do may do it first.
                    Control::Stop => {
                        if engine.close_requested() {
                            engine.exit();
                        }
                    }
                    #[cfg(feature = "audio")]
                    Control::Mute => {
                        let mute = value
                            .and_then(|v| v.as_bool())
                            .unwrap_or(self.unmute.is_none());
                        if mute
                            && self.unmute.is_none()
                            && let Some(m) =
                                engine.resources.get::<Arc<horizon_audio::AudioMixer>>()
                        {
                            self.unmute = Some((m.clone(), m.master_volume()));
                            m.set_master_volume(0.);
                        } else if !mute {
                            self.restore_volume();
                        }
                    }
                    _ => {}
                }
                Msg::State(self.state(engine))
            }
            #[cfg(feature = "assets")]
            Msg::Tiles { path, text } if self.reload.is_some() => {
                let message = engine.map_edited(&path, &text).err()?;
                Msg::Log { level: bridge::LogLevel::Error, message }
            }
            Msg::ScriptDrawings { on } => {
                if let Some(handler) = &mut self.drawings {
                    handler(engine, on);
                    // A game that is paused shows it too.
                    engine.scenes.commands.request_frame();
                }
                return None;
            }
            Msg::GetMetrics {
                request_id,
                gpu_passes,
            } => Msg::Metrics {
                request_id,
                metrics: engine.bridge_metrics_with_passes(gpu_passes),
            },
            Msg::ReloadAsset { path, request_id } => {
                let result = match &mut self.reload {
                    Some(handler) => handler(engine, &path),
                    None => Err("asset reload is disabled".to_owned()),
                };
                Msg::ReloadResult(bridge::ReloadResult {
                    request_id,
                    paths: vec![path],
                    kind: "asset".into(),
                    ok: result.is_ok(),
                    reloaded_count: result.as_ref().copied().unwrap_or(0).min(i32::MAX as usize)
                        as i32,
                    error: result.err(),
                    diagnostics: None,
                })
            }
            Msg::TimeTravel { op, args } => match &mut self.time_travel {
                Some(handler) => match handler(engine, &op, &args) {
                    Ok(state) => Msg::TimeTravelState {
                        ok: true,
                        state,
                        error: None,
                    },
                    Err(error) => Msg::TimeTravelState {
                        ok: false,
                        state: bridge::json::Value::Null,
                        error: Some(error),
                    },
                },
                None => Msg::TimeTravelState {
                    ok: false,
                    state: bridge::json::Value::Null,
                    error: Some("time travel is not active".to_owned()),
                },
            },
            message @ (Msg::SetEditorCamera { .. } | Msg::PickAt { .. } | Msg::PickRect { .. }
                | Msg::SetTransform2D { .. } | Msg::SetComponent { .. } | Msg::RemoveComponent { .. }
                | Msg::AddToScene { .. } | Msg::RemoveFromScene { .. } | Msg::SpawnEntity { .. } | Msg::DestroyEntity { .. }
                | Msg::ReparentEntity { .. } | Msg::GetRuntimeChanges) => {
                return self.authoring.as_mut().and_then(|authoring| authoring.handle(engine, message));
            }
            _ => return None,
        };
        Some(reply)
    }
    #[cfg(feature = "audio")]
    fn restore_volume(&mut self) {
        if let Some((m, volume)) = self.unmute.take()
            && m.master_volume() == 0.
        {
            m.set_master_volume(volume);
        }
    }
}
/// The path of the scene on screen where it is from a file.
fn scene_name(engine: &GameEngine) -> &str {
    let Some(layer) = engine.scenes.layers.last() else {
        return "";
    };
    #[cfg(feature = "assets")]
    if let Some(assets) = crate::assets2d::SceneAssets::of(&layer.world) {
        return assets.name();
    }
    layer.scene.name()
}
impl Drop for LocalBridge {
    fn drop(&mut self) {
        #[cfg(feature = "audio")]
        self.restore_volume();
        self.link.close();
    }
}
impl GameEngine {
    pub fn pump_local_bridge(&mut self) -> Result<(), bridge::BridgeMessageError> {
        let Some(mut session) = self.resources.remove::<LocalBridge>() else {
            return Ok(());
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(waker) = &self.waker {
            session.link.set_waker(Some(waker.clone()));
        }
        let pumped = session.pump(self);
        if pumped.is_err() || session.link.is_finished() {
            // Nobody is left who could let a stopped script go on.
            let leave = bridge::json::json!({ "type": "request", "seq": 0, "command": "disconnect" });
            let _ = session.debug(self, Some(&leave));
        }
        pumped?;
        if !session.link.is_finished() && !self.resources.contains::<LocalBridge>() {
            self.resources.insert(session);
        }
        Ok(())
    }
    /// Last completed profiler interval and last submitted Canvas geometry counters.
    /// No GPU time is inferred from CPU submission time.
    pub fn bridge_metrics(&self) -> Metrics {
        self.bridge_metrics_with_passes(false)
    }
    fn bridge_metrics_with_passes(&self, include_passes: bool) -> Metrics {
        let snapshot = self.diagnostics.snapshot();
        let report = snapshot.last_frame.filter(|_| snapshot.profiling);
        let interval = report.map_or(0., |r| r.since_last_ms);
        let gpu_frame_ms = snapshot.gpu.as_ref().and_then(|g| g.frame_ms);
        let gpu_passes=snapshot.gpu.filter(|g|include_passes && !g.passes.is_empty()).map(|gpu|{
            bridge::json::Value::Array(gpu.passes.iter().map(|p|bridge::json::json!({"name":p.name,"milliseconds":p.milliseconds,"depth":p.depth,"count":p.count})).collect())
        });
        Metrics {
            fps: if interval > 0. { 1000. / interval } else { 0. },
            frame_time_ms: interval,
            cpu_frame_ms: report.map(|r| r.cpu_ms),
            gpu_frame_ms,
            gpu_passes,
            draw_calls: snapshot.counters.map(|c| c.draw_calls),
            triangles: snapshot.counters.map(|c| u64::from(c.triangles)),
            cells: self.cell_metrics(),
        }
    }
    #[cfg(all(feature = "nanite", not(target_arch = "wasm32")))]
    fn cell_metrics(&self) -> Option<bridge::CellMetrics> {
        let told = crate::scene3d::streaming::authored::stats(self.scenes.world()?);
        // A scene that is loaded as a whole has none.
        (told.loaded + told.waiting + told.failed > 0).then_some(bridge::CellMetrics {
            loaded: told.loaded,
            waiting: told.waiting,
            failed: told.failed,
            main_bytes: told.main_bytes,
            gpu_bytes: told.gpu_bytes,
            main_us: told.main_us,
        })
    }
    #[cfg(not(all(feature = "nanite", not(target_arch = "wasm32"))))]
    fn cell_metrics(&self) -> Option<bridge::CellMetrics> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn controls_and_denied_reload_are_pumped() {
        let (game, mut peer) = MemoryLink::pair();
        let mut engine = GameEngine::new(Default::default());
        engine.resources.insert(LocalBridge::new(game));
        peer.send(&Msg::Control {
            action: Control::Pause,
            value: None,
        })
        .unwrap();
        peer.send(&Msg::ReloadAsset {
            path: "data".into(),
            request_id: Some(2),
        })
        .unwrap();
        engine.pump_local_bridge().unwrap();
        assert!(engine.scenes.paused);
        assert!(matches!(
            peer.try_read_message().unwrap(),
            Some(Msg::State(_))
        ));
        assert!(
            matches!(peer.try_read_message().unwrap(),Some(Msg::ReloadResult(r)) if !r.ok && r.request_id==Some(2))
        );
    }

    #[test]
    fn an_editor_hides_and_shows_what_scripts_draw() {
        let (game, mut peer) = MemoryLink::pair();
        let mut engine = GameEngine::new(Default::default());
        let told = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let heard = told.clone();
        engine.resources.insert(LocalBridge::new(game).with_drawings(move |_, on| heard.borrow_mut().push(on)));
        for on in [false, true] {
            let message = Msg::from_json(&bridge::json::json!({"type": "script_drawings", "on": on})).unwrap();
            assert_eq!(message, Msg::ScriptDrawings { on });
            peer.send(&message).unwrap();
        }
        engine.pump_local_bridge().unwrap();
        assert_eq!(*told.borrow(), [false, true]);
        assert!(peer.try_read_message().unwrap().is_none());
    }

    /// Hex sends the whole map after each stroke, and tells of the file when it is saved.
    #[cfg(feature = "gameplay")]
    #[test]
    fn a_painted_map_is_taken_from_the_editor_until_its_file_is_read_again() {
        use crate::{assets2d::Assets2D, components2d::TileMapComponent};
        let map = |rows: &str| format!("tiles {{ size: (8, 8), sets: {{ a: {{ image: \"a.png\", kinds: {{ \"#\": {{ tile: (0, 0) }} }} }} }}, layers: {{ ground: {{ rows: [\"{rows}\"] }} }} }}");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(8, 8).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let files = [("a.tiles.hor", map("#").into_bytes()), ("a.png", png.into_inner())];
        let source = horizon_content::MemorySource::from_entries(files).unwrap();
        let assets = Assets2D::new(Arc::new(horizon_content::ContentStore::new(Arc::new(source))));

        struct Cave(Assets2D);
        impl crate::scene2d::Scene2DApp for Cave {
            fn init(&mut self, ctx: &mut crate::scene2d::Scene2DContext<'_>) {
                let scope = crate::assets2d::SceneAssets::install(ctx.world, &self.0, "cave");
                let id = ctx.world.spawn("cave");
                ctx.world.add(id, TileMapComponent::load(&scope, "a.tiles.hor").unwrap()).unwrap();
            }
        }
        let (game, mut peer) = MemoryLink::pair();
        let mut engine = GameEngine::new(Default::default());
        engine.resources.insert(assets.clone());
        let config = engine.config.clone();
        engine.start(crate::scene2d::Scene2D::new(Cave(assets), &config));
        engine.scenes.paused = true;
        engine.resources.insert(LocalBridge::new(game).with_reload(|engine, path| {
            engine.file_changed(path);
            Ok(1)
        }));
        let at = |engine: &GameEngine| {
            let world = &engine.scenes.layers.last().unwrap().world;
            let (_, map) = world.query::<TileMapComponent>().next().unwrap();
            [0, 1].map(|x| map.map().unwrap().painted_at(0, x, 0))
        };
        let mut paint = |engine: &mut GameEngine, text: String| {
            let message = Msg::Tiles { path: "a.tiles.hor".into(), text };
            assert_eq!(Msg::from_json(&message.to_json()).unwrap(), message);
            peer.send(&message).unwrap();
            engine.pump_local_bridge().unwrap();
            peer.try_read_message().unwrap()
        };
        assert_eq!(at(&engine), [Some('#'), None]);
        assert_eq!(paint(&mut engine, map(".#")), None);
        assert_eq!(at(&engine), [None, Some('#')]);
        let answer = paint(&mut engine, map("?#"));
        assert!(matches!(answer, Some(Msg::Log { level: bridge::LogLevel::Error, .. })), "{answer:?}");
        assert_eq!(at(&engine), [None, Some('#')]);

        peer.send(&Msg::ReloadAsset { path: "a.tiles.hor".into(), request_id: None }).unwrap();
        engine.pump_local_bridge().unwrap();
        assert!(matches!(peer.try_read_message().unwrap(), Some(Msg::ReloadResult(result)) if result.ok));
        assert_eq!(at(&engine), [Some('#'), None]);
    }

    #[test]
    fn news_comes_without_a_question() {
        let (game, mut peer) = MemoryLink::pair();
        let mut engine = GameEngine::new(Default::default());
        let mut left = 2;
        engine.resources.insert(LocalBridge::new(game).with_news(move |_| {
            left -= 1;
            (left == 0).then_some(Msg::Pong { id: Some(5) }).into_iter().collect()
        }));
        engine.pump_local_bridge().unwrap();
        assert_eq!(peer.try_read_message().unwrap(), None);
        engine.pump_local_bridge().unwrap();
        assert_eq!(peer.try_read_message().unwrap(), Some(Msg::Pong { id: Some(5) }));
    }

    #[test]
    fn authoring_picks_edits_and_reports_changes() {
        let (game, mut peer) = MemoryLink::pair();
        let mut engine = GameEngine::new(EngineConfig::new("test", 500, 400));
        let center = engine.viewport().center();
        struct TestScene;
        impl crate::scene2d::Scene2DApp for TestScene {
            fn init(&mut self, ctx: &mut crate::scene2d::Scene2DContext<'_>) {
                let id = ctx.world.spawn("original");
                ctx.world.transform_mut(id).unwrap().size = glam::Vec2::splat(40.0);
            }
        }
        let config = engine.config.clone();
        engine.start(crate::scene2d::Scene2D::new(TestScene, &config));
        engine.resources.insert(LocalBridge::new(game).with_authoring());
        peer.send(&Msg::SetEditorCamera { enabled: true, position: [0.0, 0.0], zoom: 1.0 }).unwrap();
        peer.send(&Msg::PickAt { x: center.x, y: center.y }).unwrap();
        engine.pump_local_bridge().unwrap();
        let edited = |engine: &GameEngine| engine.scenes.world().unwrap().resources.contains::<crate::scene2d::EditedByHand>();
        assert!(!edited(&engine), "to look is no change");
        let Some(Msg::PickResult { entity_ids }) = peer.try_read_message().unwrap() else {
            panic!("missing pick reply");
        };
        assert_eq!(entity_ids.len(), 1);
        let id = entity_ids[0];
        let commands = [
            Msg::SetTransform2D { entity_id: id, position: [12.0, 25.0], rotation: 30.0, scale: [2.0, 2.0] },
            Msg::SpawnEntity { name: "child".into(), parent: Some(id) },
            Msg::GetRuntimeChanges,
        ];
        for command in commands {
            assert_eq!(Msg::from_json(&command.to_json()).unwrap(), command);
            peer.send(&command).unwrap();
        }
        engine.pump_local_bridge().unwrap();
        let Some(Msg::EntitySpawned { entity_id: child }) = peer.try_read_message().unwrap() else {
            panic!("missing spawn reply");
        };
        let Some(Msg::RuntimeChanges { changes }) = peer.try_read_message().unwrap() else {
            panic!("missing changes reply");
        };
        assert!(edited(&engine));
        assert_eq!(changes[0]["entityId"], id);
        assert_eq!(changes[0]["properties"]["transform2D"]["position"], bridge::json::json!([12.0, 25.0]));
        assert_eq!(changes[1]["kind"], "spawned");

        peer.send(&Msg::ReparentEntity { entity_id: child, new_parent: None, keep_world: true }).unwrap();
        peer.send(&Msg::DestroyEntity { entity_id: id }).unwrap();
        engine.pump_local_bridge().unwrap();
        let world = engine.scenes.world().unwrap();
        let (remaining, entity) = world.iter().next().unwrap();
        assert_eq!(entity.name, "child");
        assert_eq!(world.world_position(remaining), Some(glam::Vec2::new(12.0, 25.0)));
        assert_eq!(world.len(), 1);
    }

    #[cfg(all(feature = "assets", feature = "effects"))]
    #[test]
    fn authoring_sets_components_of_the_running_scene() {
        use crate::components2d::{LightingMode2D, PipelineSettings2D, SceneLight2D};
        struct TestScene;
        impl crate::scene2d::Scene2DApp for TestScene {
            fn init(&mut self, ctx: &mut crate::scene2d::Scene2DContext<'_>) {
                let room = ctx.world.spawn("Room");
                let torch = ctx.world.spawn_child(room, "Torch").unwrap();
                ctx.world.add(torch, SceneLight2D::default());
                ctx.world.add(torch, crate::assets2d::ComponentNames {
                    entries: vec![("glow".into(), "Horizon.Rendering.Lighting.Light2D".into())],
                });
            }
        }
        let (game, mut peer) = MemoryLink::pair();
        let mut engine = GameEngine::new(EngineConfig::new("test", 500, 400));
        let config = engine.config.clone();
        engine.start(crate::scene2d::Scene2D::new(TestScene, &config));
        engine.resources.insert(LocalBridge::new(game).with_authoring());
        let set = |entity: &[&str], component: &str, fields: &str| Msg::SetComponent {
            entity: entity.iter().map(|name| (*name).to_owned()).collect(),
            component: component.into(),
            fields: fields.into(),
        };
        for command in [
            set(&["Room", "Torch"], "glow", "range: 90\nheight: 12"),
            set(&["Room", "Torch"], "Transform2D", "position: (3, 4)\nrotation: 0.5deg"),
            set(&["Room"], "RenderPipeline2D", "preset: \"pathtraced\"\ngi_rays: 16"),
        ] {
            assert_eq!(Msg::from_json(&command.to_json()).unwrap(), command);
            peer.send(&command).unwrap();
        }
        engine.pump_local_bridge().unwrap();
        assert_eq!(peer.try_read_message().unwrap(), None);
        let world = engine.scenes.world().unwrap();
        let room = world.roots()[0];
        let torch = world.children_of(room).unwrap()[0];
        let light = world.get::<SceneLight2D>(torch).unwrap().0;
        assert_eq!((light.range, light.height), (90.0, 12.0));
        let pose = world.entity(torch).unwrap().transform();
        assert_eq!((pose.position, pose.rotation), (glam::Vec2::new(3.0, 4.0), 0.5));
        let pipeline = PipelineSettings2D::active(world).unwrap();
        assert_eq!((pipeline.lighting_mode, pipeline.gi_rays), (LightingMode2D::PathTraced, 16));

        // One field at a time leaves the others as they are, and what is wrong is reported.
        peer.send(&set(&["Room"], "RenderPipeline2D", "exposure: 2")).unwrap();
        for wrong in [
            set(&["Hall"], "Light2D", "range: 1"),
            set(&["Room"], "Lamp", "range: 1"),
            set(&["Room"], "Light2D", "radios: 1"),
            set(&["Room"], "Light2D", "} entity X {"),
        ] {
            peer.send(&wrong).unwrap();
        }
        engine.pump_local_bridge().unwrap();
        for says in ["Hall", "Lamp", "radios", ""] {
            let Some(Msg::Error { message, .. }) = peer.try_read_message().unwrap() else {
                panic!("nothing said about {says}");
            };
            assert!(message.contains(says), "{message}");
        }
        let world = engine.scenes.world().unwrap();
        let pipeline = PipelineSettings2D::active(world).unwrap();
        assert_eq!((pipeline.exposure, pipeline.gi_rays), (2.0, 16));
        assert_eq!(world.len(), 2);
    }

}

#[cfg(not(target_arch = "wasm32"))]
#[path = "editor_bridge.rs"]
mod editor_bridge;
#[cfg(not(target_arch = "wasm32"))]
pub use editor_bridge::EditorBridge;
