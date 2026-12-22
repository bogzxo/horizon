//! Exercises the actual window, swap chain, input loop and presentation path.
use horizon::prelude::*;
struct Probe(u32);
impl Scene for Probe {
    fn initialize(&mut self, c: &mut SceneContext<'_>) {
        let gpu = c
            .resources
            .get::<horizon::graphics::GraphicsDevice>()
            .expect("host GPU");
        let info = gpu.adapter.get_info();
        println!("Presenter started on {} ({:?})", info.name, info.backend);
    }
    fn draw(&mut self, c: &mut SceneContext<'_>, f: &mut Frame) {
        f.clear_color = Color::rgb8(18, 21, 30);
        f.circle(
            c.viewport.center(),
            16. + self.0 as f32,
            Color::rgb8(60, 198, 210),
        );
        f.text(&Font::inter(), "Horizon", vec2(18., 15.), 18., Color::WHITE);
        self.0 += 1;
        if self.0 == 4 {
            println!("Four frames recorded");
            c.exit()
        }
    }
}
fn main() -> Result<(), horizon::RunError> {
    let mut config = EngineConfig::new("Horizon presentation test", 320, 200);
    config.window.visible = false;
    GameEngine::new(config).run(Probe(0))
}
