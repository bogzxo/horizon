//! The components of the C# `compositor.*` list that show numbers and state (readout, meter, graph, segments, badge,
//! symbol, notifications, sparks, tab_strip), the ones that hold others (window, tree_view), and image. Each takes the
//! properties its C# class exposes, under the names it exposes them. A property the Rust control has nothing behind for
//! says so, with what is missing, and a component the Rust UI has no control for at all does the same.

use horizon_graphics::{Filter, Image};
use horizon_hidl::Value;

use super::widgets::RegionImage;
use super::{
    Breadcrumbs, LayoutHost, Props, SKIN_TEXT_SCALE, check_props, parse_origin, prop_f32, prop_text, prop_value,
    to_bool, to_color, to_vec2,
};
use crate::controls::TextArea;
use crate::design::DrawingPanel;
use crate::display::{Badge, Graph, Icon, Meter, Readout, SegmentBar, Sparkline};
use crate::dock_widget::{DockChromeStyle, DockHost};
use crate::editor::CodeEditor;
use crate::image_view::ImageView;
use crate::lists::TabStripView;
use crate::panels::WindowPanel;
use crate::theme::Tone;
use crate::tree::TreeView;
use crate::tree_widget::TreeWidget;
use crate::look::text;
use crate::notices::NotificationFeed;

fn parse_dock_chrome_style(name: &str) -> Result<DockChromeStyle, String> {
    match name.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(DockChromeStyle::Auto),
        "none" => Ok(DockChromeStyle::None),
        "flat" => Ok(DockChromeStyle::Flat),
        "embedded" => Ok(DockChromeStyle::Embedded),
        "carded" => Ok(DockChromeStyle::Carded),
        other => Err(format!(
            "chrome must be true, false, or one of: auto, none, flat, embedded, carded (got '{other}')"
        )),
    }
}

pub(super) fn dock_chrome_name(style: DockChromeStyle) -> &'static str {
    match style {
        DockChromeStyle::Auto => "auto",
        DockChromeStyle::None => "none",
        DockChromeStyle::Flat => "flat",
        DockChromeStyle::Embedded => "embedded",
        DockChromeStyle::Carded => "carded",
    }
}

pub(super) fn apply_dock_chrome_value(dock: &mut DockHost, value: &Value) -> Result<(), String> {
    match value {
        Value::Bool(b) => {
            dock.set_chrome_visible(*b);
            Ok(())
        }
        Value::String(name) => {
            let style = parse_dock_chrome_style(name)?;
            dock.set_chrome_style(style);
            Ok(())
        }
        _ => {
            Err("chrome must be true, false, or one of: auto, none, flat, embedded, carded".into())
        }
    }
}

/// A size in pixels from a script's `text_scale`, which is a multiple of the skin's text scale: the size a control
/// has when nothing is said is the one at the skin's own.
pub(super) fn scaled(base: f32, scale: f32) -> f32 {
    base * scale.max(0.0) / SKIN_TEXT_SCALE
}

/// Fails on a property of the C# component the Rust control has no way to do, with what it would take.
pub(super) fn reject(widget: &str, props: Props<'_>, gaps: &[(&str, &str)]) -> Result<(), String> {
    let Some(obj) = props else {
        return Ok(());
    };
    for (key, _) in obj {
        if let Some((_, needs)) = gaps.iter().find(|(gap, _)| gap == key) {
            return Err(format!(
                "{widget} property '{key}' can't be done by the Rust control yet, it needs {needs}."
            ));
        }
    }
    Ok(())
}

/// The tone a script names (`"success"`, `"danger"`).
pub(super) fn parse_tone(value: &Value) -> Result<Tone, String> {
    let name = to_text_of(value, "tone")?;
    match name.trim().to_ascii_lowercase().as_str() {
        "neutral" => Ok(Tone::Neutral),
        "accent" => Ok(Tone::Accent),
        "success" => Ok(Tone::Success),
        "warning" => Ok(Tone::Warning),
        "danger" => Ok(Tone::Danger),
        "info" => Ok(Tone::Info),
        other => Err(format!(
            "tone must be neutral, accent, info, success, warning or danger (got '{other}')."
        )),
    }
}

