//! The text report of one scene. A number that the backend does not give reads "not measured", never 0.

use std::fmt::Write as _;

use horizon::render3d::frame::FRAME;

use crate::stage::{Frame, Stage};
use crate::turns::{Turn, middle};
use crate::world::World;

/// The rows of the table in section 5 of the foliage plan, each with the renderer's steps that belong to it.
pub const ROWS: &[(&str, &[&str])] = &[
    (
        "Culling",
        &[
            "instance cull 1",
            "node cull 1",
            "args after nodes 1",
            "cluster cull 1",
            "args after clusters 1",
            "instance cull 2",
            "args after instances 2",
            "node cull 2",
            "args after nodes 2",
            "cluster cull 2",
            "args after clusters 2",
        ],
    ),
    ("Making grass", &[]),
    (
        "Raster",
        &[
            "hardware raster 1",
            "software raster 1",
            "software merge 1",
            "hardware raster 2",
            "software raster 2",
            "software merge 2",
        ],
    ),
    ("Depth levels, twice", &["hzb 1", "hzb 2"]),
    ("Shadow pages", &["shadow pages"]),
    ("Materials", &["classify", "shade", "motion"]),
    ("Soft shading, light masks", &["gtao", "light masks"]),
    ("Light probes", &["gi"]),
    ("Lighting", &["reflections", "lighting"]),
    ("Sky, fog, glass", &["sky", "fog", "glass"]),
    ("TAA, bloom, tone map", &["taa", "bloom", "exposure", "tone map"]),
    ("Other (not in the plan's table)", &["stream upload", "reset arguments", "debug", "read back"]),
];

/// The middle one and the largest.
fn spread<T: Copy + PartialOrd>(values: impl Iterator<Item = T>) -> Option<(T, T)> {
    let mut values: Vec<T> = values.collect();
    values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some((*values.get(values.len() / 2)?, *values.last()?))
}

/// The middle one of the frames for each number.
pub fn turn(frames: &[Frame]) -> Turn {
    let timed = || frames.iter().filter_map(|frame| frame.ms.as_ref());
    let steps = FRAME.iter().enumerate().map(|(at, step)| (step.name(), middle(timed().map(|ms| ms[at] as f32).collect())));
    Turn {
        frame: None,
        in_a_row: None,
        card: middle(timed().map(|ms| ms.iter().sum::<f64>() as f32).collect()),
        processor: middle(frames.iter().map(|frame| frame.cpu_ms.iter().sum::<f64>() as f32).collect()),
        steps: steps.collect(),
    }
}

/// The median over the frames of what the steps of a row took, or why there is no number.
fn time(frames: &[Frame], steps: &[&str]) -> String {
    if steps.is_empty() {
        return "no pass: the grass is ordinary meshes until part 7E".into();
    }
    let of = |ms: &Vec<f64>| -> f64 {
        FRAME.iter().zip(ms).filter(|(step, _)| steps.contains(&step.name())).map(|(_, ms)| ms).sum()
    };
    match spread(frames.iter().filter_map(|frame| frame.ms.as_ref()).map(of)) {
        Some((median, most)) if most > 0.0 => {
            let ms = |v: f64| if v < 0.001 { "under 0.001".into() } else { format!("{v:.3}") };
            format!("median {} ms, most {} ms", ms(median), ms(most))
        }
        _ => "not measured".into(),
    }
}

