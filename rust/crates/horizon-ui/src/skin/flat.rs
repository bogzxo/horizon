//! The flat skin and its themes as text, for a program that carries them in itself.

/// The skin and each of its themes, with the path that a resolver knows it by.
pub const FLAT: &[(&str, &str)] = &[
    (
        "flat/skin.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/skin.hor"),
    ),
    (
        "flat/themes/dark.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/dark.hor"),
    ),
    (
        "flat/themes/graphite.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/graphite.hor"),
    ),
    (
        "flat/themes/horizon.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/horizon.hor"),
    ),
    (
        "flat/themes/light.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/light.hor"),
    ),
    (
        "flat/themes/midnight.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/midnight.hor"),
    ),
    (
        "flat/themes/slate.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/slate.hor"),
    ),
    (
        "flat/themes/sunset.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/sunset.hor"),
    ),
    (
        "flat/themes/visual_studio.hor",
        include_str!("../../../../../Horizon/Assets/uix/flat/themes/visual_studio.hor"),
    ),
];
