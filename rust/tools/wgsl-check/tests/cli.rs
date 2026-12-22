//! End-to-end regression tests for the checker: each test writes a small fake workspace, runs the
//! real `wgsl-check` binary on it and reads its output and exit code. Nothing here needs a GPU.

use std::path::PathBuf;
use std::process::Command;

struct Fixture {
    root: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fixtures").join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let f = Self { root };
        f.write("crates/a/Cargo.toml", "[package]\nname = \"a\"\n");
        f
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn run(&self, strict: bool) -> Run {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_wgsl-check"));
        cmd.arg(&self.root);
        if strict {
            cmd.arg("--strict");
        }
        let out = cmd.output().unwrap();
        Run {
            text: String::from_utf8_lossy(&out.stdout).into_owned(),
            code: out.status.code().unwrap(),
        }
    }
}

struct Run {
    text: String,
    code: i32,
}

impl Run {
    fn line(&self, needle: &str) -> bool {
        self.text.lines().any(|l| l.contains(needle))
    }
    fn assert_ok(&self) {
        assert_eq!(self.code, 0, "{}", self.text);
    }
    fn assert_fails(&self, needle: &str) {
        assert_eq!(self.code, 1, "{}", self.text);
        assert!(self.line(needle), "no line with `{needle}` in:\n{}", self.text);
    }
}


fn vertex() -> &'static str {
    "@vertex fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {\n    return vec4<f32>(f32(i), 0.0, 0.0, 1.0);\n}\n"
}

fn fragment(name: &str) -> String {
    format!("@fragment fn {name}() -> @location(0) vec4<f32> {{\n    return vec4<f32>(1.0);\n}}\n")
}

/// Two shaders, `a.wgsl` with `fs_a` and `b.wgsl` with `fs_b`, and a Rust file whose
/// `fullscreen(module, fragment)` takes the fragment name as a parameter.
fn two_modules(name: &str, calls: &str) -> Fixture {
    let f = Fixture::new(name);
    f.write("crates/a/src/a.wgsl", &format!("{}{}", vertex(), fragment("fs_a")));
    f.write("crates/a/src/b.wgsl", &format!("{}{}", vertex(), fragment("fs_b")));
    f.write(
        "crates/a/src/lib.rs",
        &format!(
            r#"
fn fullscreen(device: &Device, label: &str, module: &ShaderModule, fragment: &str) {{
    device.create_render_pipeline(&RenderPipelineDescriptor {{
        label: Some(label),
        vertex: VertexState {{ module, entry_point: Some("vs_main"), buffers: &[] }},
        fragment: Some(FragmentState {{ module, entry_point: Some(fragment), targets: &[] }}),
    }})
}}
fn build(device: &Device) {{
    let a_mod = device.create_shader_module(wgpu::include_wgsl!("a.wgsl"));
    let b_mod = device.create_shader_module(wgpu::include_wgsl!("b.wgsl"));
    {calls}
}}
"#
        ),
    );
    f
}

#[test]
fn a_variable_entry_is_checked_against_the_module_of_the_same_call() {
    let f = two_modules(
        "pairs",
        "fullscreen(device, \"a\", &a_mod, \"fs_a\");\n    fullscreen(device, \"b\", &b_mod, \"fs_b\");",
    );
    let run = f.run(true);
    run.assert_ok();
    assert!(run.line("entry_point sites traced"), "{}", run.text);
}

#[test]
fn a_name_that_exists_only_in_the_other_module_of_the_file_is_rejected() {
    // `fs_b` is a real fragment entry of the file's other shader, which a file-wide match accepts.
    let f = two_modules(
        "crossed",
        "fullscreen(device, \"a\", &a_mod, \"fs_a\");\n    fullscreen(device, \"b\", &a_mod, \"fs_b\");",
    );
    let run = f.run(false);
    run.assert_fails("entry_point \"fs_b\" (Fragment) is not an entry point of");
    assert!(run.text.contains("a.wgsl"), "{}", run.text);
}

#[test]
fn a_misspelled_name_is_rejected_even_when_the_others_are_valid() {
    let f = two_modules(
        "typo",
        "fullscreen(device, \"a\", &a_mod, \"fs_a\");\n    fullscreen(device, \"b\", &b_mod, \"fs_b\");\n    fullscreen(device, \"c\", &b_mod, \"fs_bb\");",
    );
    let run = f.run(false);
    run.assert_fails("entry_point \"fs_bb\"");
    assert!(!run.line("\"fs_a\" (Fragment) is not"), "{}", run.text);
}

