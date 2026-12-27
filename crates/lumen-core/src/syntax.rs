use std::cmp::{Ordering, Reverse};
use std::collections::BinaryHeap;
use std::fmt;
use std::ops::Range;
use std::path::Path;
use std::sync::OnceLock;

use ropey::Rope;
use tree_sitter::{Query, QueryCursor, StreamingIterator};

use crate::Document;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Language {
    Rust,
    Json,
    Toml,
    Php,
    Python,
    JavaScript,
    TypeScript,
    Tsx,
    Go,
    Bash,
    C,
    Cpp,
    Java,
    CSharp,
    Ruby,
    Html,
    Css,
    Yaml,
    Markdown,
    #[default]
    PlainText,
}

struct GrammarConfig {
    language: tree_sitter::Language,
    query: Query,
}

impl Language {
    /// Case-insensitive extension detection.
    pub fn from_path(path: Option<&Path>) -> Self {
        let Some(ext) = path.and_then(|p| p.extension()).and_then(|e| e.to_str()) else {
            return Self::PlainText;
        };
        if ext.eq_ignore_ascii_case("rs") {
            Self::Rust
        } else if ext.eq_ignore_ascii_case("json") {
            Self::Json
        } else if ext.eq_ignore_ascii_case("toml") {
            Self::Toml
        } else if ext.eq_ignore_ascii_case("php") || ext.eq_ignore_ascii_case("phtml") {
            Self::Php
        } else if ext.eq_ignore_ascii_case("py") || ext.eq_ignore_ascii_case("pyi") {
            Self::Python
        } else if ext.eq_ignore_ascii_case("js")
            || ext.eq_ignore_ascii_case("mjs")
            || ext.eq_ignore_ascii_case("cjs")
            || ext.eq_ignore_ascii_case("jsx")
        {
            Self::JavaScript
        } else if ext.eq_ignore_ascii_case("ts")
            || ext.eq_ignore_ascii_case("mts")
            || ext.eq_ignore_ascii_case("cts")
        {
            Self::TypeScript
        } else if ext.eq_ignore_ascii_case("tsx") {
            Self::Tsx
        } else if ext.eq_ignore_ascii_case("go") {
            Self::Go
        } else if ext.eq_ignore_ascii_case("sh")
            || ext.eq_ignore_ascii_case("bash")
            || ext.eq_ignore_ascii_case("zsh")
        {
            Self::Bash
        } else if ext.eq_ignore_ascii_case("c") || ext.eq_ignore_ascii_case("h") {
            Self::C
        } else if ext.eq_ignore_ascii_case("cpp")
            || ext.eq_ignore_ascii_case("cc")
            || ext.eq_ignore_ascii_case("cxx")
            || ext.eq_ignore_ascii_case("hpp")
            || ext.eq_ignore_ascii_case("hh")
            || ext.eq_ignore_ascii_case("hxx")
        {
            Self::Cpp
        } else if ext.eq_ignore_ascii_case("java") {
            Self::Java
        } else if ext.eq_ignore_ascii_case("cs") {
            Self::CSharp
        } else if ext.eq_ignore_ascii_case("rb")
            || ext.eq_ignore_ascii_case("rake")
            || ext.eq_ignore_ascii_case("gemspec")
        {
            Self::Ruby
        } else if ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm") {
            Self::Html
        } else if ext.eq_ignore_ascii_case("css") {
            Self::Css
        } else if ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml") {
            Self::Yaml
        } else if ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown") {
            Self::Markdown
        } else {
            Self::PlainText
        }
    }

    /// Detects language from the leading shebang or opening tag when a file has no extension.
    pub fn from_content_prefix(text: &str) -> Self {
        let trimmed_bom = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut after_shebang = trimmed_bom;

        if let Some(first_line) = trimmed_bom.lines().next()
            && let Some(rest) = first_line.strip_prefix("#!")
        {
            let mut parts = rest.split_whitespace();
            if let Some(cmd) = parts.next() {
                let mut bin = cmd.rsplit('/').next().unwrap_or(cmd);
                if bin == "env" {
                    for arg in parts {
                        if arg.starts_with('-') {
                            continue;
                        }
                        bin = arg.rsplit('/').next().unwrap_or(arg);
                        break;
                    }
                }
                let bin_lower = bin.to_ascii_lowercase();
                if bin_lower == "php" || bin_lower.starts_with("php") {
                    return Self::Php;
                }
                if bin_lower == "python" || bin_lower.starts_with("python") {
                    return Self::Python;
                }
                if matches!(bin_lower.as_str(), "node" | "nodejs") {
                    return Self::JavaScript;
                }
                if bin_lower == "ruby" {
                    return Self::Ruby;
                }
                if matches!(bin_lower.as_str(), "sh" | "bash" | "zsh" | "dash" | "ksh") {
                    return Self::Bash;
                }
            }
            after_shebang = trimmed_bom
                .split_once('\n')
                .map(|(_, tail)| tail)
                .unwrap_or("");
        }

        let start = after_shebang.trim_start();
        if start.starts_with("<?php") || start.starts_with("<?PHP") || start.starts_with("<?=") {
            return Self::Php;
        }
        let lower_prefix: String = start
            .chars()
            .take(16)
            .collect::<String>()
            .to_ascii_lowercase();
        if lower_prefix.starts_with("<!doctype html") || lower_prefix.starts_with("<html") {
            return Self::Html;
        }
        Self::PlainText
    }

    /// Detects language from path extension first, falling back to content inspection.
    pub fn from_path_and_content(path: Option<&Path>, text: &str) -> Self {
        let by_path = Self::from_path(path);
        if by_path != Self::PlainText {
            by_path
        } else {
            Self::from_content_prefix(text)
        }
    }

    /// Human-readable status bar label.
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Rust => "Rust",
            Self::Json => "JSON",
            Self::Toml => "TOML",
            Self::Php => "PHP",
            Self::Python => "Python",
            Self::JavaScript => "JavaScript",
            Self::TypeScript => "TypeScript",
            Self::Tsx => "TSX",
            Self::Go => "Go",
            Self::Bash => "Shell",
            Self::C => "C",
            Self::Cpp => "C++",
            Self::Java => "Java",
            Self::CSharp => "C#",
            Self::Ruby => "Ruby",
            Self::Html => "HTML",
            Self::Css => "CSS",
            Self::Yaml => "YAML",
            Self::Markdown => "Markdown",
            Self::PlainText => "Plain Text",
        }
    }

    fn grammar(self) -> Option<&'static GrammarConfig> {
        static RUST_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static JSON_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static TOML_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static PHP_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static PYTHON_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static JS_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static TS_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static TSX_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static GO_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static BASH_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static C_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static CPP_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static JAVA_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static CSHARP_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static RUBY_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static HTML_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static CSS_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static YAML_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();
        static MARKDOWN_GRAMMAR: OnceLock<GrammarConfig> = OnceLock::new();

        match self {
            Self::Rust => Some(RUST_GRAMMAR.get_or_init(|| {
                GrammarConfig {
                    language: tree_sitter_rust::LANGUAGE.into(),
                    query: Query::new(
                        &tree_sitter_rust::LANGUAGE.into(),
                        tree_sitter_rust::HIGHLIGHTS_QUERY,
                    )
                    .expect("valid Rust highlight query"),
                }
            })),
            Self::Json => Some(JSON_GRAMMAR.get_or_init(|| {
                GrammarConfig {
                    language: tree_sitter_json::LANGUAGE.into(),
                    query: Query::new(
                        &tree_sitter_json::LANGUAGE.into(),
                        tree_sitter_json::HIGHLIGHTS_QUERY,
                    )
                    .expect("valid JSON highlight query"),
                }
            })),
            Self::Toml => Some(TOML_GRAMMAR.get_or_init(|| {
                GrammarConfig {
                    language: tree_sitter_toml_ng::LANGUAGE.into(),
                    query: Query::new(
                        &tree_sitter_toml_ng::LANGUAGE.into(),
                        tree_sitter_toml_ng::HIGHLIGHTS_QUERY,
                    )
                    .expect("valid TOML highlight query"),
                }
            })),
            Self::Php => Some(PHP_GRAMMAR.get_or_init(|| {
                GrammarConfig {
                    language: tree_sitter_php::LANGUAGE_PHP.into(),
                    query: Query::new(
                        &tree_sitter_php::LANGUAGE_PHP.into(),
                        tree_sitter_php::HIGHLIGHTS_QUERY,
                    )
                    .expect("valid PHP highlight query"),
                }
            })),
            Self::Python => Some(PYTHON_GRAMMAR.get_or_init(|| {
                GrammarConfig {
                    language: tree_sitter_python::LANGUAGE.into(),
                    query: Query::new(
                        &tree_sitter_python::LANGUAGE.into(),
                        tree_sitter_python::HIGHLIGHTS_QUERY,
                    )
                    .expect("valid Python highlight query"),
                }
            })),
            Self::JavaScript => Some(JS_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_javascript::LANGUAGE.into();
                let combined = format!(
                    "{}\n{}",
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
                );
                GrammarConfig {
                    query: Query::new(&lang, &combined).expect("valid JavaScript highlight query"),
                    language: lang,
                }
            })),
            Self::TypeScript => Some(TS_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language =
                    tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into();
                let combined = format!(
                    "{}\n{}",
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_typescript::HIGHLIGHTS_QUERY
                );
                GrammarConfig {
                    query: Query::new(&lang, &combined).expect("valid TypeScript highlight query"),
                    language: lang,
                }
            })),
            Self::Tsx => Some(TSX_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_typescript::LANGUAGE_TSX.into();
                let combined = format!(
                    "{}\n{}\n{}",
                    tree_sitter_javascript::HIGHLIGHT_QUERY,
                    tree_sitter_typescript::HIGHLIGHTS_QUERY,
                    tree_sitter_javascript::JSX_HIGHLIGHT_QUERY
                );
                GrammarConfig {
                    query: Query::new(&lang, &combined).expect("valid TSX highlight query"),
                    language: lang,
                }
            })),
            Self::Go => Some(GO_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_go::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_go::HIGHLIGHTS_QUERY)
                        .expect("valid Go highlight query"),
                    language: lang,
                }
            })),
            Self::Bash => Some(BASH_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_bash::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_bash::HIGHLIGHT_QUERY)
                        .expect("valid Bash highlight query"),
                    language: lang,
                }
            })),
            Self::C => Some(C_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_c::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_c::HIGHLIGHT_QUERY)
                        .expect("valid C highlight query"),
                    language: lang,
                }
            })),
            Self::Cpp => Some(CPP_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_cpp::LANGUAGE.into();
                let combined = format!(
                    "{}\n{}",
                    tree_sitter_c::HIGHLIGHT_QUERY,
                    tree_sitter_cpp::HIGHLIGHT_QUERY
                );
                GrammarConfig {
                    query: Query::new(&lang, &combined).expect("valid C++ highlight query"),
                    language: lang,
                }
            })),
            Self::Java => Some(JAVA_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_java::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_java::HIGHLIGHTS_QUERY)
                        .expect("valid Java highlight query"),
                    language: lang,
                }
            })),
            Self::CSharp => Some(CSHARP_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_c_sharp::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_c_sharp::HIGHLIGHTS_QUERY)
                        .expect("valid C# highlight query"),
                    language: lang,
                }
            })),
            Self::Ruby => Some(RUBY_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_ruby::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_ruby::HIGHLIGHTS_QUERY)
                        .expect("valid Ruby highlight query"),
                    language: lang,
                }
            })),
            Self::Html => Some(HTML_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_html::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_html::HIGHLIGHTS_QUERY)
                        .expect("valid HTML highlight query"),
                    language: lang,
                }
            })),
            Self::Css => Some(CSS_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_css::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_css::HIGHLIGHTS_QUERY)
                        .expect("valid CSS highlight query"),
                    language: lang,
                }
            })),
            Self::Yaml => Some(YAML_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_yaml::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_yaml::HIGHLIGHTS_QUERY)
                        .expect("valid YAML highlight query"),
                    language: lang,
                }
            })),
            Self::Markdown => Some(MARKDOWN_GRAMMAR.get_or_init(|| {
                let lang: tree_sitter::Language = tree_sitter_md::LANGUAGE.into();
                GrammarConfig {
                    query: Query::new(&lang, tree_sitter_md::HIGHLIGHT_QUERY_BLOCK)
                        .expect("valid Markdown highlight query"),
                    language: lang,
                }
            })),
            Self::PlainText => None,
        }
    }

    pub(crate) fn ts_language(self) -> Option<tree_sitter::Language> {
        self.grammar().map(|g| g.language.clone())
    }

    pub(crate) fn highlight_query(self) -> Option<&'static Query> {
        self.grammar().map(|g| &g.query)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HighlightKind {
    Keyword,        // #F59E0B  [0xF5, 0x9E, 0x0B]
    String,         // #A3E635  [0xA3, 0xE6, 0x35]
    Comment,        // #64748B  [0x64, 0x74, 0x8B]
    Function,       // #38BDF8  [0x38, 0xBD, 0xF8]
    Type,           // #FDE68A  [0xFD, 0xE6, 0x8A]
    NumberConstant, // #FB923C  [0xFB, 0x92, 0x3C]
    #[default]
    Variable, // #E2E8F0  [0xE2, 0xE8, 0xF0]
    Punctuation,    // #94A3B8  [0x94, 0xA3, 0xB8]
}

