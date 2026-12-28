use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use std::collections::HashMap;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LumenConfig {
    pub editor: EditorConfig,
    pub ui: UiConfig,
    pub theme: ThemeConfig,
    pub lsp: LspConfig,
    pub search: SearchConfig,
    pub terminal: TerminalConfig,
    pub git: GitConfig,
    pub session: SessionConfig,
}

impl LumenConfig {
    pub fn sanitize(&mut self) {
        if !self.editor.font_size.is_finite() || self.editor.font_size <= 0.0 {
            self.editor.font_size = 18.0;
        } else {
            self.editor.font_size = self.editor.font_size.clamp(8.0, 48.0);
        }

        if !self.editor.line_height.is_finite() || self.editor.line_height <= 0.0 {
            self.editor.line_height = 26.0;
        } else {
            self.editor.line_height = self.editor.line_height.clamp(10.0, 72.0);
        }

        self.editor.tab_size = self.editor.tab_size.clamp(1, 16);
        self.editor.format_timeout_ms = self.editor.format_timeout_ms.min(60_000);
        self.editor.rulers.retain(|&col| col > 0 && col <= 500);
        self.editor.default_line_ending = match self
            .editor
            .default_line_ending
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "lf" => "lf".to_string(),
            "crlf" => "crlf".to_string(),
            _ => "auto".to_string(),
        };

        if !self.ui.sidebar_width.is_finite() {
            self.ui.sidebar_width = 240.0;
        } else {
            self.ui.sidebar_width = self.ui.sidebar_width.clamp(160.0, 480.0);
        }
        self.ui.sticky_scroll_max_lines = self.ui.sticky_scroll_max_lines.clamp(1, 10);
        self.ui.gitignore_mode = match self.ui.gitignore_mode.trim().to_ascii_lowercase().as_str() {
            "hide" => "hide".to_string(),
            "show" => "show".to_string(),
            _ => "dim".to_string(),
        };

        if self.lsp.rust_analyzer_path.trim().is_empty() {
            self.lsp.rust_analyzer_path = "rust-analyzer".to_string();
        }
        self.lsp.hover_delay_ms = self.lsp.hover_delay_ms.clamp(0, 10_000);
        self.lsp.max_completion_items = self.lsp.max_completion_items.clamp(1, 2_000);

        self.search.max_results = self.search.max_results.clamp(1, 10_000);

        if !self.terminal.height.is_finite() || self.terminal.height <= 0.0 {
            self.terminal.height = 220.0;
        } else {
            self.terminal.height = self.terminal.height.clamp(100.0, 800.0);
        }

        self.terminal.scrollback_lines = self.terminal.scrollback_lines.clamp(100, 50_000);

        if !self.terminal.font_size.is_finite() || self.terminal.font_size <= 0.0 {
            self.terminal.font_size = 14.0;
        } else {
            self.terminal.font_size = self.terminal.font_size.clamp(8.0, 48.0);
        }

        if !self.terminal.line_height.is_finite() || self.terminal.line_height <= 0.0 {
            self.terminal.line_height = 20.0;
        } else {
            self.terminal.line_height = self.terminal.line_height.clamp(10.0, 72.0);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WhitespaceRenderMode {
    None,
    #[default]
    Selection,
    All,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    pub font_size: f32,
    pub line_height: f32,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub show_line_numbers: bool,
    pub word_wrap: bool,
    pub format_on_save: bool,
    pub format_timeout_ms: u64,
    pub auto_pairs: bool,
    pub auto_indent: bool,
    pub indent_guides: bool,
    pub render_whitespace: WhitespaceRenderMode,
    pub trim_trailing_whitespace_on_save: bool,
    pub insert_final_newline: bool,
    pub rulers: Vec<usize>,
    pub default_line_ending: String,
    pub watch_external_changes: bool,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            font_size: 18.0,
            line_height: 26.0,
            tab_size: 4,
            insert_spaces: true,
            show_line_numbers: true,
            word_wrap: false,
            format_on_save: false,
            format_timeout_ms: 1500,
            auto_pairs: true,
            auto_indent: true,
            indent_guides: true,
            render_whitespace: WhitespaceRenderMode::Selection,
            trim_trailing_whitespace_on_save: false,
            insert_final_newline: false,
            rulers: Vec::new(),
            default_line_ending: "auto".to_string(),
            watch_external_changes: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub show_status_bar: bool,
    pub breadcrumbs: bool,
    pub sticky_scroll: bool,
    pub sticky_scroll_max_lines: usize,
    pub file_icons: bool,
    pub show_dotfiles: bool,
    pub gitignore_mode: String,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            sidebar_visible: false,
            sidebar_width: 240.0,
            show_status_bar: true,
            breadcrumbs: true,
            sticky_scroll: true,
            sticky_scroll_max_lines: 5,
            file_icons: true,
            show_dotfiles: true,
            gitignore_mode: "dim".to_string(),
        }
    }
}