#[test]
fn a_fragment_name_used_as_the_vertex_stage_is_rejected() {
    let f = Fixture::new("stage");
    f.write("crates/a/src/a.wgsl", &format!("{}{}", vertex(), fragment("fs_a")));
    f.write(
        "crates/a/src/lib.rs",
        r#"
fn build(device: &Device) {
    let m = device.create_shader_module(wgpu::include_wgsl!("a.wgsl"));
    device.create_render_pipeline(&RenderPipelineDescriptor {
        vertex: VertexState { module: &m, entry_point: Some("fs_a"), buffers: &[] },
        fragment: Some(FragmentState { module: &m, entry_point: Some("fs_a"), targets: &[] }),
    });
    let _ = "vs_main";
}
"#,
    );
    let run = f.run(false);
    run.assert_fails("entry_point \"fs_a\" (Vertex)");
    assert!(run.text.contains("only as [Fragment]"), "{}", run.text);
}

/// A tuple `let` against the arms of a `match`, a later `let` that falls back to the first, and a
/// conditional at the use: the shape the canvas pipeline builder has.
fn pipeline_builder(arm_name: &str) -> Fixture {
    let f = Fixture::new(&format!("builder-{arm_name}"));
    f.write(
        "crates/a/src/all.wgsl",
        &format!("{}{}{}", vertex(), fragment("fs_a"), fragment("fs_b")),
    );
    f.write(
        "crates/a/src/lib.rs",
        &format!(
            r#"
fn pipeline(device: &Device, shader: &ShaderModule, mode: Mode, mesh: bool, faded: bool) {{
    let (vertex, fragment) = match mesh {{
        false => ("vs_main", if mode == Mode::Multiply {{ "fs_a" }} else {{ "{arm_name}" }}),
        true => ("vs_main", "fs_b"),
    }};
    let fragment = if faded {{
        match mode {{ Mode::Multiply => "fs_a", _ => "fs_b" }}
    }} else {{
        fragment
    }};
    device.create_render_pipeline(&RenderPipelineDescriptor {{
        vertex: VertexState {{ module: shader, entry_point: Some(vertex), buffers: &[] }},
        fragment: Some(FragmentState {{
            module: shader,
            entry_point: Some(if mode == Mode::Mask {{ if mesh {{ "fs_b" }} else {{ "fs_a" }} }} else {{ fragment }}),
            targets: &[],
        }}),
    }})
}}
fn build(device: &Device) {{
    let shader = device.create_shader_module(wgpu::include_wgsl!("all.wgsl"));
    pipeline(device, &shader, Mode::Alpha, false, false);
}}
"#
        ),
    );
    f
}

#[test]
fn tuple_match_let_chains_and_conditionals_resolve() {
    let run = pipeline_builder("fs_b").run(true);
    run.assert_ok();
}

#[test]
fn one_wrong_arm_of_the_builder_is_found() {
    let run = pipeline_builder("fs_c").run(false);
    run.assert_fails("entry_point \"fs_c\" (Fragment)");
}

#[test]
fn a_value_that_cannot_be_traced_is_a_warning_that_strict_rejects() {
    let f = Fixture::new("untraced");
    f.write("crates/a/src/a.wgsl", &format!("{}{}", vertex(), fragment("fs_a")));
    f.write(
        "crates/a/src/lib.rs",
        r#"
fn build(device: &Device) {
    let m = device.create_shader_module(wgpu::include_wgsl!("a.wgsl"));
    let name = std::env::var("FRAGMENT").unwrap();
    let _ = ("vs_main", "fs_a");
    device.create_render_pipeline(&RenderPipelineDescriptor {
        vertex: VertexState { module: &m, entry_point: Some("vs_main"), buffers: &[] },
        fragment: Some(FragmentState { module: &m, entry_point: Some(&name), targets: &[] }),
    });
}
"#,
    );
    let loose = f.run(false);
    loose.assert_ok();
    assert!(loose.line("cannot be traced to any string literal"), "{}", loose.text);
    f.run(true).assert_fails("cannot be traced to any string literal");
}

// ------------------------------------------------------------- includes ----

fn macro_file(calls: &str) -> String {
    format!(
        r#"
macro_rules! asset {{
    ($path:literal) => {{
        include_str!(concat!("../fixtures/", $path))
    }};
}}
fn all() {{ let _ = [{calls}]; }}
"#
    )
}

