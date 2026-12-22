//! How a long file gets its colours while the grammar hasn't read all of it. The lines on screen are read on
//! their own as soon as they are drawn, and the rest follows on a thread, a part at a time.
use super::{READ_ON_LINES, Syntax};
use horizon_syntax::{ReadPart, SyntaxSpan, TextEdit, TextMateHighlighter, UnreadPart};
use horizon_text::TextDocument;
use std::cell::{Ref, RefCell};
use std::ops::Range;

/// How many lines a thread is given at once. An edit in between makes them worthless.
const PART_LINES: usize = 4_096;
/// How far above the screen a line is looked for that the reading can begin at.
const BEGIN_WITHIN: usize = 200;
/// The most lines that are read on their own. More only come between two rows when text is folded.
const GLIMPSE_LINES: usize = 1_000;

/// What a frame spends on the reading where there are no threads, in steps of [`READ_ON_LINES`].
#[cfg(not(target_arch = "wasm32"))]
const READ_ON_TIME: std::time::Duration = std::time::Duration::from_millis(3);

/// The part of the text that is being read on a thread.
#[derive(Default)]
pub(super) struct Reader {
    #[cfg(not(target_arch = "wasm32"))]
    running: Option<std::thread::JoinHandle<ReadPart>>,
    /// Whether a thread couldn't do it, so that the frames do.
    failed: bool,
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
enum Reading {
    Running,
    Done(ReadPart),
    Idle,
}

impl Reader {
    #[cfg(not(target_arch = "wasm32"))]
    fn poll(&mut self) -> Reading {
        match self.running.take() {
            None => Reading::Idle,
            Some(thread) if !thread.is_finished() => {
                self.running = Some(thread);
                Reading::Running
            }
            Some(thread) => match thread.join() {
                Ok(part) => Reading::Done(part),
                Err(_) => {
                    self.failed = true;
                    Reading::Idle
                }
            },
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn start(&mut self, part: UnreadPart) -> bool {
        self.running = std::thread::Builder::new()
            .name("syntax".to_owned())
            .spawn(move || part.read())
            .ok();
        self.failed = self.running.is_none();
        !self.failed
    }
    #[cfg(target_arch = "wasm32")]
    fn poll(&mut self) -> Reading {
        Reading::Idle
    }
    #[cfg(target_arch = "wasm32")]
    fn start(&mut self, _: UnreadPart) -> bool {
        self.failed = true;
        false
    }
}

/// Lines far below what the grammar has read, read from a line where most likely nothing is open. Only
/// drawn with, because the grammar may find something else once it gets there.
pub(super) struct Glimpse {
    start: usize,
    version: u64,
    reader: TextMateHighlighter,
}

impl Glimpse {
    pub(super) fn line(&self, line: usize) -> &[SyntaxSpan] {
        line.checked_sub(self.start)
            .map_or(&[], |line| self.reader.span_at(line))
    }
    fn end(&self) -> usize {
        self.start + self.reader.lexed_line_count()
    }
    /// Follows the edit that made this version of the document out of the last one. `false` when it can't.
    fn follow(&mut self, doc: &TextDocument) -> bool {
        if self.version == doc.version() {
            return true;
        }
        let Some(edit) = doc.recent_edit().filter(|edit| {
            self.version.wrapping_add(1) == doc.version() && edit.start_line >= self.start
        }) else {
            return false;
        };
        self.version = doc.version();
        self.reader.read_edit_fast(
            &doc.lines()[self.start..],
            doc.version(),
            TextEdit {
                start_line: edit.start_line - self.start,
                old_end_line: edit.old_end_line - self.start,
                new_end_line: edit.new_end_line - self.start,
            },
        );
        true
    }
}

/// The nearest line above `line`, or itself, that looks like the outermost level of the text: not indented
/// and after an empty line, or else only not indented.
fn begin(lines: &[String], line: usize, least: usize) -> usize {
    let outermost = |at: &usize| {
        lines[*at]
            .chars()
            .next()
            .is_some_and(|c| !c.is_whitespace() && !"})]*".contains(c))
    };
    let above = || (line.saturating_sub(BEGIN_WITHIN).max(least)..=line).rev();
    above()
        .filter(outermost)
        .find(|&at| at == 0 || lines[at - 1].trim().is_empty())
        .or_else(|| above().find(outermost))
        .unwrap_or(line)
}

impl Syntax {
    /// Reads on without holding up a frame. Returns whether there is more.
    pub(super) fn read_on(&mut self, doc: &TextDocument) -> bool {
        match self.reader.poll() {
            Reading::Running => return true,
            Reading::Done(part) => {
                let taken = self.textmate.as_mut().and_then(|tm| tm.take_part(part));
                if let Some(lines) = taken {
                    self.mark_fresh(lines);
                }
            }
            Reading::Idle => {}
        }
        if self.lines_read() >= doc.line_count() {
            return false;
        }
        if !self.reader.failed
            && let Some(tm) = &self.textmate
            && let Some(part) = tm.next_part(doc.lines(), PART_LINES)
            && self.reader.start(part)
        {
            return true;
        }
        self.read_on_here(doc)
    }

    fn read_on_here(&mut self, doc: &TextDocument) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        let began = std::time::Instant::now();
        loop {
            self.read_through(doc, self.lines_read() + READ_ON_LINES);
            if self.lines_read() >= doc.line_count() {
                return false;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if began.elapsed() < READ_ON_TIME {
                continue;
            }
            return true;
        }
    }

    /// The colours to draw `rows` with, when the grammar hasn't read as far as that.
    pub(super) fn glimpse(
        &self,
        doc: &TextDocument,
        rows: Range<usize>,
    ) -> Option<Ref<'_, Glimpse>> {
        let read = self.lines_read();
        let end = rows
            .end
            .min(doc.line_count())
            .min(rows.start + GLIMPSE_LINES);
        let mut held = self.glimpse.borrow_mut();
        let Some(tm) = self.textmate.as_ref().filter(|_| read < end) else {
            *held = None;
            return None;
        };
        let first = rows.start.max(read);
        if !held.as_mut().is_some_and(|glimpse| {
            glimpse.follow(doc) && (glimpse.start..=glimpse.end() + BEGIN_WITHIN).contains(&first)
        }) {
            let start = if first - read <= BEGIN_WITHIN {
                read
            } else {
                begin(doc.lines(), first, read)
            };
            *held = Some(Glimpse {
                start,
                version: doc.version(),
                reader: tm.from_line(start),
            });
        }
        if let Some(glimpse) = held.as_mut() {
            let start = glimpse.start;
            glimpse
                .reader
                .ensure_through(&doc.lines()[start..], end - start);
        }
        drop(held);
        Ref::filter_map(self.glimpse.borrow(), Option::as_ref).ok()
    }
}

pub(super) type HeldGlimpse = RefCell<Option<Glimpse>>;