fn default_theme_preset() -> String {
    "lumen-amber".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    #[serde(default = "default_theme_preset")]
    pub preset: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub canvas_bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surface: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub border: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_primary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text_muted: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accent_soft: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_keyword: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_string: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_comment: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_function: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_variable: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub syntax_punctuation: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diag_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diag_warning: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diag_info: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_added: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_modified: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_deleted: Option<String>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: default_theme_preset(),
            canvas_bg: None,
            surface: None,
            border: None,
            text_primary: None,
            text_muted: None,
            accent: None,
            accent_soft: None,
            syntax_keyword: None,
            syntax_string: None,
            syntax_comment: None,
            syntax_function: None,
            syntax_type: None,
            syntax_number: None,
            syntax_variable: None,
            syntax_punctuation: None,
            diag_error: None,
            diag_warning: None,
            diag_info: None,
            diff_added: None,
            diff_modified: None,
            diff_deleted: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LspConfig {
    pub auto_start: bool,
    pub rust_analyzer_path: String,
    pub servers: HashMap<String, LspServerConfig>,
    pub auto_complete: bool,
    pub hover_on_mouse: bool,
    pub hover_delay_ms: u64,
    pub max_completion_items: usize,
    pub inlay_hints: bool,
    pub semantic_tokens: bool,
    pub document_highlight: bool,
    pub signature_help: bool,
}

impl Default for LspConfig {
    fn default() -> Self {
        Self {
            auto_start: false,
            rust_analyzer_path: "rust-analyzer".to_string(),
            servers: HashMap::new(),
            auto_complete: true,
            hover_on_mouse: true,
            hover_delay_ms: 400,
            max_completion_items: 100,
            inlay_hints: true,
            semantic_tokens: true,
            document_highlight: true,
            signature_help: true,
        }
    }
}

/// Per-language LSP override configured under `[lsp.servers.<key>]`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct LspServerConfig {
    pub enabled: Option<bool>,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub auto_start: Option<bool>,
    pub initialization_options: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    pub restore_on_startup: bool,
    pub save_on_exit: bool,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            restore_on_startup: true,
            save_on_exit: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    pub max_results: usize,
    pub case_sensitive: bool,
    pub use_regex: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            max_results: 500,
            case_sensitive: false,
            use_regex: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    pub shell: String,
    pub height: f32,
    pub scrollback_lines: usize,
    pub font_size: f32,
    pub line_height: f32,
    pub auto_start: bool,
}

impl Default for TerminalConfig {
    fn default() -> Self {
        Self {
            shell: String::new(),
            height: 220.0,
            scrollback_lines: 1000,
            font_size: 14.0,
            line_height: 20.0,
            auto_start: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GitConfig {
    pub diff_markers: bool,
    pub blame_inline: bool,
}

impl Default for GitConfig {
    fn default() -> Self {
        Self {
            diff_markers: true,
            blame_inline: false,
        }
    }
}

pub fn parse_hex_color(input: &str) -> Option<(u8, u8, u8)> {
    let bytes = input.as_bytes();
    if bytes.len() != 7 || bytes[0] != b'#' {
        return None;
    }
    if !bytes[1..].iter().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&input[1..3], 16).ok()?;
    let g = u8::from_str_radix(&input[3..5], 16).ok()?;
    let b = u8::from_str_radix(&input[5..7], 16).ok()?;
    Some((r, g, b))
}

pub fn parse_hex_color_or(input: &str, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
    parse_hex_color(input).unwrap_or(fallback)
}

pub fn resolve_config_path_with_env(
    is_windows: bool,
    xdg_config_home: Option<&OsStr>,
    home: Option<&OsStr>,
    appdata: Option<&OsStr>,
) -> Option<PathBuf> {
    if is_windows {
        let dir = appdata.filter(|s| !s.is_empty())?;
        return Some(PathBuf::from(dir).join("lumen").join("config.toml"));
    }

    if let Some(xdg) = xdg_config_home.filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(xdg).join("lumen").join("config.toml"));
    }

