//! The icons of the controls and of tools. Those of a kind of entity, of a tool and of a state are drawn for Horizon
//! (`Horizon/Assets/fonts/horizon_icons/icons.txt`), the usual ones of any program come from the Codicons.

use std::sync::LazyLock;

use horizon_graphics::Font;

use crate::display::{CODICONS, codicon_char};

/// An icon, which is a character of a font of icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Icon {
    set: Set,
    glyph: char,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Set {
    Horizon,
    Codicons,
}

/// The first character of the icons of Horizon.
const FIRST: u32 = 0xE000;

macro_rules! icons {
    (drawn { $($drawn:ident $name:literal,)* } usual { $($usual:ident $codicon:literal,)* }) => {
        /// The names in the file of the drawn ones, in the order of the characters.
        const DRAWN: &[&str] = &[$($name),*];

        impl Icon {
            $(pub const $drawn: Self = drawn($name);)*
            $(pub const $usual: Self = usual($codicon);)*

            /// Those that have a name here.
            pub const ALL: &[Self] = &[$(Self::$drawn,)* $(Self::$usual,)*];
        }
    };
}

icons! {
    drawn {
        TERRAIN "terrain", WATER "water", SKY "sky", PLANTS "plants", CAMERA "camera", LIGHT "light", SUN "sun", GROUP "group",
        PREFAB "prefab", PERSON "person", SCENE "scene", MESH "mesh", BLOCK "block", SPRITE "sprite", LAYOUT "layout", SOUND "sound",
        PARTICLES "particles", BODY "body", COLLIDER "collider", PATH "path", JOINT "joint", PROBE "probe", CLIP "clip",
        ENTITY "entity", SCRIPT "script", MATERIAL "material", CLOUD "cloud", SELECT "select", MOVE "move", ROTATE "rotate",
        SCALE "scale", HAND "hand", FRAME "frame", TRANSFORM "transform", BRUSH "brush", SNAP "snap", MARKER "marker",
        MEASURE "measure", CHART "chart", EYE "eye", EYE_OFF "eye_off", LOCK "lock",
        HAIR_COMB "hair_comb", HAIR_CUT "hair_cut", HAIR_GROW "hair_grow", HAIR_THICKEN "hair_thicken", HAIR_THIN "hair_thin",
        HAIR_CLUMP "hair_clump", HAIR_WAVE "hair_wave", HAIR_FRIZZ "hair_frizz", HAIR_SMOOTH "hair_smooth",
        HAIR_HANDLES "hair_handles", HAIR_PART "hair_part", HAIR_TIE "hair_tie",
    }
    usual {
        DOWN "chevron_down", RIGHT "chevron_right", LEFT "chevron_left", SEARCH "search", ADD "add", CLOSE "close", CHECK "check", PLAY "play",
        PAUSE "debug_pause", STOP "debug_stop", STEP "debug_step_over", BACK "debug_step_back", CONTINUE "debug_continue", STEP_INTO "debug_step_into", STEP_OUT "debug_step_out",
        REVERSE "debug_reverse_continue", AGAIN "debug_restart", HEAT "flame", STOP_POINT "debug_breakpoint_data",
        MORE "ellipsis", GEAR "settings_gear", WARNING "warning", SAVE "save", FILE "file", FOLDER "folder", LAYERS "layers", RECORD "record", KEYS "record_keys",
        RESET "discard", TRASH "trash", EDIT "edit", OPEN "go_to_file", LIST "list_flat", CARDS "gripper",
        DOCK "sign_in", DASH "dash", ERROR "error", UP "chevron_up", ARROW_LEFT "arrow_left", ARROW_RIGHT "arrow_right",
        ARROW_UP "arrow_up", ARROW_DOWN "arrow_down", FILES "files", GIT "source_control", AGENT "robot", OUTLINE "list_tree",
        DEBUG "debug_alt", TESTS "beaker", EXTENSIONS "extensions", CODE "code", PACKAGE "package", TERMINAL "terminal",
        SPLIT "split_horizontal", PREVIEW "open_preview", OWN_WINDOW "link_external", WHOLE "screen_full", USUAL "screen_normal", INFO "info", FILTER "filter", HINT "lightbulb", COLOR "symbol_color", CALCULATION "symbol_operator",
        REFRESH "refresh", SYNC "sync", BRANCH "git_branch", MERGE "git_merge", COMMIT "git_commit", REPOSITORY "repo", ARCHIVE "archive", COPY "copy",
        CLOCK "clock", RING "circle_outline", KEY "key", DATABASE "database", SERVER "server", TABLE "table", COLUMN "symbol_field",
    }
}

const fn is_same(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// One of the drawn ones. A name that isn't there doesn't compile.
const fn drawn(name: &str) -> Icon {
    let mut at = 0;
    while !is_same(DRAWN[at], name) {
        at += 1;
    }
    let glyph = char::from_u32(FIRST + at as u32).expect("a character for own use");
    Icon {
        set: Set::Horizon,
        glyph,
    }
}

const fn usual(name: &str) -> Icon {
    let mut at = 0;
    while !is_same(CODICONS[at].0, name) {
        at += 1;
    }
    let glyph = char::from_u32(CODICONS[at].1 as u32).expect("a character for own use");
    Icon {
        set: Set::Codicons,
        glyph,
    }
}

static HORIZON: LazyLock<Font> = LazyLock::new(|| {
    let file =
        include_bytes!("../../../../../Horizon/Assets/fonts/horizon_icons/horizon_icons.ttf");
    Font::from_bytes(&file[..]).expect("the icons are a font")
});
static USUAL: LazyLock<Font> = LazyLock::new(Font::icons);

impl Icon {
    /// The icon with this name, for a name out of a file or of a language server. Those of Horizon come first, then the
    /// Codicons, whose words may be joined with `-` as well as with `_`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        match DRAWN
            .iter()
            .position(|known| known.eq_ignore_ascii_case(name))
        {
            Some(at) => char::from_u32(FIRST + at as u32).map(|glyph| Self {
                set: Set::Horizon,
                glyph,
            }),
            None => codicon_char(name).map(|glyph| Self {
                set: Set::Codicons,
                glyph,
            }),
        }
    }

    /// The Codicon with this character, as a layout writes it in front of a label.
    #[must_use]
    pub const fn codicon(glyph: char) -> Self {
        Self {
            set: Set::Codicons,
            glyph,
        }
    }

    /// The font it is in and its character.
    #[must_use]
    pub fn glyph(self) -> (&'static Font, char) {
        let font = match self.set {
            Set::Horizon => &HORIZON,
            Set::Codicons => &USUAL,
        };
        (font, self.glyph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_has_a_glyph_and_the_drawn_ones_are_in_the_order_of_their_file() {
        for icon in Icon::ALL {
            let (font, glyph) = icon.glyph();
            assert!(font.has_glyph(glyph), "{icon:?}");
        }
        let file = include_str!("../../../../../Horizon/Assets/fonts/horizon_icons/icons.txt");
        let lines = file.lines().filter(|line| !line.starts_with('#'));
        let names: Vec<_> = lines
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        assert_eq!(names, DRAWN);
    }

    #[test]
    fn an_icon_is_found_by_its_name() {
        assert_eq!(Icon::named("terrain"), Some(Icon::TERRAIN));
        assert_eq!(Icon::named("source-control"), Some(Icon::GIT));
        assert_eq!(Icon::named("no icon"), None);
    }
}
