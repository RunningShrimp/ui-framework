//! 语法高亮语言表、语义令牌与主题调色板(ADR-021,零外部依赖)。

/// 支持的轻量语法高亮语言。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum HighlightLang {
    /// 纯文本(无词法着色)。
    #[default]
    Plain,
    /// Rust。
    Rust,
    /// TypeScript / JavaScript。
    TypeScript,
    /// Python。
    Python,
    /// C / C++。
    Cpp,
    /// Go。
    Go,
    /// JSON / JSONC。
    Json,
    /// TOML。
    Toml,
}

impl HighlightLang {
    /// 由 Markdown 围栏语言标识解析语言。
    #[must_use]
    pub fn from_fence(tag: &str) -> Self {
        match tag.trim().to_ascii_lowercase().as_str() {
            "rs" | "rust" => Self::Rust,
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "typescript" | "javascript" => {
                Self::TypeScript
            }
            "py" | "pyi" | "python" => Self::Python,
            "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "hxx" | "c++" => Self::Cpp,
            "go" | "golang" => Self::Go,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            _ => Self::Plain,
        }
    }

    /// 由文件扩展名(可带或不带前导 `.`)解析语言。
    #[must_use]
    pub fn from_extension(ext: &str) -> Self {
        Self::from_fence(ext.trim().trim_start_matches('.'))
    }

    /// 返回该语言的词法规则表。
    #[must_use]
    pub(crate) const fn rules(self) -> LangRules {
        match self {
            Self::Plain => PLAIN_RULES,
            Self::Rust => RUST_RULES,
            Self::TypeScript => TS_RULES,
            Self::Python => PYTHON_RULES,
            Self::Cpp => CPP_RULES,
            Self::Go => GO_RULES,
            Self::Json => JSON_RULES,
            Self::Toml => TOML_RULES,
        }
    }
}

/// 16 种语义词法令牌类别。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum TokenKind {
    /// 普通文本/空白。
    #[default]
    Plain,
    /// 声明/修饰关键字。
    Keyword,
    /// 控制流关键字。
    ControlFlow,
    /// 类型名或原生基础类型。
    Type,
    /// 函数或方法调用/定义名。
    Function,
    /// 宏调用(如 Rust `println!`)。
    Macro,
    /// 普通变量/标识符。
    Variable,
    /// 属性/字段/JSON 或 TOML 键名。
    Property,
    /// 数字字面量。
    Number,
    /// 字符串或字符字面量。
    String,
    /// 普通注释。
    Comment,
    /// 文档注释(`///`, `//!`, `/** */`)。
    DocComment,
    /// 属性/装饰器(`#[derive(...)]`, `@decorator`, `[section]`)。
    Attribute,
    /// 运算符。
    Operator,
    /// 分隔/标点符号。
    Punctuation,
    /// Rust 生命周期标识(`'a`, `'static`)。
    Lifetime,
}

/// 单个令牌的视觉样式。
#[derive(Copy, Clone, Debug, Eq, PartialEq, Hash)]
pub struct TokenStyle {
    /// 前景色(RGBA8)。
    pub color: [u8; 4],
    /// 字重(100–900)。
    pub weight: u16,
    /// 是否斜体。
    pub italic: bool,
}

/// 语法高亮主题预设(满足 APCA 高可读对比度)。
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq, Hash)]
pub enum SyntaxTheme {
    /// 深色编辑器主题(VS Code Dark+ 灵感)。
    #[default]
    DarkPlus,
    /// 浅色编辑器主题(VS Code Light+ 灵感)。
    LightPlus,
    /// 高对比度无障碍主题。
    HighContrast,
}

impl SyntaxTheme {
    /// 返回指定令牌类别在当前主题下的前景色/字重/斜体样式。
    #[must_use]
    pub const fn style_for(self, kind: TokenKind) -> TokenStyle {
        let (color, weight, italic) = match self {
            Self::DarkPlus => dark_plus_style(kind),
            Self::LightPlus => light_plus_style(kind),
            Self::HighContrast => high_contrast_style(kind),
        };
        TokenStyle {
            color,
            weight,
            italic,
        }
    }

    /// 搜索命中背景高亮色(RGBA8)。
    #[must_use]
    pub const fn search_match_bg(self) -> [u8; 4] {
        match self {
            Self::DarkPlus => [234, 179, 8, 96],
            Self::LightPlus => [250, 204, 21, 128],
            Self::HighContrast => [255, 230, 0, 140],
        }
    }

