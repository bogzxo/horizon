//! UIComponent.MeasureTreeUntimed selects fixed axes after Panel, StackPanel and
//! GridPanel measure their padded contents. ArrangeTree then insets the final box.
use glam::{Vec2, vec2};
use horizon_core::{Insets, Origin, Rect};
use horizon_layout::{
    Direction, Fill, Item, Layout, Style, Track, Tracks, arrange, measure, place,
};

fn item(style: Style, intrinsic: Vec2) -> Item {
    Item {
        desired: measure(&style, intrinsic, &[], Vec2::splat(1600.)),
        style,
        visible: true,
    }
}

#[test]
fn acrylic_bank_row_and_sidebar_keep_their_authored_extents() {
    // samples/AcrylicBank/Assets/ui/bank.layout.hor
    let card = item(
        Style {
            size: vec2(265., 118.),
            padding: Insets::all(14.),
            ..Default::default()
        },
        Vec2::ZERO,
    );
    let row = Style {
        layout: Layout::Stack {
            direction: Direction::Horizontal,
            spacing: 12.,
            stretch: false,
        },
        ..Default::default()
    };
    let cards = [card; 4];
    let size = measure(&row, Vec2::ZERO, &cards, vec2(1600., 900.));
    assert_eq!(size, vec2(1096., 118.));
    let boxes = arrange(&row, Rect::from_min_size(Vec2::ZERO, size), &cards);
    assert_eq!(boxes[3], Rect::new(831., 0., 265., 118.));
    let fill = item(
        Style {
            fill: Fill::Both,
            ..Default::default()
        },
        Vec2::ZERO,
    );
    assert_eq!(
        arrange(&card.style, boxes[3], &[fill])[0],
        Rect::new(845., 14., 237., 90.)
    );
    let rail = Style {
        size: vec2(220., 760.),
        ..card.style
    };
    assert_eq!(measure(&rail, vec2(400., 900.), &cards, size), rail.size);
}

#[test]
fn mixed_axes_constrain_the_padded_box_before_adding_asymmetric_margins() {
    let mut style = Style {
        size: vec2(100., 0.),
        padding: Insets::new(4., 5., 6., 7.),
        margin: Insets::new(1., 2., 3., 4.),
        anchor: Origin::TopLeft,
        min: vec2(0., 30.),
        max: vec2(90., 50.),
        ..Default::default()
    };
    let short = item(style, vec2(20., 8.));
    assert_eq!(short.desired, vec2(94., 36.));
    let long = item(style, vec2(220., 44.));
    assert_eq!(long.desired, vec2(94., 56.));
    assert_eq!(
        place(&style, long.desired, Rect::new(0., 0., 300., 300.)),
        Rect::new(1., 2., 90., 50.)
    );
    style.size = vec2(0., 36.);
    assert_eq!(item(style, vec2(24., 80.)).desired, vec2(38., 42.));
}

#[test]
fn fixed_or_capped_width_wraps_at_the_inner_edge_and_grows_height() {
    let mut wrap = Style {
        size: vec2(110., 0.),
        layout: Layout::Wrap {
            spacing: vec2(4., 3.),
        },
        padding: Insets::all(5.),
        ..Default::default()
    };
    let word = item(Style::default(), vec2(48., 16.));
    let longer = item(Style::default(), vec2(49., 16.));
    let room = vec2(800., 600.);
    assert_eq!(
        measure(&wrap, Vec2::ZERO, &[word, word], room),
        vec2(110., 26.)
    );
    let children = [word, longer];
    let size = measure(&wrap, Vec2::ZERO, &children, room);
    assert_eq!(size, vec2(110., 45.));
    assert_eq!(
        arrange(&wrap, Rect::from_min_size(Vec2::ZERO, size), &children)[1].y,
        24.
    );
    wrap.size.x = 0.;
    wrap.max.x = 110.;
    assert_eq!(measure(&wrap, Vec2::ZERO, &children, room), vec2(59., 45.));
    wrap.size.x = 8.;
    assert_eq!(measure(&wrap, Vec2::ZERO, &[word; 3], room), vec2(8., 64.));
}

#[test]
fn nested_grid_and_auto_tracks_count_child_margin_and_parent_padding_once() {
    let child = item(
        Style {
            size: vec2(70., 0.),
            padding: Insets::all(5.),
            margin: Insets::all(2.),
            ..Default::default()
        },
        vec2(130., 10.),
    );
    assert_eq!(child.desired, vec2(74., 24.));
    for layout in [
        Layout::Grid {
            columns: 2,
            spacing: 6.,
        },
        Layout::Tracks {
            columns: Tracks::repeat(2, Track::Auto),
            rows: Tracks::default(),
            spacing: Vec2::splat(6.),
        },
    ] {
        let style = Style {
            layout,
            padding: Insets::all(3.),
            ..Default::default()
        };
        let size = measure(&style, Vec2::ZERO, &[child; 2], Vec2::splat(500.));
        assert_eq!(size, vec2(160., 30.));
        assert_eq!(
            arrange(&style, Rect::from_min_size(Vec2::ZERO, size), &[child; 2])[1],
            Rect::new(85., 5., 70., 20.)
        );
    }
}

#[test]
fn only_groups_include_the_reach_of_centered_children_in_auto_size() {
    let centered = item(
        Style {
            size: vec2(30., 10.),
            position: vec2(-20., 15.),
            margin: Insets::all(2.),
            ..Default::default()
        },
        Vec2::ZERO,
    );
    let mut edge = centered;
    edge.style.position = Vec2::splat(200.);
    edge.style.anchor = Origin::TopLeft;
    let mut pivot = edge;
    pivot.style.anchor = Origin::Center;
    pivot.style.pivot = Some(Origin::TopLeft);
    let mut hidden = pivot;
    hidden.style.pivot = None;
    hidden.visible = false;
    let children = [centered, edge, pivot, hidden];
    let style = Style {
        padding: Insets::all(5.),
        ..Default::default()
    };
    let room = Vec2::splat(500.);
    assert_eq!(measure(&style, Vec2::ZERO, &children, room), vec2(44., 24.));
    let reach = horizon_layout::group_content_size(&children);
    let size = measure(&style, reach, &children, room);
    assert_eq!(size, vec2(84., 54.));
    assert_eq!(
        arrange(&style, Rect::from_min_size(Vec2::ZERO, size), &children)[0],
        Rect::new(7., 37., 30., 10.)
    );
    let mut explicit = centered;
    explicit.style.pivot = Some(Origin::Center);
    assert_eq!(horizon_layout::group_content_size(&[explicit]), reach);
}
