//! What stands around and over the texts of a merge: what each text is, what can be taken from a side, what became of every
//! conflict, and the card with the values of the one that is looked at.

use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_text::TextPosition;

use super::blocks::MergeBlock;
use super::panes::{Colors, MergePanes, Pane, below_title};
use super::values::{Value, Values};
use super::{MergeChoice, MergeQuestion, MergeRegion, MergeSide};
use crate::accessibility::{AccessNode, Role};
use crate::compare::{CompareSide, text_aloud};
use crate::look::{Face, State, Variant, corner, height, line, parts, space, text};
use crate::theme::Tone;
use crate::{Paint, Theme};

/// How far a plate reaches over the first line of its conflict.
const LIFTED: f32 = 20.0;
/// How far what is said about a conflict stands from the end of its line.
const APART: f32 = 26.0;
const CARD_WIDTH: f32 = 612.0;
/// The room for the names of the values, and for the name of a side on a button.
const NAMES: f32 = 110.0;
const SIDE: f32 = 180.0;
/// So many values have a row in the card, and so many names are listed behind a line.
const MOST_ROWS: usize = 8;
const MOST_NAMES: usize = 3;

/// Something that can be pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spot {
    /// Decide about a conflict.
    Take(usize, MergeChoice),
    /// Go to a conflict that has no line in the result.
    Look(usize),
    /// Take one side of a file whose lines can't be merged.
    Side(MergeSide),
}

impl Spot {
    pub(super) fn tip(self, sides: &[CompareSide; 3]) -> Option<String> {
        let [mine, theirs, _] = sides;
        match self {
            Self::Take(_, MergeChoice::Mine) => Some(format!(
                "Put what {} has here into the result (Alt+1)",
                mine.name
            )),
            Self::Take(_, MergeChoice::Theirs) => Some(format!(
                "Put what {} has here into the result (Alt+2)",
                theirs.name
            )),
            Self::Take(..) => Some(format!(
                "Both after each other, {} first (Alt+3). With Alt+4 {} comes first",
                mine.name, theirs.name
            )),
            Self::Look(_) => Some("Go to this conflict".to_owned()),
            Self::Side(_) => None,
        }
    }
}

/// The ink of a piece of what is said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Ink {
    Quiet,
    Mine,
    Theirs,
}

pub(super) type Said = Vec<(String, Ink)>;

/// The button over a conflict in the text of a side.
struct Plate {
    at: usize,
    side: MergeSide,
    area: Rect,
    button: Rect,
}

/// What there is to know about the open conflict that the caret is in, with what can be done about it.
struct Card {
    area: Rect,
    rows: Vec<Rect>,
    /// How many values have no row.
    more: usize,
    foot: Rect,
    buttons: [(MergeChoice, String, Rect); 3],
}

pub(super) struct Over<'a> {
    pub panes: &'a MergePanes,
    pub blocks: &'a [MergeBlock],
    pub sides: &'a [CompareSide; 3],
    pub rooms: Vec<(Pane, Rect)>,
    pub selected: usize,
    /// The conflict that the card is about.
    pub card: Option<usize>,
    /// The conflict that the pointer is at.
    pub near: Option<usize>,
    /// How high a row of the card is.
    pub row: f32,
}

const fn choice_of(side: MergeSide) -> MergeChoice {
    match side {
        MergeSide::Mine => MergeChoice::Mine,
        MergeSide::Theirs => MergeChoice::Theirs,
    }
}

