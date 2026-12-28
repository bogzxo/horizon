use horizon_core::Rect;
use horizon_input::{InputState, Modifiers};
use horizon_text::TextPosition;

use super::*;
use crate::{Ui, WidgetId};

/// `b` and `g` are changed by one side, `d` and `f` by both. The second conflict has no line in the ancestor.
const BASE: &str = "a\nb\nc\nd\ne\nf\ng\n";
const MINE: &str = "a\nb1\nb2\nc\nmine\ne\nnew here\nf\ng\n";
const THEIRS: &str = "a\nb\nc\ntheirs\ntoo\ne\nnew there\nf\n";
/// Where nobody has decided yet, the own lines stand.
const START: &str = "a\nb1\nb2\nc\nmine\ne\nnew here\nf\n";

/// What the program did that the merge belongs to.
#[derive(Default)]
struct Kept {
    saved: Vec<String>,
    taken: Vec<MergeSide>,
}

impl MergeModel for Kept {
    fn saves(view: &mut MergeView<Self>, _ctx: &mut EventCtx) {
        let text = view.result_text();
        view.saved.push(text);
    }

    fn takes(view: &mut MergeView<Self>, side: MergeSide, _ctx: &mut EventCtx) {
        view.taken.push(side);
    }
}

type Merge = MergeView<Kept>;

fn sides() -> [CompareSide; 3] {
    [("main", "yours"), ("gate", "theirs"), ("Before", "")]
        .map(|(name, says)| CompareSide::new(name, says))
}

fn opened(base: &str, mine: &str, theirs: &str) -> Merge {
    let mut view = Merge::default();
    view.open("a.rs", MergeTexts::of(base, mine, theirs), sides());
    view
}

fn view() -> Merge {
    let view = opened(BASE, MINE, THEIRS);
    assert_eq!(view.result_text(), START);
    assert_eq!((view.conflict_count(), view.unresolved_count()), (2, 2));
    view
}

fn write(view: &mut Merge, work: impl FnOnce(&mut TextDocument)) {
    work(view.panes.result_mut().document_mut());
    view.follow();
    assert_eq!(view.result_text(), view.panes.result().document().text());
}

#[test]
fn what_is_typed_settles_the_conflict_it_is_in() {
    let mut view = view();
    // The caret begins at the first conflict.
    write(&mut view, |text| text.type_char('x'));
    write(&mut view, |text| text.type_char('y'));
    assert_eq!(view.result_text(), START.replace("\nmine", "\nxymine"));
    assert_eq!(view.unresolved_count(), 1);
    assert!(view.undo(), "the word is one step");
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        (START, 2)
    );
    assert!(!view.can_undo() && !view.has_unsaved_changes());
    assert!(view.redo());
    assert_eq!(view.unresolved_count(), 1);

    write(&mut view, |text| {
        text.move_to(TextPosition::new(0, 1), false);
        text.type_char('!');
    });
    assert_eq!(view.unresolved_count(), 1, "that line is in no conflict");

    view.step_conflict(1);
    write(&mut view, |text| text.insert("one\n"));
    assert_eq!(
        view.result_text(),
        "a!\nb1\nb2\nc\nxymine\ne\none\nnew here\nf\n"
    );
    assert_eq!(view.unresolved_count(), 0);
}

#[test]
fn a_conflict_without_a_line_gets_what_is_typed_where_it_stands() {
    // The own side took the line out that the other one changed.
    let mut view = opened("a\nb\nc\n", "a\nc\n", "a\nchanged\nc\n");
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        ("a\nc\n", 1)
    );
    assert!(view.blocks[view.selected_block].text.is_empty());
    write(&mut view, |text| text.insert("one\n"));
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        ("a\none\nc\n", 0)
    );
    assert!(view.undo());
    assert!(
        view.accept_selected(MergeChoice::Mine),
        "that it stays out can be decided too"
    );
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        ("a\nc\n", 0)
    );
    assert!(view.undo() && view.accept_selected(MergeChoice::Theirs));
    assert_eq!(view.result_text(), "a\nchanged\nc\n");
}

