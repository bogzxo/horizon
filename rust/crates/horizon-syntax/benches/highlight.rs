//! How long the grammars take to read a file, per line, and a number over all spans to see that
//! a change of the engine colors nothing differently.
//!
//! `cargo bench -p horizon-syntax --bench highlight -- [--runs 10] [part of a name ...]`

use std::path::Path;
use std::time::Instant;

use horizon_syntax::{Language, LanguageRegistry, TextMateHighlighter};

const START: u64 = 0xcbf2_9ce4_8422_2325;

fn add_spans(sum: &mut u64, reader: &TextMateHighlighter, lines: usize) {
    for line in 0..lines {
        for span in reader.span_at(line) {
            for part in [span.start as u64, span.end() as u64, span.kind as u64] {
                *sum = (*sum ^ part).wrapping_mul(0x0100_0000_01b3);
            }
        }
    }
}

fn main() {
    let (mut runs, mut wanted) = (10_usize, Vec::<String>::new());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).unwrap_or(10),
            "--bench" => {}
            part => wanted.push(part.to_owned()),
        }
    }
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let files = [
        ("rust", Language::Rust, "src/lib.rs"),
        ("rust, matcher", Language::Rust, "src/textmate_regex.rs"),
        ("toml", Language::Toml, "../../Cargo.lock"),
        (
            "markdown",
            Language::Markdown,
            "../../docs/coverage/engine.md",
        ),
        ("json", Language::Json, "grammars/vscode/json/package.json"),
        (
            "wgsl",
            Language::Wgsl,
            "../horizon-graphics/src/canvas.wgsl",
        ),
    ];
    let registry = LanguageRegistry::new();
    println!(
        "{:<16} {:>7} {:>12} {:>12}  spans",
        "us a line", "lines", "best", "middle"
    );
    for (name, language, path) in files {
        if !wanted.is_empty() && !wanted.iter().any(|part| name.contains(part.as_str())) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(here.join(path)) else {
            println!("{name:<16} no {path}");
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let Some(mut reader) = registry.textmate_for_language(language) else {
            println!("{name:<16} no grammar");
            continue;
        };
        let mut times = Vec::new();
        for _ in 0..=runs {
            let began = Instant::now();
            reader.read_window(&lines, 1, lines.len());
            times.push(began.elapsed().as_secs_f64() * 1e6 / lines.len() as f64);
        }
        // The first one builds the patterns.
        times.remove(0);
        times.sort_by(f64::total_cmp);
        let mut sum = START;
        add_spans(&mut sum, &reader, lines.len());
        println!(
            "{name:<16} {:>7} {:>12.3} {:>12.3}  {sum:016x}",
            lines.len(),
            times[0],
            times[times.len() / 2]
        );
    }

    // Each grammar over a bit of everything, far from what it was written for.
    if wanted.is_empty()
        || wanted
            .iter()
            .any(|part| "every grammar".contains(part.as_str()))
    {
        let mut lines = Vec::new();
        for (_, _, path) in files {
            let text = std::fs::read_to_string(here.join(path)).unwrap_or_default();
            lines.extend(text.lines().skip(40).take(120).map(str::to_owned));
        }
        let mut scopes = registry.grammar_scopes();
        scopes.sort();
        let (mut sum, mut time) = (START, 0.0);
        for scope in &scopes {
            let Some(mut reader) = registry.textmate_for_scope(scope) else {
                continue;
            };
            reader.read_window(&lines, 1, lines.len());
            let began = Instant::now();
            reader.read_window(&lines, 2, lines.len());
            time += began.elapsed().as_secs_f64() * 1e6;
            add_spans(&mut sum, &reader, lines.len());
        }
        println!(
            "{:<16} {:>7} {:>12.3} {:>12}  {sum:016x}",
            "every grammar",
            lines.len() * scopes.len(),
            time / (lines.len() * scopes.len()) as f64,
            ""
        );
    }
}