impl HighlightKind {
    pub const fn to_rgb(self) -> [u8; 3] {
        match self {
            Self::Keyword => [0xF5, 0x9E, 0x0B],
            Self::String => [0xA3, 0xE6, 0x35],
            Self::Comment => [0x64, 0x74, 0x8B],
            Self::Function => [0x38, 0xBD, 0xF8],
            Self::Type => [0xFD, 0xE6, 0x8A],
            Self::NumberConstant => [0xFB, 0x92, 0x3C],
            Self::Variable => [0xE2, 0xE8, 0xF0],
            Self::Punctuation => [0x94, 0xA3, 0xB8],
        }
    }

    pub fn from_capture_name(name: &str) -> Self {
        if name == "variable.builtin" {
            return Self::Type;
        }
        let root = name.split('.').next().unwrap_or(name);
        match root {
            "keyword" | "storage" | "attribute" | "decorator" | "tag" => Self::Keyword,
            "escape" => Self::String,
            "string" => Self::String,
            "comment" => Self::Comment,
            "function" => Self::Function,
            "type" | "constructor" | "module" => Self::Type,
            "number" | "float" | "constant" | "boolean" => Self::NumberConstant,
            "punctuation" | "operator" => Self::Punctuation,
            _ => Self::Variable,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawCapture {
    clamped_start: usize,
    clamped_end: usize,
    orig_len: usize,
    pattern_index: usize,
    capture_index: usize,
    kind: HighlightKind,
}

impl Ord for RawCapture {
    fn cmp(&self, other: &Self) -> Ordering {
        // Max-heap ordering: highest priority capture compares Greater.
        // 1. Narrower span (smaller orig_len) beats wider enclosing span.
        // 2. Semantic highlight beats generic Variable fallback on identical spans.
        // 3. Higher pattern_index beats earlier pattern_index.
        // 4. Higher capture_index breaks remaining ties deterministically.
        other
            .orig_len
            .cmp(&self.orig_len)
            .then_with(|| {
                (self.kind != HighlightKind::Variable).cmp(&(other.kind != HighlightKind::Variable))
            })
            .then_with(|| self.pattern_index.cmp(&other.pattern_index))
            .then_with(|| self.capture_index.cmp(&other.capture_index))
    }
}

impl PartialOrd for RawCapture {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

struct RopeTextProvider<'a>(&'a Rope);

struct RopeNodeChunks<'a> {
    chunks: ropey::iter::Chunks<'a>,
    skip_first: usize,
    remaining: usize,
}

impl<'a> Iterator for RopeNodeChunks<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.remaining == 0 {
                return None;
            }
            let chunk = self.chunks.next()?;
            let bytes = chunk.as_bytes();
            if self.skip_first >= bytes.len() {
                self.skip_first -= bytes.len();
                continue;
            }
            let slice = &bytes[self.skip_first..];
            self.skip_first = 0;
            if slice.is_empty() {
                continue;
            }
            let take = slice.len().min(self.remaining);
            self.remaining -= take;
            return Some(&slice[..take]);
        }
    }
}