#[test]
fn a_choice_is_a_step_like_a_word_that_was_typed() {
    let mut view = view();
    let with = |lines: &str| START.replace("mine\n", lines);
    write(&mut view, |text| text.type_char('x'));
    for (choice, lines) in [
        (MergeChoice::Theirs, "theirs\ntoo\n"),
        (MergeChoice::BothMineFirst, "mine\ntheirs\ntoo\n"),
        (MergeChoice::Mine, "mine\n"),
    ] {
        assert!(view.accept_selected(choice));
        assert_eq!(view.result_text(), with(lines));
    }
    for (lines, column) in [
        ("mine\ntheirs\ntoo\n", 0),
        ("theirs\ntoo\n", 0),
        ("xmine\n", 1),
        ("mine\n", 0),
    ] {
        assert!(view.undo());
        assert_eq!(view.result_text(), with(lines));
        // The caret is where it was before that step, behind the letter that was typed.
        assert_eq!(
            view.panes.result().document().caret(),
            TextPosition::new(4, column),
            "{lines}"
        );
    }
    assert_eq!(view.unresolved_count(), 2);
    assert!(view.redo() && view.redo());
    assert_eq!(view.result_text(), with("theirs\ntoo\n"));

    // What is decided stays when a side is taken for the rest.
    view.accept_open(MergeChoice::Mine);
    assert_eq!(
        (view.result_text(), view.unresolved_count()),
        (with("theirs\ntoo\n"), 0)
    );
    assert!(!view.can_redo());
    while view.undo() {}
    view.accept_open(MergeChoice::Theirs);
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        ("a\nb1\nb2\nc\ntheirs\ntoo\ne\nnew there\nf\n", 0)
    );
    assert!(view.undo(), "both came and went in one step");
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        (START, 2)
    );

    view.accept_selected(MergeChoice::Theirs);
    write(&mut view, |text| text.type_char('x'));
    let decided = view.result_text();
    view.start_over();
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        (START, 2)
    );
    assert!(view.undo(), "starting over is a step too");
    assert_eq!((view.result_text(), view.unresolved_count()), (decided, 1));
}

#[test]
fn work_that_is_laid_aside_keeps_the_way_back() {
    let mut view = view();
    view.accept_selected(MergeChoice::Theirs);
    write(&mut view, |text| text.type_char('x'));
    let (text, work) = (view.result_text(), view.work().expect("something to keep"));
    assert_eq!(work.text(), text);
    view.close();
    assert!(view.work().is_none());
    assert!(!view.put_back(&work), "there is no merge to put it into");
    assert!(
        !opened("a\n", "b\n", "c\n").put_back(&work),
        "and this is another one"
    );
    view.open("a.rs", MergeTexts::of(BASE, MINE, THEIRS), sides());
    assert!(view.put_back(&work));
    assert_eq!(view.result_text(), text);
    assert_eq!(view.panes.result().document().text(), text);
    assert!(view.undo() && view.undo());
    assert_eq!(
        (view.result_text().as_str(), view.unresolved_count()),
        (START, 2)
    );
    assert!(!view.can_undo());
}

