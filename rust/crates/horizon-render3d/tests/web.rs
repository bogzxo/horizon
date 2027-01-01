//! What a browser gets of the renderer: no mesh shaders, no 64-bit numbers, nothing but core WebGPU.
#![cfg(not(target_arch = "wasm32"))]

use horizon_render3d::frame::pass_table;
use horizon_render3d::pass::PassDesc;
use horizon_gpu::naga;

/// Whether only a device with more than core WebGPU draws with it. The renderer has another pass for each of these.
fn needs_more(pass: &PassDesc) -> bool {
    pass.shader.iter().any(|part| {
        part.contains("wgpu_mesh_shader") || part.contains("@mesh(") || part.contains("atomic<u64>") || part.contains("r64uint")
            || part.contains("dual_source_blending")
    })
}

/// The passes of a browser, with what naga makes of each. Two of one name have different shaders.
fn passes() -> Vec<(String, String, naga::Module)> {
    let mut found: Vec<(String, String, naga::Module)> = vec![];
    for pass in pass_table().into_iter().filter(|pass| !needs_more(pass)) {
        let source = pass.source();
        if found.iter().any(|(_, other, _)| *other == source) {
            continue;
        }
        let module = naga::front::wgsl::parse_str(&source).unwrap_or_else(|e| panic!("{}: {}", pass.entry, e.emit_to_string(&source)));
        found.push((pass.entry.into(), source, module));
    }
    found
}

#[test]
fn every_pass_of_a_browser_is_core_webgpu() {
    let mut refused = vec![];
    let all = passes();
    assert!(all.len() > 40, "only {} shaders", all.len());
    for (name, source, module) in &all {
        // Arrays of cubes are a part of core WebGPU, and only naga counts them as an extra.
        let core = naga::valid::Capabilities::CUBE_ARRAY_TEXTURES;
        let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), core);
        if let Err(error) = validator.validate(module) {
            refused.push(format!("{name}: {}", error.emit_to_string(source)));
        }
    }
    assert!(refused.is_empty(), "{} of {} shaders need more:\n{}", refused.len(), all.len(), refused.join("\n"));
    let left_out = pass_table().into_iter().filter(|pass| needs_more(pass)).count();
    println!("{} shaders, {left_out} passes are for other devices", all.len());
}

/// naga reads `a | b << 1u`, which the standard forbids and every browser refuses. The bracket has to be written.
#[test]
fn every_shader_of_a_browser_is_written_by_the_standard() {
    use wgsl_parse::syntax::TranslationUnit;
    assert!("const A = 1u | 2u << 1u;".parse::<TranslationUnit>().is_err(), "the parser is as lenient as naga");
    assert!("const A = 1u | (2u << 1u);".parse::<TranslationUnit>().is_ok());
    let refused: Vec<_> = passes()
        .iter()
        .filter_map(|(name, source, _)| {
            let error = source.parse::<TranslationUnit>().err()?;
            let line = source[..error.span.start.min(source.len())].matches('\n').count();
            Some(format!("{name}, {error}: {}", source.lines().nth(line).unwrap_or_default().trim()))
        })
        .collect();
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

#[test]
fn the_debug_drawing_shader_translates_to_metal() {
    use naga::back::msl::{self, BindTarget, EntryPointResources};

    let (_, source, module) = passes().into_iter().find(|(name, _, _)| name == "vs_draw").expect("debug drawing pass");
    let mut validator = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), msl::supported_capabilities());
    let info = validator.validate(&module).unwrap_or_else(|error| panic!("{}", error.emit_to_string(&source)));
    let resources = [
        (naga::ResourceBinding { group: 0, binding: 0 }, BindTarget { buffer: Some(0), ..Default::default() }),
        (naga::ResourceBinding { group: 0, binding: 1 }, BindTarget { texture: Some(0), ..Default::default() }),
    ].into_iter().collect::<msl::BindingMap>();
    let per_entry_point_map = module.entry_points.iter().map(|entry| {
        (entry.name.clone(), EntryPointResources { resources: resources.clone(), ..Default::default() })
    }).collect();
    let options = msl::Options { lang_version: (2, 1), per_entry_point_map, fake_missing_bindings: false, ..Default::default() };
    let pipeline = msl::PipelineOptions { vertex_pulling_transform: false, ..Default::default() };
    let (_, translated) = msl::write_string(&module, &info, &options, &pipeline).expect("Metal shader");
    assert_eq!(translated.entry_point_names.len(), 2);
    for entry in translated.entry_point_names {
        entry.expect("translated Metal entry point");
    }
}

/// Writes the shaders for `web/check-shaders.cjs`, which gives them to a real browser. Its compiler refuses more than naga
/// does, such as a texture read with derivatives behind a branch.
#[test]
#[ignore = "writes a file for web/check-shaders.cjs"]
fn write_the_shaders_of_a_browser() {
    let to = std::env::var("HORIZON_SHADERS").expect("HORIZON_SHADERS names the file");
    let all: Vec<_> = passes()
        .into_iter()
        .map(|(name, source, module)| {
            let compute = module.entry_points.iter().filter(|e| e.stage == naga::ShaderStage::Compute);
            serde_json::json!({ "name": name, "source": source, "compute": compute.map(|e| &e.name).collect::<Vec<_>>() })
        })
        .collect();
    std::fs::write(to, serde_json::to_string(&all).unwrap()).unwrap();
}
