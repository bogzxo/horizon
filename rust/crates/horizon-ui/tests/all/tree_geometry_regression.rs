use glam::Vec2;
use horizon_core::Rect;
use horizon_graphics::{Canvas, Font};
use horizon_input::InputState;
use horizon_layout::Style;
use horizon_ui::tree::{TreeColumn, TreeView};
use horizon_ui::tree_widget::TreeWidget;
use horizon_ui::{Paint, Theme, Ui, Widget, WidgetId};

const SCREEN: Rect = Rect::new(0.0, 0.0, 500.0, 300.0);
const DT: f32 = 1.0 / 60.0;

#[test]
fn measured_section_does_not_accumulate_header_or_padding_on_relayout() {
    check_section(false);
    check_section(true);
}

fn check_section(skinned: bool) {
    use horizon_core::Insets;
    use horizon_layout::{Direction, Layout};
    use horizon_ui::{containers::Group, panels::Collapsible};

    let mut ui = Ui::new();
    let mut section = Collapsible::new("Runtime Environment");
    section.header_height = 28.;
    let id = if skinned {
        use horizon_ui::skin::{FsResolver, Skin};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../Horizon.Testing/Assets/examples/skins");
        let skin = Skin::load("blocks/skin.hor", &FsResolver::new(root)).unwrap();
        skin.apply(&mut ui);
        ui.add(skin.surface("panel", section))
    } else {
        ui.add(section)
    };
    ui.set_style(
        id,
        Style {
            size: Vec2::new(320., 0.),
            padding: Insets::all(12.),
            layout: Layout::Stack {
                direction: Direction::Vertical,
                spacing: 6.,
                stretch: true,
            },
            ..Default::default()
        },
    );
    let children = [ui.add_child(id, Group), ui.add_child(id, Group)];
    for child in children {
        ui.set_style(
            child,
            Style {
                size: Vec2::new(0., 18.),
                ..Default::default()
            },
        );
    }
    let input = InputState::default();
    for frame in 0..12 {
        let mut screen = SCREEN;
        screen.width += (frame % 2) as f32 * 32.;
        ui.update(&input, screen, DT);
        ui.draw(&mut Canvas::new(), 1.);
        let section = ui.bounds(id).unwrap();
        let first = ui.bounds(children[0]).unwrap();
        let last = ui.bounds(children[1]).unwrap();
        assert_eq!(section.width, 320.);
        assert_eq!(section.height, 28. + 24. + 36. + 6., "frame {frame}");
        assert_eq!(first.y - section.y, 28. + 12.);
        assert_eq!(last.y - first.bottom(), 6.);
        assert_eq!(section.bottom() - last.bottom(), 12.);
    }
}

#[test]
fn plain_tree_glyphs_stay_in_their_own_rows_and_advance_past_file_icons() {
    let font = Font::default();
    let bounds = Rect::new(16., 16., 256., 180.);
    let paint = |label: &str, icon: &str| {
        let mut tree = TreeView::new();
        let parent = tree.create_node(label);
        let child = tree.create_node(label);
        let group = tree.node_mut(parent).unwrap();
        group.icon = "folder".into();
        group.expanded = true;
        group.expandable = true;
        tree.node_mut(child).unwrap().icon = icon.into();
        tree.add_root(parent);
        tree.add_child(parent, child);
        tree.refresh_visible();
        let widget = TreeWidget::new(tree);
        let mut canvas = Canvas::new();
        widget.paint(&mut Paint {
            canvas: &mut canvas,
            font: &font,
            theme: &Theme::default(),
            bounds,
            viewport: bounds,
            scale: 1.,
            focused: false,
            hovered: false,
            pressed: false,
            enabled: true,
        });
        let rows = [parent, child].map(|id| widget.row_bounds(bounds, id).unwrap());
        let quads = canvas.quad_geometry().map(|(_, r)| r).collect::<Vec<_>>();
        (rows, quads)
    };
    let label_left = |icon: &str| {
        let (_, plain) = paint("", icon);
        let (rows, quads) = paint("MMM", icon);
        let glyphs: Vec<_> = quads.into_iter().filter(|r| !plain.contains(r)).collect();
        let glyphs = one_per_letter(glyphs, quads_per_letter(&font, 14.));
        assert_eq!(glyphs.len(), 6);
        for (row, label) in rows.iter().zip(glyphs.chunks_exact(3)) {
            for glyph in label {
                assert!(
                    glyph.center().y >= row.y && glyph.center().y < row.bottom(),
                    "glyph {glyph:?} painted outside row {row:?}"
                );
            }
        }
        glyphs[3].x
    };
    assert!(label_left("file") - label_left("") >= 14.);
}