impl<'a> tree_sitter::TextProvider<&'a [u8]> for RopeTextProvider<'a> {
    type I = RopeNodeChunks<'a>;

    fn text(&mut self, node: tree_sitter::Node) -> Self::I {
        let len_bytes = self.0.len_bytes();
        let start = node.start_byte().min(len_bytes);
        let end = node.end_byte().min(len_bytes);
        let remaining = end.saturating_sub(start);
        let (chunks, chunk_byte_idx, _, _) = self.0.chunks_at_byte(start);
        RopeNodeChunks {
            chunks,
            skip_first: start.saturating_sub(chunk_byte_idx),
            remaining,
        }
    }
}

pub struct SyntaxHighlighter {
    cursor: QueryCursor,
    raw_captures: Vec<RawCapture>,
    boundaries: Vec<usize>,
    active_heap: BinaryHeap<RawCapture>,
}

impl Default for SyntaxHighlighter {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for SyntaxHighlighter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SyntaxHighlighter")
            .field("raw_captures_cap", &self.raw_captures.capacity())
            .field("boundaries_cap", &self.boundaries.capacity())
            .finish()
    }
}

impl SyntaxHighlighter {
    pub fn new() -> Self {
        Self {
            cursor: QueryCursor::new(),
            raw_captures: Vec::new(),
            boundaries: Vec::new(),
            active_heap: BinaryHeap::new(),
        }
    }