pub fn write(stage: &Stage, scene: &World, size: [u32; 2], wind: f32, frames: &[Frame]) -> String {
    let mut text = String::new();
    let out = &mut text;
    let count = |f: fn(&Frame) -> u64| match spread(frames.iter().map(f)) {
        Some((median, most)) => format!("median {median}, most {most}"),
        None => "not measured".into(),
    };
    // Writing to a `String` cannot fail.
    let _ = writeln!(out, "plants3d, scene {}", scene.name);
    let _ = writeln!(out, "{} on {}, {}x{}", stage.device_name, stage.backend, size[0], size[1]);
    let _ = writeln!(out, "settings: {}", stage.settings_name);
    let _ = writeln!(out, "camera path of 20 s in {} frames", frames.len());
    let _ = writeln!(out, "wind: {wind}");
    let _ = writeln!(out, "\nPlaced:");
    for (what, number) in &scene.counts {
        let _ = writeln!(out, "  {what}: {number}");
    }
    let _ = writeln!(out, "  instances in all: {}", scene.items.len());
    let _ = writeln!(out, "  triangles of all shapes, each once: {}", stage.shape_triangles);
    let _ = writeln!(out, "  triangles of all instances at full detail: {}", stage.source_triangles);

    let _ = writeln!(out, "\nTime a step (the steps of section 5 of the plan):");
    for (row, steps) in ROWS {
        let _ = writeln!(out, "  {row}: {}", time(frames, steps));
        if !steps.is_empty() {
            let each: Vec<_> = steps.iter().map(|step| format!("{step} {}", time(frames, &[*step]))).collect();
            let _ = writeln!(out, "      renderer steps: {}", each.join(", "));
        }
    }

    let mut names: Vec<&str> = vec![];
    for (name, _) in frames.iter().flat_map(|frame| &frame.pieces) {
        if !names.contains(name) {
            names.push(name);
        }
    }
    if !names.is_empty() {
        let _ = writeln!(out, "  Pieces of steps above:");
    }
    for name in names {
        // A frame without the piece took no time for it.
        let of = |frame: &Frame| frame.pieces.iter().find(|(piece, _)| *piece == name).map_or(0.0, |(_, ms)| *ms);
        let (median, most) = spread(frames.iter().filter(|frame| frame.ms.is_some()).map(of)).unwrap_or_default();
        let _ = writeln!(out, "    {name}: median {median:.3} ms, most {most:.3} ms");
    }

    let whole = spread(frames.iter().filter_map(|frame| frame.ms.as_ref()).map(|ms| ms.iter().sum::<f64>()));
    let whole = whole.filter(|(_, most)| *most > 0.0);
    let whole =
        whole.map_or("not measured".into(), |(median, most)| format!("median {median:.3} ms, most {most:.3} ms"));
    let _ = writeln!(out, "  All steps: {whole}");
    for (at, what) in ["the walk over the world", "recording the frame"].iter().enumerate() {
        let (median, most) = spread(frames.iter().map(|frame| frame.cpu_ms[at])).unwrap_or_default();
        let _ = writeln!(out, "  Processor, {what}: median {median:.3} ms, most {most:.3} ms");
    }

    let _ = writeln!(out, "\nOver the frames of the path:");
    let (median, most) = spread(frames.iter().map(|frame| frame.error_px)).unwrap_or_default();
    let _ = writeln!(out, "  pixel error drawn with: median {median:.2}, most {most:.2}");
    let _ = writeln!(out, "  triangles drawn: {}", count(|f| f.triangles.into()));
    let _ = writeln!(out, "  clusters tested: {}", count(|f| f.clusters_tested.into()));
    let _ = writeln!(out, "  clusters drawn: {}", count(|f| f.clusters_drawn.into()));
    let _ = writeln!(out, "  of those by the software raster: {}", count(|f| f.clusters_software.into()));
    let _ = writeln!(out, "  shadow pages drawn: not measured (the renderer does not give the number)");
    let _ = writeln!(
        out,
        "  shadow pages new in the table, a lower bound of those drawn: {}",
        count(|f| f.shadow_new as u64)
    );
    let _ = writeln!(out, "  shadow pages resident: {}", count(|f| f.shadow_resident as u64));
    let _ = writeln!(out, "  geometry pages resident: {}", count(|f| f.pages_resident.into()));
    let _ = writeln!(out, "  geometry pages missing: {}", count(|f| f.pages_missing.into()));
    let fullest = |at: usize| frames.iter().map(|f| f.full[at]).fold(0.0, f32::max) * 100.0;
    let _ = writeln!(
        out,
        "  fullest list: nodes {:.0} %, clusters {:.0} %, visible clusters {:.0} %",
        fullest(0),
        fullest(1),
        fullest(2)
    );
    let over = frames.iter().filter(|f| f.overflow != 0).count();
    let bits = frames.iter().fold(0, |bits, f| bits | f.overflow);
    let _ = writeln!(out, "  frames with a full list, so that something was left out: {over} (bits {bits})");

    let _ = writeln!(out, "\nMemory:");
    for line in stage.memory() {
        let _ = writeln!(out, "  {line}");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_step_of_the_renderer_is_in_one_row() {
        for step in FRAME {
            let rows = ROWS.iter().filter(|(_, steps)| steps.contains(&step.name())).count();
            assert_eq!(rows, 1, "{}", step.name());
        }
        let named: usize = ROWS.iter().map(|(_, steps)| steps.len()).sum();
        assert_eq!(named, FRAME.len());
    }

    #[test]
    fn a_time_that_nobody_measured_is_not_0() {
        let frames = [Frame::default()];
        assert_eq!(time(&frames, &["shade"]), "not measured");
        assert_eq!(time(&[Frame { ms: Some(vec![0.0; FRAME.len()]), ..Frame::default() }], &["shade"]), "not measured");
    }
}
