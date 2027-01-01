//! Shaders that no driver has seen before, for measuring a first start.
//!
//! Drivers keep what they compiled, so on the computer of whoever measures every start but the first is a quick one.
//! With `HORIZON_FRESH_SHADERS=1` each run gets a number of its own, and every entry point compares one of its inputs
//! with it. It changes nothing that is seen, but the code is another one each time, and nobody's cache has to go.

use std::borrow::Cow;
use std::sync::OnceLock;

/// The number of this run, if it is to have one.
fn number() -> Option<u32> {
    static NUMBER: OnceLock<Option<u32>> = OnceLock::new();
    *NUMBER.get_or_init(|| {
        std::env::var_os("HORIZON_FRESH_SHADERS").filter(|on| on != "0")?;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?;
        // Far above every index there is, and exact as a float.
        Some(0x0080_0000 + (now.as_millis() as u32 & 0x007f_ffff))
    })
}

pub fn source(text: String) -> String {
    match number() {
        Some(number) => with(&text, number),
        None => text,
    }
}

/// `text` with one input of every entry point compared with `number`. An entry point without a fitting input stays.
fn with(text: &str, number: u32) -> String {
    let mut out = String::with_capacity(text.len() + 4096);
    let mut rest = text;
    while let Some(at) = ["@compute", "@vertex", "@fragment"].iter().filter_map(|stage| rest.find(stage)).min() {
        let Some(open) = rest[at..].find("fn ").and_then(|f| Some(at + f + rest[at + f..].find('(')? + 1)) else { break };
        let Some(body) = rest[open..].find('{').map(|body| open + body + 1) else { break };
        let (head, inputs) = (&rest[..open], &rest[open..body]);
        out.push_str(head);
        match compared(inputs, number) {
            Some((inputs, line)) => {
                out.push_str(&inputs);
                out.push_str(&line);
            }
            None => out.push_str(inputs),
        }
        rest = &rest[body..];
    }
    out.push_str(rest);
    out
}

/// The inputs of an entry point with another name for the first that fits, and the line that makes the old one of it.
fn compared(inputs: &str, number: u32) -> Option<(Cow<'_, str>, String)> {
    let fits = ["@builtin(global_invocation_id) ", "@builtin(workgroup_id) ", "@builtin(position) ", "@builtin(vertex_index) ", "@builtin(local_invocation_index) ", "@builtin(local_invocation_id) "];
    fits.iter().find_map(|kind| {
        let from = inputs.find(kind)? + kind.len();
        let colon = from + inputs[from..].find(':')?;
        let name = inputs[from..colon].trim();
        let ty = inputs[colon + 1..].trim_start();
        let (zero, one, first, number) = if ty.starts_with("vec3<u32>") {
            ("vec3<u32>(0u)", "vec3<u32>(1u)", ".x", format!("{number}u"))
        } else if ty.starts_with("vec4<f32>") {
            ("vec4<f32>(0.0)", "vec4<f32>(1.0)", ".x", format!("{number}.0"))
        } else if ty.starts_with("u32") {
            ("0u", "1u", "", format!("{number}u"))
        } else {
            return None;
        };
        // What the function itself declares, such as the result `-> @builtin(position) vec4<f32>`, has no name.
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return None;
        }
        let renamed = format!("{}{name}_given{}", &inputs[..from], &inputs[colon..]);
        let line = format!("\n    let {name} = {name}_given + select({zero}, {one}, {name}_given{first} == {number});");
        Some((renamed.into(), line))
    })
}

#[cfg(test)]
mod tests {
    use super::with;

    #[test]
    fn entry_points_compare_an_input_and_nothing_else_changes() {
        let text = "fn help(a: u32) -> u32 { return a; }\n@compute @workgroup_size(8, 8)\nfn cs(@builtin(global_invocation_id) id: vec3<u32>) {\n    help(id.x);\n}\n@vertex\nfn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> { return vec4<f32>(f32(i)); }\n@compute @workgroup_size(1)\nfn none() { }\n";
        let fresh = with(text, 9_000_001);
        assert!(fresh.contains("fn cs(@builtin(global_invocation_id) id_given: vec3<u32>) {\n    let id = id_given + select(vec3<u32>(0u), vec3<u32>(1u), id_given.x == 9000001u);"), "{fresh}");
        assert!(fresh.contains("let i = i_given + select(0u, 1u, i_given == 9000001u); return"), "{fresh}");
        assert!(fresh.contains("fn help(a: u32)") && fresh.contains("fn none() { }"));
        assert_ne!(fresh, with(text, 9_000_002));
    }

    #[test]
    fn every_pass_is_still_a_shader() {
        let mut changed = 0;
        for desc in crate::frame::pass_table() {
            let (text, fresh) = (desc.source(), with(&desc.source(), 9_000_001));
            changed += usize::from(text != fresh);
            let module = horizon_gpu::naga::front::wgsl::parse_str(&fresh).unwrap_or_else(|e| panic!("{}: {}", desc.entry, e.emit_to_string(&fresh)));
            assert!(module.entry_points.iter().any(|entry| entry.name == desc.entry));
        }
        assert!(changed > 0);
    }
}
