//! What two sides made of one text: the lines they agree on, those they don't, and what was decided about these.

use super::values::Values;
use crate::compare::{DiffHunk, diff_lines};

/// What was decided about a conflict.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MergeChoice {
    #[default]
    Unresolved,
    Mine,
    Theirs,
    BothMineFirst,
    BothTheirsFirst,
    /// Each value from the side that changed it.
    ByValue,
    /// Somebody wrote the lines.
    Custom,
}

/// One of the two that are merged.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MergeSide {
    Mine,
    Theirs,
}

/// One clean or conflicting stretch in a three-way merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeRegion {
    Clean {
        lines: Vec<String>,
        /// What both had there before, where a side changed it.
        base_lines: Option<Vec<String>>,
    },
    Conflict {
        /// `None` when nobody knows what both had before.
        base_lines: Option<Vec<String>>,
        mine_lines: Vec<String>,
        theirs_lines: Vec<String>,
    },
}

impl MergeRegion {
    pub const fn is_conflict(&self) -> bool {
        matches!(self, Self::Conflict { .. })
    }
}

/// The texts of a merge, with lines that end in `\n`, and what became of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergeTexts {
    pub regions: Vec<MergeRegion>,
    /// What both had before, the own text and the other one. A text that isn't known is put together from the regions.
    pub base: Option<String>,
    pub mine: Option<String>,
    pub theirs: Option<String>,
}

impl MergeTexts {
    /// Merges two texts that both came from `base`.
    pub fn of(base: &str, mine: &str, theirs: &str) -> Self {
        let [base, mine, theirs] = [base, mine, theirs].map(lf);
        let regions = merge_three_way(&split(&base), &split(&mine), &split(&theirs));
        Self {
            regions,
            base: Some(base),
            mine: Some(mine),
            theirs: Some(theirs),
        }
    }

    pub fn conflict_count(&self) -> usize {
        let conflicts = self.regions.iter().filter(|region| region.is_conflict());
        conflicts.count()
    }
}

/// A stretch of the result.
///
/// While nobody has decided about a conflict, the lines of the own side stand in it, never markers such as `<<<<<<<`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeBlock {
    pub region: MergeRegion,
    pub text: String,
    pub choice: MergeChoice,
    /// The values both sides changed, when the lines of a conflict differ in nothing else.
    pub values: Option<Values>,
}

impl MergeBlock {
    pub const fn is_conflict(&self) -> bool {
        self.region.is_conflict()
    }

    /// Whether it is a conflict that nobody has decided about.
    pub fn is_open(&self) -> bool {
        self.is_conflict() && self.choice == MergeChoice::Unresolved
    }

    /// The blocks as a merge begins with them.
    pub(super) fn all_of(texts: &MergeTexts) -> Vec<Self> {
        texts.regions.iter().cloned().map(Self::begin).collect()
    }

    /// Where each value was changed by one side only, it is decided already.
    fn begin(region: MergeRegion) -> Self {
        let (text, values) = match &region {
            MergeRegion::Clean { lines, .. } => (joined(lines), None),
            MergeRegion::Conflict {
                base_lines,
                mine_lines,
                theirs_lines,
            } => {
                let base = base_lines.as_ref();
                let values = base.and_then(|base| Values::read(base, mine_lines, theirs_lines));
                (joined(mine_lines), values)
            }
        };
        let is_merged = values
            .as_ref()
            .is_some_and(|values| values.merged.is_some());
        let block = Self {
            region,
            text,
            choice: MergeChoice::Unresolved,
            values,
        };
        if is_merged {
            block.with_choice(MergeChoice::ByValue)
        } else {
            block
        }
    }

    /// Whether it was put together from the values of both sides, and nobody has changed that.
    pub fn is_by_itself(&self) -> bool {
        self.is_conflict() && self.choice == MergeChoice::ByValue
    }

    /// Whether it is or was for somebody to decide, since the sides don't go together.
    pub fn needs_somebody(&self) -> bool {
        let values = self.values.as_ref();
        self.is_conflict() && values.is_none_or(|values| values.merged.is_none())
    }

    pub(super) fn join_all(blocks: &[Self]) -> String {
        blocks.iter().map(|block| block.text.as_str()).collect()
    }

    /// Decides this block with `choice`. `Unresolved` takes the decision back.
    pub(super) fn with_choice(&self, choice: MergeChoice) -> Self {
        let MergeRegion::Conflict {
            mine_lines: mine,
            theirs_lines: theirs,
            ..
        } = &self.region
        else {
            return self.clone();
        };
        let text = match choice {
            MergeChoice::Mine | MergeChoice::Unresolved => joined(mine),
            MergeChoice::Theirs => joined(theirs),
            MergeChoice::BothMineFirst => joined(mine) + &joined(theirs),
            MergeChoice::BothTheirsFirst => joined(theirs) + &joined(mine),
            MergeChoice::ByValue => match self.values.as_ref().and_then(|of| of.merged.as_ref()) {
                Some(merged) => joined(merged),
                None => return self.clone(),
            },
            MergeChoice::Custom => self.text.clone(),
        };
        Self {
            text,
            choice,
            ..self.clone()
        }
    }

