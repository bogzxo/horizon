//! `horizon-player --render` writes frames without a window. Needs a GPU with mesh shaders, and on DX12 `HORIZON_DXC` with the path
//! of `dxcompiler.dll`: `HORIZON_GPU_TEST=1 cargo test -p horizon --features nanite,scripting,assets,tools --test render_films -- --ignored`.
//! `HORIZON_RASTER_TEST_BACKEND` takes `DX12` or `Vulkan`, without it both have a turn. With `HORIZON_PICTURES` the frames stay there.
#![cfg(all(feature = "nanite", feature = "scripting"))]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

const PROJECT: &str = "project {\n name: \"Film\",\n namespace: Film,\n version: 0.1.0,\n entry_scene: \"scenes/Room.scene.hor\",\n}\n";

/// A room that gets its light through a door and from light probes, and a bar that goes along its back wall.
const ROOM: &str = r#"scene 3d

entity Sun { position: (0, 10, 0), rotation: (-48, 38, 0), DirectionalLight3D light {} }
entity Sky { Environment3D environment {} }
entity Light { position: (0, 1.5, 0), LightProbeVolume3D probes { size: (10, 4, 10), spacing: 2 } }
entity Eye { position: (0, 1.6, 3.4), Camera3D camera {} }
entity Floor { position: (0, -0.2, 0), PrototypeBlock3D block { size: (30, 0.4, 30) } }
entity Roof { position: (0, 3.2, 0), PrototypeBlock3D block { size: (9, 0.4, 9) } }
entity West { position: (-4.2, 1.5, 0), PrototypeBlock3D block { size: (0.6, 3, 9) } }
entity East { position: (4.2, 1.5, 0), rotation: (0, 90, 0), PrototypeBlock3D block { size: (9, 3, 0.6), shape: doorway_wall, opening: (0, 0, 2, 2.4) } }
entity Back { position: (0, 1.5, 4.2), PrototypeBlock3D block { size: (9, 3, 0.6) } }
entity Front { position: (0, 1.5, -4.2), PrototypeBlock3D block { size: (9, 3, 0.6) } }
entity Door { position: (-4.2, 1.5, 2), PrototypeBlock3D block { size: (0.7, 2, 1) } }
entity Bar { position: (-2, 1.5, -3), PrototypeBlock3D block { size: (0.4, 1, 0.4), material: "orange", collision: false }, Goes goes {} }
"#;

const GOES: &str = r#"namespace Film;

/// Two metres a second to the right.
behaviour Goes() {
    on tick(dt) { me.position = me.position + vec3(2 * dt, 0, 0); }
}
"#;

const SIZE: [u32; 2] = [640, 360];
const FRAMES: usize = 24;

struct Frame(Vec<[u8; 4]>);

impl Frame {
    fn read(file: &Path) -> Self {
        let image = image::open(file).unwrap_or_else(|why| panic!("{}: {why}", file.display())).into_rgba8();
        assert_eq!([image.width(), image.height()], SIZE);
        Self(image.pixels().map(|pixel| pixel.0).collect())
    }

    /// The middle of everything orange, in pixels from the left, and how many pixels that is.
    fn bar(&self) -> (f32, usize) {
        let orange = |pixel: &[u8; 4]| pixel[0] > 40 && u32::from(pixel[0]) * 2 > u32::from(pixel[2]) * 5;
        let across: Vec<f32> = (0..self.0.len()).filter(|at| orange(&self.0[*at])).map(|at| (at % SIZE[0] as usize) as f32).collect();
        (across.iter().sum::<f32>() / across.len().max(1) as f32, across.len())
    }

    /// The mean brightness of the ceiling and the upper part of the walls, which the bar never covers. Only light probes light them.
    fn shade(&self) -> f32 {
        let above = &self.0[..self.0.len() / 5];
        above.iter().map(|pixel| f32::from(pixel[1])).sum::<f32>() / above.len() as f32
    }

