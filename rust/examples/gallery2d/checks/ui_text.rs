//! Checks/UITextCheck.cs. Drive real link events through the compositor.
use crate::{
    GalleryScene,
    harness::Script,
    ui_check::{CheckState, UiCheckScene},
};
use horizon::{
    graphics::{WrapArea, WrapShape},
    layout::Style,
    prelude::*,
    ui::{
        Action, Widget, WidgetId,
        compositor::{ModuleId, UiCompositor},
        controls::Label,
        display::{codicon_char, codicon_entries, icon_glyph},
        panels::Panel,
        rich_text::{RichText, TextRun},
    },
};

use crate::report::CheckLog;
use horizon::graphics::Canvas;
use horizon::{
    input::Modifiers,
    text::{TextEdit, TextPosition as Pos},
    ui::{
        editor::{CodeEditor, ModalDialect, ModalMode},
        editor_services::CompletionItem,
    },
};
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[path = "text_geometry.rs"]
mod geometry;
// The UI script works in a fixed 1600x900 design space. Canvas::append
// copies already transformed geometry, so record it at the live viewport
// scale before releasing the temporary compositor, just as the readback
// below maps the same design rectangles into physical capture pixels.
struct AtlasProbe {
    canvas: Canvas,
    held: (Font, Font, Vec2),
}

impl AtlasProbe {
    fn new(viewport: Rect) -> Self {
        let mut canvas = Canvas::new();
        let scale = vec2(viewport.width / 1600., viewport.height / 900.);
        let mut temporary = UiCompositor::new();
        temporary.set_font(Font::mono());
        let id = temporary.create_named("font lifetime");
        let ui = &mut temporary.module_mut(id).unwrap().ui;
        ui.font = Font::icons();
        let icons = ui.font.clone();
        let mono = temporary.font().clone();
        let extent = mono.measure("Shared", 61.);
        canvas.transformed(glam::Affine2::from_scale(scale), |atlas| {
            // Hold clones after the first module and compositor release their faces.
            atlas.fill_rect(Rect::new(40., 760., 800., 110.), Color::BLACK);
            let draw_pair = |canvas: &mut Canvas, mono: &Font, icons: &Font, x: f32| {
                canvas.text(mono, "Shared", vec2(x, 778.), 61., Color::WHITE);
                if let Some(icon) = codicon_char("save") {
                    canvas.text(
                        icons,
                        &icon.to_string(),
                        vec2(x + 270., 778.),
                        61.,
                        Color::WHITE,
                    );
                }
            };
            draw_pair(atlas, &mono, &icons, 50.);
            drop(temporary);
            draw_pair(atlas, &Font::mono(), &Font::icons(), 450.);
        });
        Self {
            canvas,
            held: (mono, icons, extent),
        }
    }
    fn fonts_survived(&self) -> bool {
        let (mono, icons, extent) = &self.held;
        mono.id() == Font::mono().id()
            && icons.id() == Font::icons().id()
            && extent.min_element() > 0.
            && mono.measure("Shared", 61.) == *extent
            && Font::mono().measure("Shared", 61.) == *extent
            && codicon_char("save").is_some_and(|c| {
                icons.has_glyph(c)
                    && Font::icons().has_glyph(c)
                    && icons.measure(&c.to_string(), 61.).min_element() > 0.
            })
    }
}