#[test]
fn every_way_through_the_history_leads_back() {
    for seed in 0..60_u32 {
        let mut view = view();
        let blocks = view.blocks.clone();
        let mut random = seed.wrapping_mul(2_654_435_761) | 1;
        let mut next = |below: usize| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random as usize % below
        };
        for _ in 0..80 {
            match next(9) {
                0 => drop(view.undo()),
                1 => drop(view.redo()),
                2 => view.step_conflict(if next(2) == 0 { 1 } else { -1 }),
                3 => {
                    let choices = [
                        MergeChoice::Mine,
                        MergeChoice::Theirs,
                        MergeChoice::BothTheirsFirst,
                        MergeChoice::Unresolved,
                    ];
                    view.accept_selected(choices[next(4)]);
                }
                4 => {
                    let (line, column) = (next(12), next(4));
                    write(&mut view, |text| {
                        text.move_to(TextPosition::new(line, column), next(3) == 0)
                    });
                }
                5 => write(&mut view, TextDocument::backspace),
                6 => write(&mut view, TextDocument::new_line),
                _ => write(&mut view, |text| {
                    text.type_char(['a', 'b', 'é', '\u{1f389}'][next(4)])
                }),
            }
            assert_eq!(
                view.result_text(),
                view.panes.result().document().text(),
                "seed {seed}"
            );
        }
        let (text, unresolved) = (view.result_text(), view.unresolved_count());
        let mut steps = 0;
        while view.undo() {
            steps += 1;
        }
        assert!(
            view.blocks == blocks,
            "seed {seed}: {:?}",
            view.result_text()
        );
        assert!(!view.has_unsaved_changes());
        for _ in 0..steps {
            assert!(view.redo());
        }
        assert_eq!(
            (view.result_text(), view.unresolved_count()),
            (text, unresolved),
            "seed {seed}"
        );
    }
}

#[test]
fn the_caret_tells_equal_letters_apart() {
    assert_eq!(difference("a\n\nb", "a\n\n\nb", 2), (1..1, "\n"));
    assert_eq!(difference("a\n\nb", "a\n\n\nb", 3), (2..2, "\n"));
    assert_eq!(difference("aaa", "aa", 1), (1..2, ""));
    assert_eq!(difference("one two", "one 2", 5), (4..7, "2"));
    assert_eq!(difference("xéx", "xèx", 3), (1..3, "è"));
    assert_eq!(difference("same", "same", 2), (2..2, ""));
}

#[test]
fn each_text_has_its_conflicts_marked() {
    let mut view = view();
    let marked = |view: &Merge, pane: Pane| {
        let code = view.panes.code(pane);
        let lines = code.document().lines();
        code.line_highlights()
            .iter()
            .map(|mark| lines[mark.line..mark.line + mark.count].join(" "))
            .collect::<Vec<_>>()
    };
    assert_eq!(marked(&view, Pane::Current), ["mine", "new here"]);
    assert_eq!(marked(&view, Pane::Incoming), ["theirs too", "new there"]);
    assert_eq!(
        marked(&view, Pane::Result),
        ["mine", "new here"],
        "the own lines stand there for now"
    );
    assert_eq!(marked(&view, Pane::Base), ["d"]);
    assert!(view.accept_selected(MergeChoice::Theirs));
    assert_eq!(marked(&view, Pane::Result), ["theirs too", "new here"]);
    assert!(view.panes.result().language() == horizon_syntax::Language::Rust);
}

const BOUNDS: Rect = Rect::new(0.0, 0.0, 1500.0, 900.0);

/// The editor in a window.
struct Window {
    ui: Ui,
    id: WidgetId,
    input: InputState,
}

impl Window {
    fn new(view: Merge) -> Self {
        let mut ui = Ui::new();
        let id = ui.add(view);
        ui.style_mut(id).unwrap().size = BOUNDS.size();
        ui.set_focus(Some(id));
        let mut shown = Self {
            ui,
            id,
            input: InputState::default(),
        };
        shown.frame();
        shown.frame();
        shown
    }

    fn view(&mut self) -> &mut Merge {
        self.ui.get_mut(self.id).unwrap()
    }

    fn frame(&mut self) {
        self.ui.update(&self.input, BOUNDS, 0.016);
        self.input.end_frame();
        self.ui.draw(&mut horizon_graphics::Canvas::new(), 1.0);
    }

