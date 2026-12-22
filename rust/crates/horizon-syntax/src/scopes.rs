use crate::SyntaxKind;

/// Maps TextMate scope stacks (e.g. `["source.cs", "comment.line.double-slash.cs"]`)
/// to Horizon [`SyntaxKind`] values using longest-prefix matching.
///
/// Mirrors C# `Horizon.UI.Scripting.SyntaxScopes`.
pub struct SyntaxScopes;

// Ordered longest-prefix first so e.g. `entity.name.function.preprocessor`
// matches before `entity.name.function`.
const SCOPE_KINDS: &[(&str, SyntaxKind)] = &[
    ("entity.name.function.preprocessor", SyntaxKind::Constant),
    (
        "punctuation.support.type.property-name",
        SyntaxKind::Property,
    ),
    ("punctuation.definition.directive", SyntaxKind::Directive),
    ("punctuation.definition.comment", SyntaxKind::Comment),
    ("punctuation.definition.heading", SyntaxKind::Declaration),
    ("punctuation.definition.string", SyntaxKind::Text),
    ("punctuation.definition.italic", SyntaxKind::Property),
    ("punctuation.definition.bold", SyntaxKind::Keyword),
    ("punctuation.definition.list", SyntaxKind::Operator),
    ("keyword.operator.logical.python", SyntaxKind::Keyword),
    ("keyword.operator.expression", SyntaxKind::Keyword),
    ("keyword.operator.wordlike", SyntaxKind::Keyword),
    ("keyword.operator.delete", SyntaxKind::Keyword),
    ("keyword.operator.new", SyntaxKind::Keyword),
    ("keyword.other.preprocessor", SyntaxKind::Directive),
    ("keyword.control.directive", SyntaxKind::Directive),
    ("variable.other.object.property", SyntaxKind::Property),
    ("variable.other.enummember", SyntaxKind::Constant),
    ("variable.other.constant", SyntaxKind::Constant),
    ("variable.other.property", SyntaxKind::Property),
    ("variable.other.member", SyntaxKind::Property),
    ("variable.other.field", SyntaxKind::Property),
    ("support.type.property-name", SyntaxKind::Property),
    ("support.function.builtin", SyntaxKind::Builtin),
    ("entity.other.inherited-class", SyntaxKind::Type),
    ("entity.other.attribute-name", SyntaxKind::Property),
    ("entity.name.scope-resolution", SyntaxKind::Type),
    ("entity.name.namespace", SyntaxKind::Type),
    ("entity.name.interface", SyntaxKind::Type),
    ("entity.name.function", SyntaxKind::Call),
    ("entity.name.constant", SyntaxKind::Constant),
    ("entity.name.selector", SyntaxKind::Call),
    ("entity.name.struct", SyntaxKind::Type),
    ("entity.name.class", SyntaxKind::Type),
    ("entity.name.enum", SyntaxKind::Type),
    ("entity.name.type", SyntaxKind::Type),
    ("entity.name.tag", SyntaxKind::Keyword),
    ("constant.other.placeholder", SyntaxKind::Markup),
    ("constant.character.escape", SyntaxKind::Escape),
    ("meta.function-call.generic", SyntaxKind::Call),
    ("keyword.preprocessor", SyntaxKind::Directive),
    ("keyword.other.unit", SyntaxKind::Number),
    ("variable.parameter", SyntaxKind::Declaration),
    ("markup.strikethrough", SyntaxKind::Comment),
    ("markup.fenced_code", SyntaxKind::Text),
    ("markup.inline.raw", SyntaxKind::Text),
    ("markup.underline", SyntaxKind::Reference),
    ("markup.inserted", SyntaxKind::Text),
    ("markup.heading", SyntaxKind::Declaration),
    ("markup.changed", SyntaxKind::Property),
    ("markup.deleted", SyntaxKind::Number),
    ("markup.italic", SyntaxKind::Property),
    ("markup.quote", SyntaxKind::Comment),
    ("markup.bold", SyntaxKind::Keyword),
    ("markup.raw", SyntaxKind::Text),
    ("meta.preprocessor", SyntaxKind::Directive),
    ("constant.character", SyntaxKind::Text),
    ("constant.language", SyntaxKind::Constant),
    ("constant.numeric", SyntaxKind::Number),
    ("string.other.link", SyntaxKind::Reference),
    ("variable.language", SyntaxKind::Keyword),
    ("variable.function", SyntaxKind::Call),
    ("support.function", SyntaxKind::Call),
    ("support.constant", SyntaxKind::Constant),
    ("support.class", SyntaxKind::Type),
    ("support.type", SyntaxKind::Type),
    ("keyword.operator", SyntaxKind::Operator),
    ("keyword.control", SyntaxKind::Control),
    ("punctuation", SyntaxKind::Punctuation),
    ("entity.name", SyntaxKind::Declaration),
    ("constant", SyntaxKind::Constant),
    ("variable", SyntaxKind::Name),
    ("keyword", SyntaxKind::Keyword),
    ("storage", SyntaxKind::Keyword),
    ("support", SyntaxKind::Builtin),
    ("comment", SyntaxKind::Comment),
    ("invalid", SyntaxKind::Number),
    ("string", SyntaxKind::Text),
];

impl SyntaxScopes {
    /// Resolves the [`SyntaxKind`] for a token's scope stack (outermost first).
    #[must_use]
    pub fn kind_of(scopes: &[&str]) -> SyntaxKind {
        for &scope in scopes.iter().skip(1) {
            if scope_matches(scope, "comment") {
                return SyntaxKind::Comment;
            }
        }
        for &scope in scopes.iter().skip(1).rev() {
            if let Some(kind) = Self::lookup(scope) {
                return kind;
            }
        }
        SyntaxKind::Name
    }

    /// Returns `true` when brackets inside this scope stack belong to code structure
    /// rather than strings, comments, or markdown markup.
    #[must_use]
    pub fn holds_brackets(scopes: &[&str]) -> bool {
        for &scope in scopes.iter().skip(1) {
            if scope_matches(scope, "string")
                || scope_matches(scope, "comment")
                || scope.starts_with("markup.")
            {
                return false;
            }
        }
        true
    }

    /// Returns `true` when `kind` represents an identifier/name category that semantic
    /// overlays or language-specific lexers may refine.
    #[must_use]
    pub const fn is_name(kind: SyntaxKind) -> bool {
        matches!(
            kind,
            SyntaxKind::Name
                | SyntaxKind::Property
                | SyntaxKind::Call
                | SyntaxKind::Declaration
                | SyntaxKind::Builtin
                | SyntaxKind::Type
                | SyntaxKind::Keyword
                | SyntaxKind::Control
                | SyntaxKind::Constant
                | SyntaxKind::EnumMember
                | SyntaxKind::NamedConstant
                | SyntaxKind::Local
                | SyntaxKind::Parameter
                | SyntaxKind::Label
                | SyntaxKind::Method
                | SyntaxKind::Class
                | SyntaxKind::Struct
                | SyntaxKind::Interface
                | SyntaxKind::Enum
                | SyntaxKind::TypeParameter
        )
    }

    #[must_use]
    pub fn lookup(scope: &str) -> Option<SyntaxKind> {
        for &(prefix, kind) in SCOPE_KINDS {
            if scope_matches(scope, prefix) {
                return Some(kind);
            }
        }
        None
    }
}

#[inline]
fn scope_matches(scope: &str, prefix: &str) -> bool {
    scope.starts_with(prefix)
        && (scope.len() == prefix.len() || scope.as_bytes()[prefix.len()] == b'.')
}