struct Text {
    geometry: geometry::Probe,
    atlas: Option<AtlasProbe>,
    atlas_rx: Option<Receiver<Result<horizon::Capture, horizon::CaptureError>>>,
    atlas_age: f32,
    atlas_drawn: bool,
    atlas_ok: Option<bool>,
    editor: WidgetId,
    wrapped: Option<(WidgetId, WidgetId)>,
    flat: Option<f32>,
    accepted: bool,
    stale: bool,
    compositor: UiCompositor,
    module: ModuleId,
    styled: WidgetId,
    doc: WidgetId,
    clicks: Vec<String>,
}
impl Text {
    fn add_wrap_fixture(&mut self) {
        let ui = &mut self.compositor.module_mut(self.module).unwrap().ui;
        let corner = ui.add(Panel::new());
        let obstacle = ui.add_child(corner, Panel::new());
        let mut text = Label::new("words that go round a box in their way, ".repeat(6));
        text.wrap = true;
        let label = ui.add_child(corner, text);
        for (id, at, size) in [
            (corner, vec2(1160., 610.), vec2(400., 250.)),
            (obstacle, vec2(250., 0.), vec2(150., 110.)),
            (label, Vec2::ZERO, vec2(400., 250.)),
        ] {
            ui.set_style(
                id,
                Style {
                    anchor: Origin::TopLeft,
                    pivot: Some(Origin::TopLeft),
                    position: at,
                    size,
                    ..Default::default()
                },
            );
        }
        self.wrapped = Some((label, obstacle));
    }
    fn wrap_height(&self) -> Option<f32> {
        let (label, _) = self.wrapped?;
        let ui = &self.compositor.module(self.module)?.ui;
        let bounds = ui.bounds(label)?;
        Some(
            ui.get::<Label>(label)?
                .measure(&Font::ui(), bounds.size())
                .y,
        )
    }
    fn wrap_obstacle(&mut self, enabled: bool) {
        let Some((id, obstacle)) = self.wrapped else {
            return;
        };
        let ui = &mut self.compositor.module_mut(self.module).unwrap().ui;
        let targets = if enabled { vec![obstacle] } else { Vec::new() };
        let areas = targets
            .iter()
            .filter_map(|&target| ui.bounds(target))
            .map(|r| WrapArea::new(WrapShape::box_shape(), r, 0.))
            .collect();
        let label = ui.get_mut::<Label>(id).unwrap();
        label.set_wrap_around(targets);
        label.set_wrap_areas(areas);
        ui.invalidate();
    }

    fn editor(&self) -> &CodeEditor {
        self.compositor
            .module(self.module)
            .unwrap()
            .ui
            .get(self.editor)
            .unwrap()
    }
    fn edit(&mut self) -> &mut CodeEditor {
        self.compositor
            .module_mut(self.module)
            .unwrap()
            .ui
            .get_mut(self.editor)
            .unwrap()
    }
    fn contents(&self) -> String {
        self.editor().document().text()
    }

    fn get(&self, id: WidgetId) -> Option<&RichText> {
        self.compositor.module(self.module)?.ui.get(id)
    }
    fn link(&self) -> Option<Vec2> {
        let m = self.compositor.module(self.module)?;
        let bounds = m.ui.bounds(self.doc)?;
        let doc = self.get(self.doc)?;
        let rect = doc.link_rects(&Font::ui(), bounds).first()?.rect;
        Some(m.to_screen(rect.center()))
    }
}
impl CheckState for Text {
    fn compositor(&mut self) -> &mut UiCompositor {
        &mut self.compositor
    }
    fn ready(&mut self, ctx: &mut Scene2DContext<'_>, dt: f32) -> bool {
        if self.atlas_ok.is_some() {
            return true;
        }
        self.atlas_age += dt;
        if self.atlas_age > 10. {
            self.atlas_ok = Some(false);
            CheckLog::observe("shared font capture timed out".into());
            return true;
        }
        if !self.atlas_drawn {
            self.atlas
                .get_or_insert_with(|| AtlasProbe::new(ctx.viewport));
            return false;
        }
        let Some(rx) = &self.atlas_rx else {
            let (tx, rx) = mpsc::channel();
            ctx.commands.capture_pixels(move |result| {
                let _ = tx.send(result);
            });
            self.atlas_rx = Some(rx);
            return false;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return false,
            Ok(Ok(shot)) => {
                CheckLog::observe(format!(
                    "atlas viewport {:?}, readback {}x{}",
                    ctx.viewport, shot.width, shot.height
                ));
                let ink = |x0: u32, x1: u32| {
                    let mut n = 0;
                    for y in 770 * shot.height / 900..865 * shot.height / 900 {
                        for x in x0 * shot.width / 1600..x1 * shot.width / 1600 {
                            let i = ((y * shot.width + x) * 4) as usize;
                            if shot.rgba[i..i + 3].iter().all(|&v| v > 175) {
                                n += 1;
                            }
                        }
                    }
                    n
                };
                let counts = [ink(50, 310), ink(320, 420), ink(450, 710), ink(720, 820)];
                CheckLog::observe(format!(
                    "retained Hack, Codicon and reacquired face ink: {counts:?}"
                ));
                self.atlas_ok = Some(counts.iter().all(|&v| v > 30));
            }
            other => {
                CheckLog::observe(format!("font capture failed: {:?}", other.err()));
                self.atlas_ok = Some(false);
            }
        }
        true
    }
    fn after_draw(&mut self, canvas: &mut Canvas) {
        if let Some(bounds) = self
            .compositor
            .module(self.module)
            .and_then(|m| m.ui.bounds(self.editor))
        {
            self.geometry.capture(canvas, bounds);
        }
        if self.atlas_ok.is_none()
            && let Some(probe) = &self.atlas
        {
            canvas.append(&probe.canvas);
            self.atlas_drawn = true;
        }
    }
    fn after_update(&mut self, _: f32) {
        for (m, id, a) in self.compositor.drain_actions() {
            if m == self.module
                && id == self.doc
                && let Action::Custom(url) = a
            {
                self.clicks.push(url);
            }
        }
    }
    fn status(&self) -> String {
        format!("Links activated  {:?}", self.clicks)
    }
}
/// How big a text lays out when written as tags or markdown, one line, no wrapping (C# `DesiredSize`).
fn size_of(markup: &str) -> Vec2 {
    RichText::from_markup(markup).measure(&Font::ui(), Vec2::splat(10_000.))
}