    /// Returns sorted, non-overlapping, gapless UTF-8 byte spans `(Range<usize>, HighlightKind)`
    /// within `byte_range` (document-absolute byte offsets).
    pub fn highlight_byte_range(
        &mut self,
        doc: &Document,
        byte_range: Range<usize>,
    ) -> Vec<(Range<usize>, HighlightKind)> {
        let rope = doc.rope();
        let len_bytes = rope.len_bytes();
        if len_bytes == 0 || byte_range.start >= byte_range.end {
            return Vec::new();
        }

        let start = snap_byte_down(rope, byte_range.start.min(len_bytes));
        let end = snap_byte_up(rope, byte_range.end.min(len_bytes)).min(len_bytes);
        if start >= end {
            return Vec::new();
        }

        let (Some(tree), Some(query)) = (doc.tree(), doc.language().highlight_query()) else {
            return vec![(start..end, HighlightKind::Variable)];
        };

        self.raw_captures.clear();
        self.boundaries.clear();
        self.active_heap.clear();

        self.cursor.set_byte_range(start..end);
        let capture_names = query.capture_names();
        let mut captures = self
            .cursor
            .captures(query, tree.root_node(), RopeTextProvider(rope));

        while let Some((m, capture_idx)) = captures.next() {
            let capture = m.captures()[*capture_idx];
            let node_start = capture.node.start_byte().min(len_bytes);
            let node_end = capture.node.end_byte().min(len_bytes);
            let clamped_start = snap_byte_down(rope, node_start.max(start));
            let clamped_end = snap_byte_up(rope, node_end.min(end)).min(end);
            if clamped_start >= clamped_end {
                continue;
            }
            let orig_len = node_end.saturating_sub(node_start);
            let kind = capture_names
                .get(capture.index as usize)
                .map_or(HighlightKind::Variable, |name| {
                    HighlightKind::from_capture_name(name)
                });
            self.raw_captures.push(RawCapture {
                clamped_start,
                clamped_end,
                orig_len,
                pattern_index: m.pattern_index,
                capture_index: *capture_idx,
                kind,
            });
        }

        if self.raw_captures.is_empty() {
            return vec![(start..end, HighlightKind::Variable)];
        }

        self.raw_captures
            .sort_unstable_by_key(|c| (c.clamped_start, Reverse(c.orig_len)));

        self.boundaries.push(start);
        self.boundaries.push(end);
        for cap in &self.raw_captures {
            self.boundaries.push(cap.clamped_start);
            self.boundaries.push(cap.clamped_end);
        }
        self.boundaries.sort_unstable();
        self.boundaries.dedup();

        let mut spans: Vec<(Range<usize>, HighlightKind)> =
            Vec::with_capacity(self.boundaries.len());
        let mut cap_cursor = 0usize;

        for window in self.boundaries.windows(2) {
            let seg_start = window[0];
            let seg_end = window[1];
            if seg_start >= seg_end {
                continue;
            }

            while cap_cursor < self.raw_captures.len()
                && self.raw_captures[cap_cursor].clamped_start <= seg_start
            {
                let cap = self.raw_captures[cap_cursor];
                if cap.clamped_end > seg_start {
                    self.active_heap.push(cap);
                }
                cap_cursor += 1;
            }

            while let Some(top) = self.active_heap.peek() {
                if top.clamped_end <= seg_start {
                    self.active_heap.pop();
                } else {
                    break;
                }
            }

            let kind = self
                .active_heap
                .peek()
                .map_or(HighlightKind::Variable, |cap| cap.kind);

            if let Some(last) = spans.last_mut()
                && last.1 == kind
                && last.0.end == seg_start
            {
                last.0.end = seg_end;
            } else {
                spans.push((seg_start..seg_end, kind));
            }
        }

        spans
    }

    /// Per-line highlight spans for `line_range` (clamped to `0..doc.len_lines()`).
    /// Each line's spans are line-local UTF-8 byte ranges covering `0..line_str.len()`
    /// (excluding trailing line terminators `\r\n`, `\n`, etc.), sorted, non-overlapping, gapless.
    /// Empty lines yield an empty `Vec`.
    /// Like [`Self::highlight_line_spans`], but each line is only highlighted for its
    /// first `max_cols` characters (spans are clipped to that prefix).
    pub fn highlight_line_spans_capped(
        &mut self,
        doc: &Document,
        line_range: Range<usize>,
        max_cols: usize,
    ) -> Vec<Vec<(Range<usize>, HighlightKind)>> {
        let total_lines = doc.len_lines();
        let start_line = line_range.start.min(total_lines);
        let end_line = line_range.end.min(total_lines);
        if start_line >= end_line {
            return Vec::new();
        }
        let any_capped = (start_line..end_line)
            .any(|l| doc.line_prefix_byte_len(l, max_cols) < doc.line_usable_byte_len(l));
        if !any_capped {
            return self.highlight_line_spans(doc, line_range);
        }
        let rope = doc.rope();
        let mut per_line = Vec::with_capacity(end_line - start_line);
        for line_idx in start_line..end_line {
            let line_start = rope.line_to_byte(line_idx);
            let len = doc.line_prefix_byte_len(line_idx, max_cols);
            if len == 0 {
                per_line.push(Vec::new());
                continue;
            }
            let byte_spans = self.highlight_byte_range(doc, line_start..line_start + len);
            let mut line_spans: Vec<(Range<usize>, HighlightKind)> = Vec::new();
            for (r, kind) in byte_spans {
                let s = r.start.max(line_start) - line_start;
                let e = r.end.min(line_start + len) - line_start;
                if s < e {
                    if let Some(last) = line_spans.last_mut()
                        && last.1 == kind
                        && last.0.end == s
                    {
                        last.0.end = e;
                    } else {
                        line_spans.push((s..e, kind));
                    }
                }
            }
            per_line.push(line_spans);
        }
        per_line
    }