#[test]
fn a_macro_include_of_files_that_are_not_shaders_is_proved_by_extension_and_content() {
    let f = Fixture::new("hor-ok");
    f.write("crates/a/fixtures/one.hor", "panel { text: \"hello\" }\n");
    f.write("crates/a/fixtures/two.hor", "panel { text: \"@ there\" }\n");
    f.write("crates/a/tests/assets.rs", &macro_file("asset!(\"one.hor\"), asset!(\"two.hor\")"));
    let run = f.run(true);
    run.assert_ok();
    assert!(run.line("non-shader includes       : 2"), "{}", run.text);
    assert!(!run.line("warn "), "{}", run.text);
}

#[test]
fn a_macro_include_that_names_a_wgsl_file_is_assembled_and_checked() {
    let f = Fixture::new("macro-wgsl");
    f.write("crates/a/fixtures/bad.wgsl", "@fragment fn fs_a( -> {");
    f.write("crates/a/tests/assets.rs", &macro_file("asset!(\"bad.wgsl\")"));
    let run = f.run(false);
    run.assert_fails("error[wgsl]");
    assert!(run.text.contains("bad.wgsl"), "{}", run.text);
}

#[test]
fn a_macro_include_of_a_file_holding_a_stage_attribute_is_checked_as_a_shader() {
    let f = Fixture::new("macro-hidden");
    f.write("crates/a/fixtures/sneaky.txt", "@fragment fn fs_a( -> {");
    f.write("crates/a/tests/assets.rs", &macro_file("asset!(\"sneaky.txt\")"));
    f.run(false).assert_fails("error[wgsl]");
}

#[test]
fn a_macro_call_with_a_non_literal_argument_stays_a_warning_that_strict_rejects() {
    let f = Fixture::new("macro-dyn");
    f.write("crates/a/fixtures/one.hor", "x\n");
    f.write("crates/a/tests/assets.rs", &macro_file("asset!(\"one.hor\"), asset!(NAME)"));
    f.run(false).assert_ok();
    f.run(true).assert_fails("cannot be resolved");
}

#[test]
fn a_macro_that_is_never_called_cannot_be_ruled_out() {
    let f = Fixture::new("macro-unused");
    f.write("crates/a/tests/assets.rs", &macro_file(""));
    f.run(true).assert_fails("is never invoked in this file");
}

#[test]
fn an_include_that_names_a_missing_non_shader_file_is_not_ignored() {
    let f = Fixture::new("macro-missing");
    f.write("crates/a/tests/assets.rs", &macro_file("asset!(\"gone.hor\")"));
    f.run(true).assert_fails("which does not exist");
}

#[test]
fn a_non_literal_argument_that_is_not_a_macro_parameter_is_unresolved() {
    let f = Fixture::new("include-env");
    f.write(
        "crates/a/src/lib.rs",
        "const S: &str = include_str!(concat!(env!(\"OUT_DIR\"), \"/shader.wgsl\"));\n",
    );
    f.run(true).assert_fails("cannot be resolved");
}

// ------------------------------------------------- unchanged rejections ----

#[test]
fn bom_invalid_and_missing_shaders_still_fail() {
    let f = Fixture::new("bom");
    f.write("crates/a/src/bom.wgsl", &format!("\u{feff}{}{}", vertex(), fragment("fs_a")));
    f.write("crates/a/src/bad.wgsl", "@vertex fn vs_main( {");
    f.write(
        "crates/a/src/lib.rs",
        "const A: &str = include_str!(\"bom.wgsl\");\nconst B: &str = include_str!(\"bad.wgsl\");\nconst C: &str = include_str!(\"missing.wgsl\");\n",
    );
    let run = f.run(false);
    assert_eq!(run.code, 1, "{}", run.text);
    assert!(run.line("BOM"), "{}", run.text);
    assert!(run.line("error[wgsl]"), "{}", run.text);
    assert!(run.line("names missing shader file `missing.wgsl`"), "{}", run.text);
}

#[test]
fn a_shader_without_entry_points_fails() {
    let f = Fixture::new("noentry");
    f.write("crates/a/src/a.wgsl", "fn helper() -> f32 { return 1.0; }\n");
    f.write("crates/a/src/lib.rs", "const A: &str = include_str!(\"a.wgsl\");\n");
    f.run(false).assert_fails("module has no entry points");
}