fn size_of_markdown(markdown: &str) -> Vec2 {
    RichText::from_markdown(markdown).measure(&Font::ui(), Vec2::splat(10_000.))
}

/// The size of a text drawn exactly as written, no tag and no `$(name)` taken out of it.
fn size_literal(text: &str) -> Vec2 {
    RichText::from_runs(vec![TextRun::new(text)]).measure(&Font::ui(), Vec2::splat(10_000.))
}

fn near(a: f32, b: f32, within: f32) -> bool {
    (a - b).abs() <= within
}

pub fn scene() -> impl GalleryScene {
    let mut compositor = UiCompositor::new();
    compositor.design_size = Some(vec2(1600., 900.));
    let module = compositor.create_named("text");
    let ui = &mut compositor.module_mut(module).unwrap().ui;
    let styled = ui.add(RichText::from_markup("[b]Bold[/b] [i]Italic[/i] [unknown]"));
    let doc=ui.add(RichText::from_markdown("# Heading\n\n- one\n- two\n\n[Read the guide](guide) and a paragraph long enough to wrap across several lines."));
    for (id, y, w, h) in [(styled, 110., 450., 65.), (doc, 190., 180., 550.)] {
        ui.set_style(
            id,
            Style {
                anchor: Origin::TopLeft,
                pivot: Some(Origin::TopLeft),
                position: vec2(90., y),
                size: vec2(w, h),
                ..Default::default()
            },
        );
    }
    let mut code = CodeEditor::new("");
    code.check_syntax = true;
    code.set_tab_moves_focus(false);
    code.set_tab_size(4);
    let editor = ui.add(code);
    ui.set_style(
        editor,
        Style {
            anchor: Origin::TopLeft,
            pivot: Some(Origin::TopLeft),
            position: vec2(385., 210.),
            size: vec2(910., 470.),
            ..Default::default()
        },
    );
    let mut script = Script::<Text>::new("Styled text and markdown");
    script.wait();
    script.check(
        "shared: held and reacquired glyphs survive atlas submission",
        |s| s.atlas_ok == Some(true),
    );
    script.check(
        "shared: Hack and Codicons outlive their first compositor",
        |s| s.atlas.as_ref().is_some_and(AtlasProbe::fonts_survived),
    );

    script.check("bold run", |s| {
        s.get(s.styled)
            .is_some_and(|t| t.runs().iter().any(|r| r.bold && r.text == "Bold"))
    });
    script.check("italic run", |s| {
        s.get(s.styled)
            .is_some_and(|t| t.runs().iter().any(|r| r.italic && r.text == "Italic"))
    });
    script.check("unknown tag stays literal", |s| {
        s.get(s.styled)
            .is_some_and(|t| t.plain_text() == "Bold Italic [unknown]")
    });
    script.check("heading is larger", |s| {
        s.get(s.doc).is_some_and(|t| {
            t.runs()
                .iter()
                .any(|r| r.scale > 1. && r.text.contains("Heading"))
        })
    });
    script.check("two bullets", |s| {
        s.get(s.doc)
            .is_some_and(|t| t.runs().iter().filter(|r| r.bullet).count() == 2)
    });
    script.check("link has a hit target", |s| s.link().is_some());
    script.click(|s| s.link().unwrap_or(Vec2::splat(-500.)));
    script.check("clicking the link emits its target once", |s| {
        s.clicks == ["guide"]
    });
    script.click(|_| vec2(700., 600.));
    script.check("outside the document no link fires", |s| {
        s.clicks == ["guide"]
    });
    script.run(|s| {
        if let Some(t) = s
            .compositor
            .module_mut(s.module)
            .and_then(|m| m.ui.get_mut::<RichText>(s.doc))
        {
            t.select_all();
        }
    });
    script.check("selection copies plain text", |s| {
        s.get(s.doc)
            .is_some_and(|t| !t.selected_text().is_empty() && t.selected_text() == t.plain_text())
    });
    script.check(
        "fenced code excludes the fences and keeps two lines",
        |_| {
            let code = RichText::from_markdown("```\nlet a = 42;\nlet b = a;\n```");
            code.line_count(&Font::ui(), 600.) == 2 && !code.plain_text().contains("```")
        },
    );
    // Sizes of tags, markdown, escapes and icons, held to what the C# check holds them to
    script.check("tags: bold is wider than plain and as tall", |_| {
        let (plain, bold) = (size_of("Plain text"), size_of("[b]Plain text[/b]"));
        CheckLog::observe(format!("bold {bold:?} plain {plain:?}"));
        bold.x > plain.x + 1. && near(bold.y, plain.y, 1.)
    });
    script.check("tags: italic leans but takes as much room as plain", |_| {
        let (plain, italic) = (size_of("Plain text"), size_of("[i]Plain text[/i]"));
        near(italic.x, plain.x, 1.) && near(italic.y, plain.y, 1.)
    });
    script.check("tags: a size of two is twice as big", |_| {
        let (plain, big) = (size_of("Plain text"), size_of("[size=2]Plain text[/size]"));
        near(big.y, plain.y * 2., 2.) && near(big.x, plain.x * 2., 3.)
    });
    script.check("tags: one it doesn't know is written as it is", |_| {
        let (plain, unknown) = (size_of("Plain text"), size_of("Plain text [unknown]"));
        unknown.x > plain.x && near(unknown.x, size_literal("Plain text [unknown]").x, 1.)
    });
    script.check("markdown: a heading is bigger than a paragraph", |_| {
        let (paragraph, heading) = (
            size_of_markdown("Plain text"),
            size_of_markdown("# Plain text"),
        );
        heading.y > paragraph.y * 1.4 && heading.x > paragraph.x * 1.4
    });
    script.check(
        "markdown: a paragraph with nothing in it is the plain text",
        |_| {
            let (plain, paragraph) = (size_of("Plain text"), size_of_markdown("Plain text"));
            near(paragraph.x, plain.x, 1.) && near(paragraph.y, plain.y, 1.)
        },
    );
    script.check(
        "markdown: a bullet a line, indented past the bullet",
        |_| {
            let list = RichText::from_markdown("- one\n- two\n- three");
            list.line_count(&Font::ui(), 600.) == 3
                && size_of_markdown("- one\n- two\n- three").x > size_of("three").x
        },
    );
    script.check("markdown: a backslash makes a star just a star", |_| {
        let escaped = RichText::from_markdown("a \\*star\\* b");
        escaped.plain_text() == "a *star* b"
            && near(
                size_of_markdown("a \\*star\\* b").x,
                size_literal("a *star* b").x,
                1.,
            )
    });
    script.check(
        "symbols: the icons loaded, both spellings of a name",
        |_| {
            codicon_entries().len() > 500
                && codicon_char("git-branch").is_some()
                && codicon_char("git-branch") == codicon_char("git_branch")
                && icon_glyph("git-branch") == icon_glyph("git_branch")
        },
    );
    script.check(
        "symbols: $(name) is an icon about as wide as a line is tall, one there isn't is written as it is",
        |_| {
            let text = "$(save) Save $(git-branch) main $(error) 2 $(warning) 1";
            let icons = size_of(text);
            let single = size_of("$(save)");
            icons.x < size_literal(text).x * 0.7
                && single.x > 0.5 * single.y
                && single.x < 1.5 * single.y
                && size_of("$(not_an_icon)").x >= size_literal("$(not_an_icon)").x - 1.
        },
    );
    script.check("styled text wraps more narrowly", |s| {
        let doc = s.get(s.doc).unwrap();
        doc.line_count(&Font::ui(), 180.) > doc.line_count(&Font::ui(), 680.)
    });
    script.click(|_| vec2(520., 300.));
    script.check("code editor takes keyboard focus", |s| {
        s.compositor.module(s.module).unwrap().ui.focused() == Some(s.editor)
    });
    script.type_text("let a = 1;");
    script.press(Key::Enter);
    script.type_text("let b = {");
    script.press(Key::Enter);
    script.type_text("c: 2");
    const SOURCE: &str = "let a = 1;\nlet b = {\n    c: 2\n}";
    script.check("brace auto closes and enter indents", |s| {
        s.contents() == SOURCE
    });
    script.run(|s| {
        s.edit()
            .document_mut()
            .select(Pos::new(1, 0), Pos::new(2, 8))
    });
    script.press(Key::Tab);
    script.check("tab indents selected lines", |s| {
        s.contents() == "let a = 1;\n    let b = {\n        c: 2\n}"
    });
    script.chord(
        Modifiers {
            shift: true,
            ..Default::default()
        },
        Key::Tab,
    );
    script.check("shift tab restores indentation", |s| s.contents() == SOURCE);
    script.run(|s| {
        s.edit()
            .document_mut()
            .set_caret(Pos::default(), Pos::default())
    });
    let primary = Modifiers {
        control: !cfg!(target_os = "macos"),
        super_key: cfg!(target_os = "macos"),
        ..Default::default()
    };
    script.chord(primary, Key::Slash);
    script.check("comment line", |s| {
        s.contents().starts_with("// let a = 1;")
    });
    script.chord(primary, Key::Z);
    script.check("undo restores first line", |s| s.contents() == SOURCE);
    script.run(|s| {
        let p = Pos::new(3, 1);
        s.edit().document_mut().set_caret(p, p);
    });
    script.type_text("!");
    script.check("malformed expression is reported on the fourth line", |s| {
        s.editor().syntax_error().is_some_and(|e| e.line == 4)
    });
    script.press(Key::Backspace);
    script.check("syntax recovers after correction", |s| {
        s.editor().syntax_error().is_none() && s.editor().document().line_count() == 4
    });
    script.paste("\nlet pasted = [1, 2];");
    script.check("multiline paste preserves line boundaries", |s| {
        s.contents().ends_with("}\nlet pasted = [1, 2];") && s.editor().document().line_count() == 5
    });
    script.run(|s| {
        let e = s.edit();
        e.set_text("");
        let old = e.begin_completion_request();
        e.insert_text("pla");
        let item = CompletionItem {
            label: "player".into(),
            ..Default::default()
        };
        let stale = e.complete_request(old, vec![item.clone()]);
        let next = e.begin_completion_request();
        let fresh = e.complete_request(next, vec![item]);
        s.stale = stale;
        s.accepted = fresh;
    });
    script.check(
        "late completion is discarded and the current one appears",
        |s| {
            !s.stale
                && s.accepted
                && s.editor()
                    .services()
                    .completions()
                    .first()
                    .is_some_and(|i| i.label == "player")
        },
    );
    script.press(Key::Enter);
    script.check("enter picks the completion without adding a line", |s| {
        s.contents() == "player"
    });
    script.run(|s| {
        let e = s.edit();
        e.insert_text(" + ");
        let request = e.begin_completion_request();
        s.accepted = e.complete_request(
            request,
            vec![CompletionItem {
                label: "let".into(),
                ..Default::default()
            }],
        );
    });
    script.check(
        "explicit completion is visible without a typed prefix",
        |s| {
            s.accepted
                && s.editor()
                    .services()
                    .completions()
                    .iter()
                    .any(|item| item.label == "let")
        },
    );
    script.press(Key::Left);
    script.check("moving the caret dismisses the completion", |s| {
        s.editor().services().completions().is_empty()
            && s.editor().caret_position() == Pos::new(0, 8)
    });
    script.run(|s| s.edit().set_text("\tx\n    x"));
    script.wait();
    script.check(
        "tab and four spaces align in layout and pointer hits",
        |s| {
            let Some(bounds) = s
                .compositor
                .module(s.module)
                .and_then(|m| m.ui.bounds(s.editor))
            else {
                return false;
            };
            let editor = s.editor();
            let font = Font::ui();
            let tab = Pos::new(0, 1);
            let spaces = Pos::new(1, 4);
            let (Some(a), Some(b)) = (
                editor.position_screen_pos(bounds, &font, tab),
                editor.position_screen_pos(bounds, &font, spaces),
            ) else {
                return false;
            };
            let half = vec2(0., (b.y - a.y) * 0.5);
            half.y > 0.
                && (a.x - b.x).abs() < 0.5
                && editor.point_to_position(bounds, &font, a - half) == tab
                && editor.point_to_position(bounds, &font, b - half) == spaces
        },
    );
    script.run(|s| {
        let e = s.edit();
        e.set_text("");
        e.insert_text("let ");
        let p = e.caret_position();
        s.accepted = e.set_prediction(
            vec![TextEdit {
                start: p,
                end: p,
                text: "player = 1;".into(),
            }],
            None,
        );
    });
    script.type_text("pl");
    script.check("typing a prediction prefix leaves only the suffix", |s| {
        s.accepted && s.editor().prediction_text() == Some("ayer = 1;") && s.contents() == "let pl"
    });
    script.press(Key::Tab);
    script.check("accepting the prediction commits only the suffix", |s| {
        s.contents() == "let player = 1;" && s.editor().prediction_edits().is_none()
    });
    for dialect in [ModalDialect::Vim, ModalDialect::Helix] {
        script.run(move |s| {
            let e = s.edit();
            e.set_text("abc");
            e.set_modal_dialect(dialect);
        });
        script.type_text("i");
        script.check(&format!("{dialect:?} enters insert mode"), |s| {
            s.editor().modal_mode() == ModalMode::Insert
        });
        script.type_text("x");
        script.press(Key::Escape);
        script.check(
            &format!("{dialect:?} returns to normal mode after insertion"),
            |s| s.contents() == "xabc" && s.editor().modal_mode() == ModalMode::Normal,
        );
    }
    script.run(|s| s.edit().set_modal_dialect(ModalDialect::Off));
    geometry::schedule(&mut script);
    script.run(Text::add_wrap_fixture);
    script.wait();
    script.run(|s| {
        s.flat = s.wrap_height();
        s.wrap_obstacle(true);
    });
    script.wait();
    script.wait();
    script.check("a panel shortens the rows beside it and adds lines", |s| {
        s.flat
            .zip(s.wrap_height())
            .is_some_and(|(flat, wrapped)| flat > 0. && wrapped > flat + 1.)
    });
    script.run(|s| s.wrap_obstacle(false));
    script.wait();
    script.wait();
    script.check("removing the obstacle restores the original height", |s| {
        s.flat
            .zip(s.wrap_height())
            .is_some_and(|(flat, restored)| (restored - flat).abs() < 0.5)
    });
    script.run(|s| s.wrap_obstacle(true));
    UiCheckScene::new(
        Text {
            geometry: Default::default(),
            atlas: None,
            atlas_rx: None,
            atlas_age: 0.,
            atlas_drawn: false,
            atlas_ok: None,
            wrapped: None,
            flat: None,
            editor,
            accepted: false,
            stale: false,
            compositor,
            module,
            styled,
            doc,
            clicks: Vec::new(),
        },
        script,
    )
}