    let home_dir = home.filter(|s| !s.is_empty())?;
    Some(
        PathBuf::from(home_dir)
            .join(".config")
            .join("lumen")
            .join("config.toml"),
    )
}

pub fn config_path() -> Option<PathBuf> {
    let xdg = std::env::var_os("XDG_CONFIG_HOME");
    let home = std::env::var_os("HOME");
    let appdata = std::env::var_os("APPDATA");
    resolve_config_path_with_env(
        cfg!(windows),
        xdg.as_deref(),
        home.as_deref(),
        appdata.as_deref(),
    )
}

pub fn load_config() -> (LumenConfig, Option<String>) {
    let Some(path) = config_path() else {
        return (LumenConfig::default(), None);
    };
    load_config_from_path(&path)
}

pub fn load_config_from_path(path: &Path) -> (LumenConfig, Option<String>) {
    let contents = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return (LumenConfig::default(), None);
        }
        Err(err) => {
            return (
                LumenConfig::default(),
                Some(format!("Failed to read config {}: {err}", path.display())),
            );
        }
    };

    match toml::from_str::<LumenConfig>(&contents) {
        Ok(mut cfg) => {
            cfg.sanitize();
            (cfg, None)
        }
        Err(err) => (
            LumenConfig::default(),
            Some(format!("Invalid config.toml: {err}")),
        ),
    }
}

pub fn save_config(config: &LumenConfig) -> io::Result<()> {
    let path = config_path().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "could not resolve config file path from environment",
        )
    })?;
    save_config_to_path(config, &path)
}

pub fn save_config_to_path(config: &LumenConfig, path: &Path) -> io::Result<()> {
    let mut sanitized = config.clone();
    sanitized.sanitize();
    let toml_text = toml::to_string_pretty(&sanitized)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    write_atomic(path, toml_text.as_bytes())
}

pub fn workspace_config_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(".lumen").join("config.toml")
}

pub fn default_workspace_config_toml() -> &'static str {
    r##"# Lumen Workspace-Local Configuration
# Safe overrides ([editor], [ui], [theme], [search], [git].diff_markers, [session])
# always apply. Executable/auto-start keys require trusting this workspace first.

[editor]
tab_size = 4
insert_spaces = true
format_on_save = false

# [theme]
# preset = "lumen-amber"
"##
}

/// Recursively merge `overlay` into `base`.
/// Tables merge key-by-key; scalars and arrays in `overlay` replace those in `base`.
pub fn merge_toml_tables(base: &mut toml::Value, overlay: toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base_map), toml::Value::Table(overlay_map)) => {
            for (k, v) in overlay_map {
                match base_map.get_mut(&k) {
                    Some(existing) if existing.is_table() && v.is_table() => {
                        merge_toml_tables(existing, v);
                    }
                    _ => {
                        base_map.insert(k, v);
                    }
                }
            }
        }
        (base_slot, overlay_val) => {
            *base_slot = overlay_val;
        }
    }
}

/// Remove executable / auto-start keys from a parsed workspace TOML table.
/// Returns the sorted list of stripped dotted key paths.
pub fn strip_restricted_workspace_keys(table: &mut toml::Value) -> Vec<String> {
    let mut stripped = Vec::new();
    let Some(root) = table.as_table_mut() else {
        return stripped;
    };

    if let Some(term) = root.get_mut("terminal").and_then(toml::Value::as_table_mut) {
        for key in ["shell", "auto_start"] {
            if term.remove(key).is_some() {
                stripped.push(format!("terminal.{key}"));
            }
        }
    }

    if let Some(lsp) = root.get_mut("lsp").and_then(toml::Value::as_table_mut) {
        for key in ["auto_start", "rust_analyzer_path"] {
            if lsp.remove(key).is_some() {
                stripped.push(format!("lsp.{key}"));
            }
        }

        if let Some(servers) = lsp.get_mut("servers").and_then(toml::Value::as_table_mut) {
            for (server_name, server_val) in servers.iter_mut() {
                if let Some(server_tbl) = server_val.as_table_mut() {
                    for key in ["command", "args", "auto_start", "initialization_options"] {
                        if server_tbl.remove(key).is_some() {
                            stripped.push(format!("lsp.servers.{server_name}.{key}"));
                        }
                    }
                }
            }
        }
    }

    stripped.sort();
    stripped
}