impl Over<'_> {
    /// The room of a text, without its title.
    fn view(&self, pane: Pane) -> Option<Rect> {
        self.rooms
            .iter()
            .find(|(at, _)| *at == pane)
            .map(|(_, room)| below_title(*room))
    }

    fn sides_shown(&self) -> impl Iterator<Item = (Pane, MergeSide, Rect)> {
        let sides = [
            (Pane::Current, MergeSide::Mine),
            (Pane::Incoming, MergeSide::Theirs),
        ];
        sides
            .into_iter()
            .filter_map(|(pane, side)| Some((pane, side, self.view(pane)?)))
    }

    /// The conflict whose lines `point` is beside in the text of a side.
    pub(super) fn conflict_at(&self, point: Vec2) -> Option<usize> {
        // On the way to its button, which reaches over the lines before it, it stays the same.
        if let Some(at) = self.near.filter(|near| {
            self.plates()
                .iter()
                .any(|plate| plate.at == *near && plate.area.contains(point))
        }) {
            return Some(at);
        }
        let (pane, _, view) = self
            .sides_shown()
            .find(|(_, _, view)| view.contains(point))?;
        let mut shown = self
            .panes
            .shown(pane)
            .filter(|&at| self.blocks[at].is_conflict());
        shown.find(|&at| {
            self.panes
                .place(pane, at, view)
                .is_some_and(|rows| rows.contains(point))
        })
    }

    /// The buttons over the conflicts that are open, and over those that are looked at.
    fn plates(&self) -> Vec<Plate> {
        let wide = parts::button_width(&Font::ui(), Face::text(TAKE), Variant::Ghost);
        let size = Vec2::new(
            wide + 2.0 * space::TIGHT,
            height::BUTTON + 2.0 * space::TIGHT,
        );
        let of_side = |(pane, side, view): (Pane, MergeSide, Rect)| {
            let shown = self.panes.shown(pane).filter(move |&at| {
                let block = &self.blocks[at];
                let is_looked_at = at == self.selected || self.near == Some(at);
                block.is_conflict()
                    && (block.is_open() || is_looked_at)
                    && block.choice != choice_of(side)
            });
            shown.filter_map(move |at| {
                let rows = self.panes.place(pane, at, view)?;
                // A conflict that goes out of view at the top takes its button along.
                let y = (rows.y - LIFTED)
                    .max(view.y + space::TIGHT)
                    .min(rows.bottom() - space::TIGHT)
                    .round();
                let area = Rect::new(
                    (view.right() - space::APART - size.x).max(view.x),
                    y,
                    size.x,
                    size.y,
                );
                let button = Rect::new(
                    area.x + space::TIGHT,
                    y + space::TIGHT,
                    wide,
                    height::BUTTON,
                );
                Some(Plate {
                    at,
                    side,
                    area,
                    button,
                })
            })
        };
        self.sides_shown().flat_map(of_side).collect()
    }

    fn card(&self) -> Option<Card> {
        let at = self
            .card
            .filter(|&at| self.blocks.get(at).is_some_and(MergeBlock::is_open))?;
        let view = self.view(Pane::Result)?;
        let lines = self.panes.place(Pane::Result, at, view)?;
        let row = self.row;
        let values = self.blocks[at]
            .values
            .as_ref()
            .map_or(0, |values| values.list.len());
        let shown = values.min(MOST_ROWS);
        // One row of names for the columns, and one that says how many values are left out.
        let count = if values == 0 {
            0
        } else {
            1 + shown + usize::from(values > shown)
        };
        let foot = height::BAR;
        let body = if count == 0 {
            0.0
        } else {
            count as f32 * row + space::INNER
        };
        let high = height::HEAD + body + foot;
        let wide = CARD_WIDTH.min(view.width - 2.0 * space::EDGE).max(0.0);

        let above = lines.y - space::GAP - high;
        let below = lines.bottom() + space::GAP;
        let y = if above >= view.y + space::TIGHT {
            above
        } else if below + high <= view.bottom() - space::TIGHT {
            below
        } else {
            (view.bottom() - space::TIGHT - high)
                .min(below)
                .max(view.y + space::TIGHT)
        };
        let x = (view.right() - 2.0 * space::APART - wide).max(view.x + space::EDGE);
        let area = Rect::new(x.round(), y.round(), wide, high);
        let rows = (0..count).map(|at| {
            Rect::new(
                area.x + space::EDGE,
                area.y + height::HEAD + at as f32 * row,
                wide - 2.0 * space::EDGE,
                row,
            )
        });
        let foot = Rect::new(area.x, area.bottom() - foot, wide, foot);

        let font = Font::ui();
        // On a narrow card the names give way, and not the buttons.
        let most = SIDE
            .min((wide - 2.0 * space::GAP) / 3.0 - 2.0 * space::EDGE - space::APART)
            .max(0.0);
        let take = |side: &CompareSide| {
            format!("Take {}", parts::fit(&font, &side.name, text::NAME, most))
        };
        let mut x = foot.x + space::GAP;
        let mut button = |choice: MergeChoice, said: String| {
            let wide = parts::button_width(&font, Face::text(&said), Variant::Secondary);
            let place = Rect::new(
                x,
                foot.y + (foot.height - height::BUTTON) * 0.5,
                wide,
                height::BUTTON,
            );
            x += wide + space::NEAR;
            (choice, said, place)
        };
        let buttons = [
            button(MergeChoice::Mine, take(&self.sides[0])),
            button(MergeChoice::Theirs, take(&self.sides[1])),
            button(MergeChoice::BothMineFirst, "Both".to_owned()),
        ];
        Some(Card {
            area,
            rows: rows.collect(),
            more: values - shown,
            foot,
            buttons,
        })
    }

    /// Everything that can be pressed now, with its place.
    pub(super) fn spots(&self) -> Vec<(Spot, Rect)> {
        let card = self.card().zip(self.card);
        let card = card.iter().flat_map(|(card, at)| {
            card.buttons
                .iter()
                .map(|(choice, _, place)| (Spot::Take(*at, *choice), *place))
        });
        let plates = self.plates();
        let plates = plates
            .iter()
            .map(|plate| (Spot::Take(plate.at, choice_of(plate.side)), plate.button));
        let view = self.view(Pane::Result).unwrap_or_default();
        let rows = self.panes.shown(Pane::Result).filter(|&at| {
            self.blocks[at].is_conflict() && self.panes.lines(Pane::Result, at).is_empty()
        });
        let rows =
            rows.filter_map(|at| Some((Spot::Look(at), self.panes.place(Pane::Result, at, view)?)));
        card.chain(plates).chain(rows).collect()
    }

    /// What is said behind the first line of a conflict.
    pub(super) fn said(&self, at: usize) -> String {
        self.note(&self.blocks[at])
            .into_iter()
            .map(|(said, _)| said)
            .collect()
    }

    /// The first row of the card, and how far the merge is as the title of the result says it.
    pub(super) fn heads(&self) -> [String; 2] {
        let card = self
            .card()
            .zip(self.card)
            .map(|(_, at)| self.head_of_card(at))
            .unwrap_or_default();
        let standing = self.standing();
        [
            card.into_iter().map(|(said, _)| said).collect(),
            standing.into_iter().map(|(said, _)| said).collect(),
        ]
    }

    /// What is at `point`: something that can be pressed, or `Some(None)` on the ground of a plate or the card.
    pub(super) fn at(&self, point: Vec2) -> Option<Option<Spot>> {
        if let Some((card, at)) = self
            .card()
            .zip(self.card)
            .filter(|(card, _)| card.area.contains(point))
        {
            let pressed = card
                .buttons
                .iter()
                .find(|(_, _, place)| place.contains(point));
            return Some(pressed.map(|(choice, ..)| Spot::Take(at, *choice)));
        }
        if let Some(plate) = self
            .plates()
            .iter()
            .rev()
            .find(|plate| plate.area.contains(point))
        {
            return Some(
                plate
                    .button
                    .contains(point)
                    .then_some(Spot::Take(plate.at, choice_of(plate.side))),
            );
        }
        let view = self
            .view(Pane::Result)
            .filter(|view| view.contains(point))?;
        let without_line = |at: &usize| {
            self.blocks[*at].is_conflict() && self.panes.lines(Pane::Result, *at).is_empty()
        };
        let mut shown = self.panes.shown(Pane::Result).filter(without_line);
        let at = shown.find(|&at| {
            self.panes
                .place(Pane::Result, at, view)
                .is_some_and(|row| row.contains(point))
        })?;
        Some(Some(Spot::Look(at)))
    }

    /// Paints everything that isn't code. `over` is what the pointer is at.
    pub(super) fn paint(&self, ctx: &mut Paint<'_>, over: Option<Spot>) {
        for &(pane, room) in &self.rooms {
            self.paint_title(
                ctx,
                pane,
                Rect::new(room.x, room.y, room.width, height::BUTTON),
            );
            self.paint_empty(ctx, pane, below_title(room));
        }
        if let Some(view) = self.view(Pane::Result) {
            self.paint_notes(ctx, view);
        }
        let font = Font::ui();
        let state = |spot: Spot| State::over(over == Some(spot));
        let plates = self.plates();
        for (_, side, view) in self.sides_shown() {
            ctx.canvas.clipped(view, |canvas| {
                for plate in plates.iter().filter(|plate| plate.side == side) {
                    parts::plate(canvas, ctx.theme, plate.area);
                    let state = state(Spot::Take(plate.at, choice_of(side)));
                    parts::button(
                        canvas,
                        &font,
                        ctx.theme,
                        plate.button,
                        Face::text(TAKE),
                        Variant::Ghost,
                        state,
                    );
                }
            });
        }
        if let Some((card, at)) = self.card().zip(self.card) {
            self.paint_card(ctx, &card, at, &state);
        }
    }

    /// What a text is called, and what it is.
    fn title(&self, pane: Pane) -> (&str, &str) {
        let [mine, theirs, before] = self.sides;
        match pane {
            Pane::Current => (&mine.name, &mine.says),
            Pane::Incoming => (&theirs.name, &theirs.says),
            Pane::Base => (&before.name, &before.says),
            Pane::Result => ("Result", "you can type in here"),
        }
    }

    /// The texts with what can be done about their conflicts, and the card of the one that is looked at.
    pub(super) fn aloud(&self) -> Vec<AccessNode> {
        let [head, standing] = self.heads();
        let texts = self.rooms.iter().map(|&(pane, room)| {
            let (name, says) = self.title(pane);
            let node = text_aloud(self.panes.code(pane), name, says, below_title(room));
            match pane {
                Pane::Result => node.describing(&*standing),
                _ => node,
            }
        });
        let button = |spot: Spot, place: Rect| {
            let does = spot.tip(self.sides).unwrap_or_default();
            match spot {
                // What became of it says which one it is.
                Spot::Look(at) => {
                    AccessNode::new(Role::Button, self.said(at), place).describing(does)
                }
                _ => AccessNode::new(Role::Button, does, place),
            }
        };
        let spots = self.spots().into_iter();
        let is_of_card = |spot: &Spot| matches!(spot, Spot::Take(at, _) if self.card == Some(*at));
        let (own, others): (Vec<_>, Vec<_>) = spots.partition(|(spot, _)| is_of_card(spot));
        let card = self.card().zip(self.card).map(|(card, at)| {
            let values = self.blocks[at].values.as_ref();
            let values = values.map_or(&[][..], |values| &values.list);
            let [mine, theirs, before] = self.sides;
            let rows = card.rows.iter().skip(1).zip(values).map(|(&row, value)| {
                let says = format!(
                    "{} {}, {} {}, {} {}",
                    before.name, value.before, mine.name, value.mine, theirs.name, value.theirs
                );
                AccessNode::new(Role::Row, &*value.name, row).with_value(says)
            });
            AccessNode::new(Role::Group, &*head, card.area)
                .with_children(rows)
                .with_children(own.iter().map(|&(spot, place)| button(spot, place)))
        });
        let others = others.iter().map(|&(spot, place)| button(spot, place));
        texts.chain(card).chain(others).collect()
    }

    fn paint_title(&self, ctx: &mut Paint<'_>, pane: Pane, row: Rect) {
        let theme = ctx.theme;
        let (font, bold) = (Font::ui(), parts::bold());
        ctx.canvas.fill_rect(row, theme.background);
        parts::rule(
            ctx.canvas,
            theme,
            row.x,
            row.bottom() - line::THIN,
            row.width,
        );
        let (name, says) = self.title(pane);
        let mut room = Rect::new(
            row.x + space::EDGE,
            row.y,
            (row.width - 2.0 * space::EDGE).max(0.0),
            row.height,
        );
        if pane == Pane::Result {
            // How far the merge is matters more than what is said beside the name.
            let standing = self.standing();
            let begins = begins(&standing);
            let last = standing.last().zip(begins.last());
            let wide = last.map_or(0.0, |((said, _), at)| {
                at + font.measure(said, text::SIDE).x
            });
            let from = (room.right() - wide).max(room.x);
            for ((said, tone), at) in standing.iter().zip(begins) {
                let place = Rect::new(from + at, room.y, (wide - at).max(0.0), room.height);
                let ink = theme.ink_of(*tone);
                parts::word(ctx.canvas, &font, place, said, text::SIDE, ink);
            }
            room.width = (from - space::EDGE - room.x).max(0.0);
        }
        let end = parts::word(ctx.canvas, &bold, room, name, text::SIDE, theme.ink());
        let rest = Rect::new(
            end + space::GAP,
            room.y,
            (room.right() - end - space::GAP).max(0.0),
            room.height,
        );
        parts::word(ctx.canvas, &font, rest, says, text::SIDE, theme.quiet());
    }

    /// How far the merge of the file is, for the right end of the result's title.
    fn standing(&self) -> Vec<(String, Tone)> {
        let count = |is_one: &dyn Fn(&MergeBlock) -> bool| {
            self.blocks
                .iter()
                .filter(|block| block.is_conflict() && is_one(block))
                .count()
        };
        let by_itself = count(&MergeBlock::is_by_itself);
        let open = count(&MergeBlock::is_open);
        let all = count(&|_| true);
        let mut said = Vec::new();
        if by_itself > 0 {
            said.push((format!("{by_itself} merged by itself"), Tone::Success));
        }
        match open {
            0 if all == 0 => said.push(("No conflicts".to_owned(), Tone::Neutral)),
            0 if by_itself < all => said.push(("all decided".to_owned(), Tone::Success)),
            0 => {}
            1 => said.push(("1 needs you".to_owned(), Tone::Warning)),
            _ => said.push((format!("{open} need you"), Tone::Warning)),
        }
        if said.len() == 2 {
            said.insert(1, ("  \u{b7}  ".to_owned(), Tone::Neutral));
        }
        said
    }

    /// The rows of conflicts that have no line in a text.
    fn paint_empty(&self, ctx: &mut Paint<'_>, pane: Pane, view: Rect) {
        let (theme, colors) = (ctx.theme, self.panes.colors());
        for at in self.panes.shown(pane) {
            let block = &self.blocks[at];
            if !block.is_conflict() || !self.panes.lines(pane, at).is_empty() {
                continue;
            }
            let Some(row) = self.panes.place(pane, at, view) else {
                continue;
            };
            parts::stripes(ctx.canvas, theme, row, view);
            let color = colors.of_text(pane, !block.is_open());
            let x = self
                .panes
                .code(pane)
                .text_left()
                .unwrap_or(view.x + space::EDGE);
            let room = Rect::new(x, row.y, (view.right() - x).max(0.0), row.height);
            ctx.canvas.clipped(view, |canvas| {
                // A line at the left says whose place this is, as the color of the lines does elsewhere.
                canvas.fill_rect(Rect::new(row.x, row.y, line::MARK, row.height), color);
                if pane == Pane::Result {
                    write(canvas, theme, colors, room, &self.note(block));
                } else {
                    parts::word(
                        canvas,
                        &Font::ui(),
                        room,
                        "nothing here",
                        text::SIDE,
                        theme.quiet(),
                    );
                }
            });
        }
    }

    /// What became of every conflict, behind its first line in the result.
    fn paint_notes(&self, ctx: &mut Paint<'_>, view: Rect) {
        let code = self.panes.code(Pane::Result);
        for at in self.panes.shown(Pane::Result) {
            let block = &self.blocks[at];
            let lines = self.panes.lines(Pane::Result, at);
            if !block.is_conflict() || lines.is_empty() {
                continue;
            }
            let end = TextPosition::new(lines.start, code.document().line_at(lines.start).len());
            let Some(place) = code.place_of(end) else {
                continue;
            };
            let x = place.x + APART;
            let room = Rect::new(
                x,
                place.y,
                (view.right() - space::EDGE - x).max(0.0),
                place.height,
            );
            ctx.canvas.clipped(view, |canvas| {
                write(
                    canvas,
                    ctx.theme,
                    self.panes.colors(),
                    room,
                    &self.note(block),
                )
            });
        }
    }

    /// What became of a conflict.
    fn note(&self, block: &MergeBlock) -> Said {
        let mine = || (self.sides[0].name.clone(), Ink::Mine);
        let theirs = || (self.sides[1].name.clone(), Ink::Theirs);
        let quiet = |said: &str| (said.to_owned(), Ink::Quiet);
        let is_empty = block.text.is_empty();
        let from = if is_empty {
            "taken out, as in "
        } else {
            "from "
        };
        match block.choice {
            MergeChoice::Unresolved => {
                let stands = if is_empty {
                    "has nothing here"
                } else {
                    "stands here for now"
                };
                vec![quiet(&format!(
                    "not decided yet, {} {stands}",
                    self.sides[0].name
                ))]
            }
            MergeChoice::Mine => vec![quiet(from), mine()],
            MergeChoice::Theirs => vec![quiet(from), theirs()],
            MergeChoice::BothMineFirst => vec![quiet("both, "), mine(), quiet(" first")],
            MergeChoice::BothTheirsFirst => vec![quiet("both, "), theirs(), quiet(" first")],
            MergeChoice::Custom if is_empty => vec![quiet("taken out by you")],
            MergeChoice::Custom => vec![quiet("changed by you")],
            MergeChoice::ByValue => {
                let list = block.values.as_ref().map_or(&[][..], |values| &values.list);
                self.note_of_values(list)
            }
        }
    }

    /// Which values came from which side, such as `depth from slower-gate, time from main`.
    fn note_of_values(&self, list: &[Value]) -> Said {
        let is_from = |value: &Value| {
            [MergeSide::Mine, MergeSide::Theirs].map(|side| value.is_changed_by(side))
        };
        let mut groups: Vec<([bool; 2], Vec<&str>)> = Vec::new();
        for value in list {
            let from = is_from(value);
            match groups.iter_mut().find(|(known, _)| *known == from) {
                Some((_, names)) => names.push(&value.name),
                None => groups.push((from, vec![&value.name])),
            }
        }
        let mut said = Said::new();
        for (at, (from, names)) in groups.iter().enumerate() {
            let names = if list.len() > MOST_NAMES {
                count_of_values(names.len())
            } else {
                listed(names)
            };
            let comma = if at > 0 { ", " } else { "" };
            let [mine, theirs] = self.sides_named();
            match from {
                [true, true] => said.push((format!("{comma}{names} the same in both"), Ink::Quiet)),
                [true, false] => said.extend([(format!("{comma}{names} from "), Ink::Quiet), mine]),
                _ => said.extend([(format!("{comma}{names} from "), Ink::Quiet), theirs]),
            }
        }
        said
    }

    fn sides_named(&self) -> [(String, Ink); 2] {
        [
            (self.sides[0].name.clone(), Ink::Mine),
            (self.sides[1].name.clone(), Ink::Theirs),
        ]
    }

    fn paint_card(
        &self,
        ctx: &mut Paint<'_>,
        card: &Card,
        at: usize,
        state: &dyn Fn(Spot) -> State,
    ) {
        let (theme, colors) = (ctx.theme, self.panes.colors());
        let (font, bold) = (Font::ui(), parts::bold());
        // Names and values are those of the code, so they are in its letters.
        let code = ctx.font;
        let canvas = &mut *ctx.canvas;
        let area = card.area;
        parts::popup(canvas, theme, area);

        let mut room = Rect::new(
            area.x + space::EDGE,
            area.y + line::MARK,
            (area.width - 2.0 * space::EDGE).max(0.0),
            height::HEAD,
        );
        for (said, is_code) in self.head_of_card(at) {
            let end = parts::word(
                canvas,
                if is_code { code } else { &bold },
                room,
                &said,
                text::NAME,
                theme.ink(),
            );
            room = Rect::new(end, room.y, (room.right() - end).max(0.0), room.height);
        }

        let values = self.blocks[at]
            .values
            .as_ref()
            .map_or(&[][..], |values| &values.list);
        let [mine, theirs, before] = self.sides;
        for (nth, row) in card.rows.iter().enumerate() {
            let names = NAMES.min(row.width * 0.25);
            let wide = (row.width - names) / 3.0;
            let column = |nth: usize| {
                Rect::new(
                    row.x + names + nth as f32 * wide,
                    row.y,
                    (wide - space::GAP).max(0.0),
                    row.height,
                )
            };
            if nth == 0 {
                let heads = [
                    (before.name.to_lowercase(), theme.quiet()),
                    (mine.name.clone(), colors.mine),
                    (theirs.name.clone(), colors.theirs),
                ];
                for (nth, (said, ink)) in heads.iter().enumerate() {
                    parts::word(canvas, &font, column(nth), said, text::SIDE, *ink);
                }
                continue;
            }
            let Some(value) = values.get(nth - 1).filter(|_| nth <= MOST_ROWS) else {
                parts::word(
                    canvas,
                    &font,
                    *row,
                    &format!("and {} more", count_of_values(card.more)),
                    text::SIDE,
                    theme.quiet(),
                );
                continue;
            };
            let name = Rect::new(row.x, row.y, (names - space::GAP).max(0.0), row.height);
            parts::word(canvas, &font, name, &value.name, text::SIDE, theme.ink());
            // What a side changed is bright, what it left as it was is quiet.
            let ink = |is_changed: bool| {
                if is_changed {
                    theme.ink()
                } else {
                    theme.quiet()
                }
            };
            let said = [
                (&value.before, theme.quiet()),
                (&value.mine, ink(value.is_changed_by(MergeSide::Mine))),
                (&value.theirs, ink(value.is_changed_by(MergeSide::Theirs))),
            ];
            for (nth, (said, ink)) in said.into_iter().enumerate() {
                parts::word(canvas, code, column(nth), said, text::SIDE, ink);
            }
        }

        parts::rule(canvas, theme, area.x, card.foot.y, area.width);
        let mut end = card.foot.x;
        for (choice, said, place) in &card.buttons {
            let face = match choice {
                MergeChoice::Mine => Face::text(said).with_ink(colors.mine),
                MergeChoice::Theirs => Face::text(said).with_ink(colors.theirs),
                _ => Face::text(said),
            };
            parts::button(
                canvas,
                &font,
                theme,
                *place,
                face,
                Variant::Secondary,
                state(Spot::Take(at, *choice)),
            );
            end = place.right();
        }
        let hint = "or change the line yourself";
        let rest = Rect::new(
            end + space::GAP,
            card.foot.y,
            (area.right() - space::EDGE - end - space::GAP).max(0.0),
            card.foot.height,
        );
        if font.measure(hint, text::SIDE).x <= rest.width {
            parts::word_at_end(canvas, &font, rest, hint, text::SIDE, theme.quiet());
        }
    }

    /// What the card is about, in pieces. Those that are code say so.
    fn head_of_card(&self, at: usize) -> Vec<(String, bool)> {
        let block = &self.blocks[at];
        let MergeRegion::Conflict {
            base_lines,
            mine_lines,
            theirs_lines,
            ..
        } = &block.region
        else {
            return Vec::new();
        };
        let lines = self.panes.lines(Pane::Result, at);
        let place = match lines.len() {
            0 | 1 => format!("line {}", lines.start + 1),
            _ => format!("lines {} to {}", lines.start + 1, lines.end),
        };
        let (mine, theirs) = (&self.sides[0].name, &self.sides[1].name);
        let words = |said: String| (said, false);
        if mine_lines.is_empty() {
            return vec![words(format!(
                "{mine} took out what {theirs} changed before {place}"
            ))];
        }
        if theirs_lines.is_empty() {
            return vec![words(format!(
                "{theirs} took out what {mine} changed in {place}"
            ))];
        }
        if base_lines.as_ref().is_some_and(Vec::is_empty) {
            return vec![words(format!("Both sides wrote something new in {place}"))];
        }
        match block.values.as_ref() {
            Some(Values {
                given_to: Some(name),
                ..
            }) => {
                vec![
                    words("Both sides changed ".to_owned()),
                    (name.clone(), true),
                    words(format!(" in {place}")),
                ]
            }
            _ => vec![words(format!("Both sides changed {place}"))],
        }
    }
}

