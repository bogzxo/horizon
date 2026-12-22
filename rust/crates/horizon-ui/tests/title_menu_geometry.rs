//! Title, leading menu, document proxy and window controls must fit at the same time.
use horizon_core::Rect;
use horizon_graphics::Font;
use horizon_ui::{Widget, panels::TitleBar};

#[test]
fn full_child_width_leaves_a_title_and_drag_gap() {
    let font = Font::ui();
    let mut bar = TitleBar::new("Meridian Private Bank").with_caption("Main account");
    bar.icon = "briefcase".into();
    bar.proxy_path = "ledger".into();
    bar.document_modified = true;
    for width in [420., 720., 1360.] {
        let area = Rect::new(16., 8., width, 38.);
        let children = area.inset(bar.child_insets());
        bar.set_accessory_bounds(None, children.width);
        let proxy = bar.proxy_bounds(&font, area);
        let title = bar.title_painted_bounds(&font, area);
        assert!(title.width > 10. && proxy.width > 0.);
        assert!(proxy.x >= children.right() + 15. && proxy.right() <= title.x);
        assert!(title.right() <= area.right() - bar.buttons_room() + 0.01);
    }
}

#[test]
fn pixel_sized_title_tracks_display_and_ui_scales() {
    let font = Font::ui();
    let mut bar = TitleBar::new("A document with a very long name").with_caption("Unsaved");
    bar.pixel_sized = true;
    bar.document_modified = true;
    for (ui_scale, display_scale) in [(1., 1.5), (2., 1.), (1., 2.), (1.25, 1.25)] {
        bar.set_scales(ui_scale, display_scale);
        let area = Rect::new(22., 10., 800., bar.bar_height());
        let menu = area.inset(bar.child_insets());
        bar.set_accessory_bounds(None, menu.width);
        let painted = bar.title_painted_bounds(&font, area);
        assert!(painted.width > 10. && painted.x >= menu.right() + 15.);
        assert!(painted.right() <= area.right() - bar.buttons_room() + 0.01);
    }
}

#[test]
fn empty_and_narrow_bars_do_not_steal_caption_hits() {
    let mut bar = TitleBar::new("");
    let area = Rect::new(0., 0., 280., 38.);
    let room = area.inset(bar.child_insets());
    assert!((room.right() - (area.right() - bar.buttons_room())).abs() < 0.01);
    bar.title = "Document".into();
    bar.set_accessory_bounds(None, room.width);
    assert_eq!(bar.title_painted_bounds(&Font::ui(), area), Rect::ZERO);
}

#[test]
fn short_menu_keeps_the_title_centered() {
    let mut bar = TitleBar::new("Hello Horizon.UI");
    let area = Rect::new(0., 0., 960., 32.);
    bar.set_accessory_bounds(None, 60.);
    let title = bar.title_painted_bounds(&Font::ui(), area);
    assert!(title.width > 50.);
    assert!((title.center().x - area.center().x).abs() < 0.5);
}

#[test]
fn arranged_menu_leaves_center_title_and_window_buttons_interactive() {
    use horizon_input::InputState;
    use horizon_layout::{Direction, Layout};
    use horizon_ui::{Ui, menus::MenuBar};
    let mut ui = Ui::new();
    let mut bar = TitleBar::new("Meridian Private Bank");
    bar.icon = "briefcase".into();
    let parent = ui.add(bar);
    let style = ui.style_mut(parent).unwrap();
    style.layout = Layout::Stack {
        direction: Direction::Horizontal,
        spacing: 6.,
        stretch: false,
    };
    let mut menu = MenuBar::new();
    for label in ["Accounts", "Backdrop", "Theme"] {
        menu.add_menu_title(label);
    }
    let ideal = menu.ideal_width(&ui.font);
    let child = ui.add_child(parent, menu);
    for width in [1360., 520., 390., 1360.] {
        ui.style_mut(parent).unwrap().size = glam::vec2(width, 38.);
        ui.update(
            &InputState::default(),
            Rect::new(0., 0., width, 600.),
            0.016,
        );
        let bar = ui.get::<TitleBar>(parent).unwrap();
        let bounds = ui.bounds(parent).unwrap();
        let menu = ui.bounds(child).unwrap();
        let available = bounds.inset(bar.child_insets()).width;
        let folded = ui
            .get::<MenuBar>(child)
            .unwrap()
            .folded_count_for_width(&ui.font, menu.width);
        assert!(
            (menu.width - available.min(ideal)).abs() < 1.,
            "menu {menu:?}, available {available}, ideal {ideal}"
        );
        assert_eq!(folded > 0, available < ideal);
        let title = bar.title_painted_bounds(&ui.font, bounds);
        assert!(
            menu.width > 80. && title.width > 10.,
            "menu {menu:?}, title {title:?}"
        );
        assert!(menu.right() <= title.x && title.right() <= bounds.right() - bar.buttons_room());
        assert_eq!(ui.hit_test(title.center()), Some(parent));
        assert_eq!(ui.hit_test(menu.center()), Some(child));
        assert_eq!(
            ui.hit_test(glam::vec2(bounds.right() - 15., bounds.center().y)),
            Some(parent)
        );
        if width > 1000. {
            assert!((title.center().x - bounds.center().x).abs() < 0.5);
        }
    }
}
