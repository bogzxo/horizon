//! How long the grammars take to read a file, per line, and a number over all spans to see that
//! a change of the engine colors nothing differently.
//!
//! `cargo bench -p horizon-syntax --bench highlight -- [--runs 10] [part of a name ...]`
//!
//! With `--file <path>`, such as `tests/shapes.cpp`, as often as wanted, it reads those files instead and says how many of their lines the grammar
//! gave up on.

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

fn read_own_files(registry: &LanguageRegistry, paths: &[String]) {
    println!(
        "{:>12} {:>7} {:>9} {:>12}  file",
        "us a line", "lines", "given up", "slowest line"
    );
    for path in paths {
        let Ok(text) = std::fs::read_to_string(path) else {
            println!("no {path}");
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let Some(mut reader) = registry.textmate_for_file(path, lines.first().copied()) else {
            println!("no grammar for {path}");
            continue;
        };
        // The first one builds the patterns.
        reader.read_window(&lines, 1, lines.len());
        reader.read_window(&lines, 2, 0);
        let (mut all, mut slowest) = (0.0, (0.0, 0));
        for line in 0..lines.len() {
            let began = Instant::now();
            reader.ensure_through(&lines, line + 1);
            let took = began.elapsed().as_secs_f64() * 1e6;
            all += took;
            if took > slowest.0 {
                slowest = (took, line + 1);
            }
        }
        let cut = reader.truncated_lines();
        println!(
            "{:>12.1} {:>7} {:>9} {:>12}  {path}  {:?}",
            all / lines.len().max(1) as f64,
            lines.len(),
            cut.len(),
            format!("{:.0} ({})", slowest.0, slowest.1),
            cut.iter().map(|l| l + 1).take(12).collect::<Vec<_>>()
        );
    }
}

fn main() {
    let (mut runs, mut wanted, mut own) = (10_usize, Vec::<String>::new(), Vec::new());
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = args.next().and_then(|n| n.parse().ok()).unwrap_or(10),
            "--file" => own.extend(args.next()),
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
    if !own.is_empty() {
        read_own_files(&registry, &own);
        return;
    }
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
