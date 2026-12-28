//! What a run of tests came to, read out of the lines it wrote: those of `cargo test`, `cargo nextest`, `hidl test`, `pytest` and
//! of the programs that say it in the same words.

use horizon_terminal::smart_blocks::CommandBlock;

use super::TerminalWidget;

/// How far up the output is read. The result stands at its end, only `cargo test` says one for each of its programs.
const MOST_ROWS: usize = 2000;

/// How many tests passed and how many failed.
type Counts = [u32; 2];

/// The counts of a line that says what a run came to.
fn counts_in(line: &str) -> Option<Counts> {
    let line = line.trim_start();
    let begins = ["test result:", "Summary [", "Tests:", "==="]
        .iter()
        .any(|start| line.starts_with(start));
    let mut found = None;
    let words: Vec<&str> = line.split_ascii_whitespace().collect();
    for (at, pair) in words.windows(2).enumerate() {
        let Ok(count) = pair[0].parse::<u32>() else { continue };
        let which = match pair[1].trim_end_matches([',', ';', '.']) {
            "passed" => 0,
            "failed" => 1,
            _ => continue,
        };
        if !begins && at != 0 && found.is_none() {
            return None;
        }
        found.get_or_insert([0; 2])[which] = count;
    }
    found
}

/// What the lines of a run say in the end, the last line first.
fn counts_of<'a>(lines: impl Iterator<Item = &'a str>) -> Option<Counts> {
    let mut sum: Option<Counts> = None;
    let mut last = None;
    for line in lines {
        let Some(counts) = counts_in(line) else { continue };
        if line.trim_start().starts_with("test result:") {
            let [passed, failed] = sum.get_or_insert([0; 2]);
            *passed = passed.saturating_add(counts[0]);
            *failed = failed.saturating_add(counts[1]);
        } else {
            last = last.or(Some(counts));
        }
    }
    sum.or(last)
}

fn in_words([passed, failed]: Counts) -> Option<String> {
    match [passed, failed] {
        [0, 0] => None,
        [passed, 0] => Some(format!("{passed} passed")),
        [0, failed] => Some(format!("{failed} failed")),
        _ => Some(format!("{failed} failed, {passed} passed")),
    }
}

impl TerminalWidget {
    /// What a command that ran tests came to, in words. `None` for any other one, whose output isn't looked at.
    pub(super) fn tests_of(&self, block: &CommandBlock) -> Option<String> {
        let first = block.output_row?;
        if !self.command_of(block).to_ascii_lowercase().contains("test") {
            return None;
        }
        let rows = first.max((block.end_row + 1).saturating_sub(MOST_ROWS))..=block.end_row;
        let lines: Vec<String> = rows
            .rev()
            .filter_map(|row| Some(self.source.row(row)?.text(0, usize::MAX, true)))
            .collect();
        in_words(counts_of(lines.iter().map(String::as_str))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(output: &str) -> Option<String> {
        in_words(counts_of(output.lines().rev())?)
    }

    #[test]
    fn a_run_of_tests_says_what_it_came_to() {
        let runs = [
            (
                "ok scripts/Tests.hor test_the_gate in scenes.Main\n3 passed",
                Some("3 passed"),
            ),
            (
                "FAIL the gate opens\n4 passed, 1 failed, 2 not run",
                Some("1 failed, 4 passed"),
            ),
            (
                "test result: ok. 5 passed; 0 failed; 1 ignored; 0 measured\n\n   Doc-tests pick\n\ntest result: ok. 2 passed; 0 failed",
                Some("7 passed"),
            ),
            (
                "test result: FAILED. 0 passed; 2 failed; 0 ignored; finished in 0.01s\n\nerror: test failed",
                Some("2 failed"),
            ),
            (
                "     Summary [   0.103s] 5 tests run: 4 passed (1 slow), 1 failed, 2 skipped",
                Some("1 failed, 4 passed"),
            ),
            ("===== 1 failed, 4 passed in 0.12s =====", Some("1 failed, 4 passed")),
            ("Tests:       1 failed, 5 passed, 6 total", Some("1 failed, 5 passed")),
            // Nothing ran, or a line only speaks of it.
            ("test result: ok. 0 passed; 0 failed", None),
            ("the light says 3 passed", None),
            ("3 files changed", None),
        ];
        for (output, wanted) in runs {
            assert_eq!(said(output).as_deref(), wanted, "{output}");
        }
    }
}