const TAKE: &str = "Take this one";

fn count_of_values(count: usize) -> String {
    match count {
        1 => "1 value".to_owned(),
        _ => format!("{count} values"),
    }
}

/// `a`, `a and b`, or `a, b and c`.
fn listed(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Where each piece of a line begins. It is measured with what stands before it, since a space at the end of a text has no
/// width.
pub(super) fn begins<T>(said: &[(String, T)]) -> Vec<f32> {
    let font = Font::ui();
    let wide = |piece: &str| font.measure(piece.trim_end(), text::SIDE).x;
    let mut line = String::new();
    said.iter()
        .map(|(piece, _)| {
            line.push_str(piece);
            wide(&line) - wide(piece)
        })
        .collect()
}

/// Writes pieces of different inks one after the other.
fn write(
    canvas: &mut horizon_graphics::Canvas,
    theme: &Theme,
    colors: &Colors,
    room: Rect,
    said: &Said,
) {
    let font = Font::ui();
    for ((said, ink), begins) in said.iter().zip(begins(said)) {
        let ink = match ink {
            Ink::Quiet => theme.quiet(),
            Ink::Mine => colors.mine,
            Ink::Theirs => colors.theirs,
        };
        let left = (room.width - begins).max(0.0);
        let place = Rect::new(room.x + begins, room.y, left, room.height);
        parts::word(canvas, &font, place, said, text::SIDE, ink);
    }
}

/// A question in place of the texts, with an answer for each side.
pub(super) struct Question<'a> {
    asks: &'a MergeQuestion,
    buttons: [(MergeSide, Rect); 2],
    top: f32,
}

