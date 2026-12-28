//! UISyntaxColors defaults and semantic fallbacks. Only explicitly assigned skin slots travel
//! with the copyable theme. Resolve the field at paint time so cached token spans remain reusable.
use super::Theme;
use horizon_core::Color;
use horizon_syntax::SyntaxKind::{self, *};

const LINE: usize = TypeParameter as usize + 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SyntaxOverrides {
    assigned: u64,
    colors: [u32; LINE + 1],
}

impl SyntaxOverrides {
    pub const NONE: Self = Self {
        assigned: 0,
        colors: [0; LINE + 1],
    };

    pub(crate) fn overlay(mut self, values: &std::collections::BTreeMap<String, Color>) -> Self {
        for (key, color) in values {
            let index = match key.as_str() {
                "line_number" => LINE,
                "name" => Name as usize,
                "keyword" => Keyword as usize,
                "property" => Property as usize,
                "call" => Call as usize,
                "text" => Text as usize,
                "number" => Number as usize,
                "comment" => Comment as usize,
                "punctuation" => Punctuation as usize,
                "directive" => Directive as usize,
                "declaration" => Declaration as usize,
                "builtin" => Builtin as usize,
                "type" => Type as usize,
                "constant" => Constant as usize,
                "reference" => Reference as usize,
                "escape" => Escape as usize,
                "markup" => Markup as usize,
                "operator" => Operator as usize,
                "bracket1" => Bracket1 as usize,
                "bracket2" => Bracket2 as usize,
                "bracket3" => Bracket3 as usize,
                "bracket4" => Bracket4 as usize,
                "bracket5" => Bracket5 as usize,
                "bracket6" => Bracket6 as usize,
                "control" => Control as usize,
                "enum_member" => EnumMember as usize,
                "named_constant" => NamedConstant as usize,
                "local" => Local as usize,
                "parameter" => Parameter as usize,
                "label" => Label as usize,
                "method" => Method as usize,
                "class" => Class as usize,
                "struct" => Struct as usize,
                "interface" => Interface as usize,
                "enum" => Enum as usize,
                "type_parameter" => TypeParameter as usize,

                _ => continue,
            };
            self.colors[index] = color.to_packed();
            self.assigned |= 1 << index;
        }
        self
    }

    fn get(&self, index: usize) -> Option<Color> {
        (self.assigned & (1 << index) != 0).then(|| Color::from_packed(self.colors[index]))
    }
}

pub(crate) struct SyntaxInk<'a> {
    overrides: &'a SyntaxOverrides,
    light: bool,
}

impl Theme {
    pub(crate) fn syntax_ink(&self, field: Color) -> SyntaxInk<'_> {
        SyntaxInk {
            overrides: &self.metrics.syntax,
            light: crate::skin::palette::light_field(field, self.surface),
        }
    }
    /// The color a kind of word has in the code editor, for code that is drawn somewhere else on `ground`.
    pub fn syntax_color(&self, kind: SyntaxKind, ground: Color) -> Color {
        self.syntax_ink(ground).color(kind)
    }
    pub(crate) fn line_number(&self) -> Color {
        self.metrics
            .syntax
            .get(LINE)
            .unwrap_or_else(|| self.text.with_alpha(self.text.a * 0.5))
    }
}

