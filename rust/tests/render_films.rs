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
fn film(root: &Path, name: &str, backend: &str, scene: &str, frames: usize) -> Vec<Frame> {
    let folder = root.join(name);
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .env("WGPU_BACKEND", backend)
        .env("LOCALAPPDATA", root.join("local"))
        .env("HORIZON_AUDIO", "off")
        .arg("--project")
        .arg(root.join("project"))
        .args(["--scene", scene])
        .arg("--render")
        .arg(&folder)
        .args(["--size", &format!("{}x{}", SIZE[0], SIZE[1]), "--fps", "30", "--frames", &frames.to_string()])
        .output()
        .unwrap();
    let said = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{backend}: {said}");
    assert!(!said.contains("not at full detail") && !said.contains("Rendering continues without"), "{backend}: {said}");
    let written = fs::read_dir(&folder).unwrap().filter(|file| file.as_ref().unwrap().path().extension().is_some_and(|end| end == "png"));
    assert_eq!(written.count(), frames, "{backend}: {said}");
    (0..frames).map(|number| Frame::read(&folder.join(format!("frame_{number:05}.png")))).collect()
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
        let [first, second] = ["first", "second"].map(|name| film(&root, name, backend, "scenes/Room.scene.hor", FRAMES));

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

const HOUSE: &str = r#"
entity Sun { rotation: (-55, 160, 0), DirectionalLight3D light {} }
entity House {
    Path3D outline { points: [(-3, 0, -2.5), (3, 0, -2.5), (3, 0, 2.5), (-3, 0, 2.5)], closed: true, corners: sharp },
    FloorPlan3D plan { floors: 2, height: 2.8, roof: gable, roof_pitch: 35deg,
        outer_material: "materials/outside.material.hor", inner_material: "materials/inside.material.hor",
        floor_material: "materials/boards.material.hor", roof_material: "materials/roof.material.hor" },
    entity FrontWindow { Opening3D opening { wall: 2, along: 3, size: (1.8, 1.4), sill: 0.9, floor: 1, model: "models/frame.obj" } }
}
"#;

fn window_frame() -> String {
    use std::fmt::Write;
    let mut obj = String::from("mtllib frame.mtl\no Frame\nusemtl Trim\n");
    let bars = [(-0.5, -0.35, 0.0, 1.0), (0.35, 0.5, 0.0, 1.0),
        (-0.35, 0.35, 0.0, 0.15), (-0.35, 0.35, 0.85, 1.0)];
    for (bar, (left, right, bottom, top)) in bars.into_iter().enumerate() {
        for z in [-0.1, 0.1] {
            for (x, y) in [(left, bottom), (right, bottom), (right, top), (left, top)] {
                writeln!(obj, "v {x} {y} {z}").unwrap();
            }
        }
        for face in [[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4], [3, 7, 6, 2], [0, 4, 7, 3], [1, 2, 6, 5]] {
            let [a, b, c, d] = face.map(|i| i + 8 * bar + 1);
            writeln!(obj, "f {a} {b} {c} {d}").unwrap();
        }
    }
    obj
}

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_floor_plan_draws_its_materials_on_each_surface() {
    assert_eq!(env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    let backend = env::var("HORIZON_RASTER_TEST_BACKEND").unwrap_or_else(|_| "dx12".into());
    let root = env::var_os("HORIZON_PICTURES").map(PathBuf::from).unwrap_or_else(env::temp_dir)
        .join(format!("horizon-building-materials-{}", std::process::id()));
    let write = |file: &str, text: &str| {
        let file = root.join("project").join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    };
    write("project.hor", "project { name: \"Film\", namespace: Film, version: 0.1.0, entry: Film.Main.main, entry_scene: \"scenes/Outside.scene.hor\", typing: checked }\n");
    write("scripts/Main.hor", "namespace Film.Main;\nfunc main(): int => 0;\n");
    write("models/frame.obj", &window_frame());
    write("models/frame.mtl", "newmtl Trim\nKd 0.8 0.02 0.8\n");
    for (name, color) in [("outside", "df2a12"), ("inside", "22e04a"), ("boards", "183eea"), ("roof", "e6d910")] {
        write(&format!("materials/{name}.material.hor"), &format!("material Finish {{ base_color: 0x{color}, unlit: true }}"));
    }
    let outside = "entity Eye { position: (6.0, 6.6, 10.5), rotation: (-18, 30, 0), Camera3D camera { fov: 52deg } }";
    let inside = "entity Eye { position: (0, 1.4, 1.5), Camera3D camera { fov: 76deg } }";
    write("scenes/Outside.scene.hor", &format!("scene 3d\n{outside}\n{HOUSE}"));
    write("scenes/Inside.scene.hor", &format!("scene 3d\n{inside}\n{HOUSE}"));
    let render = |name: &str| film(&root, name, &backend, &format!("scenes/{name}.scene.hor"), 1).remove(0).0;
    let outside = render("Outside");
    let inside = render("Inside");
    let count = |pixels: &[[u8; 4]], test: fn(u16, u16, u16) -> bool| {
        pixels.iter().filter(|&&[r, g, b, _]| test(r.into(), g.into(), b.into())).count()
    };
    let red = |r, g, b| r > 80 && r > 2 * g && r > 2 * b;
    let green = |r, g, b| g > 80 && g > 2 * r && g > 2 * b;
    let blue = |r, g, b| b > 80 && b > 2 * r && b > 2 * g;
    let yellow = |r, g, b| r > 80 && g > 80 && r > 2 * b && g > 2 * b;
    let purple = |r, g, b| r > 45 && b > 45 && r > 2 * g && b > 2 * g;
    let middle = inside.len() / 2;
    for (surface, pixels) in [
        ("exterior walls", count(&outside, red)), ("interior walls", count(&inside, green)),
        ("floor", count(&inside[middle..], blue)), ("ceiling", count(&inside[..middle], blue)),
        ("roof", count(&outside, yellow)), ("opening frame", count(&outside, purple)),
    ] {
        eprintln!("{surface}: {pixels} pixels in its own material");
        assert!(pixels > 70, "{surface} did not draw its own material");
    }
    if env::var_os("HORIZON_PICTURES").is_none() {
        fs::remove_dir_all(root).unwrap();
    }
}