    fn look<R>(&mut self, look: impl FnOnce(&Over<'_>) -> R) -> R {
        look(&self.view().over(BOUNDS))
    }

    fn spots(&mut self) -> Vec<Spot> {
        self.look(|over| over.spots().into_iter().map(|(spot, _)| spot).collect())
    }

    fn said(&mut self) -> Vec<String> {
        self.look(|over| {
            (0..over.blocks.len())
                .filter(|&at| over.blocks[at].is_conflict())
                .map(|at| over.said(at))
                .collect()
        })
    }

    fn heads(&mut self) -> [String; 2] {
        self.look(|over| over.heads())
    }

    fn press(&mut self, spot: Spot) {
        let spots = self.look(|over| over.spots());
        let (_, place) = spots
            .iter()
            .find(|(there, _)| *there == spot)
            .unwrap_or_else(|| panic!("{spot:?} in {spots:?}"));
        for down in [true, false] {
            self.input
                .push(InputEvent::mouse(MouseButton::Left, down, place.center()));
            self.frame();
        }
    }

    fn key(&mut self, key: Key) {
        self.input.push(InputEvent::key(key, true));
        self.input.push(InputEvent::key(key, false));
        self.frame();
    }
}

#[test]
fn values_that_only_one_side_changed_are_merged_and_the_rest_is_asked_for() {
    const BEFORE: &str =
        "f(depth: 2, time: 2);\nbetween\nweather.change(clouds: 0.7, wind: 0.5, time: 6);\nend\n";
    const OWN: &str =
        "f(depth: 2, time: 3);\nbetween\nweather.change(clouds: 0.9, wind: 0.8, time: 6);\nend\n";
    const OTHER: &str =
        "f(depth: 3, time: 2);\nbetween\nweather.change(clouds: 0.4, wind: 0.5, time: 10);\nend\n";
    let mut shown = Window::new(opened(BEFORE, OWN, OTHER));
    let result = OWN.replace("depth: 2", "depth: 3");
    assert_eq!(shown.view().result_text(), result);
    assert_eq!(
        shown.view().standing(),
        MergeStanding {
            at: Some(1),
            needed: 1,
            all: 2,
            open: 1
        }
    );
    assert!(
        !shown.view().has_unsaved_changes(),
        "nobody has done anything yet"
    );
    assert_eq!(
        shown.heads(),
        [
            "Both sides changed weather.change in line 3",
            "1 resolved automatically  \u{b7}  1 unresolved"
        ]
    );
    // Somebody who doesn't see it hears the same.
    let tree = shown.ui.access_tree();
    let all = &tree[0];
    assert!(all.nameless().is_empty(), "{:?}", all.nameless());
    let text = all.find(Role::MultilineTextInput, "Result");
    let standing = &text.expect("the result").description;
    assert_eq!(standing, "1 resolved automatically  \u{b7}  1 unresolved");
    let card = all.find(Role::Group, "Both sides changed weather.change in line 3");
    let card = card.expect("the card");
    let count = |role| card.walk().filter(|node| node.role == role).count();
    assert_eq!((count(Role::Row), count(Role::Button)), (3, 3));
    assert_eq!(
        shown.said(),
        [
            "depth from gate, time from main",
            "unresolved, main is shown for now"
        ]
    );
    let take = |choice| Spot::Take(2, choice);
    let (mine, theirs, both) = (
        take(MergeChoice::Mine),
        take(MergeChoice::Theirs),
        take(MergeChoice::BothMineFirst),
    );
    assert_eq!(
        shown.spots(),
        [mine, theirs, both, mine, theirs],
        "three on the card, and one over each side"
    );

    // Escape puts the card away, and a side can still be taken above.
    shown.key(Key::Escape);
    assert_eq!(shown.spots(), [mine, theirs]);
    shown.press(theirs);
    assert_eq!(
        shown.view().result_text(),
        OTHER.replace("time: 2", "time: 3")
    );
    assert_eq!(shown.said()[1], "from gate");
    assert_eq!(
        shown.heads(),
        ["", "1 resolved automatically  \u{b7}  all resolved"]
    );
    assert_eq!(shown.spots(), [mine], "the other one can still be had");
    assert!(shown.view().undo());
    shown.frame();
    shown.press(mine);
    assert_eq!(
        (shown.view().result_text(), shown.view().unresolved_count()),
        (result, 0)
    );

    // What was merged by itself can be taken apart again.
    shown.view().step_conflict(1);
    shown.frame();
    assert_eq!(shown.view().standing().at, None);
    shown.press(Spot::Take(0, MergeChoice::Mine));
    assert_eq!(
        (
            shown.view().result_text().as_str(),
            shown.said()[0].as_str()
        ),
        (OWN, "from main")
    );
}

#[test]
fn a_line_that_one_side_took_out_has_a_row_to_press() {
    let mut shown = Window::new(opened("a\nb\nc\nd\n", "a\nc\nd\n", "a\nchanged\nc\nd\n"));
    assert_eq!(shown.said(), ["unresolved, main is empty here"]);
    assert_eq!(
        shown.heads()[0],
        "main removed lines that gate changed before line 2"
    );
    write(shown.view(), |text| {
        text.move_to(TextPosition::new(2, 0), false)
    });
    shown.frame();
    let look = Spot::Look(1);
    assert_eq!(
        shown.spots(),
        [
            Spot::Take(1, MergeChoice::Mine),
            Spot::Take(1, MergeChoice::Theirs),
            look
        ],
        "the caret is elsewhere"
    );
    shown.press(look);
    assert_eq!(
        shown.spots().len(),
        6,
        "the card is there again: {:?}",
        shown.spots()
    );
    shown.press(Spot::Take(1, MergeChoice::Mine));
    assert_eq!(shown.said(), ["removed, from main"]);
}

#[test]
fn a_file_without_lines_is_a_question() {
    let mut view = Merge::default();
    let question = MergeQuestion {
        title: "Both sides modified gate.png".to_owned(),
        says: "It has no lines that could be merged.".to_owned(),
        answers: ["Keep the File of main", "Keep the File of gate"].map(str::to_owned),
    };
    view.ask("gate.png", question.clone(), sides());
    assert!(!view.has_texts() && !view.accepts_text());
    let mut shown = Window::new(view);
    let question = Question::new(&question, BOUNDS);
    for side in [MergeSide::Theirs, MergeSide::Mine] {
        let at = question.button(side).center();
        for down in [true, false] {
            shown
                .input
                .push(InputEvent::mouse(MouseButton::Left, down, at));
            shown.frame();
        }
    }
    assert_eq!(
        std::mem::take(&mut shown.view().taken),
        [MergeSide::Theirs, MergeSide::Mine]
    );
    // The keyboard alone does it too.
    for key in [Key::Right, Key::Enter, Key::Left, Key::Space] {
        shown.key(key);
    }
    assert_eq!(shown.view().taken, [MergeSide::Theirs, MergeSide::Mine]);
}

#[test]
fn the_program_hears_when_somebody_saves() {
    let mut shown = Window::new(view());
    shown.view().accept_open(MergeChoice::Mine);
    let held = Modifiers {
        control: !crate::display::PRIMARY_IS_COMMAND,
        super_key: crate::display::PRIMARY_IS_COMMAND,
        ..Modifiers::default()
    };
    shown.input.push(InputEvent::Modifiers(held));
    shown.key(Key::S);
    assert_eq!(shown.view().saved, [START]);
}

/// "frommain" was written behind each conflict that was decided.
#[test]
fn the_words_about_a_conflict_have_their_spaces() {
    let said = vec![
        ("from ".to_owned(), over::Ink::Quiet),
        ("main".to_owned(), over::Ink::Mine),
    ];
    let wide = |text: &str| Font::ui().measure(text, crate::look::text::SIDE).x;
    let begins = over::begins(&said);
    assert_eq!(begins[0], 0.0);
    assert!(begins[1] > wide("from") + 2.0, "{begins:?}");
    // The dot between the counts stands in the middle of its room.
    let said = [("1 merged", ()), ("  \u{b7}  ", ()), ("1 unresolved", ())];
    let begins = over::begins(&said.map(|(text, ink)| (text.to_owned(), ink)));
    let dot = wide("1 merged  \u{b7}") - wide("\u{b7}");
    assert!(dot - wide("1 merged") > 4.0, "{begins:?}");
    assert!(begins[2] - dot - wide("\u{b7}") > 4.0, "{begins:?}");
}