#[derive(Debug, Clone, PartialEq)]
pub struct MergedConfigResult {
    pub config: LumenConfig,
    pub global_warning: Option<String>,
    pub workspace_warning: Option<String>,
    pub restricted_keys: Vec<String>,
    pub has_workspace_config: bool,
}

pub fn load_merged_config(workspace_root: Option<&Path>, is_trusted: bool) -> MergedConfigResult {
    let global_path = config_path();
    load_merged_config_from_paths(global_path.as_deref(), workspace_root, is_trusted)
}

pub fn load_merged_config_from_paths(
    global_path: Option<&Path>,
    workspace_root: Option<&Path>,
    is_trusted: bool,
) -> MergedConfigResult {
    let mut base_value = toml::Value::try_from(LumenConfig::default())
        .unwrap_or_else(|_| toml::Value::Table(toml::map::Map::new()));
    let mut global_warning = None;

    if let Some(gpath) = global_path {
        match fs::read_to_string(gpath) {
            Ok(contents) => match toml::from_str::<toml::Value>(&contents) {
                Ok(val) => {
                    // Validate global TOML against LumenConfig schema before merging.
                    if let Err(err) = val.clone().try_into::<LumenConfig>() {
                        global_warning = Some(format!("Invalid config.toml: {err}"));
                    } else {
                        merge_toml_tables(&mut base_value, val);
                    }
                }
                Err(err) => {
                    global_warning = Some(format!("Invalid config.toml: {err}"));
                }
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                global_warning = Some(format!("Failed to read config {}: {err}", gpath.display()));
            }
        }
    }

    let mut workspace_warning = None;
    let mut restricted_keys = Vec::new();
    let mut has_workspace_config = false;

    if let Some(ws_root) = workspace_root {
        let ws_path = workspace_config_path(ws_root);
        match fs::read_to_string(&ws_path) {
            Ok(contents) => {
                has_workspace_config = true;
                match toml::from_str::<toml::Value>(&contents) {
                    Ok(mut ws_val) => {
                        if !is_trusted {
                            restricted_keys = strip_restricted_workspace_keys(&mut ws_val);
                        }
                        let mut candidate = base_value.clone();
                        merge_toml_tables(&mut candidate, ws_val);
                        match candidate.clone().try_into::<LumenConfig>() {
                            Ok(_) => {
                                base_value = candidate;
                            }
                            Err(err) => {
                                workspace_warning = Some(format!(
                                    "Invalid .lumen/config.toml (using global config): {err}"
                                ));
                            }
                        }
                    }
                    Err(err) => {
                        workspace_warning = Some(format!(
                            "Invalid .lumen/config.toml (using global config): {err}"
                        ));
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                has_workspace_config = true;
                workspace_warning = Some(format!("Failed to read .lumen/config.toml: {err}"));
            }
        }
    }

    let mut config = match base_value.try_into::<LumenConfig>() {
        Ok(cfg) => cfg,
        Err(err) => {
            if global_warning.is_none() {
                global_warning = Some(format!("Invalid config.toml: {err}"));
            }
            LumenConfig::default()
        }
    };
    config.sanitize();

    MergedConfigResult {
        config,
        global_warning,
        workspace_warning,
        restricted_keys,
        has_workspace_config,
    }
}

pub fn ensure_default_workspace_config_file(workspace_root: &Path) -> io::Result<(PathBuf, bool)> {
    let path = workspace_config_path(workspace_root);
    match fs::symlink_metadata(&path) {
        Ok(_) => return Ok((path, false)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    write_atomic(&path, default_workspace_config_toml().as_bytes())?;
    Ok((path, true))
}

pub fn default_config_toml() -> &'static str {
    r##"# Lumen Editor Configuration
# Saved changes reload automatically when editing this file in Lumen.

[editor]
font_size = 18.0
line_height = 26.0
tab_size = 4
insert_spaces = true
show_line_numbers = true
word_wrap = false
# Format document via LSP on save (Shift+Alt+F formats manually)
format_on_save = false
format_timeout_ms = 1500
auto_pairs = true
auto_indent = true
indent_guides = true
render_whitespace = "selection"
trim_trailing_whitespace_on_save = false
insert_final_newline = false
rulers = []
default_line_ending = "auto"
watch_external_changes = true

[ui]
sidebar_visible = false
sidebar_width = 240.0
show_status_bar = true
breadcrumbs = true
sticky_scroll = true
sticky_scroll_max_lines = 5
file_icons = true
show_dotfiles = true
gitignore_mode = "dim"

[theme]
# Built-in presets: "lumen-amber", "lumen-slate", "nord-minimal", "gruvbox-dark", "lumen-light",
# "catppuccin-mocha", "tokyo-night", "dracula", "one-dark", "rose-pine", "solarized-dark",
# "everforest-dark", "catppuccin-latte", "solarized-light", "gruvbox-light", "cozy-black", "crimson-dark"
preset = "lumen-amber"
# Optional hex overrides (any omitted key inherits from the selected preset):
# canvas_bg = "#0E1015"
# surface = "#161922"
# border = "#242938"
# text_primary = "#E2E8F0"
# text_muted = "#64748B"
# accent = "#F59E0B"
# accent_soft = "#FDE68A"
# syntax_keyword = "#F59E0B"
# syntax_string = "#A3E635"
# syntax_comment = "#64748B"
# syntax_function = "#38BDF8"
# syntax_type = "#FDE68A"
# syntax_number = "#FB923C"
# syntax_variable = "#E2E8F0"
# syntax_punctuation = "#94A3B8"
# diag_error = "#EF4444"
# diag_warning = "#F59E0B"
# diag_info = "#94A3B8"
# diff_added = "#4ADE80"
# diff_modified = "#F59E0B"
# diff_deleted = "#EF4444"

[lsp]
auto_start = false
rust_analyzer_path = "rust-analyzer"
# Autocomplete and hover behavior
auto_complete = true          # set false to only trigger completion manually (Ctrl+Space)
hover_on_mouse = true         # idle mouse hover tooltips
hover_delay_ms = 400          # dwell delay before mouse hover request (0..=10000)
max_completion_items = 100    # cap forwarded completion items (1..=2000)
inlay_hints = true
semantic_tokens = true
document_highlight = true
signature_help = true

# Optional per-language server overrides (missing entries use built-in presets):
# [lsp.servers.php]
# command = "intelephense"        # or "phpactor"
# args = ["--stdio"]              # phpactor: ["language-server"]
# auto_start = false
#
# [lsp.servers.python]
# command = "pyright-langserver"  # or "basedpyright-langserver", "pylsp"
# args = ["--stdio"]
#
# [lsp.servers.typescript]
# command = "typescript-language-server"
# args = ["--stdio"]
#
# [lsp.servers.rust]
# command = "rust-analyzer"
# args = []

[session]
restore_on_startup = true
save_on_exit = true

[search]
max_results = 500
case_sensitive = false
use_regex = false

[terminal]
# Empty string auto-detects default shell ($SHELL on Unix, pwsh/powershell/cmd on Windows)
shell = ""
height = 220.0
scrollback_lines = 1000
font_size = 14.0
line_height = 20.0
auto_start = false

[git]
diff_markers = true
blame_inline = false
"##
}

pub fn ensure_default_config_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Ok(false),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => return Err(err),
    }
    write_atomic(path, default_config_toml().as_bytes())?;
    Ok(true)
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "config path cannot be empty",
        ));
    }

    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "config path must include a file name",
        )
    })?;

    let parent_dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };

    let pid = std::process::id();
    let file_name_lossy = file_name.to_string_lossy();

    let (mut file, tmp_path) = loop {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent_dir.join(format!(".{file_name_lossy}.tmp.{pid}.{counter}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(f) => break (f, candidate),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    };

    let write_res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();

    drop(file);

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }

    Ok(())
}