impl<'a> Question<'a> {
    pub(super) fn new(asks: &'a MergeQuestion, bounds: Rect) -> Self {
        let font = Font::ui();
        let [first, second] = asks
            .answers
            .each_ref()
            .map(|said| parts::button_width(&font, Face::text(said), Variant::Secondary));
        let high = height::HEAD + height::CHIP + space::EDGE + height::BUTTON;
        let top = (bounds.y + (bounds.height - high) * 0.4)
            .max(bounds.y)
            .round();
        let x = bounds.center().x - (first + space::INNER + second) * 0.5;
        let x = x.max(bounds.x + space::EDGE).round();
        let y = top + height::HEAD + height::CHIP + space::EDGE;
        let button = |x: f32, wide: f32| Rect::new(x, y, wide, height::BUTTON);
        let buttons = [
            (MergeSide::Mine, button(x, first)),
            (MergeSide::Theirs, button(x + first + space::INNER, second)),
        ];
        Self { asks, buttons, top }
    }

    pub(super) fn aloud(&self, bounds: Rect) -> AccessNode {
        let answers = self.buttons.iter().zip(&self.asks.answers);
        let answers =
            answers.map(|((_, place), said)| AccessNode::new(Role::Button, &**said, *place));
        AccessNode::new(Role::Group, &*self.asks.title, bounds)
            .describing(&*self.asks.says)
            .with_children(answers)
    }

