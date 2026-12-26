//! Independent syntax highlighter for Horizon editor/tooling use.
//!
//! Provides byte-span highlighting per line with multiline incremental state,
//! HIDL color swatches & art markup, comment TODO extraction, semantic
//! highlighting overlays, TextMate grammar support, asset-driven language
//! detection, Markdown fence delegation, and scope/indent guides.

use std::sync::Arc;

mod bundled;
mod css_colors;
pub mod guides;
pub mod hidl;
mod hidl_lex;
mod json;
pub mod registry;
pub mod scopes;
pub mod semantic;
pub mod textmate;
mod textmate_regex;
mod tm_engine;
mod unicode_props;
mod unusual;

pub use css_colors::{css_color_like, extract_css_swatches_lines};
pub use guides::{
    BracketScope, IndentGuide, enclosing_bracket_scope, indent_guides, same_brackets_on_line,
};
pub use hidl::{
    HidlArt, HidlArtKind, HidlSwatch, TodoItem, TodoTag, extract_hidl_art, extract_hidl_art_lines,
    extract_hidl_swatches, extract_hidl_swatches_lines, extract_shader_swatches,
    extract_shader_swatches_lines, extract_todos, extract_todos_lines,
};
pub use registry::{CodeLanguage, LanguageRegistry, PLAIN_TEXT, without_backup_suffix};
pub use scopes::SyntaxScopes;
pub use semantic::{KeptPiece, SemanticIndex, SemanticOverlay, SemanticSpan};
pub use textmate::{
    CaptureRule, D_TMLANGUAGE_JSON, GrammarError, GrammarRule, HIDL_TMLANGUAGE_JSON, LineTokens,
    ReadPart, RuleStackState, TOML_TMLANGUAGE_JSON, TextMateGrammar, TextMateHighlighter,
    UnreadPart, UnsupportedPattern,
};
pub use unusual::{Unusual, UnusualCharacter, unusual_characters};

/// Byte span within a single line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyntaxSpan {
    /// Byte offset from the start of the line.
    pub start: usize,
    /// Length in bytes.
    pub length: usize,
    /// Semantic kind used for coloring.
    pub kind: SyntaxKind,
    /// Extra semantic flags.
    pub modifiers: SyntaxModifiers,
}

impl SyntaxSpan {
    #[must_use]
    pub const fn new(start: usize, length: usize, kind: SyntaxKind) -> Self {
        Self {
            start,
            length,
            kind,
            modifiers: SyntaxModifiers::NONE,
        }
    }

    #[must_use]
    pub const fn with_modifiers(mut self, modifiers: SyntaxModifiers) -> Self {
        self.modifiers = modifiers;
        self
    }

    #[must_use]
    pub const fn end(self) -> usize {
        self.start + self.length
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct SyntaxModifiers(u8);

impl SyntaxModifiers {
    pub const NONE: Self = Self(0);
    pub const STATIC: Self = Self(1 << 0);
    pub const READONLY: Self = Self(1 << 1);
    pub const MUTABLE: Self = Self(1 << 2);
    pub const DEPRECATED: Self = Self(1 << 3);
    pub const DECLARATION: Self = Self(1 << 4);

    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[must_use]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[must_use]
    pub const fn bits(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SyntaxKind {
    Name,
    Keyword,
    Property,
    Call,
    Text,
    Number,
    Comment,
    Punctuation,
    Directive,
    Declaration,
    Builtin,
    Type,
    Constant,
    Reference,
    Escape,
    Markup,
    Operator,
    Bracket1,
    Bracket2,
    Bracket3,
    Bracket4,
    Bracket5,
    Bracket6,
    Control,
    EnumMember,
    NamedConstant,
    Local,
    Parameter,
    Label,
    Method,
    Class,
    Struct,
    Interface,
    Enum,
    TypeParameter,
}

impl SyntaxKind {
    #[must_use]
    pub const fn is_bracket(self) -> bool {
        matches!(
            self,
            Self::Bracket1
                | Self::Bracket2
                | Self::Bracket3
                | Self::Bracket4
                | Self::Bracket5
                | Self::Bracket6
        )
    }
}

/// Multiline lexer state carried across lines.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct LineState {
    pub block_comment_depth: u16,
    pub in_string: Option<StringDelimiter>,
    /// When inside a template, number of `{` braces opened for expressions.
    pub template_expr_brace_depth: i16,
    pub in_template: bool,
    /// HIDL: the delimiter and expression brace depth of each enclosing template.
    pub template_parents: Vec<(StringDelimiter, i16)>,
    /// Bracket nesting depth at line start (used for bracket coloring).
    pub bracket_depth: i32,
    /// Markdown fenced code block (``` or ~~~).
    pub in_fenced_code: bool,
    pub fence_char: u8,
    pub fence_len: u8,
    /// Active language parsed from an opening Markdown fence info string.
    pub fence_language: Option<Language>,
    /// Nested lexer state inside a delegated Markdown fenced code block.
    pub fence_state: Option<Box<LineState>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringDelimiter {
    Double,
    Single,
    Backtick,
    TripleDouble,
    TripleSingle,
}

impl LineState {
    #[must_use]
    pub fn is_plain(&self) -> bool {
        self.block_comment_depth == 0
            && self.in_string.is_none()
            && !self.in_template
            && self.template_parents.is_empty()
            && self.template_expr_brace_depth == 0
            && !self.in_fenced_code
            && self.fence_language.is_none()
            && self.fence_state.is_none()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HighlightedLine {
    pub spans: Vec<SyntaxSpan>,
    pub end_state: LineState,
}

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct HighlightResult {
    /// One span list per source line.
    pub lines: Vec<Vec<SyntaxSpan>>,
    /// State at the start of each line; length is `lines.len() + 1`.
    pub states: Vec<LineState>,
}

impl HighlightResult {
    #[must_use]
    pub fn line(&self, index: usize) -> Option<&[SyntaxSpan]> {
        self.lines.get(index).map(Vec::as_slice)
    }
}

/// Incremental highlight result sharing immutable line span slices across edits.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct SharedHighlightResult {
    /// One shared span slice per source line.
    pub lines: Vec<Arc<[SyntaxSpan]>>,
    /// State at the start of each line; length is `lines.len() + 1`.
    pub states: Vec<LineState>,
}

impl SharedHighlightResult {
    #[must_use]
    pub fn line(&self, index: usize) -> Option<&[SyntaxSpan]> {
        self.lines.get(index).map(Arc::as_ref)
    }

    #[must_use]
    pub fn to_highlight_result(&self) -> HighlightResult {
        HighlightResult {
            lines: self.lines.iter().map(|s| s.to_vec()).collect(),
            states: self.states.clone(),
        }
    }
}

/// Describes an edit in line terms for incremental highlighting.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct TextEdit {
    pub start_line: usize,
    pub old_end_line: usize,
    pub new_end_line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    Hidl,
    Rust,
    CSharp,
    Wgsl,
    Slang,
    Markdown,
    Json,
    Toml,
    Python,
    JavaScript,
    TypeScript,
    D,
    Xml,
    Html,
    Css,
    Shell,
    Ini,
    Diff,
}

impl Language {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Hidl => "HIDL",
            Self::Rust => "Rust",
            Self::CSharp => "C#",
            Self::Wgsl => "WGSL",
            Self::Slang => "Slang",
            Self::Markdown => "Markdown",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::D => "D",
            Self::Xml => "XML",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Shell => "Shell",
            Self::Ini => "INI",
            Self::Diff => "Diff",
        }
    }

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Hidl => "hidl",
            Self::Rust => "rust",
            Self::CSharp => "csharp",
            Self::Wgsl => "wgsl",
            Self::Slang => "slang",
            Self::Markdown => "markdown",
            Self::Json => "json",
            Self::Toml => "toml",
            Self::Python => "python",
            Self::JavaScript => "javascript",
            Self::TypeScript => "typescript",
            Self::D => "d",
            Self::Xml => "xml",
            Self::Html => "html",
            Self::Css => "css",
            Self::Shell => "shell",
            Self::Ini => "ini",
            Self::Diff => "diff",
        }
    }

    /// The TextMate scope name of the grammar that highlights this language. WGSL has none among the packaged grammars,
    /// so `LanguageRegistry::textmate_for_scope` answers `None` for it.
    #[must_use]
    pub const fn textmate_scope(self) -> &'static str {
        match self {
            Self::Hidl => "source.hidl",
            Self::Rust => "source.rust",
            Self::CSharp => "source.cs",
            Self::Wgsl => "source.wgsl",
            Self::Slang => "source.hlsl",
            Self::Markdown => "text.html.markdown",
            Self::Json => "source.json",
            Self::Toml => "source.toml",
            Self::Python => "source.python",
            Self::JavaScript => "source.js",
            Self::TypeScript => "source.ts",
            Self::D => "source.d",
            Self::Xml => "text.xml",
            Self::Html => "text.html.derivative",
            Self::Css => "source.css",
            Self::Shell => "source.shell",
            Self::Ini => "source.ini",
            Self::Diff => "source.diff",
        }
    }

    #[must_use]
    pub fn from_extension(ext: &str) -> Option<Self> {
        let ext = ext.strip_prefix('.').unwrap_or(ext);
        match ext.to_ascii_lowercase().as_str() {
            "hor" | "jab" | "hex-workspace" => Some(Self::Hidl),
            "rs" => Some(Self::Rust),
            "cs" => Some(Self::CSharp),
            "wgsl" => Some(Self::Wgsl),
            "slang" | "hlsl" | "hlsli" | "usf" | "ush" => Some(Self::Slang),
            "md" | "markdown" => Some(Self::Markdown),
            "json" | "jsonc" => Some(Self::Json),
            "toml" => Some(Self::Toml),
            "py" => Some(Self::Python),
            "js" | "mjs" | "cjs" | "jsx" => Some(Self::JavaScript),
            "ts" | "mts" | "cts" | "tsx" => Some(Self::TypeScript),
            "d" | "di" => Some(Self::D),
            "xml" | "csproj" | "props" | "targets" | "axaml" | "xaml" | "svg" | "plist" => {
                Some(Self::Xml)
            }
            "html" | "htm" | "xhtml" => Some(Self::Html),
            "css" | "scss" | "less" => Some(Self::Css),
            "sh" | "bash" | "zsh" | "fish" => Some(Self::Shell),
            "ini" | "cfg" | "conf" => Some(Self::Ini),
            "diff" | "patch" => Some(Self::Diff),
            _ => None,
        }
    }

    #[must_use]
    pub fn from_language_id(id: &str) -> Option<Self> {
        match id.to_ascii_lowercase().as_str() {
            "hidl" => Some(Self::Hidl),
            "rust" | "rs" => Some(Self::Rust),
            "csharp" | "c#" | "cs" => Some(Self::CSharp),
            "wgsl" => Some(Self::Wgsl),
            "slang" | "hlsl" => Some(Self::Slang),
            "markdown" | "md" => Some(Self::Markdown),
            "json" | "jsonc" => Some(Self::Json),
            "toml" => Some(Self::Toml),
            "python" | "py" => Some(Self::Python),
            "javascript" | "js" | "jsx" => Some(Self::JavaScript),
            "typescript" | "ts" | "tsx" => Some(Self::TypeScript),
            "d" | "dlang" => Some(Self::D),
            "xml" | "xaml" | "axaml" | "svg" => Some(Self::Xml),
            "html" | "htm" => Some(Self::Html),
            "css" | "scss" | "less" => Some(Self::Css),
            "shell" | "sh" | "bash" | "zsh" | "shellscript" => Some(Self::Shell),
            "ini" | "conf" | "cfg" => Some(Self::Ini),
            "diff" | "patch" => Some(Self::Diff),
            _ => None,
        }
    }

    /// Parses the language from a Markdown fenced code block info string (e.g. ```` ```rs,no_run ````).
    #[must_use]
    pub fn from_fence_info(info: &str) -> Option<Self> {
        let token = info
            .trim()
            .split(|c: char| c.is_whitespace() || matches!(c, ',' | '{' | '('))
            .next()?;
        if token.is_empty() {
            return None;
        }
        Self::from_language_id(token).or_else(|| Self::from_extension(token))
    }

    #[must_use]
    pub fn from_path(path: &str) -> Option<Self> {
        let ext = std::path::Path::new(path).extension()?.to_str()?;
        Self::from_extension(ext)
    }
}

#[derive(Clone, Debug)]
struct LanguageDef {
    keywords: &'static [&'static str],
    control_keywords: &'static [&'static str],
    type_keywords: &'static [&'static str],
    constants: &'static [&'static str],
    builtins: &'static [&'static str],
    line_comment: Option<&'static str>,
    block_comment: Option<(&'static str, &'static str)>,
    // string kinds supported
    double_string: bool,
    single_string: bool,
    backtick_string: bool,
    triple_double: bool,
    triple_single: bool,
    number_prefixes: bool,
    line_directive_prefix: Option<char>,
}