    /// The mean difference of a channel, in steps of 255.
    fn apart(&self, other: &Self) -> f32 {
        let sum: u64 = self.0.iter().zip(&other.0).flat_map(|(a, b)| (0..3).map(|i| u64::from(a[i].abs_diff(b[i])))).sum();
        sum as f32 / (self.0.len() * 3) as f32
    }
}

/// Runs the player and reads what it wrote. The folder of the game data belongs to one start after the other.
fn film(root: &Path, name: &str, backend: &str) -> Vec<Frame> {
    let folder = root.join(name);
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .env("WGPU_BACKEND", backend)
        .env("LOCALAPPDATA", root.join("local"))
        .env("HORIZON_AUDIO", "off")
        .arg("--project")
        .arg(root.join("project"))
        .arg("--render")
        .arg(&folder)
        .args(["--size", &format!("{}x{}", SIZE[0], SIZE[1]), "--fps", "30", "--frames", &FRAMES.to_string()])
        .output()
        .unwrap();
    let said = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{backend}: {said}");
    assert!(!said.contains("not at full detail") && !said.contains("Rendering continues without"), "{backend}: {said}");
    let written = fs::read_dir(&folder).unwrap().filter(|file| file.as_ref().unwrap().path().extension().is_some_and(|end| end == "png"));
    assert_eq!(written.count(), FRAMES, "{backend}: {said}");
    (0..FRAMES).map(|number| Frame::read(&folder.join(format!("frame_{number:05}.png")))).collect()
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_film_without_a_window_has_every_frame_whole() {
    assert_eq!(env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    let only = env::var("HORIZON_RASTER_TEST_BACKEND").ok();
    for backend in ["dx12", "vulkan"].into_iter().filter(|name| only.as_ref().is_none_or(|only| only.eq_ignore_ascii_case(name))) {
        let kept = env::var_os("HORIZON_PICTURES").map(PathBuf::from);
        let root = kept.clone().unwrap_or_else(env::temp_dir).join(format!("horizon-film-{backend}-{}", std::process::id()));
        for (file, text) in [("project.hor", PROJECT), ("scenes/Room.scene.hor", ROOM), ("scripts/Goes.hor", GOES)] {
            let file = root.join("project").join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }
        // The first has nothing yet, no light and no pipelines. The second finds all of it.
        let [first, second] = ["first", "second"].map(|name| film(&root, name, backend));

        let bar: Vec<(f32, usize)> = first.iter().map(Frame::bar).collect();
        // The first frame shows the scene as it begins, and its clock starts with the second.
        let step = (bar[FRAMES - 1].0 - bar[1].0) / (FRAMES - 2) as f32;
        let off: Vec<f32> = bar[1..].iter().enumerate().map(|(frame, (at, _))| at - bar[1].0 - step * frame as f32).collect();
        let shade: Vec<f32> = first.iter().map(Frame::shade).collect();
        let apart: Vec<f32> = first.iter().zip(&second).map(|(a, b)| a.apart(b)).collect();
        println!("{backend}: the bar goes {step:.2} pixels a frame and is {off:.1?} off an even line");
        println!("{backend}: the shade is {shade:.1?} of 255, and the second film is {apart:.2?} apart");
        assert!(bar.iter().all(|(_, pixels)| *pixels > 200), "the bar isn't there: {bar:?}");
        // A frame in which the clock stands still, or goes twice as far, puts those before and after it half a step off the line.
        assert!(step > 1.0 && off.iter().all(|off| off.abs() < step * 0.4), "the clock isn't even: {step}, {off:?}");
        let end = shade[FRAMES - 1];
        assert!(end > 5.0 && shade.iter().all(|shade| (shade - end).abs() < end * 0.05), "the light still comes in: {shade:?}");
        assert!(apart.iter().all(|apart| *apart < 1.5), "it isn't the same twice: {apart:?}");
        if kept.is_none() {
            fs::remove_dir_all(&root).unwrap();
        }
    }
}