impl SyntaxInk<'_> {
    pub(crate) fn color(&self, kind: SyntaxKind) -> Color {
        if let Some(c) = self.overrides.get(kind as usize) {
            return c;
        }
        match kind {
            Local | Label => self.color(Name),
            Class | Struct | Interface | Enum | TypeParameter => self.color(Type),
            Method => self.color(Call),
            EnumMember | NamedConstant => self.color(Constant),
            Parameter => self.color(Declaration),
            Control => self.color(Keyword),
            Bracket4 | Bracket5 | Bracket6
                if self.overrides.assigned != 0
                    && self.color(Bracket1) == self.color(Bracket2)
                    && self.color(Bracket2) == self.color(Bracket3) =>
            {
                self.color(Bracket1)
            }
            Name => {
                if self.light {
                    Color::rgb(0.13, 0.15, 0.2)
                } else {
                    Color::rgb(0.84, 0.87, 0.93)
                }
            }
            Keyword => {
                if self.light {
                    Color::rgb(0.5, 0.12, 0.7)
                } else {
                    Color::rgb(0.78, 0.57, 0.95)
                }
            }
            Property => {
                if self.light {
                    Color::rgb(0.05, 0.35, 0.65)
                } else {
                    Color::rgb(0.49, 0.78, 0.98)
                }
            }
            Call => {
                if self.light {
                    Color::rgb(0.55, 0.36, 0.0)
                } else {
                    Color::rgb(0.98, 0.82, 0.48)
                }
            }
            Text => {
                if self.light {
                    Color::rgb(0.12, 0.45, 0.12)
                } else {
                    Color::rgb(0.62, 0.86, 0.55)
                }
            }
            Number => {
                if self.light {
                    Color::rgb(0.7, 0.26, 0.08)
                } else {
                    Color::rgb(0.98, 0.63, 0.47)
                }
            }
            Comment => {
                if self.light {
                    Color::rgb(0.38, 0.41, 0.46)
                } else {
                    Color::rgb(0.45, 0.5, 0.58)
                }
            }
            Punctuation => {
                if self.light {
                    Color::rgb(0.32, 0.35, 0.42)
                } else {
                    Color::rgb(0.6, 0.65, 0.74)
                }
            }
            Directive => {
                if self.light {
                    Color::rgb(0.65, 0.12, 0.42)
                } else {
                    Color::rgb(0.95, 0.55, 0.75)
                }
            }
            Declaration => {
                if self.light {
                    Color::rgb(0.0, 0.3, 0.55)
                } else {
                    Color::rgb(0.55, 0.88, 1.0)
                }
            }
            Builtin => {
                if self.light {
                    Color::rgb(0.55, 0.32, 0.0)
                } else {
                    Color::rgb(0.95, 0.72, 0.42)
                }
            }
            Type => {
                if self.light {
                    Color::rgb(0.0, 0.45, 0.4)
                } else {
                    Color::rgb(0.38, 0.85, 0.72)
                }
            }
            Constant => {
                if self.light {
                    Color::rgb(0.0, 0.28, 0.75)
                } else {
                    Color::rgb(0.45, 0.65, 1.0)
                }
            }
            Reference => {
                if self.light {
                    Color::rgb(0.55, 0.08, 0.55)
                } else {
                    Color::rgb(0.92, 0.62, 0.92)
                }
            }
            Escape => {
                if self.light {
                    Color::rgb(0.52, 0.36, 0.0)
                } else {
                    Color::rgb(0.95, 0.85, 0.5)
                }
            }
            Markup => {
                if self.light {
                    Color::rgb(0.28, 0.45, 0.28)
                } else {
                    Color::rgb(0.47, 0.68, 0.47)
                }
            }
            Operator => {
                if self.light {
                    Color::rgb(0.28, 0.31, 0.38)
                } else {
                    Color::rgb(0.72, 0.76, 0.86)
                }
            }
            Bracket1 => {
                if self.light {
                    Color::rgb(0.54, 0.38, 0.0)
                } else {
                    Color::rgb(1.0, 0.84, 0.0)
                }
            }
            Bracket2 => {
                if self.light {
                    Color::rgb(0.55, 0.15, 0.55)
                } else {
                    Color::rgb(0.85, 0.44, 0.84)
                }
            }
            Bracket3 => {
                if self.light {
                    Color::rgb(0.0, 0.36, 0.75)
                } else {
                    Color::rgb(0.09, 0.62, 1.0)
                }
            }
            Bracket4 => {
                if self.light {
                    Color::rgb(0.04, 0.48, 0.32)
                } else {
                    Color::rgb(0.32, 0.86, 0.64)
                }
            }
            Bracket5 => {
                if self.light {
                    Color::rgb(0.68, 0.22, 0.12)
                } else {
                    Color::rgb(0.98, 0.56, 0.44)
                }
            }
            Bracket6 => {
                if self.light {
                    Color::rgb(0.0, 0.44, 0.56)
                } else {
                    Color::rgb(0.42, 0.88, 0.96)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Ui, editor::CodeEditor, skin::SkinPack, code_preview::CodePreview};

    #[test]
    fn syntax_follows_the_field_even_on_a_contrasting_panel() {
        let theme = Theme::dark();
        let light = theme.syntax_ink(Color::WHITE);
        assert_eq!(light.color(Keyword), Color::rgb(0.5, 0.12, 0.7));
        assert_eq!(light.color(Method), light.color(Call));
        assert_eq!(light.color(Parameter), light.color(Declaration));
        assert_ne!(light.color(Bracket1), light.color(Bracket4));
        let transparent = theme.syntax_ink(Color::WHITE.with_alpha(0.0));
        assert_eq!(transparent.color(Keyword), Color::rgb(0.78, 0.57, 0.95));
    }

    #[test]
    fn attached_controls_follow_partial_skins_and_invalidate_on_syntax_only_changes() {
        let mut ui = Ui::new();
        let base = Theme::light();
        ui.set_theme(base);
        ui.add(CodeEditor::new("let x = 1;"));
        ui.add(CodePreview::new("let x = 1;"));
        let pack = SkinPack::from_hidl(
            "let skin = { syntax: { keyword: vec(1,0,0,1), line_number: vec(0,0,1,1) } };",
        )
        .unwrap();
        let custom = pack.apply_to_theme(&base);
        let mut plain = custom;
        plain.metrics.syntax = SyntaxOverrides::NONE;
        ui.set_theme(plain);
        let generation = ui.generation();
        ui.set_theme(custom);
        assert_ne!(ui.generation(), generation);
        assert_ne!(plain.fingerprint(), custom.fingerprint());
        let ink = ui.theme.syntax_ink(ui.theme.background);
        assert_eq!(ink.color(Control), Color::rgb(1., 0., 0.));
        assert_eq!(ink.color(Number), Color::rgb(0.7, 0.26, 0.08));
        assert_eq!(ui.theme.line_number(), Color::rgb(0., 0., 1.));
        ui.set_theme(Theme::dark());
        assert_eq!(
            ui.theme.syntax_ink(ui.theme.background).color(Number),
            Color::rgb(0.98, 0.63, 0.47)
        );
    }
}
