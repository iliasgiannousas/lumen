use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Document;
use crate::config::config_path;
use crate::selection::Selection;
use crate::syntax::Language;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnippetDef {
    pub name: String,
    pub prefix: String,
    #[serde(deserialize_with = "deserialize_body")]
    pub body: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, alias = "scope")]
    pub language: Option<String>,
}

impl SnippetDef {
    pub fn body_text(&self) -> String {
        self.body.join("\n")
    }

    pub fn matches_language(&self, lang: Language) -> bool {
        let Some(spec) = self.language.as_deref() else {
            return true;
        };
        let trimmed = spec.trim();
        if trimmed.is_empty() || trimmed == "*" {
            return true;
        }
        trimmed
            .split(',')
            .any(|part| language_matches_name(lang, part.trim()))
    }
}

fn deserialize_body<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum BodyField {
        One(String),
        Many(Vec<String>),
    }
    match BodyField::deserialize(deserializer)? {
        BodyField::One(s) => Ok(s.lines().map(str::to_string).collect()),
        BodyField::Many(v) => Ok(v),
    }
}

#[derive(Debug, Deserialize)]
struct JsonSnippetEntry {
    prefix: String,
    #[serde(deserialize_with = "deserialize_body")]
    body: Vec<String>,
    #[serde(default)]
    description: String,
    #[serde(default, alias = "scope")]
    language: Option<String>,
}

fn language_matches_name(lang: Language, name: &str) -> bool {
    if name.eq_ignore_ascii_case(lang.display_name()) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    match lang {
        Language::Rust => matches!(lower.as_str(), "rust" | "rs"),
        Language::Json => matches!(lower.as_str(), "json" | "jsonc"),
        Language::Toml => matches!(lower.as_str(), "toml"),
        Language::Php => matches!(lower.as_str(), "php"),
        Language::Python => matches!(lower.as_str(), "python" | "py"),
        Language::JavaScript => matches!(lower.as_str(), "javascript" | "js" | "jsx"),
        Language::TypeScript => matches!(lower.as_str(), "typescript" | "ts"),
        Language::Tsx => matches!(lower.as_str(), "tsx" | "typescriptreact"),
        Language::Go => matches!(lower.as_str(), "go" | "golang"),
        Language::Bash => matches!(lower.as_str(), "bash" | "sh" | "shell" | "zsh"),
        Language::C => matches!(lower.as_str(), "c"),
        Language::Cpp => matches!(lower.as_str(), "cpp" | "c++"),
        Language::Java => matches!(lower.as_str(), "java"),
        Language::CSharp => matches!(lower.as_str(), "csharp" | "c#" | "cs"),
        Language::Ruby => matches!(lower.as_str(), "ruby" | "rb"),
        Language::Html => matches!(lower.as_str(), "html" | "htm"),
        Language::Css => matches!(lower.as_str(), "css"),
        Language::Yaml => matches!(lower.as_str(), "yaml" | "yml"),
        Language::Markdown => matches!(lower.as_str(), "markdown" | "md"),
        Language::PlainText => matches!(lower.as_str(), "plaintext" | "text" | "txt"),
    }
}

#[derive(Debug, Clone, Default)]
pub struct SnippetLibrary {
    snippets: Vec<SnippetDef>,
    warnings: Vec<String>,
}

impl SnippetLibrary {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_defaults() -> Self {
        let mut lib = Self::new();
        for def in default_builtin_snippets() {
            lib.add_or_replace(def);
        }
        lib
    }

    pub fn global_snippets_path() -> Option<PathBuf> {
        config_path().and_then(|p| p.parent().map(|d| d.join("snippets.json")))
    }

    pub fn workspace_snippets_path(workspace_root: &Path) -> PathBuf {
        workspace_root.join(".lumen").join("snippets.json")
    }

    pub fn load_default(workspace_root: Option<&Path>) -> Self {
        let global = Self::global_snippets_path();
        let workspace = workspace_root.map(Self::workspace_snippets_path);
        Self::load_from_paths(global.as_deref(), workspace.as_deref())
    }