    /// 匹配括号背景高亮色(RGBA8)。
    #[must_use]
    pub const fn bracket_match_bg(self) -> [u8; 4] {
        match self {
            Self::DarkPlus => [86, 156, 214, 96],
            Self::LightPlus => [59, 130, 246, 72],
            Self::HighContrast => [0, 255, 255, 110],
        }
    }

    /// 当前活动行背景色(RGBA8)。
    #[must_use]
    pub const fn active_line_bg(self) -> [u8; 4] {
        match self {
            Self::DarkPlus => [42, 45, 52, 255],
            Self::LightPlus => [239, 244, 251, 255],
            Self::HighContrast => [26, 36, 54, 255],
        }
    }

    /// 代码容器背景色(RGBA8)。
    #[must_use]
    pub const fn editor_bg(self) -> [u8; 4] {
        match self {
            Self::DarkPlus => [30, 30, 30, 255],
            Self::LightPlus => [255, 255, 255, 255],
            Self::HighContrast => [0, 0, 0, 255],
        }
    }

    /// 代码容器行号槽文字色(RGBA8)。
    #[must_use]
    pub const fn gutter_fg(self) -> [u8; 4] {
        match self {
            Self::DarkPlus => [133, 133, 133, 255],
            Self::LightPlus => [110, 118, 129, 255],
            Self::HighContrast => [200, 200, 200, 255],
        }
    }

    /// 诊断严重度背景提示色(RGBA8)。
    #[must_use]
    pub const fn diagnostic_tint(self, error: bool, warning: bool) -> [u8; 4] {
        match (self, error, warning) {
            (Self::DarkPlus, true, _) => [244, 71, 71, 64],
            (Self::LightPlus, true, _) => [220, 38, 38, 48],
            (Self::HighContrast, true, _) => [255, 68, 68, 96],
            (Self::DarkPlus, false, true) => [234, 179, 8, 56],
            (Self::LightPlus, false, true) => [217, 119, 6, 44],
            (Self::HighContrast, false, true) => [255, 214, 0, 88],
            (Self::DarkPlus, false, false) => [55, 148, 255, 48],
            (Self::LightPlus, false, false) => [37, 99, 235, 36],
            (Self::HighContrast, false, false) => [0, 212, 255, 80],
        }
    }
}

const fn dark_plus_style(kind: TokenKind) -> ([u8; 4], u16, bool) {
    match kind {
        TokenKind::Plain => ([212, 212, 212, 255], 400, false),
        TokenKind::Keyword => ([86, 156, 214, 255], 600, false),
        TokenKind::ControlFlow => ([197, 134, 192, 255], 600, false),
        TokenKind::Type => ([78, 201, 176, 255], 400, false),
        TokenKind::Function => ([220, 220, 170, 255], 400, false),
        TokenKind::Macro => ([86, 182, 194, 255], 500, false),
        TokenKind::Variable | TokenKind::Property => ([156, 220, 254, 255], 400, false),
        TokenKind::Number => ([181, 206, 168, 255], 400, false),
        TokenKind::String => ([206, 145, 120, 255], 400, false),
        TokenKind::Comment => ([106, 153, 85, 255], 400, true),
        TokenKind::DocComment => ([122, 174, 102, 255], 400, true),
        TokenKind::Attribute => ([229, 192, 123, 255], 400, false),
        TokenKind::Operator => ([212, 212, 212, 255], 400, false),
        TokenKind::Punctuation => ([180, 180, 180, 255], 400, false),
        TokenKind::Lifetime => ([215, 186, 125, 255], 400, true),
    }
}

const fn light_plus_style(kind: TokenKind) -> ([u8; 4], u16, bool) {
    match kind {
        TokenKind::Plain | TokenKind::Operator => ([36, 41, 47, 255], 400, false),
        TokenKind::Keyword => ([0, 51, 179, 255], 600, false),
        TokenKind::ControlFlow => ([175, 0, 219, 255], 600, false),
        TokenKind::Type => ([38, 127, 153, 255], 400, false),
        TokenKind::Function => ([121, 94, 38, 255], 400, false),
        TokenKind::Macro => ([11, 114, 133, 255], 500, false),
        TokenKind::Variable => ([0, 16, 128, 255], 400, false),
        TokenKind::Property => ([4, 81, 165, 255], 400, false),
        TokenKind::Number => ([9, 134, 88, 255], 400, false),
        TokenKind::String => ([163, 21, 21, 255], 400, false),
        TokenKind::Comment => ([0, 128, 0, 255], 400, true),
        TokenKind::DocComment => ([21, 115, 71, 255], 400, true),
        TokenKind::Attribute => ([128, 90, 0, 255], 400, false),
        TokenKind::Punctuation => ([87, 96, 106, 255], 400, false),
        TokenKind::Lifetime => ([135, 80, 0, 255], 400, true),
    }
}