    pub fn highlight_line_spans(
        &mut self,
        doc: &Document,
        line_range: Range<usize>,
    ) -> Vec<Vec<(Range<usize>, HighlightKind)>> {
        let total_lines = doc.len_lines();
        let start_line = line_range.start.min(total_lines);
        let end_line = line_range.end.min(total_lines);
        if start_line >= end_line {
            return Vec::new();
        }

        let rope = doc.rope();
        let first_byte = rope.line_to_byte(start_line);
        let last_line_idx = end_line - 1;
        let last_byte = rope.line_to_byte(last_line_idx) + doc.line_usable_byte_len(last_line_idx);

        let byte_spans = self.highlight_byte_range(doc, first_byte..last_byte);
        let mut per_line = Vec::with_capacity(end_line - start_line);
        let mut span_idx = 0usize;

        for line_idx in start_line..end_line {
            let line_start = rope.line_to_byte(line_idx);
            let usable_len = doc.line_usable_byte_len(line_idx);
            if usable_len == 0 {
                per_line.push(Vec::new());
                continue;
            }
            let line_end = line_start + usable_len;

            while span_idx < byte_spans.len() && byte_spans[span_idx].0.end <= line_start {
                span_idx += 1;
            }

            let mut line_spans: Vec<(Range<usize>, HighlightKind)> = Vec::new();
            let mut k = span_idx;
            while k < byte_spans.len() && byte_spans[k].0.start < line_end {
                let s = byte_spans[k].0.start.max(line_start) - line_start;
                let e = byte_spans[k].0.end.min(line_end) - line_start;
                if s < e {
                    let kind = byte_spans[k].1;
                    if let Some(last) = line_spans.last_mut()
                        && last.1 == kind
                        && last.0.end == s
                    {
                        last.0.end = e;
                    } else {
                        line_spans.push((s..e, kind));
                    }
                }
                if byte_spans[k].0.end <= line_end {
                    span_idx = k + 1;
                }
                k += 1;
            }

            per_line.push(line_spans);
        }

        per_line
    }
}

fn snap_byte_down(rope: &Rope, byte_idx: usize) -> usize {
    let b = byte_idx.min(rope.len_bytes());
    rope.char_to_byte(rope.byte_to_char(b))
}

