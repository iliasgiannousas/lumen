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

        if !self.ui.sidebar_width.is_finite() {
            self.ui.sidebar_width = 240.0;
        } else {
            self.ui.sidebar_width = self.ui.sidebar_width.clamp(160.0, 480.0);
        }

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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorConfig {
    pub font_size: f32,
    pub line_height: f32,
    pub tab_size: usize,
    pub insert_spaces: bool,
    pub show_line_numbers: bool,
    pub format_on_save: bool,
    pub format_timeout_ms: u64,
}

impl Default for EditorConfig {
    fn default() -> Self {
        Self {
            font_size: 18.0,
            line_height: 26.0,
            tab_size: 4,
            insert_spaces: true,
            show_line_numbers: true,
            format_on_save: false,
            format_timeout_ms: 1500,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub show_status_bar: bool,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            sidebar_visible: false,
            sidebar_width: 240.0,
            show_status_bar: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub canvas_bg: String,
    pub surface: String,
    pub border: String,
    pub text_primary: String,
    pub text_muted: String,
    pub accent: String,
    pub accent_soft: String,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            canvas_bg: "#0E1015".to_string(),
            surface: "#161922".to_string(),
            border: "#242938".to_string(),
            text_primary: "#E2E8F0".to_string(),
            text_muted: "#64748B".to_string(),
            accent: "#F59E0B".to_string(),
            accent_soft: "#FDE68A".to_string(),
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
}

impl Default for GitConfig {
    fn default() -> Self {
        Self { diff_markers: true }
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
    resolve_config_path_with_env(cfg!(windows), xdg.as_deref(), home.as_deref(), appdata.as_deref())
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

pub fn default_config_toml() -> &'static str {
    r##"# Lumen Editor Configuration
# Saved changes reload automatically when editing this file in Lumen.

[editor]
font_size = 18.0
line_height = 26.0
tab_size = 4
insert_spaces = true
show_line_numbers = true
# Format document via LSP on save (Shift+Alt+F formats manually)
format_on_save = false
format_timeout_ms = 1500

[ui]
sidebar_visible = false
sidebar_width = 240.0
show_status_bar = true

[theme]
canvas_bg = "#0E1015"
surface = "#161922"
border = "#242938"
text_primary = "#E2E8F0"
text_muted = "#64748B"
accent = "#F59E0B"
accent_soft = "#FDE68A"

[lsp]
auto_start = false
rust_analyzer_path = "rust-analyzer"
# Autocomplete and hover behavior
auto_complete = true          # set false to only trigger completion manually (Ctrl+Space)
hover_on_mouse = true         # idle mouse hover tooltips
hover_delay_ms = 400          # dwell delay before mouse hover request (0..=10000)
max_completion_items = 100    # cap forwarded completion items (1..=2000)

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