fn def_for(lang: Language) -> LanguageDef {
    match lang {
        Language::Hidl => LanguageDef {
            keywords: &["let", "const", "func", "new", "delete", "in"],
            control_keywords: &[
                "if", "else", "while", "do", "for", "return", "break", "continue",
            ],
            type_keywords: &[],
            constants: &["true", "false", "null"],
            builtins: &[
                "compositor",
                "version",
                "reset",
                "to_text",
                "keys",
                "values",
                "has",
                "entries",
                "range",
                "print",
                "merge",
                "error",
                "include",
                "defined",
                "definition",
                "text",
                "number",
                "format",
                "typeof",
                "len",
                "math",
                "vec",
            ],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: false,
            backtick_string: true,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: Some('#'),
        },
        Language::Rust => LanguageDef {
            keywords: &[
                "as", "async", "await", "const", "crate", "dyn", "enum", "extern", "fn", "impl",
                "let", "mod", "move", "mut", "pub", "ref", "self", "Self", "static", "struct",
                "super", "trait", "type", "unsafe", "use", "where", "union", "macro",
            ],
            control_keywords: &[
                "if", "else", "match", "loop", "while", "for", "in", "return", "break", "continue",
            ],
            type_keywords: &[
                "bool", "char", "str", "usize", "isize", "u8", "u16", "u32", "u64", "u128", "i8",
                "i16", "i32", "i64", "i128", "f32", "f64", "String", "Option", "Result", "Vec",
                "Box", "Rc", "Arc", "Some", "None", "Ok", "Err",
            ],
            constants: &["true", "false"],
            builtins: &[
                "println",
                "eprintln",
                "format",
                "panic",
                "dbg",
                "vec",
                "todo",
                "unimplemented",
            ],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: true, // char literals / lifetimes handled specially
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: None,
        },
        Language::CSharp => LanguageDef {
            keywords: &[
                "namespace",
                "using",
                "class",
                "struct",
                "interface",
                "enum",
                "record",
                "delegate",
                "public",
                "private",
                "protected",
                "internal",
                "static",
                "readonly",
                "const",
                "new",
                "virtual",
                "override",
                "abstract",
                "sealed",
                "partial",
                "async",
                "await",
                "var",
                "get",
                "set",
                "init",
                "value",
                "this",
                "base",
                "params",
                "out",
                "ref",
                "in",
                "is",
                "as",
                "typeof",
                "nameof",
                "default",
                "with",
                "required",
                "global",
                "file",
                "operator",
                "implicit",
                "explicit",
                "event",
                "where",
                "when",
                "yield",
                "lock",
            ],
            control_keywords: &[
                "if", "else", "switch", "case", "for", "foreach", "while", "do", "break",
                "continue", "return", "throw", "try", "catch", "finally", "goto",
            ],
            type_keywords: &[
                "void", "bool", "byte", "sbyte", "short", "ushort", "int", "uint", "long", "ulong",
                "float", "double", "decimal", "char", "string", "object", "dynamic", "nint",
                "nuint",
            ],
            constants: &["true", "false", "null"],
            builtins: &[],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: true,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: Some('#'),
        },
        Language::Wgsl => LanguageDef {
            keywords: &[
                "fn",
                "let",
                "var",
                "const",
                "struct",
                "type",
                "alias",
                "override",
                "enable",
                "requires",
                "diagnostic",
            ],
            control_keywords: &[
                "if", "else", "for", "while", "loop", "switch", "case", "default", "break",
                "continue", "return", "discard",
            ],
            type_keywords: &[
                "bool",
                "i32",
                "u32",
                "f32",
                "f16",
                "vec2",
                "vec3",
                "vec4",
                "vec2i",
                "vec3i",
                "vec4i",
                "vec2u",
                "vec3u",
                "vec4u",
                "vec2f",
                "vec3f",
                "vec4f",
                "vec2h",
                "vec3h",
                "vec4h",
                "mat2x2",
                "mat2x3",
                "mat2x4",
                "mat3x2",
                "mat3x3",
                "mat3x4",
                "mat4x2",
                "mat4x3",
                "mat4x4",
                "mat2x2f",
                "mat3x3f",
                "mat4x4f",
                "array",
                "atomic",
                "texture_2d",
                "texture_3d",
                "texture_cube",
                "texture_multisampled_2d",
                "texture_storage_2d",
                "texture_depth_2d",
                "sampler",
                "sampler_comparison",
            ],
            constants: &["true", "false"],
            builtins: &[
                "abs",
                "min",
                "max",
                "clamp",
                "dot",
                "cross",
                "normalize",
                "length",
                "distance",
                "mix",
                "select",
                "saturate",
                "step",
                "smoothstep",
                "vec2",
                "vec3",
                "vec4",
                "textureSample",
                "textureSampleLevel",
                "textureLoad",
                "textureStore",
            ],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: false,
            single_string: false,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: Some('@'),
        },
        Language::Slang => LanguageDef {
            keywords: &[
                "struct",
                "interface",
                "extension",
                "typealias",
                "typedef",
                "namespace",
                "import",
                "module",
                "public",
                "internal",
                "private",
                "static",
                "const",
                "uniform",
                "in",
                "out",
                "inout",
                "let",
                "var",
                "func",
                "property",
                "get",
                "set",
                "where",
                "associatedtype",
                "cbuffer",
                "register",
                "packoffset",
                "enum",
            ],
            control_keywords: &[
                "if", "else", "for", "while", "do", "switch", "case", "default", "break",
                "continue", "return", "discard",
            ],
            type_keywords: &[
                "void",
                "bool",
                "int",
                "uint",
                "int16_t",
                "uint16_t",
                "int64_t",
                "uint64_t",
                "half",
                "float",
                "double",
                "float2",
                "float3",
                "float4",
                "float2x2",
                "float3x3",
                "float4x4",
                "half2",
                "half3",
                "half4",
                "int2",
                "int3",
                "int4",
                "uint2",
                "uint3",
                "uint4",
                "bool2",
                "bool3",
                "bool4",
                "Texture2D",
                "Texture3D",
                "TextureCube",
                "RWTexture2D",
                "SamplerState",
                "SamplerComparisonState",
                "StructuredBuffer",
                "RWStructuredBuffer",
                "ByteAddressBuffer",
                "RWByteAddressBuffer",
            ],
            constants: &["true", "false", "null"],
            builtins: &[
                "abs",
                "saturate",
                "lerp",
                "dot",
                "cross",
                "normalize",
                "mul",
                "transpose",
                "min",
                "max",
                "clamp",
                "step",
                "smoothstep",
                "asfloat",
                "asuint",
                "asint",
            ],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: false,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: Some('#'),
        },
        Language::Markdown => LanguageDef {
            keywords: &[],
            control_keywords: &[],
            type_keywords: &[],
            constants: &[],
            builtins: &[],
            line_comment: None,
            block_comment: None,
            double_string: false,
            single_string: false,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: None,
        },
        Language::Json => LanguageDef {
            keywords: &[],
            control_keywords: &[],
            type_keywords: &[],
            constants: &["true", "false", "null"],
            builtins: &[],
            line_comment: None,
            block_comment: None,
            double_string: true,
            single_string: false,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: None,
        },
        Language::Toml => LanguageDef {
            keywords: &[],
            control_keywords: &[],
            type_keywords: &[],
            constants: &["true", "false", "inf", "nan"],
            builtins: &[],
            line_comment: Some("#"),
            block_comment: None,
            double_string: true,
            single_string: true,
            backtick_string: false,
            triple_double: true,
            triple_single: true,
            number_prefixes: true,
            line_directive_prefix: None,
        },
        Language::Python => LanguageDef {
            keywords: &[
                "def", "class", "lambda", "import", "from", "as", "global", "nonlocal", "async",
                "await", "with", "assert", "del", "pass", "raise", "yield", "in", "is", "not",
                "and", "or",
            ],
            control_keywords: &[
                "if", "elif", "else", "for", "while", "break", "continue", "return", "try",
                "except", "finally", "match", "case",
            ],
            type_keywords: &[],
            constants: &["True", "False", "None"],
            builtins: &[
                "print",
                "len",
                "range",
                "list",
                "dict",
                "set",
                "tuple",
                "int",
                "float",
                "str",
                "bool",
                "enumerate",
                "zip",
                "isinstance",
                "open",
                "super",
                "type",
                "min",
                "max",
                "sum",
            ],
            line_comment: Some("#"),
            block_comment: None,
            double_string: true,
            single_string: true,
            backtick_string: false,
            triple_double: true,
            triple_single: true,
            number_prefixes: true,
            line_directive_prefix: Some('@'), // decorator
        },
        Language::JavaScript | Language::TypeScript => LanguageDef {
            keywords: &[
                "function",
                "const",
                "let",
                "var",
                "class",
                "extends",
                "new",
                "delete",
                "typeof",
                "instanceof",
                "void",
                "import",
                "from",
                "export",
                "default",
                "async",
                "await",
                "this",
                "super",
                "static",
                "get",
                "set",
                "of",
                "in",
                "yield",
                "interface",
                "type",
                "implements",
                "enum",
                "public",
                "private",
                "protected",
                "readonly",
                "as",
                "satisfies",
                "declare",
                "namespace",
                "abstract",
                "override",
            ],
            control_keywords: &[
                "if", "else", "for", "while", "do", "switch", "case", "break", "continue",
                "return", "throw", "try", "catch", "finally",
            ],
            type_keywords: &[
                "string", "number", "boolean", "any", "unknown", "never", "void", "object",
                "bigint", "symbol",
            ],
            constants: &["true", "false", "null", "undefined", "NaN", "Infinity"],
            builtins: &[
                "console", "Math", "JSON", "Promise", "Array", "Object", "Map", "Set", "Date",
            ],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: true,
            backtick_string: true,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: None,
        },
        Language::D => LanguageDef {
            keywords: &[
                "abstract",
                "alias",
                "align",
                "asm",
                "assert",
                "auto",
                "body",
                "cast",
                "class",
                "const",
                "debug",
                "default",
                "delegate",
                "delete",
                "deprecated",
                "enum",
                "export",
                "extern",
                "final",
                "function",
                "immutable",
                "import",
                "in",
                "inout",
                "interface",
                "invariant",
                "is",
                "lazy",
                "macro",
                "mixin",
                "module",
                "new",
                "nothrow",
                "out",
                "override",
                "package",
                "pragma",
                "private",
                "protected",
                "public",
                "pure",
                "ref",
                "scope",
                "shared",
                "static",
                "struct",
                "super",
                "synchronized",
                "template",
                "this",
                "throw",
                "typedef",
                "typeid",
                "typeof",
                "union",
                "unittest",
                "version",
                "with",
                "__gshared",
                "__traits",
            ],
            control_keywords: &[
                "if",
                "else",
                "for",
                "foreach",
                "foreach_reverse",
                "while",
                "do",
                "switch",
                "case",
                "break",
                "continue",
                "return",
                "goto",
                "try",
                "catch",
                "finally",
            ],
            type_keywords: &[
                "void",
                "bool",
                "byte",
                "ubyte",
                "short",
                "ushort",
                "int",
                "uint",
                "long",
                "ulong",
                "cent",
                "ucent",
                "float",
                "double",
                "real",
                "char",
                "wchar",
                "dchar",
                "string",
                "wstring",
                "dstring",
                "size_t",
                "ptrdiff_t",
            ],
            constants: &["true", "false", "null"],
            builtins: &["writeln", "writefln", "write", "writef", "to"],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: true,
            backtick_string: true,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: None,
        },
        Language::Xml | Language::Html => LanguageDef {
            keywords: &[],
            control_keywords: &[],
            type_keywords: &[],
            constants: &["true", "false", "null"],
            builtins: &[],
            line_comment: None,
            block_comment: Some(("<!--", "-->")),
            double_string: true,
            single_string: true,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: None,
        },
        Language::Css => LanguageDef {
            keywords: &[
                "import",
                "media",
                "keyframes",
                "supports",
                "layer",
                "charset",
                "namespace",
                "font-face",
                "from",
                "to",
                "important",
                "var",
                "calc",
                "clamp",
                "min",
                "max",
            ],
            control_keywords: &["if", "else", "for", "each", "while"],
            type_keywords: &[
                "px", "em", "rem", "vh", "vw", "deg", "ms", "fr", "auto", "none", "inherit",
                "initial", "unset", "block", "flex", "grid", "inline",
            ],
            constants: &["true", "false", "transparent", "currentColor"],
            builtins: &[
                "rgb",
                "rgba",
                "hsl",
                "hsla",
                "oklch",
                "url",
                "linear-gradient",
            ],
            line_comment: Some("//"),
            block_comment: Some(("/*", "*/")),
            double_string: true,
            single_string: true,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: None,
        },
        Language::Shell => LanguageDef {
            keywords: &[
                "function", "local", "export", "readonly", "declare", "typeset", "unset", "alias",
                "source",
            ],
            control_keywords: &[
                "if", "then", "elif", "else", "fi", "for", "in", "do", "done", "while", "until",
                "case", "esac", "break", "continue", "return", "exit",
            ],
            type_keywords: &["set", "shopt", "shift", "trap"],
            constants: &["true", "false"],
            builtins: &[
                "echo", "printf", "cd", "pwd", "test", "read", "grep", "sed", "awk", "cat", "ls",
                "mkdir", "rm", "cp", "mv",
            ],
            line_comment: Some("#"),
            block_comment: None,
            double_string: true,
            single_string: true,
            backtick_string: true,
            triple_double: false,
            triple_single: false,
            number_prefixes: true,
            line_directive_prefix: None,
        },
        Language::Ini => LanguageDef {
            keywords: &[],
            control_keywords: &[],
            type_keywords: &[],
            constants: &["true", "false", "yes", "no", "on", "off"],
            builtins: &[],
            line_comment: Some(";"),
            block_comment: None,
            double_string: true,
            single_string: true,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: None,
        },
        Language::Diff => LanguageDef {
            keywords: &[],
            control_keywords: &[],
            type_keywords: &[],
            constants: &[],
            builtins: &[],
            line_comment: None,
            block_comment: None,
            double_string: false,
            single_string: false,
            backtick_string: false,
            triple_double: false,
            triple_single: false,
            number_prefixes: false,
            line_directive_prefix: None,
        },
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn is_ident_continue(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

fn is_line_start(line: &str, index: usize) -> bool {
    line.as_bytes()[..index]
        .iter()
        .all(|b| b.is_ascii_whitespace())
}

pub(crate) fn push_span(
    spans: &mut Vec<SyntaxSpan>,
    start: usize,
    length: usize,
    kind: SyntaxKind,
) {
    if length == 0 {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.kind == kind && last.end() == start && !kind.is_bracket() {
            last.length += length;
            return;
        }
    }
    spans.push(SyntaxSpan::new(start, length, kind));
}

pub(crate) fn bracket_kind(depth: i32) -> SyntaxKind {
    match depth.rem_euclid(6) {
        0 => SyntaxKind::Bracket1,
        1 => SyntaxKind::Bracket2,
        2 => SyntaxKind::Bracket3,
        3 => SyntaxKind::Bracket4,
        4 => SyntaxKind::Bracket5,
        _ => SyntaxKind::Bracket6,
    }
}

fn scan_block_comment(
    line: &str,
    mut i: usize,
    def: &LanguageDef,
    spans: &mut Vec<SyntaxSpan>,
    state: &mut LineState,
) -> usize {
    let (open, close) = def.block_comment.unwrap_or(("/*", "*/"));
    let bytes = line.as_bytes();
    let start = i.saturating_sub(open.len()); // include opening delimiter
    while i < bytes.len() {
        if line[i..].starts_with(close) {
            i += close.len();
            state.block_comment_depth = state.block_comment_depth.saturating_sub(1);
            if state.block_comment_depth == 0 {
                push_span(spans, start, i - start, SyntaxKind::Comment);
                return i;
            }
        } else if line[i..].starts_with(open) {
            state.block_comment_depth += 1;
            i += open.len();
        } else {
            let ch = line[i..].chars().next().unwrap();
            i += ch.len_utf8();
        }
    }
    push_span(spans, start, bytes.len() - start, SyntaxKind::Comment);
    bytes.len()
}

fn scan_string(
    line: &str,
    mut i: usize,
    delim: StringDelimiter,
    spans: &mut Vec<SyntaxSpan>,
    state: &mut LineState,
) -> usize {
    let bytes = line.as_bytes();
    let start = i;
    let quote: &str = match delim {
        StringDelimiter::Double => "\"",
        StringDelimiter::Single => "'",
        StringDelimiter::Backtick => "`",
        StringDelimiter::TripleDouble => "\"\"\"",
        StringDelimiter::TripleSingle => "'''",
    };
    let triple = matches!(
        delim,
        StringDelimiter::TripleDouble | StringDelimiter::TripleSingle
    );

    // consume opening delimiter if not already inside
    if state.in_string != Some(delim) {
        if line[i..].starts_with(quote) {
            i += quote.len();
            state.in_string = Some(delim);
        } else {
            return i;
        }
    }

    while i < bytes.len() {
        if line[i..].starts_with(quote) {
            i += quote.len();
            state.in_string = None;
            if delim == StringDelimiter::Backtick {
                state.in_template = false;
                state.template_expr_brace_depth = 0;
            }
            push_span(spans, start, i - start, SyntaxKind::Text);
            return i;
        }
        let ch = line[i..].chars().next().unwrap();
        if ch == '\\' && delim != StringDelimiter::TripleSingle {
            // emit text before escape
            if i > start {
                push_span(spans, start, i - start, SyntaxKind::Text);
            }
            let esc_start = i;
            i += 1;
            if i < bytes.len() {
                let next = line[i..].chars().next().unwrap();
                i += next.len_utf8();
                if next == 'x' {
                    for _ in 0..2 {
                        if i < bytes.len() && line.as_bytes()[i].is_ascii_hexdigit() {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                } else if next == 'u' {
                    if i < bytes.len() && line.as_bytes()[i] == b'{' {
                        i += 1;
                        while i < bytes.len() && line.as_bytes()[i] != b'}' {
                            i += 1;
                        }
                        if i < bytes.len() {
                            i += 1;
                        }
                    } else {
                        for _ in 0..4 {
                            if i < bytes.len() && line.as_bytes()[i].is_ascii_hexdigit() {
                                i += 1;
                            } else {
                                break;
                            }
                        }
                    }
                } else if next == 'U' {
                    for _ in 0..8 {
                        if i < bytes.len() && line.as_bytes()[i].is_ascii_hexdigit() {
                            i += 1;
                        } else {
                            break;
                        }
                    }
                }
            }
            push_span(spans, esc_start, i - esc_start, SyntaxKind::Escape);
            // continue as a new string segment (same delimiter, already inside)
            return scan_string(line, i, delim, spans, state);
        }
        if !triple && (ch == '\n' || ch == '\r') {
            state.in_string = None;
            push_span(spans, start, i - start, SyntaxKind::Text);
            return i;
        }
        if delim == StringDelimiter::Backtick && ch == '$' && bytes.get(i + 1) == Some(&b'{') {
            if i > start {
                push_span(spans, start, i - start, SyntaxKind::Text);
            }
            push_span(spans, i, 2, SyntaxKind::Punctuation);
            i += 2;
            state.in_string = None;
            state.in_template = true;
            state.template_expr_brace_depth = 1;
            return i;
        }
        i += ch.len_utf8();
    }

    // end of line
    push_span(spans, start, bytes.len() - start, SyntaxKind::Text);
    if !triple && delim != StringDelimiter::Backtick {
        // Unterminated single-line string does not carry across lines.
        state.in_string = None;
    }
    bytes.len()
}

fn scan_number(line: &str, mut i: usize, spans: &mut Vec<SyntaxSpan>, def: &LanguageDef) -> usize {
    let bytes = line.as_bytes();
    let start = i;
    if bytes[i] == b'0' && i + 1 < bytes.len() {
        let p = bytes[i + 1] as char;
        if def.number_prefixes && matches!(p, 'x' | 'X' | 'b' | 'B' | 'o' | 'O') {
            i += 2;
            while i < bytes.len() {
                let c = bytes[i] as char;
                if c.is_ascii_alphanumeric() || c == '_' {
                    i += 1;
                } else {
                    break;
                }
            }
            push_span(spans, start, i - start, SyntaxKind::Number);
            return i;
        }
    }
    let mut seen_dot = false;
    let mut seen_exp = false;
    while i < bytes.len() {
        let c = bytes[i] as char;
        if c.is_ascii_digit() || c == '_' {
            i += 1;
        } else if c == '.' && !seen_dot && !seen_exp {
            if bytes.get(i + 1) == Some(&b'.') {
                break;
            }
            if i + 1 < bytes.len() && (bytes[i + 1] as char).is_ascii_digit() {
                seen_dot = true;
                i += 1;
            } else {
                break;
            }
        } else if (c == 'e' || c == 'E' || c == 'p' || c == 'P') && !seen_exp {
            seen_exp = true;
            i += 1;
            if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
                i += 1;
            }
        } else {
            break;
        }
    }
    while i < bytes.len() && (bytes[i] as char).is_ascii_alphabetic() {
        i += 1;
    }
    push_span(spans, start, i - start, SyntaxKind::Number);
    i
}

fn classify_word(word: &str, def: &LanguageDef, line: &str, after: usize) -> SyntaxKind {
    if def.constants.contains(&word) {
        return SyntaxKind::Constant;
    }
    if def.control_keywords.contains(&word) {
        return SyntaxKind::Control;
    }
    if def.keywords.contains(&word) {
        return SyntaxKind::Keyword;
    }
    if def.type_keywords.contains(&word) {
        return SyntaxKind::Type;
    }
    if def.builtins.contains(&word) {
        return SyntaxKind::Builtin;
    }

    let next = next_non_space(line, after);
    if next == Some('(') {
        if word.chars().next().is_some_and(|c| c.is_uppercase())
            && word.chars().any(|c| c.is_lowercase())
        {
            return SyntaxKind::Type;
        }
        return SyntaxKind::Call;
    }
    if next == Some(':') && next_non_space(line, after + 1) != Some(':') {
        return SyntaxKind::Property;
    }
    if word.chars().next().is_some_and(|c| c.is_uppercase())
        && word.chars().any(|c| c.is_lowercase())
    {
        return SyntaxKind::Type;
    }
    SyntaxKind::Name
}

fn next_non_space(line: &str, mut i: usize) -> Option<char> {
    let bytes = line.as_bytes();
    while i < bytes.len() {
        let ch = line[i..].chars().next().unwrap();
        if ch.is_whitespace() {
            i += ch.len_utf8();
        } else {
            return Some(ch);
        }
    }
    None
}

fn scan_rust_raw_string(line: &str, i: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut j = i;
    // optional b prefix
    if bytes.get(j) == Some(&b'b') && bytes.get(j + 1) == Some(&b'r') {
        j += 1;
    }
    if bytes.get(j) != Some(&b'r') {
        return None;
    }
    j += 1;
    let mut hashes = 0usize;
    while bytes.get(j) == Some(&b'#') {
        hashes += 1;
        j += 1;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        if bytes[j] == b'"' {
            let mut k = 0usize;
            while k < hashes && bytes.get(j + 1 + k) == Some(&b'#') {
                k += 1;
            }
            if k == hashes {
                return Some(j + 1 + hashes);
            }
        }
        let ch = line[j..].chars().next().unwrap();
        j += ch.len_utf8();
    }
    Some(bytes.len())
}

fn scan_csharp_verbatim_or_interpolated(line: &str, i: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut j = i;
    // $ @ $" @$ $@" @"
    let mut saw_dollar = false;
    let mut saw_at = false;
    while j < bytes.len() {
        match bytes[j] {
            b'$' if !saw_dollar => {
                saw_dollar = true;
                j += 1;
            }
            b'@' if !saw_at => {
                saw_at = true;
                j += 1;
            }
            b'"' => break,
            _ => return None,
        }
    }
    if !saw_at && !saw_dollar {
        return None;
    }
    if bytes.get(j) != Some(&b'"') {
        return None;
    }
    j += 1;
    if saw_at {
        // verbatim: "" escapes quote
        while j < bytes.len() {
            if bytes[j] == b'"' {
                if bytes.get(j + 1) == Some(&b'"') {
                    j += 2;
                    continue;
                }
                j += 1;
                return Some(j);
            }
            j += 1;
        }
        return Some(bytes.len());
    }
    // interpolated regular string $"" - scan like normal string
    while j < bytes.len() {
        match bytes[j] {
            b'\\' => {
                j += 1;
                if j < bytes.len() {
                    let ch = line[j..].chars().next().unwrap();
                    j += ch.len_utf8();
                }
            }
            b'"' => {
                j += 1;
                return Some(j);
            }
            _ => {
                let ch = line[j..].chars().next().unwrap();
                j += ch.len_utf8();
            }
        }
    }
    Some(bytes.len())
}

fn scan_code_token(
    line: &str,
    i: usize,
    spans: &mut Vec<SyntaxSpan>,
    state: &mut LineState,
    def: &LanguageDef,
    lang: Language,
    in_template_expr: bool,
) -> usize {
    let bytes = line.as_bytes();
    if i >= bytes.len() {
        return i;
    }
    let ch = line[i..].chars().next().unwrap();
    let ch_len = ch.len_utf8();

    if ch.is_whitespace() {
        return i + ch_len;
    }

    // HIDL preprocessor line
    if lang == Language::Hidl
        && def.line_directive_prefix == Some('#')
        && is_line_start(line, i)
        && ch == '#'
    {
        let start = i;
        let mut j = i + 1;
        while j < bytes.len() && (bytes[j] as char).is_whitespace() {
            j += 1;
        }
        let word_start = j;
        while j < bytes.len() {
            let c = line[j..].chars().next().unwrap();
            if is_ident_continue(c) {
                j += c.len_utf8();
            } else {
                break;
            }
        }
        // '#' token
        push_span(spans, start, 1, SyntaxKind::Directive);
        if j > word_start {
            let word = &line[word_start..j];
            let kind = if word == "defined" {
                SyntaxKind::Builtin
            } else {
                SyntaxKind::Directive
            };
            push_span(spans, word_start, j - word_start, kind);
        }
        // rest of line: tokenize simply
        let mut k = j;
        while k < bytes.len() {
            let c = line[k..].chars().next().unwrap();
            let cl = c.len_utf8();
            if c.is_whitespace() {
                k += cl;
                continue;
            }
            if line[k..].starts_with("//") {
                push_span(spans, k, bytes.len() - k, SyntaxKind::Comment);
                return bytes.len();
            }
            if is_ident_start(c) {
                let s = k;
                k += cl;
                while k < bytes.len() {
                    let cc = line[k..].chars().next().unwrap();
                    if is_ident_continue(cc) {
                        k += cc.len_utf8();
                    } else {
                        break;
                    }
                }
                let w = &line[s..k];
                let kind = match w {
                    "true" | "false" | "null" => SyntaxKind::Constant,
                    "defined" => SyntaxKind::Builtin,
                    _ => SyntaxKind::Constant,
                };
                push_span(spans, s, k - s, kind);
                continue;
            }
            if c.is_ascii_digit() {
                let s = k;
                k = scan_number(line, k, spans, def);
                if k == s {
                    k += cl;
                }
                continue;
            }
            if matches!(c, '(' | ')' | '{' | '}' | '[' | ']' | ',') {
                push_span(spans, k, cl, SyntaxKind::Punctuation);
                k += cl;
                continue;
            }
            if matches!(c, '!' | '&' | '|' | '=' | '<' | '>') {
                push_span(spans, k, cl, SyntaxKind::Operator);
                k += cl;
                continue;
            }
            k += cl;
        }
        return bytes.len();
    }

    // C#/Slang preprocessor lines
    if (lang == Language::CSharp || lang == Language::Slang)
        && def.line_directive_prefix == Some('#')
        && is_line_start(line, i)
        && ch == '#'
    {
        push_span(spans, i, bytes.len() - i, SyntaxKind::Directive);
        return bytes.len();
    }

    // line comment
    if let Some(lc) = def.line_comment {
        if lc != "#"
            || matches!(
                lang,
                Language::Python | Language::Toml | Language::Shell | Language::Ini
            )
        {
            if line[i..].starts_with(lc) {
                // Rust: `//` yes, but `#` is not a comment
                push_span(spans, i, bytes.len() - i, SyntaxKind::Comment);
                return bytes.len();
            }
        } else if line[i..].starts_with(lc) {
            push_span(spans, i, bytes.len() - i, SyntaxKind::Comment);
            return bytes.len();
        }
    }
    if lang == Language::Ini && ch == '#' {
        push_span(spans, i, bytes.len() - i, SyntaxKind::Comment);
        return bytes.len();
    }
    // Rust has no line_comment '#' but has //
    if lang == Language::Rust && line[i..].starts_with("//") {
        push_span(spans, i, bytes.len() - i, SyntaxKind::Comment);
        return bytes.len();
    }

    // block comment
    if lang == Language::D && line[i..].starts_with("/+") {
        let comment_start = i;
        let mut j = i + 2;
        let mut depth = 1usize;
        while j < bytes.len() {
            if line[j..].starts_with("+/") {
                j += 2;
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if line[j..].starts_with("/+") {
                depth += 1;
                j += 2;
            } else {
                let c = line[j..].chars().next().unwrap();
                j += c.len_utf8();
            }
        }
        push_span(spans, comment_start, j - comment_start, SyntaxKind::Comment);
        return j;
    }
    if let Some((open, _)) = def.block_comment {
        if line[i..].starts_with(open) {
            state.block_comment_depth += 1;
            let j = i + open.len();
            return scan_block_comment(line, j, def, spans, state);
        }
    }

    // strings
    if def.triple_double && line[i..].starts_with("\"\"\"") {
        state.in_string = Some(StringDelimiter::TripleDouble);
        return scan_string(line, i, StringDelimiter::TripleDouble, spans, state);
    }
    if def.triple_single && line[i..].starts_with("'''") {
        return scan_string(line, i, StringDelimiter::TripleSingle, spans, state);
    }

    // C# verbatim/interpolated
    if lang == Language::CSharp && (ch == '@' || ch == '$') {
        if let Some(end) = scan_csharp_verbatim_or_interpolated(line, i) {
            push_span(spans, i, end - i, SyntaxKind::Text);
            return end;
        }
    }

    if lang == Language::Hidl && ch == '"' {
        return hidl::scan_hidl_string_with_markup(line, i, spans);
    }

    if def.double_string && ch == '"' {
        return scan_string(line, i, StringDelimiter::Double, spans, state);
    }
    if def.single_string && ch == '\'' {
        if lang == Language::Rust {
            // detect char literal vs lifetime
            let rest = &line[i + ch_len..];
            let mut it = rest.chars();
            let c1 = it.next();
            let c2 = it.next();
            let is_char_lit = match (c1, c2) {
                (Some('\\'), _) => true,
                (Some(c), Some('\'')) if c != '\'' => true,
                (Some(_), Some(_)) => false,
                _ => false,
            };
            if !is_char_lit {
                let start = i;
                let mut j = i + ch_len;
                while j < bytes.len() {
                    let c = line[j..].chars().next().unwrap();
                    if is_ident_continue(c) {
                        j += c.len_utf8();
                    } else {
                        break;
                    }
                }
                if j > start + ch_len {
                    push_span(spans, start, j - start, SyntaxKind::Label);
                    return j;
                }
            }
        }
        return scan_string(line, i, StringDelimiter::Single, spans, state);
    }
    if def.backtick_string && ch == '`' {
        return scan_string(line, i, StringDelimiter::Backtick, spans, state);
    }

    // numbers
    if ch.is_ascii_digit()
        || (ch == '.' && i + 1 < bytes.len() && (bytes[i + 1] as char).is_ascii_digit())
    {
        return scan_number(line, i, spans, def);
    }

    // Rust raw strings / identifiers
    if is_ident_start(ch) {
        if lang == Language::Rust && (ch == 'r' || ch == 'b') {
            if let Some(end) = scan_rust_raw_string(line, i) {
                push_span(spans, i, end - i, SyntaxKind::Text);
                return end;
            }
        }
        return scan_identifier_or_keyword(line, i, spans, def, lang);
    }

    // decorators / attributes
    if ch == '@' && lang == Language::Python {
        push_span(spans, i, bytes.len() - i, SyntaxKind::Directive);
        return bytes.len();
    }
    if ch == '@' && lang == Language::Wgsl {
        let start = i;
        let mut j = i + ch_len;
        while j < bytes.len() {
            let c = line[j..].chars().next().unwrap();
            if is_ident_continue(c) {
                j += c.len_utf8();
            } else {
                break;
            }
        }
        push_span(spans, start, j - start, SyntaxKind::Directive);
        return j;
    }

    // brackets
    match ch {
        '(' | '[' | '{' => {
            if in_template_expr && ch == '{' {
                state.template_expr_brace_depth += 1;
            }
            let kind = bracket_kind(state.bracket_depth);
            state.bracket_depth += 1;
            push_span(spans, i, ch_len, kind);
            return i + ch_len;
        }
        ')' | ']' | '}' => {
            if in_template_expr && ch == '}' {
                state.template_expr_brace_depth -= 1;
                if state.template_expr_brace_depth <= 0 {
                    state.template_expr_brace_depth = 0;
                    push_span(spans, i, ch_len, SyntaxKind::Punctuation);
                    state.in_string = Some(StringDelimiter::Backtick);
                    return scan_string(line, i + ch_len, StringDelimiter::Backtick, spans, state);
                }
            }
            state.bracket_depth = (state.bracket_depth - 1).max(0);
            let kind = bracket_kind(state.bracket_depth);
            push_span(spans, i, ch_len, kind);
            return i + ch_len;
        }
        _ => {}
    }

    // operators / punctuation
    let (kind, len) = operator_or_punct(line, i);
    push_span(spans, i, len, kind);
    i + len
}

fn operator_or_punct(line: &str, i: usize) -> (SyntaxKind, usize) {
    let bytes = line.as_bytes();
    let ch = line[i..].chars().next().unwrap();
    let ch_len = ch.len_utf8();
    if i + 2 <= bytes.len() {
        let two = &line[i..i + 2];
        if matches!(
            two,
            "==" | "!="
                | "<="
                | ">="
                | "&&"
                | "||"
                | "=>"
                | "->"
                | "::"
                | "+="
                | "-="
                | "*="
                | "/="
                | "%="
                | "??"
                | "?."
                | "|>"
                | "<<"
                | ">>"
                | ".."
                | "##"
        ) {
            return (SyntaxKind::Operator, 2);
        }
    }
    if i + 3 <= bytes.len() {
        let three = &line[i..i + 3];
        if matches!(three, "===" | "!==" | ">>>" | "<<=" | ">>=" | "...") {
            return (SyntaxKind::Operator, 3);
        }
    }
    let kind = match ch {
        '+' | '-' | '*' | '/' | '%' | '=' | '!' | '<' | '>' | '&' | '|' | '^' | '~' | '?' | ':'
        | '\\' => SyntaxKind::Operator,
        '.' | ',' | ';' => SyntaxKind::Punctuation,
        _ => SyntaxKind::Punctuation,
    };
    (kind, ch_len)
}

fn scan_identifier_or_keyword(
    line: &str,
    mut i: usize,
    spans: &mut Vec<SyntaxSpan>,
    def: &LanguageDef,
    _lang: Language,
) -> usize {
    let bytes = line.as_bytes();
    let start = i;
    let first = line[i..].chars().next().unwrap();
    i += first.len_utf8();
    while i < bytes.len() {
        let ch = line[i..].chars().next().unwrap();
        if is_ident_continue(ch) {
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    let word = &line[start..i];
    let kind = classify_word(word, def, line, i);
    push_span(spans, start, i - start, kind);
    i
}

fn highlight_code_line(
    line: &str,
    start: &LineState,
    def: &LanguageDef,
    lang: Language,
) -> HighlightedLine {
    let bytes = line.as_bytes();
    let mut spans: Vec<SyntaxSpan> = Vec::new();
    let mut i: usize = 0;
    let mut state = start.clone();

    // Continue multiline states.
    if let Some(delim) = state.in_string {
        i = scan_string(line, i, delim, &mut spans, &mut state);
    } else if state.in_template && state.template_expr_brace_depth == 0 {
        // inside template literal text
        state.in_string = Some(StringDelimiter::Backtick);
        i = scan_string(line, i, StringDelimiter::Backtick, &mut spans, &mut state);
        if state.in_string.is_none() && !state.in_template {
            // closed
        }
    } else if state.block_comment_depth > 0 {
        i = scan_block_comment(line, i, def, &mut spans, &mut state);
    }

    while i < bytes.len() {
        if state.in_string.is_some() {
            let delim = state.in_string.unwrap();
            i = scan_string(line, i, delim, &mut spans, &mut state);
            continue;
        }
        if state.block_comment_depth > 0 {
            i = scan_block_comment(line, i, def, &mut spans, &mut state);
            continue;
        }
        let in_template_expr = state.in_template && state.template_expr_brace_depth > 0;
        let next = scan_code_token(line, i, &mut spans, &mut state, def, lang, in_template_expr);
        if next == i {
            // safety: advance by one char
            let ch = line[i..].chars().next().unwrap();
            push_span(&mut spans, i, ch.len_utf8(), SyntaxKind::Name);
            i += ch.len_utf8();
        } else {
            i = next;
        }
    }

    // A template string that was open continues to next line (backtick strings are multiline in JS/HIDL).
    if state.in_template && state.template_expr_brace_depth == 0 && state.in_string.is_none() {
        // closed template on this line
        state.in_template = false;
    }

    HighlightedLine {
        spans,
        end_state: state,
    }
}

fn highlight_json_line(line: &str, start: &LineState) -> HighlightedLine {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut i = 0usize;
    let mut state = start.clone();

    // JSON has no multiline comments/strings in standard form, but keep state for robustness.
    while i < bytes.len() {
        let ch = line[i..].chars().next().unwrap();
        let cl = ch.len_utf8();
        if ch.is_whitespace() {
            i += cl;
            continue;
        }
        if ch == '"' {
            let start_s = i;
            i += 1;
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if c == '\\' {
                    i += c.len_utf8();
                    if i < bytes.len() {
                        let n = line[i..].chars().next().unwrap();
                        i += n.len_utf8();
                    }
                    continue;
                }
                if c == '"' {
                    i += c.len_utf8();
                    break;
                }
                i += c.len_utf8();
            }
            // classify as property key if followed by ':'
            let mut j = i;
            while j < bytes.len() && (line.as_bytes()[j] as char).is_whitespace() {
                j += 1;
            }
            let kind = if j < bytes.len() && bytes[j] == b':' {
                SyntaxKind::Property
            } else {
                SyntaxKind::Text
            };
            push_span(&mut spans, start_s, i - start_s, kind);
            continue;
        }
        if ch == '-' || ch.is_ascii_digit() {
            let s = i;
            if ch == '-' {
                i += 1;
            }
            while i < bytes.len() {
                let c = bytes[i] as char;
                if c.is_ascii_digit() || c == '.' || c == 'e' || c == 'E' || c == '+' || c == '-' {
                    i += 1;
                } else {
                    break;
                }
            }
            push_span(&mut spans, s, i - s, SyntaxKind::Number);
            continue;
        }
        if is_ident_start(ch) {
            let s = i;
            i += cl;
            while i < bytes.len() {
                let c = line[i..].chars().next().unwrap();
                if is_ident_continue(c) {
                    i += c.len_utf8();
                } else {
                    break;
                }
            }
            let word = &line[s..i];
            let kind = match word {
                "true" | "false" | "null" => SyntaxKind::Constant,
                _ => SyntaxKind::Name,
            };
            push_span(&mut spans, s, i - s, kind);
            continue;
        }
        let kind = match ch {
            '{' | '}' | '[' | ']' => {
                if matches!(ch, '{' | '[') {
                    let k = bracket_kind(state.bracket_depth);
                    state.bracket_depth += 1;
                    k
                } else {
                    state.bracket_depth = (state.bracket_depth - 1).max(0);
                    bracket_kind(state.bracket_depth)
                }
            }
            ',' | ':' => SyntaxKind::Punctuation,
            _ => SyntaxKind::Punctuation,
        };
        push_span(&mut spans, i, cl, kind);
        i += cl;
    }

    HighlightedLine {
        spans,
        end_state: state,
    }
}

fn highlight_markdown_line(
    line: &str,
    start: &LineState,
    delegate_fences: bool,
) -> HighlightedLine {
    let mut spans = Vec::new();
    let mut state = start.clone();

    // fenced code block
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();
    if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
        let fence_char = trimmed.as_bytes()[0];
        let mut fence_len = 0usize;
        for b in trimmed.bytes() {
            if b == fence_char {
                fence_len += 1;
            } else {
                break;
            }
        }
        push_span(&mut spans, indent, trimmed.len(), SyntaxKind::Directive);
        if state.in_fenced_code
            && fence_char == state.fence_char
            && fence_len as u8 >= state.fence_len
        {
            state.in_fenced_code = false;
            state.fence_char = 0;
            state.fence_len = 0;
            state.fence_language = None;
            state.fence_state = None;
        } else if !state.in_fenced_code {
            let info = &trimmed[fence_len..];
            state.in_fenced_code = true;
            state.fence_char = fence_char;
            state.fence_len = fence_len as u8;
            state.fence_language = Language::from_fence_info(info);
            state.fence_state = state.fence_language.map(|_| Box::new(LineState::default()));
        }
        return HighlightedLine {
            spans,
            end_state: state,
        };
    }
    if state.in_fenced_code {
        if delegate_fences {
            if let Some(lang) = state.fence_language {
                if lang != Language::Markdown {
                    let inner_start = state.fence_state.as_deref().cloned().unwrap_or_default();
                    let hl = Highlighter::new(lang).highlight_line(line, &inner_start);
                    state.fence_state = Some(Box::new(hl.end_state));
                    return HighlightedLine {
                        spans: hl.spans,
                        end_state: state,
                    };
                }
            }
        }
        if !line.is_empty() {
            push_span(&mut spans, 0, line.len(), SyntaxKind::Text);
        }
        return HighlightedLine {
            spans,
            end_state: state,
        };
    }

    // heading
    if trimmed.starts_with('#') {
        let mut hashes = 0usize;
        for b in trimmed.bytes() {
            if b == b'#' {
                hashes += 1;
            } else {
                break;
            }
        }
        if hashes > 0
            && hashes <= 6
            && trimmed
                .as_bytes()
                .get(hashes)
                .copied()
                .map(|b| b == b' ' || b == b'\t')
                .unwrap_or(true)
        {
            push_span(&mut spans, 0, line.len(), SyntaxKind::Declaration);
            return HighlightedLine {
                spans,
                end_state: state,
            };
        }
    }

    // blockquote
    if trimmed.starts_with('>') {
        push_span(&mut spans, indent, 1, SyntaxKind::Property);
        // rest as text with inline scanning
        let rest_start = indent + 1;
        if rest_start < line.len() {
            highlight_markdown_inline(line, rest_start, &mut spans);
        }
        return HighlightedLine {
            spans,
            end_state: state,
        };
    }

    // list marker
    if let Some(marker_len) = markdown_list_marker(trimmed) {
        push_span(&mut spans, indent, marker_len, SyntaxKind::Operator);
        let rest = indent + marker_len;
        if rest < line.len() {
            highlight_markdown_inline(line, rest, &mut spans);
        }
        return HighlightedLine {
            spans,
            end_state: state,
        };
    }

    // normal line: scan inline
    highlight_markdown_inline(line, 0, &mut spans);
    HighlightedLine {
        spans,
        end_state: state,
    }
}

fn markdown_list_marker(trimmed: &str) -> Option<usize> {
    let bytes = trimmed.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    if (bytes[0] == b'-' || bytes[0] == b'*' || bytes[0] == b'+')
        && bytes
            .get(1)
            .copied()
            .map(|b| b == b' ' || b == b'\t')
            .unwrap_or(false)
    {
        return Some(2);
    }
    let mut i = 0usize;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i > 0
        && i < bytes.len()
        && (bytes[i] == b'.' || bytes[i] == b')')
        && bytes
            .get(i + 1)
            .copied()
            .map(|b| b == b' ' || b == b'\t')
            .unwrap_or(false)
    {
        return Some(i + 2);
    }
    None
}

fn highlight_markdown_inline(line: &str, mut i: usize, spans: &mut Vec<SyntaxSpan>) {
    let bytes = line.as_bytes();
    let mut text_start: Option<usize> = None;
    let flush_text = |spans: &mut Vec<SyntaxSpan>, text_start: &mut Option<usize>, end: usize| {
        if let Some(s) = *text_start {
            if end > s {
                push_span(spans, s, end - s, SyntaxKind::Name);
            }
            *text_start = None;
        }
    };

    while i < bytes.len() {
        // inline code
        if bytes[i] == b'`' {
            flush_text(spans, &mut text_start, i);
            let start = i;
            let mut j = i + 1;
            while j < bytes.len() && bytes[j] != b'`' {
                j += 1;
            }
            if j < bytes.len() {
                j += 1;
                push_span(spans, start, j - start, SyntaxKind::Text);
                i = j;
            } else {
                push_span(spans, start, 1, SyntaxKind::Text);
                i = start + 1;
            }
            continue;
        }
        // bold/italic markers
        if bytes[i] == b'*' || bytes[i] == b'_' {
            flush_text(spans, &mut text_start, i);
            let start = i;
            let mut j = i;
            while j < bytes.len() && bytes[j] == bytes[i] {
                j += 1;
            }
            push_span(spans, start, j - start, SyntaxKind::Keyword);
            i = j;
            continue;
        }
        // link [text](url)
        if bytes[i] == b'[' {
            if let Some(end) = find_link_end(line, i) {
                flush_text(spans, &mut text_start, i);
                push_span(spans, i, end - i, SyntaxKind::Reference);
                i = end;
                continue;
            }
        }
        if text_start.is_none() {
            text_start = Some(i);
        }
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    flush_text(spans, &mut text_start, bytes.len());
}

fn find_link_end(line: &str, i: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    if bytes.get(i).copied() != Some(b'[') {
        return None;
    }
    let mut j = i + 1;
    while j < bytes.len() && bytes[j] != b']' {
        j += 1;
    }
    if j >= bytes.len() {
        return None;
    }
    j += 1;
    if bytes.get(j).copied() == Some(b'(') {
        j += 1;
        while j < bytes.len() && bytes[j] != b')' {
            j += 1;
        }
        if j < bytes.len() {
            return Some(j + 1);
        }
    }
    Some(j)
}

fn highlight_markup_line(line: &str, start: &LineState) -> HighlightedLine {
    let bytes = line.as_bytes();
    let mut spans = Vec::new();
    let mut state = start.clone();
    let mut i = 0usize;

    if state.block_comment_depth > 0 {
        if let Some(rel) = line.find("-->") {
            let end = rel + 3;
            push_span(&mut spans, 0, end, SyntaxKind::Comment);
            state.block_comment_depth = 0;
            i = end;
        } else {
            push_span(&mut spans, 0, bytes.len(), SyntaxKind::Comment);
            return HighlightedLine {
                spans,
                end_state: state,
            };
        }
    }

    while i < bytes.len() {
        if line[i..].starts_with("<!--") {
            if let Some(rel) = line[i + 4..].find("-->") {
                let end = i + 4 + rel + 3;
                push_span(&mut spans, i, end - i, SyntaxKind::Comment);
                i = end;
            } else {
                push_span(&mut spans, i, bytes.len() - i, SyntaxKind::Comment);
                state.block_comment_depth = 1;
                break;
            }
            continue;
        }

        if line[i..].starts_with("<!") || line[i..].starts_with("<?") {
            let close = if line[i..].starts_with("<?") {
                "?>"
            } else {
                ">"
            };
            if let Some(rel) = line[i + 2..].find(close) {
                let end = i + 2 + rel + close.len();
                push_span(&mut spans, i, end - i, SyntaxKind::Directive);
                i = end;
            } else {
                push_span(&mut spans, i, bytes.len() - i, SyntaxKind::Directive);
                break;
            }
            continue;
        }

        if bytes[i] == b'<' {
            let open_len = if line[i..].starts_with("</") { 2 } else { 1 };
            push_span(&mut spans, i, open_len, SyntaxKind::Punctuation);
            i += open_len;

            // Tag name
            let name_start = i;
            while i < bytes.len() {
                let ch = line[i..].chars().next().unwrap();
                if ch.is_alphanumeric() || matches!(ch, '_' | '-' | ':') {
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
            if i > name_start {
                push_span(&mut spans, name_start, i - name_start, SyntaxKind::Keyword);
            }

            // Attributes until `>` or EOL
            while i < bytes.len() {
                let ch = line[i..].chars().next().unwrap();
                let cl = ch.len_utf8();
                if ch.is_whitespace() {
                    i += cl;
                    continue;
                }
                if line[i..].starts_with("/>") {
                    push_span(&mut spans, i, 2, SyntaxKind::Punctuation);
                    i += 2;
                    break;
                }
                if ch == '>' {
                    push_span(&mut spans, i, 1, SyntaxKind::Punctuation);
                    i += 1;
                    break;
                }
                if ch == '"' || ch == '\'' {
                    let s = i;
                    i += 1;
                    while i < bytes.len() && bytes[i] != ch as u8 {
                        let c = line[i..].chars().next().unwrap();
                        i += c.len_utf8();
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    push_span(&mut spans, s, i - s, SyntaxKind::Text);
                    continue;
                }
                if ch == '=' {
                    push_span(&mut spans, i, 1, SyntaxKind::Operator);
                    i += 1;
                    continue;
                }
                let attr_start = i;
                while i < bytes.len() {
                    let c = line[i..].chars().next().unwrap();
                    if c.is_alphanumeric() || matches!(c, '_' | '-' | ':' | '.') {
                        i += c.len_utf8();
                    } else {
                        break;
                    }
                }
                if i > attr_start {
                    push_span(&mut spans, attr_start, i - attr_start, SyntaxKind::Property);
                } else {
                    push_span(&mut spans, i, cl, SyntaxKind::Punctuation);
                    i += cl;
                }
            }
            continue;
        }

        if bytes[i] == b'&' {
            if let Some(semi) = line[i..].find(';') {
                if semi > 1 && semi <= 16 && !line[i..i + semi].contains(char::is_whitespace) {
                    push_span(&mut spans, i, semi + 1, SyntaxKind::Escape);
                    i += semi + 1;
                    continue;
                }
            }
        }

        let ch = line[i..].chars().next().unwrap();
        let cl = ch.len_utf8();
        if !ch.is_whitespace() {
            push_span(&mut spans, i, cl, SyntaxKind::Name);
        }
        i += cl;
    }

    HighlightedLine {
        spans,
        end_state: state,
    }
}

fn highlight_diff_line(line: &str, start: &LineState) -> HighlightedLine {
    let mut spans = Vec::new();
    let state = start.clone();
    if line.is_empty() {
        return HighlightedLine {
            spans,
            end_state: state,
        };
    }

    if line.starts_with("+++")
        || line.starts_with("---")
        || line.starts_with("diff ")
        || line.starts_with("index ")
    {
        push_span(&mut spans, 0, line.len(), SyntaxKind::Directive);
    } else if line.starts_with("@@") {
        if let Some(rel) = line[2..].find("@@") {
            let end = 2 + rel + 2;
            push_span(&mut spans, 0, end, SyntaxKind::Label);
            if end < line.len() {
                push_span(&mut spans, end, line.len() - end, SyntaxKind::Comment);
            }
        } else {
            push_span(&mut spans, 0, line.len(), SyntaxKind::Label);
        }
    } else if line.starts_with('+') {
        push_span(&mut spans, 0, line.len(), SyntaxKind::Declaration);
    } else if line.starts_with('-') {
        push_span(&mut spans, 0, line.len(), SyntaxKind::Operator);
    } else {
        push_span(&mut spans, 0, line.len(), SyntaxKind::Name);
    }

    HighlightedLine {
        spans,
        end_state: state,
    }
}

/// Highlighter for a specific language.
#[derive(Clone, Debug)]
pub struct Highlighter {
    language: Language,
    def: LanguageDef,
    fence_delegation: bool,
}

impl Highlighter {
    #[must_use]
    pub fn new(language: Language) -> Self {
        Self {
            language,
            def: def_for(language),
            fence_delegation: false,
        }
    }

    /// Enables or disables delegating Markdown fenced code blocks (` ```lang `)
    /// to that language's highlighter.
    #[must_use]
    pub const fn with_fence_delegation(mut self, enabled: bool) -> Self {
        self.fence_delegation = enabled;
        self
    }

    #[must_use]
    pub const fn fence_delegation(&self) -> bool {
        self.fence_delegation
    }

    #[must_use]
    pub fn for_extension(ext: &str) -> Option<Self> {
        Language::from_extension(ext).map(Self::new)
    }

    #[must_use]
    pub fn for_language_id(id: &str) -> Option<Self> {
        Language::from_language_id(id).map(Self::new)
    }

    #[must_use]
    pub const fn language(&self) -> Language {
        self.language
    }

    /// Highlight a full source document.
    #[must_use]
    pub fn highlight(&self, source: &str) -> HighlightResult {
        let mut lines = Vec::new();
        let mut states = Vec::new();
        let mut state = LineState::default();
        states.push(state.clone());

        let mut texts: Vec<&str> = Vec::new();
        for raw in source.split('\n') {
            let line = raw.strip_suffix('\r').unwrap_or(raw);
            let hl = self.highlight_line_raw(line, &state);
            state = hl.end_state.clone();
            lines.push(hl.spans);
            states.push(state.clone());
            texts.push(line);
        }

        if lines.is_empty() {
            lines.push(Vec::new());
        }
        self.overlay_names(&texts, &mut lines);

        HighlightResult { lines, states }
    }

    /// Highlight a pre-split slice of lines without joining into a single string.
    #[must_use]
    pub fn highlight_lines<S: AsRef<str>>(&self, source_lines: &[S]) -> HighlightResult {
        if source_lines.is_empty() {
            return HighlightResult {
                lines: vec![Vec::new()],
                states: vec![LineState::default(), LineState::default()],
            };
        }
        let mut lines = Vec::with_capacity(source_lines.len());
        let mut states = Vec::with_capacity(source_lines.len() + 1);
        let mut state = LineState::default();
        states.push(state.clone());

        for raw in source_lines {
            let line = raw.as_ref().strip_suffix('\r').unwrap_or(raw.as_ref());
            let hl = self.highlight_line_raw(line, &state);
            state = hl.end_state;
            lines.push(hl.spans);
            states.push(state.clone());
        }
        self.overlay_names(source_lines, &mut lines);

        HighlightResult { lines, states }
    }

    /// Highlight a single line given the starting multiline state.
    #[must_use]
    pub fn highlight_line(&self, line: &str, start: &LineState) -> HighlightedLine {
        let mut read = self.highlight_line_raw(line, start);
        if self.language == Language::Hidl {
            // What the names of the line are is read from the line alone here, as C# `ReadLine` does
            let mut rows = vec![std::mem::take(&mut read.spans)];
            hidl_lex::overlay(&[line], 0, 1, &mut rows);
            read.spans = rows.swap_remove(0);
        }
        read
    }

    /// One line as the scanner of its language reads it, with nothing laid over it that needs the lines round it.
    fn highlight_line_raw(&self, line: &str, start: &LineState) -> HighlightedLine {
        match self.language {
            Language::Hidl => {
                let mut state = start.clone();
                let spans = hidl_lex::scan_line(line, &mut state);
                HighlightedLine {
                    spans,
                    end_state: state,
                }
            }
            Language::Markdown => highlight_markdown_line(line, start, self.fence_delegation),
            Language::Json => highlight_json_line(line, start),
            Language::Xml | Language::Html => highlight_markup_line(line, start),
            Language::Diff => highlight_diff_line(line, start),
            _ => highlight_code_line(line, start, &self.def, self.language),
        }
    }

    /// Incrementally re-highlight after a line-range edit.
    ///
    /// `previous` must be the highlight result for the text before `source` was edited.
    /// The edit range is expressed in old/new line indices (inclusive start, inclusive end).
    #[must_use]
    pub fn highlight_incremental(
        &self,
        source: &str,
        previous: &HighlightResult,
        edit: TextEdit,
    ) -> HighlightResult {
        let new_lines: Vec<&str> = source
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect();
        self.highlight_lines_incremental(&new_lines, previous, edit)
    }

    /// Incrementally re-highlights pre-split lines after a line-range edit.
    #[must_use]
    pub fn highlight_lines_incremental<S: AsRef<str>>(
        &self,
        new_lines: &[S],
        previous: &HighlightResult,
        edit: TextEdit,
    ) -> HighlightResult {
        let new_len = new_lines.len().max(1);
        let old_lines_len = previous.lines.len();
        let line_delta = new_len as isize - old_lines_len as isize;

        let mut out_lines: Vec<Vec<SyntaxSpan>> = Vec::with_capacity(new_len);
        let mut out_states: Vec<LineState> = Vec::with_capacity(new_len + 1);

        let first = edit.start_line.min(new_len.saturating_sub(1));
        let mut fresh_end = first;

        // Copy unchanged prefix.
        for i in 0..first {
            out_lines.push(previous.lines.get(i).cloned().unwrap_or_default());
            out_states.push(previous.states.get(i).cloned().unwrap_or_default());
        }

        let mut state = previous
            .states
            .get(first)
            .cloned()
            .unwrap_or_else(|| out_states.last().cloned().unwrap_or_default());
        if out_states.len() == first {
            out_states.push(state.clone());
        } else if out_states.len() < first + 1 {
            while out_states.len() < first {
                out_states.push(LineState::default());
            }
            out_states.push(state.clone());
        }

        for i in first..new_len {
            let line = new_lines
                .get(i)
                .map(|s| s.as_ref().strip_suffix('\r').unwrap_or(s.as_ref()))
                .unwrap_or("");
            let hl = self.highlight_line_raw(line, &state);
            out_lines.push(hl.spans);
            let new_end = hl.end_state;
            fresh_end = i + 1;
            out_states.push(new_end.clone());

            // Convergence check: after the edited region, if end state matches previous start-of-next-line state.
            if i >= edit.new_end_line {
                let old_next_state_index = (i as isize + 1 - line_delta) as isize;
                if old_next_state_index >= 0
                    && (old_next_state_index as usize) < previous.states.len()
                    && previous.states[old_next_state_index as usize] == new_end
                {
                    let mut j = i + 1;
                    while j < new_len {
                        let old_j = (j as isize - line_delta) as isize;
                        if old_j >= 0 && (old_j as usize) < previous.lines.len() {
                            out_lines.push(previous.lines[old_j as usize].clone());
                        } else {
                            let tail_line = new_lines
                                .get(j)
                                .map(|s| s.as_ref().strip_suffix('\r').unwrap_or(s.as_ref()))
                                .unwrap_or("");
                            let hl2 =
                                self.highlight_line_raw(tail_line, out_states.last().unwrap());
                            out_states.push(hl2.end_state);
                            fresh_end = j + 1;
                            out_lines.push(hl2.spans);
                            j += 1;
                            continue;
                        }
                        let old_state_j = (j as isize + 1 - line_delta) as isize;
                        if old_state_j >= 0 && (old_state_j as usize) < previous.states.len() {
                            out_states.push(previous.states[old_state_j as usize].clone());
                        } else {
                            out_states.push(out_states.last().cloned().unwrap_or_default());
                        }
                        j += 1;
                    }
                    while out_states.len() < out_lines.len() + 1 {
                        out_states.push(out_states.last().cloned().unwrap_or_default());
                    }
                    out_states.truncate(out_lines.len() + 1);
                    self.overlay_changed(new_lines, &mut out_lines, &out_states, first, fresh_end);
                    return HighlightResult {
                        lines: out_lines,
                        states: out_states,
                    };
                }
            }

            state = new_end;
        }

        while out_states.len() < out_lines.len() + 1 {
            out_states.push(out_states.last().cloned().unwrap_or_default());
        }
        out_states.truncate(out_lines.len() + 1);
        self.overlay_changed(new_lines, &mut out_lines, &out_states, first, fresh_end);
        HighlightResult {
            lines: out_lines,
            states: out_states,
        }
    }

    /// Highlights pre-split lines into `Arc<[SyntaxSpan]>` slices for O(1) unaffected line reuse.
    #[must_use]
    pub fn highlight_shared_lines<S: AsRef<str>>(
        &self,
        source_lines: &[S],
    ) -> SharedHighlightResult {
        if source_lines.is_empty() {
            return SharedHighlightResult {
                lines: vec![Arc::from([])],
                states: vec![LineState::default(), LineState::default()],
            };
        }
        let mut lines = Vec::with_capacity(source_lines.len());
        let mut states = Vec::with_capacity(source_lines.len() + 1);
        let mut state = LineState::default();
        states.push(state.clone());

        for raw in source_lines {
            let line = raw.as_ref().strip_suffix('\r').unwrap_or(raw.as_ref());
            let hl = self.highlight_line_raw(line, &state);
            state = hl.end_state;
            lines.push(Arc::from(hl.spans));
            states.push(state.clone());
        }
        self.overlay_names(source_lines, &mut lines);

        SharedHighlightResult { lines, states }
    }

    /// Incrementally updates a `SharedHighlightResult` without cloning unaffected line spans.
    #[must_use]
    pub fn highlight_shared_incremental<S: AsRef<str>>(
        &self,
        new_lines: &[S],
        previous: &SharedHighlightResult,
        edit: TextEdit,
    ) -> SharedHighlightResult {
        let new_len = new_lines.len().max(1);
        let old_lines_len = previous.lines.len();
        let line_delta = new_len as isize - old_lines_len as isize;

        let mut out_lines: Vec<Arc<[SyntaxSpan]>> = Vec::with_capacity(new_len);
        let mut out_states: Vec<LineState> = Vec::with_capacity(new_len + 1);

        let first = edit.start_line.min(new_len.saturating_sub(1));
        let mut fresh_end = first;
        for i in 0..first {
            out_lines.push(
                previous
                    .lines
                    .get(i)
                    .cloned()
                    .unwrap_or_else(|| Arc::from([])),
            );
            out_states.push(previous.states.get(i).cloned().unwrap_or_default());
        }

        let mut state = previous
            .states
            .get(first)
            .cloned()
            .unwrap_or_else(|| out_states.last().cloned().unwrap_or_default());
        while out_states.len() < first {
            out_states.push(LineState::default());
        }
        if out_states.len() == first {
            out_states.push(state.clone());
        }

        for i in first..new_len {
            let line = new_lines
                .get(i)
                .map(|s| s.as_ref().strip_suffix('\r').unwrap_or(s.as_ref()))
                .unwrap_or("");
            let hl = self.highlight_line_raw(line, &state);
            out_lines.push(Arc::from(hl.spans));
            let new_end = hl.end_state;
            fresh_end = i + 1;
            out_states.push(new_end.clone());

            if i >= edit.new_end_line {
                let old_next_state_index = (i as isize + 1 - line_delta) as isize;
                if old_next_state_index >= 0
                    && (old_next_state_index as usize) < previous.states.len()
                    && previous.states[old_next_state_index as usize] == new_end
                {
                    let mut j = i + 1;
                    while j < new_len {
                        let old_j = (j as isize - line_delta) as isize;
                        if old_j >= 0 && (old_j as usize) < previous.lines.len() {
                            out_lines.push(Arc::clone(&previous.lines[old_j as usize]));
                        } else {
                            let tail_line = new_lines
                                .get(j)
                                .map(|s| s.as_ref().strip_suffix('\r').unwrap_or(s.as_ref()))
                                .unwrap_or("");
                            let hl2 =
                                self.highlight_line_raw(tail_line, out_states.last().unwrap());
                            out_states.push(hl2.end_state);
                            fresh_end = j + 1;
                            out_lines.push(Arc::from(hl2.spans));
                            j += 1;
                            continue;
                        }
                        let old_state_j = (j as isize + 1 - line_delta) as isize;
                        if old_state_j >= 0 && (old_state_j as usize) < previous.states.len() {
                            out_states.push(previous.states[old_state_j as usize].clone());
                        } else {
                            out_states.push(out_states.last().cloned().unwrap_or_default());
                        }
                        j += 1;
                    }
                    while out_states.len() < out_lines.len() + 1 {
                        out_states.push(out_states.last().cloned().unwrap_or_default());
                    }
                    out_states.truncate(out_lines.len() + 1);
                    self.overlay_changed(new_lines, &mut out_lines, &out_states, first, fresh_end);
                    return SharedHighlightResult {
                        lines: out_lines,
                        states: out_states,
                    };
                }
            }

            state = new_end;
        }

        while out_states.len() < out_lines.len() + 1 {
            out_states.push(out_states.last().cloned().unwrap_or_default());
        }
        out_states.truncate(out_lines.len() + 1);
        self.overlay_changed(new_lines, &mut out_lines, &out_states, first, fresh_end);
        SharedHighlightResult {
            lines: out_lines,
            states: out_states,
        }
    }

    /// For HIDL, the pass over the tokens of the whole text that says what each name is (see `hidl_lex`).
    fn overlay_names<S: AsRef<str>>(&self, lines: &[S], rows: &mut impl hidl_lex::SpanRows) {
        if self.language == Language::Hidl {
            hidl_lex::overlay(lines, 0, lines.len(), rows);
        }
    }

    /// The same after an edit, over the lines it changed and out to the nearest places where nothing is open.
    fn overlay_changed<S: AsRef<str>>(
        &self,
        lines: &[S],
        rows: &mut impl hidl_lex::SpanRows,
        states: &[LineState],
        from: usize,
        fresh_end: usize,
    ) {
        if self.language == Language::Hidl {
            let (start, end) = hidl_lex::window(lines, states, from, fresh_end);
            hidl_lex::overlay(lines, start, end, rows);
        }
    }
}

/// A foldable range of lines. `start` is the line that remains visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRange {
    pub start: usize,
    pub end: usize,
    pub kind: FoldKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FoldKind {
    Braces,
    Brackets,
    Parens,
    /// By how far in the lines begin, or by headings.
    Indent,
    Comment,
    Region,
    Imports,
}

/// Compute simple fold ranges from source text.
/// Uses bracket/brace/paren nesting and comment blocks. Portable and language-aware enough for editors.
#[must_use]
pub fn fold_ranges(source: &str, language: Language) -> Vec<FoldRange> {
    let lines: Vec<&str> = source
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    let mut ranges: Vec<FoldRange> = Vec::new();
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut block_comment_depth: u16 = 0;
    let mut plus_comment_depth: u16 = 0;
    let mut comment_start: usize = 0;
    let mut in_string: Option<char> = None;
    let mut escape = false;

    let allows_c_block = !matches!(
        language,
        Language::Python
            | Language::Toml
            | Language::Markdown
            | Language::Json
            | Language::Shell
            | Language::Ini
            | Language::Xml
            | Language::Html
            | Language::Diff
    );
    let allows_slash_slash = allows_c_block;
    let allows_hash_comment = matches!(
        language,
        Language::Python | Language::Toml | Language::Shell | Language::Ini
    );
    let is_markup = matches!(language, Language::Xml | Language::Html);

    for (line_idx, line) in lines.iter().enumerate() {
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let ch = line[i..].chars().next().unwrap();
            let cl = ch.len_utf8();

            if block_comment_depth > 0 {
                let close = if is_markup { "-->" } else { "*/" };
                let open = if is_markup { "<!--" } else { "/*" };
                if line[i..].starts_with(close) {
                    block_comment_depth -= 1;
                    i += close.len();
                    if block_comment_depth == 0 && line_idx > comment_start {
                        ranges.push(FoldRange {
                            start: comment_start,
                            end: line_idx,
                            kind: FoldKind::Comment,
                        });
                    }
                    continue;
                }
                if !is_markup && line[i..].starts_with(open) {
                    block_comment_depth += 1;
                    i += open.len();
                    continue;
                }
                i += cl;
                continue;
            }

            if plus_comment_depth > 0 {
                if line[i..].starts_with("+/") {
                    plus_comment_depth -= 1;
                    i += 2;
                    if plus_comment_depth == 0 && line_idx > comment_start {
                        ranges.push(FoldRange {
                            start: comment_start,
                            end: line_idx,
                            kind: FoldKind::Comment,
                        });
                    }
                    continue;
                }
                if line[i..].starts_with("/+") {
                    plus_comment_depth += 1;
                    i += 2;
                    continue;
                }
                i += cl;
                continue;
            }

            if let Some(q) = in_string {
                if escape {
                    escape = false;
                    i += cl;
                    continue;
                }
                if ch == '\\' {
                    escape = true;
                    i += cl;
                    continue;
                }
                if ch == q {
                    in_string = None;
                }
                i += cl;
                continue;
            }

            // line comments
            if (allows_slash_slash && line[i..].starts_with("//"))
                || (allows_hash_comment && ch == '#')
                || (language == Language::Ini && ch == ';')
            {
                break;
            }
            if is_markup && line[i..].starts_with("<!--") {
                block_comment_depth = 1;
                comment_start = line_idx;
                i += 4;
                continue;
            }
            if allows_c_block && line[i..].starts_with("/*") {
                block_comment_depth = 1;
                comment_start = line_idx;
                i += 2;
                continue;
            }
            if language == Language::D && line[i..].starts_with("/+") {
                plus_comment_depth = 1;
                comment_start = line_idx;
                i += 2;
                continue;
            }

            if language == Language::Rust && (ch == 'r' || ch == 'b') {
                if let Some(end) = scan_rust_raw_string(line, i) {
                    i = end;
                    continue;
                }
            }

            if ch == '\'' && language == Language::Rust && !is_rust_char_literal(line, i + cl) {
                i += cl;
                continue;
            }

            match ch {
                '"' | '\'' | '`' => {
                    in_string = Some(ch);
                    i += cl;
                    continue;
                }
                '{' | '[' | '(' => {
                    stack.push((ch, line_idx));
                    i += cl;
                    continue;
                }
                '}' | ']' | ')' => {
                    let open = match ch {
                        '}' => '{',
                        ']' => '[',
                        ')' => '(',
                        _ => ch,
                    };
                    if let Some(pos) = stack.iter().rposition(|(o, _)| *o == open) {
                        let (_, start) = stack.remove(pos);
                        if line_idx > start {
                            let kind = match ch {
                                '}' => FoldKind::Braces,
                                ']' => FoldKind::Brackets,
                                ')' => FoldKind::Parens,
                                _ => FoldKind::Braces,
                            };
                            ranges.push(FoldRange {
                                start,
                                end: line_idx,
                                kind,
                            });
                        }
                    }
                    i += cl;
                    continue;
                }
                _ => {}
            }

            i += cl;
        }
        in_string = None; // single-line strings end at line break
        escape = false;
    }

    // Markdown heading folds (simple: until next heading of same or higher level)
    if language == Language::Markdown {
        ranges.extend(markdown_heading_folds(&lines));
    }

    ranges.sort_by_key(|r| (r.start, r.end));
    ranges.dedup();
    ranges
}

fn is_rust_char_literal(text: &str, after_quote: usize) -> bool {
    let rest = text.get(after_quote..).unwrap_or("");
    let mut it = rest.chars();
    match (it.next(), it.next()) {
        (Some('\\'), _) => true,
        (Some(c), Some('\'')) if c != '\'' => true,
        _ => false,
    }
}

fn markdown_heading_folds(lines: &[&str]) -> Vec<FoldRange> {
    let mut ranges = Vec::new();
    let mut headings: Vec<(usize, usize)> = Vec::new(); // (line, level)
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        let hashes = t.bytes().take_while(|b| *b == b'#').count();
        if hashes > 0
            && hashes <= 6
            && t.as_bytes()
                .get(hashes)
                .copied()
                .map(|b| b == b' ' || b == b'\t')
                .unwrap_or(t.len() == hashes)
        {
            headings.push((i, hashes));
        }
    }
    for (idx, &(start, level)) in headings.iter().enumerate() {
        let mut end = lines.len().saturating_sub(1);
        for &(next_line, next_level) in headings.iter().skip(idx + 1) {
            if next_level <= level {
                end = next_line.saturating_sub(1);
                break;
            }
        }
        while end > start && lines[end].trim().is_empty() {
            end -= 1;
        }
        if end > start {
            ranges.push(FoldRange {
                start,
                end,
                kind: FoldKind::Region,
            });
        }
    }
    ranges
}

/// Find the byte range of the word at `offset` (byte offset within `line`).
#[must_use]
pub fn word_range_at(line: &str, offset: usize) -> Option<(usize, usize)> {
    let bytes = line.as_bytes();
    if offset > bytes.len() {
        return None;
    }
    let mut pos = offset.min(bytes.len());
    // if at end or not on ident, try previous char
    let at_ident = line
        .get(pos..)
        .and_then(|s| s.chars().next())
        .is_some_and(is_ident_continue);
    if !at_ident {
        if pos == 0 {
            return None;
        }
        // move left by one char
        let mut prev = pos - 1;
        while prev > 0 && !line.is_char_boundary(prev) {
            prev -= 1;
        }
        let ch = line[prev..].chars().next().unwrap();
        if !is_ident_continue(ch) {
            return None;
        }
        pos = prev;
    }
    let mut start = pos;
    while start > 0 {
        let mut prev = start - 1;
        while prev > 0 && !line.is_char_boundary(prev) {
            prev -= 1;
        }
        let ch = line[prev..].chars().next().unwrap();
        if is_ident_continue(ch) {
            start = prev;
        } else {
            break;
        }
    }
    let mut end = pos;
    while end < bytes.len() {
        let ch = line[end..].chars().next().unwrap();
        if is_ident_continue(ch) {
            end += ch.len_utf8();
        } else {
            break;
        }
    }
    if end > start {
        Some((start, end))
    } else {
        None
    }
}

/// Find matching bracket in `source` for the bracket at `offset` (byte offset in full source).
/// Returns the byte offset of the matching bracket.
#[must_use]
pub fn matching_bracket(source: &str, offset: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    if offset >= bytes.len() {
        return None;
    }
    let ch = *bytes.get(offset)? as char;
    let (open, close, forward) = match ch {
        '(' => ('(', ')', true),
        '[' => ('[', ']', true),
        '{' => ('{', '}', true),
        ')' => ('(', ')', false),
        ']' => ('[', ']', false),
        '}' => ('{', '}', false),
        _ => return None,
    };
    let mut depth: i32 = 0;
    if forward {
        let mut i = offset;
        while i < bytes.len() {
            let c = source[i..].chars().next().unwrap();
            if c == open {
                depth += 1;
            } else if c == close {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            i += c.len_utf8();
        }
    } else {
        // walk backward by char boundaries
        let mut i = offset as isize;
        while i >= 0 {
            let iu = i as usize;
            let c = source[iu..].chars().next().unwrap();
            if c == close {
                depth += 1;
            } else if c == open {
                depth -= 1;
                if depth == 0 {
                    return Some(iu);
                }
            }
            // prev char boundary
            let mut prev = iu as isize - 1;
            while prev >= 0 && !source.is_char_boundary(prev as usize) {
                prev -= 1;
            }
            i = prev;
        }
    }
    None
}

/// Return bracket pairs (open_offset, close_offset) for the source, useful for selection/enclosure.
#[must_use]
pub fn bracket_pairs(source: &str) -> Vec<(usize, usize)> {
    bracket_pairs_for(source, None)
}

/// Language-aware bracket pair finder supporting nested comments and lifetimes.
#[must_use]
pub fn bracket_pairs_for(source: &str, language: Option<Language>) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut i = 0usize;
    let bytes = source.as_bytes();
    let mut in_string: Option<char> = None;
    let mut escape = false;
    let mut in_line_comment = false;
    let mut block_comment_depth: usize = 0;
    let mut plus_comment_depth: usize = 0;

    let allows_hash = matches!(
        language,
        Some(Language::Python | Language::Toml | Language::Shell | Language::Ini)
    );
    let check_lifetimes = matches!(language, None | Some(Language::Rust));

    while i < bytes.len() {
        let ch = source[i..].chars().next().unwrap();
        let cl = ch.len_utf8();
        if in_line_comment {
            if ch == '\n' {
                in_line_comment = false;
            }
            i += cl;
            continue;
        }
        if block_comment_depth > 0 {
            if source[i..].starts_with("*/") {
                block_comment_depth -= 1;
                i += 2;
                continue;
            }
            if source[i..].starts_with("/*") {
                block_comment_depth += 1;
                i += 2;
                continue;
            }
            i += cl;
            continue;
        }
        if plus_comment_depth > 0 {
            if source[i..].starts_with("+/") {
                plus_comment_depth -= 1;
                i += 2;
                continue;
            }
            if source[i..].starts_with("/+") {
                plus_comment_depth += 1;
                i += 2;
                continue;
            }
            i += cl;
            continue;
        }
        if let Some(q) = in_string {
            if escape {
                escape = false;
                i += cl;
                continue;
            }
            if ch == '\\' {
                escape = true;
                i += cl;
                continue;
            }
            if ch == q {
                in_string = None;
            }
            i += cl;
            continue;
        }
        if source[i..].starts_with("//") || (allows_hash && ch == '#') {
            in_line_comment = true;
            i += if ch == '#' { 1 } else { 2 };
            continue;
        }
        if source[i..].starts_with("/*") {
            block_comment_depth = 1;
            i += 2;
            continue;
        }
        if language == Some(Language::D) && source[i..].starts_with("/+") {
            plus_comment_depth = 1;
            i += 2;
            continue;
        }
        if ch == '\'' && check_lifetimes && !is_rust_char_literal(source, i + cl) {
            i += cl;
            continue;
        }
        match ch {
            '"' | '\'' | '`' => in_string = Some(ch),
            '(' | '[' | '{' => stack.push((ch, i)),
            ')' | ']' | '}' => {
                let open = match ch {
                    ')' => '(',
                    ']' => '[',
                    '}' => '{',
                    _ => ch,
                };
                if let Some(pos) = stack.iter().rposition(|(o, _)| *o == open) {
                    let (_, open_i) = stack.remove(pos);
                    pairs.push((open_i, i));
                }
            }
            _ => {}
        }
        i += cl;
    }
    pairs
}

/// Return the smallest enclosing bracket pair for `offset`.
#[must_use]
pub fn enclosing_brackets(source: &str, offset: usize) -> Option<(usize, usize)> {
    let mut best: Option<(usize, usize)> = None;
    for (open, close) in bracket_pairs(source) {
        if open <= offset && offset <= close {
            match best {
                None => best = Some((open, close)),
                Some((bo, bc)) if (close - open) < (bc - bo) => best = Some((open, close)),
                _ => {}
            }
        }
    }
    best
}

/// Convenience: split source into lines (without line endings).
#[must_use]
pub fn split_lines(source: &str) -> Vec<&str> {
    source
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(line_spans: &[SyntaxSpan], source_line: &str) -> Vec<(String, SyntaxKind)> {
        line_spans
            .iter()
            .map(|s| (source_line[s.start..s.end()].to_string(), s.kind))
            .collect()
    }

    fn has_token(spans: &[SyntaxSpan], line: &str, text: &str, kind: SyntaxKind) -> bool {
        spans
            .iter()
            .any(|s| &line[s.start..s.end()] == text && s.kind == kind)
    }

    #[test]
    fn hidl_keywords_comments_numbers_strings() {
        let src = "let x = 42; // hi\nconst name = \"ok\";";
        let h = Highlighter::new(Language::Hidl);
        let r = h.highlight(src);
        assert_eq!(r.lines.len(), 2);
        assert!(has_token(
            &r.lines[0],
            "let x = 42; // hi",
            "let",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[0],
            "let x = 42; // hi",
            "42",
            SyntaxKind::Number
        ));
        assert!(has_token(
            &r.lines[0],
            "let x = 42; // hi",
            "// hi",
            SyntaxKind::Comment
        ));
        assert!(has_token(
            &r.lines[1],
            "const name = \"ok\";",
            "const",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "const name = \"ok\";",
            "\"ok\"",
            SyntaxKind::Text
        ));
    }

    #[test]
    fn hidl_block_comment_multiline_state() {
        let src = "let a = 1; /* open\nstill comment\nend */ let b = 2;";
        let h = Highlighter::new(Language::Hidl);
        let r = h.highlight(src);
        assert_eq!(r.lines.len(), 3);
        // middle line is entirely comment
        assert!(r.lines[1].iter().all(|s| s.kind == SyntaxKind::Comment));
        // after comment closes, 'let' on line 3 is keyword
        assert!(has_token(
            &r.lines[2],
            "end */ let b = 2;",
            "let",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[2],
            "end */ let b = 2;",
            "2",
            SyntaxKind::Number
        ));
        // states: line 1 starts plain, line 2 starts in block comment, line 3 starts in block comment, end plain
        assert!(r.states[0].block_comment_depth == 0);
        assert!(r.states[1].block_comment_depth > 0);
        assert!(r.states[2].block_comment_depth > 0);
        assert!(r.states[3].block_comment_depth == 0);
    }

    #[test]
    fn rust_highlighting_basics() {
        let src =
            "fn main() {\n    let mut x: u32 = 0xFF;\n    // comment\n    println!(\"hi\\n\");\n}";
        let h = Highlighter::new(Language::Rust);
        let r = h.highlight(src);
        assert!(has_token(
            &r.lines[0],
            "fn main() {",
            "fn",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "    let mut x: u32 = 0xFF;",
            "let",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "    let mut x: u32 = 0xFF;",
            "mut",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "    let mut x: u32 = 0xFF;",
            "u32",
            SyntaxKind::Type
        ));
        assert!(has_token(
            &r.lines[1],
            "    let mut x: u32 = 0xFF;",
            "0xFF",
            SyntaxKind::Number
        ));
        assert!(has_token(
            &r.lines[2],
            "    // comment",
            "// comment",
            SyntaxKind::Comment
        ));
        assert!(has_token(
            &r.lines[3],
            "    println!(\"hi\\n\");",
            "println",
            SyntaxKind::Builtin
        ));
        // string and escape
        assert!(r.lines[3].iter().any(|s| s.kind == SyntaxKind::Text));
        assert!(r.lines[3].iter().any(|s| s.kind == SyntaxKind::Escape));
    }

    #[test]
    fn csharp_highlighting_basics() {
        let src = "using System;\npublic class Foo {\n    // note\n    string s = \"hello\";\n    if (true) return 1;\n}";
        let h = Highlighter::new(Language::CSharp);
        let r = h.highlight(src);
        assert!(has_token(
            &r.lines[0],
            "using System;",
            "using",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "public class Foo {",
            "public",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "public class Foo {",
            "class",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[2],
            "    // note",
            "// note",
            SyntaxKind::Comment
        ));
        assert!(has_token(
            &r.lines[3],
            "    string s = \"hello\";",
            "string",
            SyntaxKind::Type
        ));
        assert!(has_token(
            &r.lines[3],
            "    string s = \"hello\";",
            "\"hello\"",
            SyntaxKind::Text
        ));
        assert!(has_token(
            &r.lines[4],
            "    if (true) return 1;",
            "if",
            SyntaxKind::Control
        ));
        assert!(has_token(
            &r.lines[4],
            "    if (true) return 1;",
            "true",
            SyntaxKind::Constant
        ));
        assert!(has_token(
            &r.lines[4],
            "    if (true) return 1;",
            "return",
            SyntaxKind::Control
        ));
        assert!(has_token(
            &r.lines[4],
            "    if (true) return 1;",
            "1",
            SyntaxKind::Number
        ));
    }

    #[test]
    fn wgsl_highlighting() {
        let src = "@vertex\nfn main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {\n  let x = 1.0;\n  return vec4f(0.0, 0.0, 0.0, 1.0);\n}";
        let h = Highlighter::new(Language::Wgsl);
        let r = h.highlight(src);
        assert!(has_token(
            &r.lines[0],
            "@vertex",
            "@vertex",
            SyntaxKind::Directive
        ));
        assert!(has_token(
            &r.lines[1],
            "fn main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {",
            "fn",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[1],
            "fn main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {",
            "u32",
            SyntaxKind::Type
        ));
        assert!(has_token(
            &r.lines[2],
            "  let x = 1.0;",
            "let",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[2],
            "  let x = 1.0;",
            "1.0",
            SyntaxKind::Number
        ));
        assert!(has_token(
            &r.lines[3],
            "  return vec4f(0.0, 0.0, 0.0, 1.0);",
            "return",
            SyntaxKind::Control
        ));
    }

    #[test]
    fn slang_highlighting() {
        let src = "struct V { float3 p; };\n[numthreads(1,1,1)]\nvoid main() { return; }";
        let h = Highlighter::new(Language::Slang);
        let r = h.highlight(src);
        assert!(has_token(
            &r.lines[0],
            "struct V { float3 p; };",
            "struct",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[0],
            "struct V { float3 p; };",
            "float3",
            SyntaxKind::Type
        ));
        assert!(has_token(
            &r.lines[2],
            "void main() { return; }",
            "void",
            SyntaxKind::Type
        ));
        assert!(has_token(
            &r.lines[2],
            "void main() { return; }",
            "return",
            SyntaxKind::Control
        ));
    }

    #[test]
    fn json_highlighting() {
        let src = "{\n  \"name\": \"hex\",\n  \"count\": 3,\n  \"ok\": true,\n  \"x\": null\n}";
        let h = Highlighter::new(Language::Json);
        let r = h.highlight(src);
        assert!(has_token(
            &r.lines[1],
            "  \"name\": \"hex\",",
            "\"name\"",
            SyntaxKind::Property
        ));
        assert!(has_token(
            &r.lines[1],
            "  \"name\": \"hex\",",
            "\"hex\"",
            SyntaxKind::Text
        ));
        assert!(has_token(
            &r.lines[2],
            "  \"count\": 3,",
            "3",
            SyntaxKind::Number
        ));
        assert!(has_token(
            &r.lines[3],
            "  \"ok\": true,",
            "true",
            SyntaxKind::Constant
        ));
        assert!(has_token(
            &r.lines[4],
            "  \"x\": null",
            "null",
            SyntaxKind::Constant
        ));
    }

    #[test]
    fn markdown_highlighting() {
        let src =
            "# Title\n\n- item\n> quote\n`code` and **bold** [link](x)\n```rs\nlet x = 1;\n```";
        let h = Highlighter::new(Language::Markdown);
        let r = h.highlight(src);
        assert!(r.lines[0].iter().any(|s| s.kind == SyntaxKind::Declaration)); // heading
        assert!(r.lines[2].iter().any(|s| s.kind == SyntaxKind::Operator)); // list marker
        assert!(r.lines[3].iter().any(|s| s.kind == SyntaxKind::Property)); // blockquote
        assert!(r.lines[4].iter().any(|s| s.kind == SyntaxKind::Text)); // inline code
        assert!(r.lines[4].iter().any(|s| s.kind == SyntaxKind::Keyword)); // bold markers
        assert!(r.lines[4].iter().any(|s| s.kind == SyntaxKind::Reference)); // link
        assert!(r.lines[5].iter().any(|s| s.kind == SyntaxKind::Directive)); // fence
        assert!(r.lines[6].iter().any(|s| s.kind == SyntaxKind::Text)); // fenced code treated as text
        assert!(r.lines[7].iter().any(|s| s.kind == SyntaxKind::Directive)); // closing fence
    }

    #[test]
    fn incremental_multiline_block_comment() {
        let h = Highlighter::new(Language::Rust);
        let before = "fn a() {}\n/* comment\nstill */\nfn b() {}\n";
        let mut r = h.highlight(before);
        assert!(r.lines[2].iter().all(|s| s.kind == SyntaxKind::Comment));

        // Edit line 1: remove comment start so following lines become code.
        let after = "fn a() {}\n// comment\nstill */\nfn b() {}\n";
        let edit = TextEdit {
            start_line: 1,
            old_end_line: 1,
            new_end_line: 1,
        };
        r = h.highlight_incremental(after, &r, edit);
        assert!(has_token(
            &r.lines[1],
            "// comment",
            "// comment",
            SyntaxKind::Comment
        ));
        // line 2 should no longer be a pure block comment
        assert!(r.lines[2].iter().any(|s| s.kind != SyntaxKind::Comment));
        // line 3 should be highlighted as code
        assert!(has_token(
            &r.lines[3],
            "fn b() {}",
            "fn",
            SyntaxKind::Keyword
        ));

        // Full re-highlight should match.
        let full = h.highlight(after);
        assert_eq!(r.lines, full.lines);
        assert_eq!(r.states, full.states);
    }

    #[test]
    fn folding_braces_and_markdown() {
        let code = "fn main() {\n  if true {\n    x();\n  }\n}\n";
        let ranges = fold_ranges(code, Language::Rust);
        assert!(
            ranges
                .iter()
                .any(|r| r.kind == FoldKind::Braces && r.start == 0 && r.end == 4)
        );
        assert!(
            ranges
                .iter()
                .any(|r| r.kind == FoldKind::Braces && r.start == 1 && r.end == 3)
        );

        let md = "# A\ntext\n## B\nmore\n# C\n";
        let md_ranges = fold_ranges(md, Language::Markdown);
        assert!(
            md_ranges
                .iter()
                .any(|r| r.kind == FoldKind::Region && r.start == 0)
        );
    }

    #[test]
    fn selection_helpers() {
        let line = "let hello_world = 1;";
        let w = word_range_at(line, 6).unwrap();
        assert_eq!(&line[w.0..w.1], "hello_world");
        assert!(word_range_at(line, 3).is_some());

        let src = "fn f() { let x = (1 + 2); }";
        let open = src.find('{').unwrap();
        let close = matching_bracket(src, open).unwrap();
        assert_eq!(&src[close..close + 1], "}");
        let inner_open = src.find('(').unwrap();
        let inner_close = matching_bracket(src, inner_open).unwrap();
        assert_eq!(&src[inner_close..inner_close + 1], ")");
        let enc = enclosing_brackets(src, src.find("1 + 2").unwrap()).unwrap();
        assert_eq!(&src[enc.0..enc.0 + 1], "(");
    }

    #[test]
    fn language_lookup() {
        assert_eq!(Language::from_extension("rs"), Some(Language::Rust));
        assert_eq!(Language::from_extension(".hor"), Some(Language::Hidl));
        assert_eq!(Language::from_language_id("csharp"), Some(Language::CSharp));
        assert_eq!(
            Language::from_path("foo/bar.ts"),
            Some(Language::TypeScript)
        );
        let h = Highlighter::for_extension("wgsl").unwrap();
        assert_eq!(h.language().name(), "WGSL");
    }

    #[test]
    fn template_string_multiline_js() {
        let src = "const s = `hello\n${name}\nend`;\nconst x = 1;";
        let h = Highlighter::new(Language::JavaScript);
        let r = h.highlight(src);
        // backtick spans are text
        assert!(r.lines[0].iter().any(|s| s.kind == SyntaxKind::Text));
        // middle line is inside template but has expression
        assert!(has_token(&r.lines[1], "${name}", "name", SyntaxKind::Name));
        // after template closes, next line is normal code
        assert!(has_token(
            &r.lines[3],
            "const x = 1;",
            "const",
            SyntaxKind::Keyword
        ));
        assert!(has_token(
            &r.lines[3],
            "const x = 1;",
            "1",
            SyntaxKind::Number
        ));
    }
}