const fn high_contrast_style(kind: TokenKind) -> ([u8; 4], u16, bool) {
    match kind {
        TokenKind::Plain => ([255, 255, 255, 255], 400, false),
        TokenKind::Keyword => ([86, 182, 255, 255], 700, false),
        TokenKind::ControlFlow => ([255, 138, 240, 255], 700, false),
        TokenKind::Type => ([92, 242, 216, 255], 500, false),
        TokenKind::Function => ([255, 240, 138, 255], 500, false),
        TokenKind::Macro => ([110, 231, 255, 255], 600, false),
        TokenKind::Variable | TokenKind::Property => ([186, 230, 253, 255], 400, false),
        TokenKind::Number => ([187, 247, 208, 255], 500, false),
        TokenKind::String => ([255, 190, 152, 255], 400, false),
        TokenKind::Comment => ([134, 239, 172, 255], 400, true),
        TokenKind::DocComment => ([167, 243, 208, 255], 400, true),
        TokenKind::Attribute => ([253, 224, 71, 255], 500, false),
        TokenKind::Operator => ([255, 255, 255, 255], 500, false),
        TokenKind::Punctuation => ([229, 231, 235, 255], 400, false),
        TokenKind::Lifetime => ([253, 186, 116, 255], 400, true),
    }
}

/// 单语言词法特性规则表。
#[derive(Copy, Clone, Debug)]
pub(crate) struct LangRules {
    pub slash_comment: bool,
    pub hash_comment: bool,
    pub block_comment: bool,
    pub nested_block_comment: bool,
    pub raw_strings: bool,
    pub triple_strings: bool,
    pub template_strings: bool,
    pub backtick_raw: bool,
    pub single_quote_string: bool,
    pub rust_lifetimes: bool,
    pub rust_macros: bool,
    pub rust_attributes: bool,
    pub decorator_at: bool,
    pub toml_sections: bool,
    pub json_keys: bool,
    pub control_flow: &'static [&'static str],
    pub keywords: &'static [&'static str],
    pub primitive_types: &'static [&'static str],
}

const PLAIN_RULES: LangRules = LangRules {
    slash_comment: false,
    hash_comment: false,
    block_comment: false,
    nested_block_comment: false,
    raw_strings: false,
    triple_strings: false,
    template_strings: false,
    backtick_raw: false,
    single_quote_string: false,
    rust_lifetimes: false,
    rust_macros: false,
    rust_attributes: false,
    decorator_at: false,
    toml_sections: false,
    json_keys: false,
    control_flow: &[],
    keywords: &[],
    primitive_types: &[],
};

const RUST_RULES: LangRules = LangRules {
    slash_comment: true,
    block_comment: true,
    nested_block_comment: true,
    raw_strings: true,
    rust_lifetimes: true,
    rust_macros: true,
    rust_attributes: true,
    control_flow: &[
        "if", "else", "match", "for", "in", "while", "loop", "break", "continue", "return",
        "async", "await", "yield",
    ],
    keywords: &[
        "as", "const", "crate", "dyn", "enum", "extern", "false", "fn", "impl", "let", "mod",
        "move", "mut", "pub", "ref", "self", "Self", "static", "struct", "super", "trait", "true",
        "type", "unsafe", "use", "where",
    ],
    primitive_types: &[
        "bool", "char", "f32", "f64", "i8", "i16", "i32", "i64", "i128", "isize", "str", "u8",
        "u16", "u32", "u64", "u128", "usize", "Option", "Result", "String", "Vec", "Box", "Arc",
        "Rc",
    ],
    ..PLAIN_RULES
};