fn snap_byte_up(rope: &Rope, byte_idx: usize) -> usize {
    let b = byte_idx.min(rope.len_bytes());
    let c = rope.byte_to_char(b);
    let down = rope.char_to_byte(c);
    if down == b {
        b
    } else {
        rope.char_to_byte(c + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_detection_and_display_names() {
        assert_eq!(Language::from_path(None), Language::PlainText);
        assert_eq!(
            Language::from_path(Some(Path::new("no_ext"))),
            Language::PlainText
        );
        assert_eq!(
            Language::from_path(Some(Path::new("main.rs"))),
            Language::Rust
        );
        assert_eq!(
            Language::from_path(Some(Path::new("LIB.RS"))),
            Language::Rust
        );
        assert_eq!(
            Language::from_path(Some(Path::new("cfg.json"))),
            Language::Json
        );
        assert_eq!(
            Language::from_path(Some(Path::new("CFG.JSON"))),
            Language::Json
        );
        assert_eq!(
            Language::from_path(Some(Path::new("Cargo.toml"))),
            Language::Toml
        );
        assert_eq!(
            Language::from_path(Some(Path::new("CFG.TOML"))),
            Language::Toml
        );
        assert_eq!(
            Language::from_path(Some(Path::new("notes.txt"))),
            Language::PlainText
        );
        // Content-based detection for extensionless scripts.
        assert_eq!(
            Language::from_path_and_content(
                Some(Path::new("builds")),
                "#!/usr/bin/env php\n<?php\necho 'hi';\n"
            ),
            Language::Php
        );
        assert_eq!(
            Language::from_path_and_content(Some(Path::new("spark")), "<?php\n$a = 1;\n"),
            Language::Php
        );
        assert_eq!(
            Language::from_path_and_content(
                Some(Path::new("script")),
                "#!/usr/bin/env python3\nprint('hi')\n"
            ),
            Language::Python
        );
        assert_eq!(
            Language::from_path_and_content(Some(Path::new("run")), "#!/bin/bash\necho hi\n"),
            Language::Bash
        );
        assert_eq!(
            Language::from_path_and_content(Some(Path::new("notes.txt")), "<?php\n"),
            Language::Php
        );
        // Explicit known extension still wins over content.
        assert_eq!(
            Language::from_path_and_content(Some(Path::new("doc.md")), "<?php\n"),
            Language::Markdown
        );

        assert_eq!(Language::Rust.display_name(), "Rust");
        assert_eq!(Language::Json.display_name(), "JSON");
        assert_eq!(Language::Toml.display_name(), "TOML");
        assert_eq!(Language::PlainText.display_name(), "Plain Text");
    }

    #[test]
    fn highlight_kind_palette_and_capture_mapping() {
        assert_eq!(HighlightKind::Keyword.to_rgb(), [0xF5, 0x9E, 0x0B]);
        assert_eq!(HighlightKind::String.to_rgb(), [0xA3, 0xE6, 0x35]);
        assert_eq!(HighlightKind::Comment.to_rgb(), [0x64, 0x74, 0x8B]);
        assert_eq!(HighlightKind::Function.to_rgb(), [0x38, 0xBD, 0xF8]);
        assert_eq!(HighlightKind::Type.to_rgb(), [0xFD, 0xE6, 0x8A]);
        assert_eq!(HighlightKind::NumberConstant.to_rgb(), [0xFB, 0x92, 0x3C]);
        assert_eq!(HighlightKind::Variable.to_rgb(), [0xE2, 0xE8, 0xF0]);
        assert_eq!(HighlightKind::Punctuation.to_rgb(), [0x94, 0xA3, 0xB8]);

        assert_eq!(
            HighlightKind::from_capture_name("keyword"),
            HighlightKind::Keyword
        );
        assert_eq!(
            HighlightKind::from_capture_name("keyword.control"),
            HighlightKind::Keyword
        );
        assert_eq!(
            HighlightKind::from_capture_name("string"),
            HighlightKind::String
        );
        assert_eq!(
            HighlightKind::from_capture_name("string.special.key"),
            HighlightKind::String
        );
        assert_eq!(
            HighlightKind::from_capture_name("escape"),
            HighlightKind::String
        );
        assert_eq!(
            HighlightKind::from_capture_name("comment"),
            HighlightKind::Comment
        );
        assert_eq!(
            HighlightKind::from_capture_name("comment.documentation"),
            HighlightKind::Comment
        );
        assert_eq!(
            HighlightKind::from_capture_name("function"),
            HighlightKind::Function
        );
        assert_eq!(
            HighlightKind::from_capture_name("function.method"),
            HighlightKind::Function
        );
        assert_eq!(
            HighlightKind::from_capture_name("constructor"),
            HighlightKind::Type
        );
        assert_eq!(
            HighlightKind::from_capture_name("type"),
            HighlightKind::Type
        );
        assert_eq!(
            HighlightKind::from_capture_name("type.builtin"),
            HighlightKind::Type
        );
        assert_eq!(
            HighlightKind::from_capture_name("number"),
            HighlightKind::NumberConstant
        );
        assert_eq!(
            HighlightKind::from_capture_name("float"),
            HighlightKind::NumberConstant
        );
        assert_eq!(
            HighlightKind::from_capture_name("constant"),
            HighlightKind::NumberConstant
        );
        assert_eq!(
            HighlightKind::from_capture_name("constant.builtin"),
            HighlightKind::NumberConstant
        );
        assert_eq!(
            HighlightKind::from_capture_name("boolean"),
            HighlightKind::NumberConstant
        );
        assert_eq!(
            HighlightKind::from_capture_name("punctuation"),
            HighlightKind::Punctuation
        );
        assert_eq!(
            HighlightKind::from_capture_name("punctuation.bracket"),
            HighlightKind::Punctuation
        );
        assert_eq!(
            HighlightKind::from_capture_name("operator"),
            HighlightKind::Punctuation
        );
        assert_eq!(
            HighlightKind::from_capture_name("variable"),
            HighlightKind::Variable
        );
        assert_eq!(
            HighlightKind::from_capture_name("variable.parameter"),
            HighlightKind::Variable
        );
        assert_eq!(
            HighlightKind::from_capture_name("property"),
            HighlightKind::Variable
        );
        assert_eq!(
            HighlightKind::from_capture_name("label"),
            HighlightKind::Variable
        );
        assert_eq!(
            HighlightKind::from_capture_name("unknown.custom"),
            HighlightKind::Variable
        );
    }

    #[test]
    fn byte_range_snapping_and_plaintext_fallback() {
        let doc = Document::from_text("é🦀");
        let mut hl = SyntaxHighlighter::new();

        // 'é' = 0..2, '🦀' = 2..6
        let spans = hl.highlight_byte_range(&doc, 1..3);
        assert_eq!(spans, vec![(0..6, HighlightKind::Variable)]);

        assert!(hl.highlight_byte_range(&doc, 4..4).is_empty());
        assert!(hl.highlight_byte_range(&doc, 10..20).is_empty());
    }

    #[test]
    fn rust_json_toml_queries_and_line_spans() {
        let mut hl = SyntaxHighlighter::new();

        let rust_doc = Document::from_text_with_language(
            "// comment\nfn add(x: i32) -> i32 { x + 42 }\n",
            Language::Rust,
        );
        let line_spans = hl.highlight_line_spans(&rust_doc, 0..3);
        assert_eq!(line_spans.len(), 3);
        assert_eq!(line_spans[0], vec![(0..10, HighlightKind::Comment)]);
        assert!(line_spans[2].is_empty());
        let line1 = rust_doc.line_str(1).unwrap();
        let fn_span = line_spans[1]
            .iter()
            .find(|(r, _)| &line1[r.clone()] == "fn")
            .unwrap();
        assert_eq!(fn_span.1, HighlightKind::Keyword);
        let add_span = line_spans[1]
            .iter()
            .find(|(r, _)| &line1[r.clone()] == "add")
            .unwrap();
        assert_eq!(add_span.1, HighlightKind::Function);
        let num_span = line_spans[1]
            .iter()
            .find(|(r, _)| &line1[r.clone()] == "42")
            .unwrap();
        assert_eq!(num_span.1, HighlightKind::NumberConstant);

        let json_doc = Document::from_text_with_language("{\"k\": [1, true]}", Language::Json);
        let json_spans = hl.highlight_line_spans(&json_doc, 0..1);
        let json_line = json_doc.line_str(0).unwrap();
        assert!(
            json_spans[0]
                .iter()
                .any(|(r, k)| &json_line[r.clone()] == "\"k\"" && *k == HighlightKind::String)
        );
        assert!(
            json_spans[0]
                .iter()
                .any(|(r, k)| &json_line[r.clone()] == "1" && *k == HighlightKind::NumberConstant)
        );
        assert!(
            json_spans[0].iter().any(
                |(r, k)| &json_line[r.clone()] == "true" && *k == HighlightKind::NumberConstant
            )
        );

        let toml_doc = Document::from_text_with_language(
            "[pkg]\nname = \"lumen\"\ncount = 3\n",
            Language::Toml,
        );
        let toml_spans = hl.highlight_line_spans(&toml_doc, 0..3);
        let line0 = toml_doc.line_str(0).unwrap();
        assert!(
            toml_spans[0]
                .iter()
                .any(|(r, k)| &line0[r.clone()] == "pkg" && *k == HighlightKind::Type)
        );
        let line1 = toml_doc.line_str(1).unwrap();
        assert!(
            toml_spans[1]
                .iter()
                .any(|(r, k)| &line1[r.clone()] == "name" && *k == HighlightKind::Type)
        );
        assert!(
            toml_spans[1]
                .iter()
                .any(|(r, k)| &line1[r.clone()] == "\"lumen\"" && *k == HighlightKind::String)
        );
    }
    fn kind_at<'a>(
        spans: &'a [(Range<usize>, HighlightKind)],
        line: &'a str,
        needle: &str,
    ) -> Option<HighlightKind> {
        let start = line.find(needle)?;
        let end = start + needle.len();
        spans
            .iter()
            .find(|(r, _)| r.start <= start && r.end >= end)
            .map(|(_, k)| *k)
    }

    #[test]
    fn new_language_extension_mapping_and_display_names() {
        assert_eq!(
            Language::from_path(Some(Path::new("index.php"))),
            Language::Php
        );
        assert_eq!(
            Language::from_path(Some(Path::new("view.PHTML"))),
            Language::Php
        );
        assert_eq!(
            Language::from_path(Some(Path::new("app.py"))),
            Language::Python
        );
        assert_eq!(
            Language::from_path(Some(Path::new("stub.pyi"))),
            Language::Python
        );
        assert_eq!(
            Language::from_path(Some(Path::new("main.js"))),
            Language::JavaScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("mod.mjs"))),
            Language::JavaScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("mod.cjs"))),
            Language::JavaScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("App.jsx"))),
            Language::JavaScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("main.ts"))),
            Language::TypeScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("mod.mts"))),
            Language::TypeScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("mod.cts"))),
            Language::TypeScript
        );
        assert_eq!(
            Language::from_path(Some(Path::new("App.tsx"))),
            Language::Tsx
        );

        assert_eq!(Language::Php.display_name(), "PHP");
        assert_eq!(Language::Python.display_name(), "Python");
        assert_eq!(Language::JavaScript.display_name(), "JavaScript");
        assert_eq!(Language::TypeScript.display_name(), "TypeScript");
        assert_eq!(Language::Tsx.display_name(), "TSX");
    }

    #[test]
    fn new_languages_highlight_spans_and_incremental_edits() {
        let mut hl = SyntaxHighlighter::new();

        // PHP including <?php tag, $variable, strings, function and return.
        let php = "<?php\n// note\n$name = \"lumen\";\nfunction greet($n) { return $n; }\n";
        let mut php_doc = Document::from_text_with_language(php, Language::Php);
        let spans = hl.highlight_line_spans(&php_doc, 0..5);
        let l0 = php_doc.line_str(0).unwrap();
        assert_eq!(
            kind_at(&spans[0], &l0, "<?php"),
            Some(HighlightKind::Keyword)
        );
        let l1 = php_doc.line_str(1).unwrap();
        assert_eq!(
            kind_at(&spans[1], &l1, "// note"),
            Some(HighlightKind::Comment)
        );
        let l2 = php_doc.line_str(2).unwrap();
        assert_eq!(
            kind_at(&spans[2], &l2, "$"),
            Some(HighlightKind::Punctuation)
        );
        assert_eq!(
            kind_at(&spans[2], &l2, "name"),
            Some(HighlightKind::Variable)
        );
        assert_eq!(
            kind_at(&spans[2], &l2, "\"lumen\""),
            Some(HighlightKind::String)
        );
        let l3 = php_doc.line_str(3).unwrap();
        assert_eq!(
            kind_at(&spans[3], &l3, "function"),
            Some(HighlightKind::Keyword)
        );
        assert_eq!(
            kind_at(&spans[3], &l3, "greet"),
            Some(HighlightKind::Function)
        );
        let before = php_doc.parse_stats().full_parses;
        php_doc.set_cursor_line_col(1, 0);
        php_doc.insert_str("$x = 1;\n");
        assert_eq!(php_doc.parse_stats().full_parses, before);
        assert_eq!(php_doc.parse_stats().incremental_parses, 1);
        let fresh = Document::from_text_with_language(&php_doc.text(), Language::Php);
        assert_eq!(
            php_doc.tree().unwrap().root_node().to_sexp(),
            fresh.tree().unwrap().root_node().to_sexp()
        );

        // Python def, decorator, comment, string/f-string.
        let py = "import os\n\n@decorator\ndef greet(name: str) -> str:\n    # note\n    return f\"hello {name}\"\n";
        let mut py_doc = Document::from_text_with_language(py, Language::Python);
        let spans = hl.highlight_line_spans(&py_doc, 0..7);
        let l0 = py_doc.line_str(0).unwrap();
        assert_eq!(
            kind_at(&spans[0], &l0, "import"),
            Some(HighlightKind::Keyword)
        );
        let l2 = py_doc.line_str(2).unwrap();
        assert_eq!(
            kind_at(&spans[2], &l2, "@decorator"),
            Some(HighlightKind::Function)
        );
        let l3 = py_doc.line_str(3).unwrap();
        assert_eq!(kind_at(&spans[3], &l3, "def"), Some(HighlightKind::Keyword));
        assert_eq!(
            kind_at(&spans[3], &l3, "greet"),
            Some(HighlightKind::Function)
        );
        assert_eq!(kind_at(&spans[3], &l3, "str"), Some(HighlightKind::Type));
        let l4 = py_doc.line_str(4).unwrap();
        assert_eq!(
            kind_at(&spans[4], &l4, "# note"),
            Some(HighlightKind::Comment)
        );
        let before = py_doc.parse_stats().full_parses;
        py_doc.set_cursor_line_col(1, 0);
        py_doc.insert_str("é\n");
        assert_eq!(py_doc.parse_stats().full_parses, before);
        assert_eq!(py_doc.parse_stats().incremental_parses, 1);
        let fresh = Document::from_text_with_language(&py_doc.text(), Language::Python);
        assert_eq!(
            py_doc.tree().unwrap().root_node().to_sexp(),
            fresh.tree().unwrap().root_node().to_sexp()
        );

        // JavaScript arrow function + JSX tag/attribute.
        let js = "const add = (a, b) => a + b;\nconst el = <div className=\"x\">{add(1, 2)}</div>;\n// end\n";
        let mut js_doc = Document::from_text_with_language(js, Language::JavaScript);
        let spans = hl.highlight_line_spans(&js_doc, 0..4);
        let l0 = js_doc.line_str(0).unwrap();
        assert_eq!(
            kind_at(&spans[0], &l0, "const"),
            Some(HighlightKind::Keyword)
        );
        assert_eq!(
            kind_at(&spans[0], &l0, "add"),
            Some(HighlightKind::Function)
        );
        let l1 = js_doc.line_str(1).unwrap();
        assert_eq!(kind_at(&spans[1], &l1, "div"), Some(HighlightKind::Keyword));
        let before = js_doc.parse_stats().full_parses;
        js_doc.set_cursor_line_col(2, 0);
        js_doc.insert_str("// inserted\n");
        assert_eq!(js_doc.parse_stats().full_parses, before);
        assert_eq!(js_doc.parse_stats().incremental_parses, 1);

        // TypeScript types/keywords.
        let ts = "interface Foo { x: number }\nconst f = (a: string): Foo => ({ x: 1 });\n";
        let mut ts_doc = Document::from_text_with_language(ts, Language::TypeScript);
        let spans = hl.highlight_line_spans(&ts_doc, 0..3);
        let l0 = ts_doc.line_str(0).unwrap();
        assert_eq!(
            kind_at(&spans[0], &l0, "interface"),
            Some(HighlightKind::Keyword)
        );
        assert_eq!(kind_at(&spans[0], &l0, "Foo"), Some(HighlightKind::Type));
        assert_eq!(kind_at(&spans[0], &l0, "number"), Some(HighlightKind::Type));
        let before = ts_doc.parse_stats().full_parses;
        ts_doc.set_cursor_line_col(1, 0);
        ts_doc.insert_str("// note\n");
        assert_eq!(ts_doc.parse_stats().full_parses, before);
        assert_eq!(ts_doc.parse_stats().incremental_parses, 1);

        // TSX tags + generics.
        let tsx = "type Props = { name: string };\nconst App = (p: Props) => <section className=\"a\">{p.name}</section>;\n";
        let mut tsx_doc = Document::from_text_with_language(tsx, Language::Tsx);
        let spans = hl.highlight_line_spans(&tsx_doc, 0..3);
        let l0 = tsx_doc.line_str(0).unwrap();
        assert_eq!(
            kind_at(&spans[0], &l0, "type"),
            Some(HighlightKind::Keyword)
        );
        assert_eq!(kind_at(&spans[0], &l0, "Props"), Some(HighlightKind::Type));
        let l1 = tsx_doc.line_str(1).unwrap();
        assert_eq!(
            kind_at(&spans[1], &l1, "section"),
            Some(HighlightKind::Keyword)
        );
        let before = tsx_doc.parse_stats().full_parses;
        tsx_doc.set_cursor_line_col(0, 0);
        tsx_doc.insert_str("// é🦀\n");
        assert_eq!(tsx_doc.parse_stats().full_parses, before);
        assert_eq!(tsx_doc.parse_stats().incremental_parses, 1);
        let fresh = Document::from_text_with_language(&tsx_doc.text(), Language::Tsx);
        assert_eq!(
            tsx_doc.tree().unwrap().root_node().to_sexp(),
            fresh.tree().unwrap().root_node().to_sexp()
        );

        // UTF-8 boundary safety across every new language.
        for (src, lang) in [
            ("<?php $x = \"é🦀\";\n", Language::Php),
            ("x = \"é🦀\"\n", Language::Python),
            ("const s = \"é🦀\";\n", Language::JavaScript),
            ("const s: string = \"é🦀\";\n", Language::TypeScript),
            ("const s = <p>\"é🦀\"</p>;\n", Language::Tsx),
        ] {
            let doc = Document::from_text_with_language(src, lang);
            let spans = hl.highlight_byte_range(&doc, 1..src.len().saturating_sub(1));
            for (r, _) in spans {
                assert!(doc.rope().byte_to_char(r.start) <= doc.rope().len_chars());
                assert!(r.start <= r.end);
            }
        }
    }
}
