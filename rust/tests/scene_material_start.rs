//! Scripted scene materials on the first presented frame. Run with `HORIZON_GPU_TEST=1`.
#![cfg(all(feature = "nanite", feature = "scripting"))]

use std::{env, fs, path::PathBuf, process::Command};

const SCRIPT: &str = r#"
behaviour Start {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        if (this.ticks == 3) { change_scene(scenes.Later, fade: 0s); }
    }
}

behaviour Later {
    var ticks: int = 0;
    on fixed_tick(dt) {
        this.ticks += 1;
        if (this.ticks == 5) { spawn(prefabs.Fresh, at: vec3(-2, 0, 0)); }
        if (this.ticks == 13) { this.visit(); }
    }
    async func visit() {
        let there = await world.load_around(vec3(3000, 0, 0));
        if (there) { scene.Eye.position = vec3(3000, 0, 7); }
    }
}
"#;

const VIEW: &str = r#"
entity Eye { position: (0, 0, 7), Camera3D camera { fov: 51deg } }
entity Sun { rotation: (-35, 35, 0), DirectionalLight3D sun {} }
"#;

#[test]
#[ignore = "needs a GPU with mesh shaders"]
fn a_scripted_scene_uses_materials_before_the_first_frame_and_as_entities_arrive() {
    assert_eq!(env::var("HORIZON_GPU_TEST").as_deref(), Ok("1"), "set HORIZON_GPU_TEST=1");
    let kept = env::var_os("HORIZON_PICTURES").map(PathBuf::from);
    let root = kept.clone().unwrap_or_else(env::temp_dir).join(format!("horizon-scene-material-start-{}", std::process::id()));
    let project = root.join("project");
    let write = |file: &str, text: &str| {
        let path = project.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    write("project.hor", "project { name: \"Looks\", namespace: Looks, version: 0.1.0, entry: Looks.Main.main, entry_scene: \"scenes/Start.scene.hor\", typing: loose }");
    write("scripts/Main.hor", "namespace Looks.Main;\nfunc main(): int => 0;\n");
    write("scripts/Travel.hor", SCRIPT);
    for (name, color) in [("red", "ea251c"), ("green", "25e944"), ("blue", "283bec"), ("yellow", "ecc91e")] {
        write(&format!("materials/{name}.material.hor"), &format!("material Finish {{ base_color: 0x{color}, unlit: true }}"));
    }
    let block = |color: &str| format!("PrototypeBlock3D block {{ size: (1.4, 1.4, 1.4) }}, Material3D paint {{ material: \"materials/{color}.material.hor\" }}");
    write("scenes/Start.scene.hor", &format!("scene 3d\n{VIEW}\nentity First {{ position: (-2, 0, 0), Start action {{}}, {} }}", block("red")));
    write("scenes/Later.scene.hor", &format!("scene 3d\n{VIEW}\nentity Land {{ Streaming3D streaming {{ distance: 128 }} }}\nentity Next {{ position: (2, 0, 0), Later action {{}}, {} }}\nentity Far {{ position: (3000, 0, 0), {} }}", block("green"), block("yellow")));
    write("prefabs/Fresh.prefab.hor", &format!("prefab 3d\nentity Fresh {{ {} }}", block("blue")));

    let frames = root.join("frames");
    let output = Command::new(env!("CARGO_BIN_EXE_horizon-player"))
        .env("LOCALAPPDATA", root.join("local"))
        .env("HORIZON_COOK_CACHE", root.join("cooks"))
        .env("HORIZON_AUDIO", "off")
        .arg("--project").arg(&project)
        .arg("--render").arg(&frames)
        .args(["--size", "640x360", "--fps", "30", "--frames", "36"])
        .output().unwrap();
    let said = format!("{}\n{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert!(output.status.success(), "{said}");
    assert!(!said.contains("Rendering continues without") && !said.contains("not at full detail"), "{said}");

    let first = image::open(frames.join("frame_00000.png")).unwrap().into_rgb8();
    let strong = |pixel: [u8; 3], hue: usize| {
        let [r, g, b] = pixel.map(u16::from);
        match hue {
            0 => r > 90 && r > g * 2 && r > b * 2,
            1 => g > 90 && g > r * 2 && g > b * 2,
            2 => b > 90 && b > r * 2 && b > g * 2,
            _ => r > 90 && g > 90 && r > b * 2 && g > b * 2,
        }
    };
    let amount = |frame: &image::RgbImage, hue| frame.pixels().filter(|p| strong(p.0, hue)).count();
    assert!(amount(&first, 0) > 500, "the entry scene starts without its red material");

    let mut changed = false;
    let mut spawned = false;
    let mut streamed = false;
    for number in 1..36 {
        let frame = image::open(frames.join(format!("frame_{number:05}.png"))).unwrap().into_rgb8();
        let right = frame.enumerate_pixels().filter(|(x, y, p)| {
            (390..530).contains(x) && (105..255).contains(y) && p.0.into_iter().any(|v| v > 55)
        }).count();
        if !changed && right > 500 {
            changed = true;
            assert!(amount(&frame, 1) > 500, "the later scene starts without its green material in frame {number}");
        }
        spawned |= amount(&frame, 2) > 500;
        streamed |= amount(&frame, 3) > 500;
    }
    assert!(changed && spawned && streamed, "scene changed: {changed}, prefab drew blue: {spawned}, streamed cell drew yellow: {streamed}\n{said}");
    if kept.is_none() {
        fs::remove_dir_all(root).unwrap();
    }
}
