//! The tests of the widgets that need no state of the whole program. They are one program, since each program is linked on its own and
//! sixty of them took longer to build than to run. `cargo test --test all find_box::` runs the tests of one file.
//!
//! A test that sets something for the whole program (the speed of animations, reduced motion, the text smoothing, how fast a held arrow key
//! goes) belongs into a file beside this folder, which is a program of its own.

mod button_icons;
mod chooser_interaction;
mod column_selection;
mod completion_popup;
mod contrast_reference;
mod control_interaction;
mod dialog_validation;
mod display_locale_boundary;
mod dock_chrome;
mod dock_pane_title_locale;
mod editor_bidi_workflows;
mod editor_geometry_contracts;
mod editor_reference_complete;
mod find_box;
mod floating_window_rooms;
mod keyboard_place;
mod layout_documents;
mod line_cards;
mod list_motion;
mod low_panes;
mod menu_motion;
mod menu_popup_geometry;
mod overscroll_band;
mod panel_contracts;
mod panel_localization;
mod reference_bold_text;
mod reference_fluid_ui;
mod reference_list_scroll;
mod reference_modal_commands;
mod reference_multibuffer;
mod reference_settings;
mod reference_upstream_fixes;
mod reference_windows;
mod rich_text_contracts;
mod script_screen_contracts;
mod scripted_assets;
mod settings_localization;
mod skin_pack;
mod skin_pack_reference;
mod sonnet_property_help;
mod sonnet_script_locale;
mod sonnet_scripted_properties;
mod tab_tear_reference;
mod table_form_contracts;
mod table_hit_mapping;
mod terminal_features;
mod terminal_fold_geometry;
mod terminal_panes;
mod terminal_transport;
mod text_scale_reference;
mod text_trim_reference;
mod title_menu_geometry;
mod tooling_reference;
mod tooling_transport;
mod touch_routing;
mod tree_dock_contracts;
mod tree_geometry_regression;
mod tree_key_routing;
mod ui_selection_refresh;
mod ui_window_scope;
mod whole_lines;
mod window_contracts;