    pub fn load_from_paths(global_path: Option<&Path>, workspace_path: Option<&Path>) -> Self {
        let mut lib = Self::with_defaults();
        for path in [global_path, workspace_path].into_iter().flatten() {
            match fs::read_to_string(path) {
                Ok(text) => {
                    if let Err(err) = lib.load_from_json_str(&text) {
                        lib.warnings
                            .push(format!("Invalid snippets file {}: {err}", path.display()));
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    lib.warnings
                        .push(format!("Failed to read {}: {err}", path.display()));
                }
            }
        }
        lib
    }

    pub fn load_from_json_str(&mut self, json: &str) -> Result<usize, String> {
        let trimmed = json.trim();
        if trimmed.is_empty() {
            return Ok(0);
        }
        if trimmed.starts_with('[') {
            let defs: Vec<SnippetDef> = serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
            let count = defs.len();
            for def in defs {
                self.add_or_replace(def);
            }
            return Ok(count);
        }
        let map: HashMap<String, JsonSnippetEntry> =
            serde_json::from_str(trimmed).map_err(|e| e.to_string())?;
        let mut entries: Vec<(String, JsonSnippetEntry)> = map.into_iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let count = entries.len();
        for (name, entry) in entries {
            self.add_or_replace(SnippetDef {
                name,
                prefix: entry.prefix,
                body: entry.body,
                description: entry.description,
                language: entry.language,
            });
        }
        Ok(count)
    }

    pub fn add_or_replace(&mut self, def: SnippetDef) {
        if let Some(existing) = self.snippets.iter_mut().find(|s| {
            s.prefix == def.prefix
                && s.language.as_deref().map(str::to_ascii_lowercase)
                    == def.language.as_deref().map(str::to_ascii_lowercase)
        }) {
            *existing = def;
        } else {
            self.snippets.push(def);
        }
    }

    pub fn snippets(&self) -> &[SnippetDef] {
        &self.snippets
    }

    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    pub fn for_language(&self, lang: Language) -> Vec<&SnippetDef> {
        self.snippets
            .iter()
            .filter(|s| s.matches_language(lang))
            .collect()
    }

    pub fn find_by_prefix(&self, prefix: &str, lang: Language) -> Option<&SnippetDef> {
        // Prefer language-specific snippet over global snippet.
        self.snippets
            .iter()
            .find(|s| s.prefix == prefix && s.language.is_some() && s.matches_language(lang))
            .or_else(|| {
                self.snippets
                    .iter()
                    .find(|s| s.prefix == prefix && s.language.is_none())
            })
    }
}

fn default_builtin_snippets() -> Vec<SnippetDef> {
    vec![
        SnippetDef {
            name: "Rust Function".to_string(),
            prefix: "fn".to_string(),
            body: vec![
                "fn ${1:name}(${2:params}) -> ${3:()} {".to_string(),
                "    $0".to_string(),
                "}".to_string(),
            ],
            description: "Define a Rust function".to_string(),
            language: Some("rust".to_string()),
        },
        SnippetDef {
            name: "Rust Test".to_string(),
            prefix: "test".to_string(),
            body: vec![
                "#[test]".to_string(),
                "fn ${1:test_name}() {".to_string(),
                "    $0".to_string(),
                "}".to_string(),
            ],
            description: "Define a Rust unit test".to_string(),
            language: Some("rust".to_string()),
        },
        SnippetDef {
            name: "Rust println!".to_string(),
            prefix: "pr".to_string(),
            body: vec!["println!(\"${1:{:?}}\", ${2:val});$0".to_string()],
            description: "Print formatted value to stdout".to_string(),
            language: Some("rust".to_string()),
        },
        SnippetDef {
            name: "Python Function".to_string(),
            prefix: "def".to_string(),
            body: vec![
                "def ${1:name}(${2:args}):".to_string(),
                "    ${0:pass}".to_string(),
            ],
            description: "Define a Python function".to_string(),
            language: Some("python".to_string()),
        },
        SnippetDef {
            name: "JS/TS Console Log".to_string(),
            prefix: "clg".to_string(),
            body: vec!["console.log(${1:value});$0".to_string()],
            description: "Log to console".to_string(),
            language: Some("javascript,typescript,tsx".to_string()),
        },
        SnippetDef {
            name: "If Block".to_string(),
            prefix: "if".to_string(),
            body: vec![
                "if ${1:condition} {".to_string(),
                "    $0".to_string(),
                "}".to_string(),
            ],
            description: "Conditional block".to_string(),
            language: Some("rust,javascript,typescript,tsx,go,c,cpp,java,csharp".to_string()),
        },
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnippetTabstop {
    pub index: u32,
    pub start_char: usize,
    pub end_char: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSnippet {
    pub text: String,
    pub tabstops: Vec<SnippetTabstop>,
}

pub fn parse_snippet_tabstops(raw: &str) -> ParsedSnippet {
    let mut text = String::with_capacity(raw.len());
    let mut tabstops = Vec::new();
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut char_pos = 0usize;
    parse_segment(
        bytes,
        &mut i,
        false,
        &mut text,
        &mut char_pos,
        &mut tabstops,
    );
    ParsedSnippet { text, tabstops }
}

fn parse_segment(
    bytes: &[u8],
    i: &mut usize,
    stop_on_brace: bool,
    out: &mut String,
    char_pos: &mut usize,
    tabstops: &mut Vec<SnippetTabstop>,
) {
    while *i < bytes.len() {
        let b = bytes[*i];
        if stop_on_brace && b == b'}' {
            *i += 1;
            return;
        }
        if b == b'\\' && *i + 1 < bytes.len() {
            let next = bytes[*i + 1];
            if matches!(next, b'$' | b'\\' | b'}') {
                out.push(next as char);
                *char_pos += 1;
                *i += 2;
                continue;
            }
        }
        if b == b'$' {
            if *i + 1 < bytes.len() && bytes[*i + 1].is_ascii_digit() {
                *i += 1;
                let num_start = *i;
                while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                    *i += 1;
                }
                if let Ok(index) = std::str::from_utf8(&bytes[num_start..*i])
                    .unwrap_or("0")
                    .parse::<u32>()
                {
                    tabstops.push(SnippetTabstop {
                        index,
                        start_char: *char_pos,
                        end_char: *char_pos,
                    });
                }
                continue;
            }
            if *i + 2 < bytes.len() && bytes[*i + 1] == b'{' && bytes[*i + 2].is_ascii_digit() {
                let save_i = *i;
                *i += 2;
                let num_start = *i;
                while *i < bytes.len() && bytes[*i].is_ascii_digit() {
                    *i += 1;
                }
                let index = std::str::from_utf8(&bytes[num_start..*i])
                    .unwrap_or("0")
                    .parse::<u32>()
                    .unwrap_or(0);
                if *i < bytes.len() && bytes[*i] == b'}' {
                    *i += 1;
                    tabstops.push(SnippetTabstop {
                        index,
                        start_char: *char_pos,
                        end_char: *char_pos,
                    });
                    continue;
                } else if *i < bytes.len() && bytes[*i] == b':' {
                    *i += 1;
                    let ts_start = *char_pos;
                    parse_segment(bytes, i, true, out, char_pos, tabstops);
                    let ts_end = *char_pos;
                    tabstops.push(SnippetTabstop {
                        index,
                        start_char: ts_start,
                        end_char: ts_end,
                    });
                    continue;
                } else if *i < bytes.len() && bytes[*i] == b'|' {
                    *i += 1;
                    let choice_start = *i;
                    while *i < bytes.len() && bytes[*i] != b'}' {
                        *i += 1;
                    }
                    let choices_str = std::str::from_utf8(&bytes[choice_start..*i]).unwrap_or("");
                    if *i < bytes.len() && bytes[*i] == b'}' {
                        *i += 1;
                    }
                    let inner = choices_str.strip_suffix('|').unwrap_or(choices_str);
                    let first = inner.split(',').next().unwrap_or("");
                    let ts_start = *char_pos;
                    out.push_str(first);
                    *char_pos += first.chars().count();
                    let ts_end = *char_pos;
                    tabstops.push(SnippetTabstop {
                        index,
                        start_char: ts_start,
                        end_char: ts_end,
                    });
                    continue;
                } else {
                    *i = save_i;
                }
            }
        }
        // Push one UTF-8 char.
        let s = std::str::from_utf8(&bytes[*i..]).unwrap_or("");
        if let Some(ch) = s.chars().next() {
            out.push(ch);
            *char_pos += 1;
            *i += ch.len_utf8();
        } else {
            *i += 1;
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnippetSession {
    origin_char: usize,
    end_char: usize,
    tabstops: Vec<SnippetTabstop>,
    ordered_indices: Vec<u32>,
    current_step: usize,
    active: bool,
}

impl SnippetSession {
    pub fn from_parsed(origin_char: usize, parsed: &ParsedSnippet) -> Option<Self> {
        let inserted_chars = parsed.text.chars().count();
        let tabstops: Vec<SnippetTabstop> = parsed
            .tabstops
            .iter()
            .map(|ts| SnippetTabstop {
                index: ts.index,
                start_char: origin_char + ts.start_char,
                end_char: origin_char + ts.end_char,
            })
            .collect();

        if tabstops.is_empty() {
            return None;
        }

        let mut unique: BTreeSet<u32> = BTreeSet::new();
        let mut has_zero = false;
        for ts in &tabstops {
            if ts.index == 0 {
                has_zero = true;
            } else {
                unique.insert(ts.index);
            }
        }
        let mut ordered_indices: Vec<u32> = unique.into_iter().collect();
        if has_zero {
            ordered_indices.push(0);
        }
        if ordered_indices.is_empty() {
            return None;
        }

        let active = ordered_indices[0] != 0;
        Some(Self {
            origin_char,
            end_char: origin_char + inserted_chars,
            tabstops,
            ordered_indices,
            current_step: 0,
            active,
        })
    }

    pub fn start(doc: &mut Document, body: &str) -> Option<Self> {
        let primary = doc.primary_selection();
        let (start, end) = primary.range();
        let line_idx = doc.rope().char_to_line(start);
        let line_str = doc.line_str(line_idx).unwrap_or_default();
        let base_indent: String = line_str
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();

        let indented_body = indent_snippet_body(body, &base_indent, doc.line_ending().as_str());
        let parsed = parse_snippet_tabstops(&indented_body);
        doc.replace_spans_atomic(vec![(start, end, parsed.text.clone())], None);

        let session = Self::from_parsed(start, &parsed)?;
        session.select_current_tabstops(doc);
        Some(session)
    }

    fn select_current_tabstops(&self, doc: &mut Document) {
        let ranges: Vec<Selection> = self
            .current_ranges()
            .into_iter()
            .map(|(start_char, end_char)| {
                Selection::new(
                    start_char.min(doc.len_chars()),
                    end_char.min(doc.len_chars()),
                )
            })
            .collect();
        if !ranges.is_empty() {
            doc.set_selections_clamped(&ranges, 0);
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn cancel(&mut self) {
        self.active = false;
    }

    pub fn origin_char(&self) -> usize {
        self.origin_char
    }

    pub fn end_char(&self) -> usize {
        self.end_char
    }

    pub fn current_index(&self) -> Option<u32> {
        self.ordered_indices.get(self.current_step).copied()
    }

    pub fn tabstops(&self) -> &[SnippetTabstop] {
        &self.tabstops
    }

    pub fn current_range(&self) -> Option<(usize, usize)> {
        let idx = self.current_index()?;
        self.tabstops
            .iter()
            .find(|ts| ts.index == idx)
            .map(|ts| (ts.start_char, ts.end_char))
    }

    pub fn current_ranges(&self) -> Vec<(usize, usize)> {
        let Some(idx) = self.current_index() else {
            return Vec::new();
        };
        self.tabstops
            .iter()
            .filter(|ts| ts.index == idx)
            .map(|ts| (ts.start_char, ts.end_char))
            .collect()
    }

    pub fn next_tabstop(&mut self, doc: &mut Document) -> bool {
        if !self.active {
            return false;
        }
        if self.current_step + 1 < self.ordered_indices.len() {
            self.current_step += 1;
            let idx = self.ordered_indices[self.current_step];
            self.select_current_tabstops(doc);
            if idx == 0 {
                self.active = false;
            }
            true
        } else {
            let end = self.end_char.min(doc.len_chars());
            doc.set_selections_clamped(&[Selection::caret(end)], 0);
            self.active = false;
            true
        }
    }

    pub fn prev_tabstop(&mut self, doc: &mut Document) -> bool {
        if !self.active || self.current_step == 0 {
            return false;
        }
        self.current_step -= 1;
        self.select_current_tabstops(doc);
        true
    }

    pub fn update_on_edit(&mut self, edit_start: usize, old_end: usize, new_len: usize) {
        if !self.active {
            return;
        }
        if edit_start < self.origin_char || old_end > self.end_char {
            self.active = false;
            return;
        }
        let delta = new_len as isize - (old_end - edit_start) as isize;
        self.end_char = ((self.end_char as isize) + delta).max(self.origin_char as isize) as usize;
        let active_idx = self.current_index();

        for ts in &mut self.tabstops {
            if old_end <= ts.start_char
                && !(edit_start == ts.start_char
                    && Some(ts.index) == active_idx
                    && old_end == edit_start)
            {
                ts.start_char = ((ts.start_char as isize) + delta).max(0) as usize;
                ts.end_char = ((ts.end_char as isize) + delta).max(ts.start_char as isize) as usize;
            } else if edit_start >= ts.end_char {
                if edit_start == ts.end_char
                    && old_end == ts.end_char
                    && Some(ts.index) == active_idx
                {
                    ts.end_char =
                        ((ts.end_char as isize) + delta).max(ts.start_char as isize) as usize;
                }
            } else {
                // Edit overlaps this tabstop.
                if edit_start < ts.start_char {
                    ts.start_char = edit_start;
                }
                ts.end_char = ((ts.end_char as isize) + delta).max(ts.start_char as isize) as usize;
            }
        }
    }
}

fn indent_snippet_body(body: &str, base_indent: &str, eol: &str) -> String {
    let lines: Vec<&str> = body.split('\n').collect();
    if lines.len() <= 1 {
        return body.to_string();
    }
    let mut out = String::with_capacity(body.len() + base_indent.len() * lines.len());
    for (idx, line) in lines.iter().enumerate() {
        let clean = line.strip_suffix('\r').unwrap_or(line);
        if idx > 0 {
            out.push_str(eol);
            if !clean.is_empty() {
                out.push_str(base_indent);
            }
        }
        out.push_str(clean);
    }
    out
}