    pub(super) fn at(&self, point: Vec2) -> Option<Spot> {
        let mut buttons = self.buttons.iter();
        let (side, _) = buttons.find(|(_, place)| place.contains(point))?;
        Some(Spot::Side(*side))
    }

    #[cfg(test)]
    pub(super) fn button(&self, side: MergeSide) -> Rect {
        self.buttons[usize::from(side == MergeSide::Theirs)].1
    }

    /// Neither of the two is the usual answer, so the buttons are alike. `chosen` is the one that Enter presses.
    pub(super) fn paint(&self, ctx: &mut Paint<'_>, over: Option<Spot>, chosen: Option<MergeSide>) {
        let (theme, bounds) = (ctx.theme, ctx.bounds);
        let font = Font::ui();
        ctx.canvas.fill_rect(bounds, theme.background);
        let wide = (bounds.width - 2.0 * space::EDGE).max(0.0);
        let row = |y: f32, high: f32| Rect::new(bounds.x + space::EDGE, y, wide, high);
        let title = row(self.top, height::HEAD);
        parts::word_in_middle(
            ctx.canvas,
            &parts::bold(),
            title,
            &self.asks.title,
            text::HEAD,
            theme.ink(),
        );
        let says = row(self.top + height::HEAD, height::CHIP);
        parts::word_in_middle(
            ctx.canvas,
            &font,
            says,
            &self.asks.says,
            text::NAME,
            theme.quiet(),
        );
        for ((side, place), said) in self.buttons.iter().zip(&self.asks.answers) {
            let state = State::over(over == Some(Spot::Side(*side)));
            parts::button(
                ctx.canvas,
                &font,
                theme,
                *place,
                Face::text(said),
                Variant::Secondary,
                state,
            );
            if chosen == Some(*side) {
                parts::ring(ctx.canvas, theme, *place, theme.radius(corner::BUTTON));
            }
        }
    }
}