fn to_text_of(value: &Value, what: &str) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        _ => Err(format!("{what} must be a string")),
    }
}

impl LayoutHost<'_, '_, '_> {
    /// A number and what it is counted in: `compositor.readout({ text: "73", unit: "fps", align: "right" })`.
    pub(super) fn make_readout(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.readout",
            props,
            &[
                "text",
                "unit",
                "text_scale",
                "unit_scale",
                "color",
                "unit_color",
                "align",
            ],
            true,
        )?;
        let mut readout = Readout::new(
            prop_text(props, "text")?.unwrap_or_default(),
            prop_text(props, "unit")?.unwrap_or_default(),
        );
        readout.text_size = self.text_px(
            readout.text_size,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        );
        readout.unit_size = self.text_px(
            readout.unit_size,
            prop_f32(props, "unit_scale")?.unwrap_or_default(),
        );
        if let Some(value) = prop_value(props, "color") {
            readout.color = Some(to_color(value, "color")?);
        }
        if let Some(value) = prop_value(props, "unit_color") {
            readout.unit_color = Some(to_color(value, "unit_color")?);
        }
        if let Some(value) = prop_value(props, "align") {
            readout.align = parse_origin(value, "align")?;
        }
        self.finish(readout, props)
    }

    pub(super) fn make_meter(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.meter",
            props,
            &["value", "color", "track_color"],
            true,
        )?;
        let mut meter = Meter::new(prop_f32(props, "value")?.unwrap_or(0.0));
        if let Some(value) = prop_value(props, "color") {
            meter.color = Some(to_color(value, "color")?);
        }
        if let Some(value) = prop_value(props, "track_color") {
            meter.track_color = Some(to_color(value, "track_color")?);
        }
        self.finish(meter, props)
    }

    /// `bars` is how many bars it has room for, a hundred and twenty unless told otherwise.
    pub(super) fn make_graph(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.graph",
            props,
            &[
                "bars",
                "top",
                "line",
                "budget",
                "unit",
                "boxed",
                "bar_width",
                "peaks_only",
                "color",
            ],
            true,
        )?;
        let bars = prop_f32(props, "bars")?.map_or(120, |bars| bars.max(1.0) as usize);
        let mut graph = Graph::new(bars);
        if let Some(top) = prop_f32(props, "top")? {
            graph.top = top;
        }
        if let Some(line) = prop_f32(props, "line")? {
            graph.line = line;
        }
        if let Some(budget) = prop_f32(props, "budget")? {
            graph.budget = budget;
        }
        if let Some(unit) = prop_text(props, "unit")? {
            graph.unit = unit;
        }
        if let Some(value) = prop_value(props, "boxed") {
            graph.boxed = to_bool(value, "boxed")?;
        }
        if let Some(width) = prop_f32(props, "bar_width")? {
            graph.bar_width = width.max(0.0);
        }
        if let Some(value) = prop_value(props, "peaks_only") {
            graph.peaks_only = to_bool(value, "peaks_only")?;
        }
        if let Some(value) = prop_value(props, "color") {
            graph.color = Some(to_color(value, "color")?);
        }
        self.finish(graph, props)
    }

    pub(super) fn make_segments(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.segments",
            props,
            &["whole", "track_color", "marker", "ahead_opacity"],
            true,
        )?;
        let mut bar = SegmentBar::new();
        if let Some(whole) = prop_f32(props, "whole")? {
            bar.whole = whole.max(0.0);
        }
        if let Some(value) = prop_value(props, "track_color") {
            bar.track_color = Some(to_color(value, "track_color")?);
        }
        if let Some(marker) = prop_f32(props, "marker")? {
            bar.marker = marker;
        }
        if let Some(opacity) = prop_f32(props, "ahead_opacity")? {
            bar.ahead_opacity = opacity.clamp(0.0, 1.0);
        }
        self.finish(bar, props)
    }

    pub(super) fn make_badge(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.badge",
            props,
            &["text", "icon", "tone", "dot", "pulse", "text_scale"],
            true,
        )?;
        let mut badge = Badge::new(prop_text(props, "text")?.unwrap_or_default());
        if let Some(icon) = prop_text(props, "icon")? {
            badge.icon = icon;
        }
        if let Some(value) = prop_value(props, "tone") {
            badge.tone = parse_tone(value)?;
        }
        if let Some(value) = prop_value(props, "dot") {
            badge.dot = to_bool(value, "dot")?;
        }
        if let Some(value) = prop_value(props, "pulse") {
            badge.pulse = to_bool(value, "pulse")?;
        }
        badge.font_size = self.text_px(
            badge.font_size,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        );
        self.finish(badge, props)
    }

    /// A glyph of the icon font by name: `compositor.symbol({ icon: "home", color: vec(1, 1, 1, 1) })`.
    pub(super) fn make_symbol(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.symbol", props, &["icon", "color"], true)?;
        let mut icon = Icon::new(prop_text(props, "icon")?.unwrap_or_default());
        if let Some(value) = prop_value(props, "color") {
            icon.color = Some(to_color(value, "color")?);
        }
        self.finish(icon, props)
    }

    /// The notifications stack: `most_shown` is how many are on screen at once. Messages are put in with
    /// `NotificationFeed::show` on the widget the layout named.
    pub(super) fn make_notifications(&mut self, props: Props<'_>) -> Result<Value, String> {
        reject(
            "compositor.notifications",
            props,
            &[(
                "show",
                "nothing: show is a function the C# component has, call NotificationFeed::show on the widget",
            )],
        )?;
        check_props(
            "compositor.notifications",
            props,
            &["most_shown", "width", "text_scale"],
            true,
        )?;
        let mut stack = NotificationFeed::new();
        if let Some(width) = prop_f32(props, "width")? {
            stack.width = if width > 0.0 { width } else { 380.0 };
        }
        stack.set_text_scale(self.explicit_scale(props, text::NAME)?);
        if let Some(shown) = prop_f32(props, "most_shown")? {
            stack.max_shown = shown.max(1.0) as usize;
        }
        self.finish(stack, props)
    }

    /// A line chart of a few numbers, put in with `Sparkline::push` on the widget the layout named.
    pub(super) fn make_sparks(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.sparks", props, &[], true)?;
        self.finish(Sparkline::new(Vec::new()), props)
    }

    /// A strip of tabs the program fills.
    pub(super) fn make_tab_strip(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.tab_strip",
            props,
            &["text_scale", "max_tab_width"],
            true,
        )?;
        let mut strip = TabStripView::from_labels(Vec::<String>::new());
        strip.set_text_scale(self.relative_text_scale(
            13.0,
            13.0,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        ));
        if let Some(width) = prop_f32(props, "max_tab_width")? {
            strip.set_max_tab_width(width);
        }
        self.finish(strip, props)
    }

    /// Art of the skin (`region`) or a picture file (`file`): `compositor.image({ file: "logo.png", tint: ... })`.
    pub(super) fn make_image(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.image",
            props,
            &["region", "file", "animated", "tint"],
            true,
        )?;
        let region = prop_text(props, "region")?.filter(|region| !region.is_empty());
        let file = prop_text(props, "file")?.filter(|file| !file.is_empty());
        let tint = match prop_value(props, "tint") {
            Some(value) => to_color(value, "tint")?,
            None => horizon_core::Color::WHITE,
        };
        let animated = match prop_value(props, "animated") {
            Some(value) => to_bool(value, "animated")?,
            None => true,
        };
        match (region, file) {
            (Some(_), Some(_)) => {
                Err("compositor.image takes a region of the skin or a file, not both.".to_owned())
            }
            (Some(region), None) => {
                let renderer = self.skin.as_ref().map(|skin| skin.renderer().clone());
                let mut image = RegionImage::new(region, renderer);
                image.tint = tint;
                image.animated = animated;
                self.finish(image, props)
            }
            (None, Some(file)) => {
                if prop_value(props, "animated").is_some() && animated {
                    return Err(
                        "compositor.image can't animate a file, only a region of the skin."
                            .to_owned(),
                    );
                }
                let assets = self.assets.clone().ok_or_else(|| {
                    "compositor.image needs the layout to be loaded with assets to read a file from."
                        .to_owned()
                })?;
                let bytes = assets
                    .read(&file)
                    .ok_or_else(|| format!("compositor.image can't read '{file}'."))?;
                let image = Image::decode(&bytes, Filter::Linear)
                    .map_err(|error| format!("compositor.image can't read '{file}': {error}"))?;
                let mut view = ImageView::from_image(image);
                view.tint = tint;
                self.finish(view, props)
            }
            (None, None) => self.finish(ImageView::new(None), props),
        }
    }

    /// A window the user can move, close and resize, with what is inside it as its children.
    pub(super) fn make_window(&mut self, props: Props<'_>) -> Result<Value, String> {
        reject(
            "compositor.window",
            props,
            &[
                (
                    "icon_file",
                    "an icon from a file on WindowPanel, only TitleBar has one",
                ),
                (
                    "pixel_sized",
                    "a pixel-sized switch on WindowPanel, only TitleBar has one",
                ),
            ],
        )?;
        check_props(
            "compositor.window",
            props,
            &[
                "title",
                "icon",
                "closable",
                "resize_grip",
                "movable",
                "title_height",
                "text_scale",
            ],
            true,
        )?;
        let mut window = WindowPanel::new(prop_text(props, "title")?.unwrap_or_default());
        if let Some(value) = prop_value(props, "closable") {
            window.closable = to_bool(value, "closable")?;
        }
        if let Some(value) = prop_value(props, "resize_grip") {
            window.resize_grip = to_bool(value, "resize_grip")?;
        }
        if let Some(value) = prop_value(props, "movable") {
            window.movable = to_bool(value, "movable")?;
        }
        if let Some(height) = prop_f32(props, "title_height")? {
            window.title_height = height.max(0.0);
        }
        if let Some(icon) = prop_text(props, "icon")? {
            window.icon = icon.trim().to_owned();
        }
        window.text_scale = self.explicit_scale(props, 14.0)?;
        self.finish(window, props)
    }

    /// A tree the program fills (`TreeWidget::tree_mut`). `on_header_pressed(column)` says a title was pressed.
    pub(super) fn make_tree_view(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.tree_view",
            props,
            &[
                "row_height",
                "text_scale",
                "guides",
                "toggle_on_click",
                "indent",
                "color",
                "radius",
                "takes_keys",
                "focus_line",
                "key_events",
            ],
            true,
        )?;
        let mut tree = TreeWidget::new(TreeView::new());
        if let Some(indent) = prop_f32(props, "indent")? {
            tree.set_indent(indent);
        }
        if let Some(value) = prop_value(props, "color") {
            tree.set_color(Some(to_color(value, "color")?));
        }
        if let Some(radius) = prop_f32(props, "radius")? {
            tree.set_radius(radius);
        }
        if let Some(value) = prop_value(props, "takes_keys") {
            tree.set_takes_keys(to_bool(value, "takes_keys")?);
        }
        if let Some(value) = prop_value(props, "key_events") {
            tree.set_key_events(to_bool(value, "key_events")?);
        }
        if let Some(value) = prop_value(props, "focus_line") {
            tree.set_focus_line(to_bool(value, "focus_line")?);
        }
        if let Some(value) = prop_value(props, "toggle_on_click") {
            tree.tree_mut()
                .set_toggle_on_click(to_bool(value, "toggle_on_click")?);
        }
        if let Some(height) = prop_f32(props, "row_height")? {
            tree.set_row_height(height.max(1.0));
        }
        tree.set_font_size(self.text_px(14.0, prop_f32(props, "text_scale")?.unwrap_or_default()));
        if let Some(value) = prop_value(props, "guides") {
            tree.set_show_guides(to_bool(value, "guides")?);
        }
        self.finish(tree, props)
    }

    /// `compositor.breadcrumbs`: the path to where one is. Its parts are set from the program, with
    /// `compositor.set_parts` or [`Breadcrumbs::set`].
    pub(super) fn make_breadcrumbs(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.breadcrumbs", props, &["text_scale"], true)?;
        let mut crumbs = Breadcrumbs::new();
        if let Some(scale) = prop_f32(props, "text_scale")? {
            crumbs.text_scale = self.text_px(14.0, scale) / 14.0;
        }
        self.finish(crumbs, props)
    }

    /// `compositor.drawing`: a surface the program draws shapes on, with its own zoom and pan.
    pub(super) fn make_drawing(&mut self, props: Props<'_>) -> Result<Value, String> {
        reject(
            "compositor.drawing",
            props,
            &[(
                "view_size",
                "a value to set: the size of the view is only read, with the drawing's own view_size",
            )],
        )?;
        check_props(
            "compositor.drawing",
            props,
            &["zoom", "pan", "navigable", "color"],
            true,
        )?;
        let mut drawing = DrawingPanel::new();
        if let Some(zoom) = prop_f32(props, "zoom")? {
            drawing.zoom = zoom.clamp(DrawingPanel::MIN_ZOOM, DrawingPanel::MAX_ZOOM);
        }
        if let Some(value) = prop_value(props, "pan") {
            drawing.pan = super::live::down(to_vec2(value, "pan")?);
        }
        if let Some(value) = prop_value(props, "navigable") {
            drawing.pannable = to_bool(value, "navigable")?;
        }
        if let Some(value) = prop_value(props, "color") {
            drawing.background = Some(to_color(value, "color")?);
        }
        self.finish(drawing, props)
    }

    /// `compositor.dock_workspace`: the dock host, to which the program adds its panes.
    pub(super) fn make_dock_workspace(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.dock_workspace",
            props,
            &["header_height", "splitter_size", "chrome", "chrome_style"],
            true,
        )?;
        let mut dock = DockHost::new();
        if let Some(value) =
            prop_value(props, "chrome_style").or_else(|| prop_value(props, "chrome"))
        {
            apply_dock_chrome_value(&mut dock, value)?;
        }
        if let Some(height) = prop_f32(props, "header_height")? {
            dock.set_header_height(height);
        }
        if let Some(size) = prop_f32(props, "splitter_size")? {
            dock.set_splitter_size(size);
        }
        self.finish(dock, props)
    }

    pub(super) fn make_code_editor(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.code_editor",
            props,
            &[
                "text",
                "text_scale",
                "line_numbers",
                "read_only",
                "highlight",
                "check_syntax",
                "color",
            ],
            true,
        )?;
        let mut editor = CodeEditor::new(prop_text(props, "text")?.unwrap_or_default());
        editor
            .set_font_size(self.text_px(14.0, prop_f32(props, "text_scale")?.unwrap_or_default()));
        if let Some(v) = prop_value(props, "line_numbers") {
            editor.line_numbers = to_bool(v, "line_numbers")?;
        }
        if let Some(v) = prop_value(props, "read_only") {
            editor.read_only = to_bool(v, "read_only")?;
        }
        if let Some(v) = prop_value(props, "highlight") {
            editor.highlight = to_bool(v, "highlight")?;
        }
        if let Some(v) = prop_value(props, "check_syntax") {
            editor.check_syntax = to_bool(v, "check_syntax")?;
        }
        if let Some(v) = prop_value(props, "color") {
            editor.background = Some(to_color(v, "color")?);
        }
        self.finish(editor, props)
    }

    pub(super) fn make_text_area(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props("compositor.text_area", props, &["text", "placeholder", "read_only"], true)?;
        let mut area = TextArea::new(prop_text(props, "placeholder")?.unwrap_or_default());
        area.begin(&prop_text(props, "text")?.unwrap_or_default());
        if let Some(v) = prop_value(props, "read_only") {
            area.set_read_only(to_bool(v, "read_only")?);
        }
        self.finish(area, props)
    }

    pub(super) fn make_code(&mut self, props: Props<'_>) -> Result<Value, String> {
        check_props(
            "compositor.code",
            props,
            &["text", "text_scale", "line_numbers"],
            true,
        )?;
        let mut view =
            crate::code_preview::CodePreview::new(prop_text(props, "text")?.unwrap_or_default())
                .with_language("hidl");
        view.font_size = self.text_px(
            view.font_size,
            prop_f32(props, "text_scale")?.unwrap_or_default(),
        );
        if let Some(v) = prop_value(props, "line_numbers") {
            view.line_numbers = to_bool(v, "line_numbers")?;
        }
        self.finish(view, props)
    }
}