    /// Puts `inserted` in the place of the bytes from `start` to `end` of all `blocks`. The blocks it changed come back as they
    /// were.
    pub(super) fn apply_edit(
        blocks: &mut [Self],
        start: usize,
        end: usize,
        inserted: &str,
        selected: &mut usize,
    ) -> Vec<(usize, Self)> {
        let mut were = Vec::new();
        let mut offset = 0;
        let mut placed = false;
        let count = blocks.len();
        for at in 0..count {
            let len = blocks[at].text.len();
            let after = offset + len;
            // What is typed where a conflict has no line belongs to it, and to the one that is looked at before others there.
            let is_empty_here =
                blocks[at].is_conflict() && len == 0 && start == offset && start == end;
            let takes_it = is_empty_here
                && (at == *selected
                    || blocks[at].is_open() && !is_selected_here_too(blocks, at, *selected));
            let is_owner = !placed && (start < after || at + 1 == count || takes_it);
            let text = &blocks[at].text;
            let from = text.floor_char_boundary(start.saturating_sub(offset));
            let to = text.floor_char_boundary(end.saturating_sub(offset));
            if is_owner || from < to {
                let new = if is_owner { inserted } else { "" };
                let edited = [&text[..from], new, &text[to..]].concat();
                if edited != *text {
                    were.push((at, blocks[at].clone()));
                    if blocks[at].is_conflict() {
                        blocks[at].choice = MergeChoice::Custom;
                    }
                }
                blocks[at].text = edited;
                if blocks[at].is_conflict() {
                    *selected = at;
                }
                placed |= is_owner;
            }
            offset = after;
        }
        were
    }
}

/// Whether the conflict that is looked at stands in the same place as the one before it, `at`, since none between has a line.
fn is_selected_here_too(blocks: &[MergeBlock], at: usize, selected: usize) -> bool {
    let is_empty = |block: &MergeBlock| block.text.is_empty();
    selected > at
        && blocks.get(selected).is_some_and(MergeBlock::is_conflict)
        && blocks[at + 1..=selected].iter().all(is_empty)
}

/// Lines as a text that ends with the last of them.
pub(super) fn joined(lines: &[String]) -> String {
    lines
        .iter()
        .flat_map(|line| [line.as_str(), "\n"])
        .collect()
}

/// The same text with lines that end in `\n`.
fn lf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn split(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let lines = text.strip_suffix('\n').unwrap_or(text).split('\n');
    lines.map(str::to_owned).collect()
}

/// The stretches of two texts that came from the same one.
fn merge_three_way(base: &[String], mine: &[String], theirs: &[String]) -> Vec<MergeRegion> {
    fn all(lines: &[String]) -> Vec<&str> {
        lines.iter().map(String::as_str).collect()
    }
    let ours = diff_lines(&all(base), &all(mine));
    let others = diff_lines(&all(base), &all(theirs));
    let mut regions = Vec::new();
    let (mut at, mut mine_at, mut theirs_at) = (0, 0, 0);
    loop {
        let next = [ours.get(mine_at), others.get(theirs_at)];
        let Some(start) = next.into_iter().flatten().map(|hunk| hunk.old_start).min() else {
            break;
        };
        let (mine_from, theirs_from) = (mine_at, theirs_at);
        let mut end = start;
        // A change of one side that touches one of the other belongs to the same stretch.
        loop {
            let reaches = |hunks: &[DiffHunk], at: usize| {
                hunks
                    .get(at)
                    .map(|hunk| hunk.old())
                    .filter(|old| old.start <= end)
            };
            if let Some(old) = reaches(&ours, mine_at) {
                end = end.max(old.end);
                mine_at += 1;
            } else if let Some(old) = reaches(&others, theirs_at) {
                end = end.max(old.end);
                theirs_at += 1;
            } else {
                break;
            }
        }
        add_clean(&mut regions, &base[at..start], None);
        at = end;

        let before = &base[start..end];
        let local = side_of(base, mine, &ours[mine_from..mine_at], start, end);
        let remote = side_of(base, theirs, &others[theirs_from..theirs_at], start, end);
        if local == remote || remote == before {
            add_clean(&mut regions, &local, Some(before));
        } else if local == before {
            add_clean(&mut regions, &remote, Some(before));
        } else {
            add_conflict(&mut regions, before, &local, &remote);
        }
    }
    add_clean(&mut regions, &base[at..], None);
    if regions.is_empty() {
        regions.push(MergeRegion::Clean {
            lines: Vec::new(),
            base_lines: None,
        });
    }
    regions
}

