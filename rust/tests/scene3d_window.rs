//! The window test of the 3D scene on macOS. It has no test harness, so that `main` runs the event loop on
//! the main thread. Elsewhere the test is in `src/scene3d/tests/gpu.rs`.

fn main() {
    #[cfg(target_os = "macos")]
    {
        const NAME: &str = "a_scene_is_drawn_in_a_window_and_again_on_a_new_device";
        if std::env::args().any(|arg| arg == "--list") {
            println!("{NAME}: test");
            return;
        }
        if !std::env::args().any(|arg| arg == "--ignored") {
            println!("test {NAME} ... ignored, needs a GPU and a desktop");
            return;
        }
        assert_eq!(std::env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
        horizon::scene3d::window_test::run();
        println!("test {NAME} ... ok");
    }
}