const TS_RULES: LangRules = LangRules {
    slash_comment: true,
    block_comment: true,
    template_strings: true,
    single_quote_string: true,
    decorator_at: true,
    control_flow: &[
        "if", "else", "switch", "case", "default", "for", "while", "do", "break", "continue",
        "return", "try", "catch", "finally", "throw", "async", "await", "yield",
    ],
    keywords: &[
        "as",
        "class",
        "const",
        "enum",
        "export",
        "extends",
        "false",
        "from",
        "function",
        "get",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "is",
        "let",
        "namespace",
        "new",
        "null",
        "of",
        "private",
        "protected",
        "public",
        "readonly",
        "set",
        "static",
        "super",
        "this",
        "true",
        "type",
        "typeof",
        "undefined",
        "var",
        "void",
    ],
    primitive_types: &[
        "any", "bigint", "boolean", "never", "number", "object", "string", "symbol", "unknown",
        "Array", "Map", "Promise", "Record", "Set",
    ],
    ..PLAIN_RULES
};

const PYTHON_RULES: LangRules = LangRules {
    hash_comment: true,
    triple_strings: true,
    single_quote_string: true,
    decorator_at: true,
    control_flow: &[
        "if", "elif", "else", "for", "while", "break", "continue", "return", "try", "except",
        "finally", "raise", "with", "as", "pass", "yield", "async", "await", "match", "case",
    ],
    keywords: &[
        "and", "assert", "class", "def", "del", "False", "from", "global", "import", "in", "is",
        "lambda", "None", "nonlocal", "not", "or", "self", "True",
    ],
    primitive_types: &[
        "bool",
        "bytes",
        "dict",
        "float",
        "frozenset",
        "int",
        "list",
        "object",
        "set",
        "str",
        "tuple",
        "Any",
        "Dict",
        "List",
        "Optional",
        "Tuple",
        "Union",
    ],
    ..PLAIN_RULES
};

const CPP_RULES: LangRules = LangRules {
    slash_comment: true,
    block_comment: true,
    control_flow: &[
        "if",
        "else",
        "switch",
        "case",
        "default",
        "for",
        "while",
        "do",
        "break",
        "continue",
        "return",
        "goto",
        "try",
        "catch",
        "throw",
        "co_await",
        "co_return",
        "co_yield",
    ],
    keywords: &[
        "auto",
        "class",
        "concept",
        "const",
        "constexpr",
        "decltype",
        "delete",
        "enum",
        "explicit",
        "extern",
        "false",
        "friend",
        "inline",
        "mutable",
        "namespace",
        "new",
        "noexcept",
        "nullptr",
        "operator",
        "override",
        "private",
        "protected",
        "public",
        "requires",
        "sizeof",
        "static",
        "struct",
        "template",
        "this",
        "true",
        "typedef",
        "typename",
        "using",
        "virtual",
        "volatile",
    ],
    primitive_types: &[
        "bool", "char", "double", "float", "int", "int8_t", "int16_t", "int32_t", "int64_t",
        "long", "short", "size_t", "string", "uint8_t", "uint16_t", "uint32_t", "uint64_t",
        "unsigned", "void",
    ],
    ..PLAIN_RULES
};

const GO_RULES: LangRules = LangRules {
    slash_comment: true,
    block_comment: true,
    backtick_raw: true,
    control_flow: &[
        "if",
        "else",
        "switch",
        "case",
        "default",
        "for",
        "range",
        "break",
        "continue",
        "return",
        "goto",
        "defer",
        "go",
        "select",
        "fallthrough",
    ],
    keywords: &[
        "chan",
        "const",
        "false",
        "func",
        "import",
        "interface",
        "map",
        "nil",
        "package",
        "struct",
        "true",
        "type",
        "var",
    ],
    primitive_types: &[
        "any", "bool", "byte", "error", "float32", "float64", "int", "int8", "int16", "int32",
        "int64", "rune", "string", "uint", "uint8", "uint16", "uint32", "uint64", "uintptr",
    ],
    ..PLAIN_RULES
};

const JSON_RULES: LangRules = LangRules {
    slash_comment: true,
    block_comment: true,
    json_keys: true,
    keywords: &["true", "false", "null"],
    ..PLAIN_RULES
};

const TOML_RULES: LangRules = LangRules {
    hash_comment: true,
    triple_strings: true,
    single_quote_string: true,
    toml_sections: true,
    keywords: &["true", "false"],
    ..PLAIN_RULES
};

/// 查询标识符是否匹配给定词表。
#[inline]
pub(crate) fn in_word_list(word: &str, list: &[&str]) -> bool {
    list.contains(&word)
}