/// Lines that nobody has to decide about. Those that nobody changed go on in the stretch before, if that is of the same kind.
fn add_clean(regions: &mut Vec<MergeRegion>, lines: &[String], before: Option<&[String]>) {
    if before.is_none() {
        if lines.is_empty() {
            return;
        }
        if let Some(MergeRegion::Clean {
            lines: last,
            base_lines: None,
        }) = regions.last_mut()
        {
            return last.extend_from_slice(lines);
        }
    }
    regions.push(MergeRegion::Clean {
        lines: lines.to_vec(),
        base_lines: before.map(<[String]>::to_vec),
    });
}

/// A conflict, without the lines at its start and end that both sides have.
fn add_conflict(
    regions: &mut Vec<MergeRegion>,
    before: &[String],
    local: &[String],
    remote: &[String],
) {
    let pairs = local.iter().zip(remote);
    let head = pairs.take_while(|(one, other)| one == other).count();
    let (own, other) = (&local[head..], &remote[head..]);
    let pairs = own.iter().rev().zip(other.iter().rev());
    let tail = pairs.take_while(|(one, other)| one == other).count();
    add_clean(regions, &local[..head], None);
    regions.push(MergeRegion::Conflict {
        base_lines: Some(before.to_vec()),
        mine_lines: own[..own.len() - tail].to_vec(),
        theirs_lines: other[..other.len() - tail].to_vec(),
    });
    add_clean(regions, &own[own.len() - tail..], None);
}

/// What a side has in the place of the lines from `start` to `end`.
fn side_of(
    base: &[String],
    side: &[String],
    hunks: &[DiffHunk],
    start: usize,
    end: usize,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut at = start;
    for hunk in hunks {
        lines.extend_from_slice(&base[at..hunk.old_start]);
        lines.extend_from_slice(&side[hunk.new()]);
        at = hunk.old().end;
    }
    lines.extend_from_slice(&base[at..end]);
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(regions: &[MergeRegion]) -> Vec<String> {
        let of = |region: &MergeRegion| match region {
            MergeRegion::Clean { lines, .. } => lines.concat(),
            MergeRegion::Conflict {
                base_lines,
                mine_lines,
                theirs_lines,
            } => {
                let base = base_lines
                    .as_ref()
                    .map_or("?".to_owned(), |lines| lines.concat());
                format!("{}|{base}|{}", mine_lines.concat(), theirs_lines.concat())
            }
        };
        regions.iter().map(of).collect()
    }

    fn merged(base: &str, mine: &str, theirs: &str) -> Vec<String> {
        said(&MergeTexts::of(base, mine, theirs).regions)
    }

    #[test]
    fn what_only_one_side_changed_is_clean() {
        assert_eq!(
            merged("a\nb\nc\nd\n", "a\nB\nc\nd\n", "a\nb\nc\nD\n"),
            ["a", "B", "c", "D"]
        );
        assert_eq!(
            merged("a\nb\nc\n", "a\nc\n", "a\nb\nc\nd\n"),
            ["a", "", "c", "d"]
        );
        assert_eq!(
            merged("a\nb\n", "a\nx\n", "a\nx\n"),
            ["a", "x"],
            "both did the same"
        );
        assert_eq!(merged("", "", ""), [""]);
    }

    #[test]
    fn a_conflict_has_no_line_that_both_sides_have() {
        let regions = merged(
            "a\nb\nc\n",
            "a\nsame\nmine\nend\nc\n",
            "a\nsame\ntheirs\nend\nc\n",
        );
        assert_eq!(regions, ["asame", "mine|b|theirs", "endc"]);
        // Lines that are there twice aren't counted from both ends.
        assert_eq!(merged("a\nb\n", "a\nx\nx\n", "a\nx\n"), ["ax", "x|b|"]);
        assert_eq!(merged("", "one\n", "two\n"), ["one||two"]);
    }

    #[test]
    fn changes_that_touch_are_one_conflict() {
        let regions = merged("a\nb\nc\nd\ne\n", "a\nB\nC\nd\ne\n", "a\nb\nCC\nD\ne\n");
        assert_eq!(regions, ["a", "BCd|bcd|bCCD", "e"]);
    }

    #[test]
    fn the_ends_of_the_lines_dont_count() {
        let texts = MergeTexts::of("a\r\nb\r\n", "a\nB\n", "a\rb\r");
        assert_eq!(
            (said(&texts.regions), texts.conflict_count()),
            (vec!["a".to_owned(), "B".to_owned()], 0)
        );
        assert_eq!(texts.base.as_deref(), Some("a\nb\n"));
    }
}
