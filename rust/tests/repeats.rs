//! Whether ten minutes of a game go the same way in two programs started one after the other, with a made-up player who
//! holds and presses everything the game knows. It takes long, so it runs only when it is asked for:
//!
//! `HORIZON_SAMPLES=<folder of projects> cargo test --release --features nanite --test repeats -- --ignored --nocapture`
//!
//! `HORIZON_REPEAT_TICKS` changes how long, `HORIZON_REPEAT_PLAYER` takes another player than the one built with it.
#![cfg(all(feature = "scripting", feature = "nanite", feature = "assets", feature = "tools"))]

use std::{
    env,
    path::{Path, PathBuf},
    process::Command,
};

const TEN_MINUTES: u32 = 36_000;
const EVERY: u32 = 600;

/// One run. What it says, and whether it went well.
fn run(project: &Path, file: &Path, ticks: u32, every: u32, more: &[&str]) -> (bool, String) {
    let player = env::var_os("HORIZON_REPEAT_PLAYER").unwrap_or_else(|| env!("CARGO_BIN_EXE_horizon-player").into());
    let mut command = Command::new(player);
    command.arg("--project").arg(project).arg("--repeat").arg(file);
    command.args(["--headless-ticks", &ticks.to_string(), "--sums-every", &every.to_string()]).args(more);
    let done = command.output().unwrap();
    let said = [done.stdout, done.stderr].map(|text| String::from_utf8_lossy(&text).into_owned()).concat();
    (done.status.success(), said)
}

/// The two ticks between which the runs part, or what went wrong otherwise.
fn compare(project: &Path, folder: &Path, ticks: u32, every: u32, more: [&[&str]; 2]) -> Result<(), Result<(u32, u32), String>> {
    let file = folder.join("run.json");
    let _ = std::fs::remove_file(&file);
    let (well, said) = run(project, &file, ticks, every, more[0]);
    if !well {
        return Err(Err(said));
    }
    let (well, said) = run(project, &file, ticks, every, more[1]);
    if well {
        return Ok(());
    }
    let ticks = said.split_once("difference between tick ").and_then(|(_, rest)| {
        let (from, rest) = rest.split_once(" and ")?;
        let to: String = rest.chars().take_while(char::is_ascii_digit).collect();
        Some((from.parse().ok()?, to.parse().ok()?))
    });
    Err(ticks.ok_or(said))
}

/// The first tick that differs and what differs in it.
fn first_difference(project: &Path, folder: &Path, to: u32) -> String {
    let at = match compare(project, folder, to, 1, [&[], &[]]) {
        Ok(()) => return format!("differs somewhere up to tick {to}, and not in another try"),
        Err(Err(said)) => return said,
        Err(Ok((_, at))) => at,
    };
    let tick = at.to_string();
    let keep = ["--keep-state", tick.as_str()];
    let file = folder.join("run.json");
    let _ = std::fs::remove_file(&file);
    run(project, &file, at, at, &keep);
    let (_, said) = run(project, &file, at, at, &keep);
    format!("differs from tick {at} on\n{said}")
}

#[test]
#[ignore = "takes minutes for each game and needs HORIZON_SAMPLES"]
fn ten_minutes_of_every_sample_repeat() {
    let samples = PathBuf::from(env::var_os("HORIZON_SAMPLES").expect("HORIZON_SAMPLES names a folder of projects"));
    let ticks = env::var("HORIZON_REPEAT_TICKS").map_or(TEN_MINUTES, |ticks| ticks.parse().unwrap());
    let folder = env::temp_dir().join(format!("horizon-repeats-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut projects: Vec<_> = std::fs::read_dir(samples).unwrap().map(|entry| entry.unwrap().path()).collect();
    projects.retain(|project| project.join("project.hor").is_file());
    projects.sort();
    assert!(!projects.is_empty());
    let mut differ = Vec::new();
    for project in projects {
        let name = project.file_name().unwrap().to_string_lossy().into_owned();
        let outcome = [
            ("compiled twice", [&[][..], &[][..]]),
            ("compiled, then interpreted", [&[][..], &["--code", "interpreted"][..]]),
        ];
        for (how, more) in outcome {
            let line = match compare(&project, &folder, ticks, EVERY, more) {
                Ok(()) => {
                    println!("{name}, {how}: repeats");
                    continue;
                }
                Err(Err(said)) => said,
                Err(Ok((from, to))) if more[1].is_empty() => {
                    format!("differs between {from} and {to}\n{}", first_difference(&project, &folder, to))
                }
                Err(Ok((from, to))) => format!("differs between {from} and {to}"),
            };
            println!("{name}, {how}: {line}");
            differ.push(format!("{name}, {how}"));
        }
    }
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(differ.is_empty(), "{differ:?}");
}