/// How many quads one letter of this size is on this computer: one where it is smoothed in grays, two where ClearType
/// erases behind it and then inks it.
fn quads_per_letter(font: &Font, px: f32) -> usize {
    let mut canvas = Canvas::new();
    canvas.text(font, "M", Vec2::ZERO, px, horizon_core::Color::rgb8(255, 255, 255));
    let quads = canvas.len();
    assert!(quads == 1 || quads == 2, "one letter became {quads} quads");
    quads
}

/// The quads with each place once, after checking that every place has as many as a letter takes.
fn one_per_letter(quads: Vec<Rect>, per_letter: usize) -> Vec<Rect> {
    let mut places: Vec<Rect> = Vec::new();
    for quad in &quads {
        if !places.contains(quad) {
            places.push(*quad);
        }
    }
    assert_eq!(quads.len(), places.len() * per_letter);
    places
}

fn setup(tree: TreeView) -> (Ui, WidgetId, Rect, Font) {
    let mut ui = Ui::new();
    let id = ui.add(TreeWidget::new(tree));
    ui.set_style(
        id,
        Style {
            size: Vec2::new(420.0, 240.0),
            ..Default::default()
        },
    );
    let input = InputState::default();
    ui.update(&input, SCREEN, DT);
    let bounds = ui.bounds(id).expect("laid out");
    (ui, id, bounds, Font::default())
}

#[test]
fn group_icon_does_not_cover_label() {
    let mut tree = TreeView::new();
    let root = tree.create_node("CPU");
    let child = tree.create_node("Core 1");
    if let Some(n) = tree.node_mut(root) {
        n.icon = "folder".to_string();
        n.expanded = true;
        n.expandable = true;
    }
    if let Some(n) = tree.node_mut(child) {
        n.icon = "file".to_string();
    }
    tree.add_root(root);
    tree.add_child(root, child);
    tree.set_columns(vec![TreeColumn::new("Name", 300.0)]);
    tree.refresh_visible();

    let (ui, id, bounds, font) = setup(tree);
    let w = ui.get::<TreeWidget>(id).expect("widget");
    let row = w.row_bounds(bounds, root).expect("root row");
    let label = w.cell_bounds(bounds, &font, root, 0).expect("label bounds");

    // Geometry must leave room for chevron slot + icon slot before label.
    let slot = (22.0_f32 * 0.62).round().max(10.0); // default row height 22
    let padding_x = 8.0_f32;
    let icon_start = bounds.x + padding_x + slot + 4.0; // after chevron slot + gap
    let icon_end = icon_start + slot;
    let min_label_x = icon_end + 4.0;

    assert!(
        label.x >= min_label_x - 1.0,
        "label overlaps icon: label.x={} icon_end={} min_label_x={}",
        label.x,
        icon_end,
        min_label_x
    );
    assert!(label.x < row.right(), "label outside row");
}

#[test]
fn leaf_without_icon_has_no_double_indent() {
    let mut tree = TreeView::new();
    let root = tree.create_node("Root");
    let leaf = tree.create_node("Leaf");
    if let Some(n) = tree.node_mut(root) {
        n.expanded = true;
        n.expandable = true;
    }
    tree.add_root(root);
    tree.add_child(root, leaf);
    tree.set_columns(vec![TreeColumn::new("Name", 300.0)]);
    tree.refresh_visible();

    let (ui, id, bounds, font) = setup(tree);
    let w = ui.get::<TreeWidget>(id).expect("widget");
    let root_label = w.cell_bounds(bounds, &font, root, 0).expect("root label");
    let leaf_label = w.cell_bounds(bounds, &font, leaf, 0).expect("leaf label");

    // Leaf is depth 1, so its label should be indented by exactly one indent step.
    let indent = 16.0_f32;
    let delta = leaf_label.x - root_label.x;
    assert!(
        (delta - indent).abs() < 2.0,
        "leaf indent should be one level ({}px), got delta={} (root.x={}, leaf.x={})",
        indent,
        delta,
        root_label.x,
        leaf_label.x
    );
}
