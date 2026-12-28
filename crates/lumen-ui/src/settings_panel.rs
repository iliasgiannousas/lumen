use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{
    LumenConfig, config_path, list_theme_presets, load_config_from_path, parse_hex_color,
    save_config_to_path, workspace_config_path,
};
use nucleo_matcher::pattern::{CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

static SETTINGS_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

const HEADER_H_LOGICAL: f32 = 38.0;
const SEARCH_BAR_H_LOGICAL: f32 = 30.0;
const CATEGORY_RAIL_W_LOGICAL: f32 = 132.0;
const ROW_H_LOGICAL: f32 = 44.0;
const PAD_LOGICAL: f32 = 12.0;
const BTN_H_LOGICAL: f32 = 24.0;
const FOOTER_H_LOGICAL: f32 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SettingsCategory {
    Editor,
    Ui,
    Lsp,
    Git,
    Terminal,
    Session,
    Theme,
}

impl SettingsCategory {
    pub const ALL: [SettingsCategory; 7] = [
        Self::Editor,
        Self::Ui,
        Self::Lsp,
        Self::Git,
        Self::Terminal,
        Self::Session,
        Self::Theme,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Ui => "UI",
            Self::Lsp => "LSP",
            Self::Git => "Git",
            Self::Terminal => "Terminal",
            Self::Session => "Session",
            Self::Theme => "Theme",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SettingsScope {
    #[default]
    Global,
    Workspace,
}

impl SettingsScope {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Global => "Global",
            Self::Workspace => "Workspace",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum SettingControlKind {
    Bool,
    Int { min: i64, max: i64, step: i64 },
    Float { min: f32, max: f32, step: f32 },
    Enum { options: Vec<&'static str> },
    Text,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingDescriptor {
    pub key: &'static str,
    pub category: SettingsCategory,
    pub label: &'static str,
    pub description: &'static str,
    pub kind: SettingControlKind,
    pub restricted_in_workspace: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsHitTarget {
    ScopeGlobal,
    ScopeWorkspace,
    SaveButton,
    ResetVisibleButton,
    SearchBar,
    Category(Option<SettingsCategory>),
    Row(usize),
    Control(usize),
    Decrement(usize),
    Increment(usize),
    ResetRow(usize),
}

#[derive(Debug, Clone)]
pub struct SettingsPageState {
    working_config: LumenConfig,
    baseline_config: LumenConfig,
    descriptors: Vec<SettingDescriptor>,
    filtered_indices: Vec<usize>,
    scope: SettingsScope,
    workspace_root: Option<PathBuf>,
    workspace_trusted: bool,
    selected_category: Option<SettingsCategory>,
    search_query: String,
    selected_index: usize,
    scroll_offset: usize,
    editing_key: Option<String>,
    editing_buffer: String,
    workspace_overrides: BTreeSet<String>,
    workspace_removals: BTreeSet<String>,
    dirty: bool,
    status_message: Option<String>,
    error_message: Option<String>,
}

impl SettingsPageState {
    pub fn new(
        mut config: LumenConfig,
        workspace_root: Option<PathBuf>,
        workspace_trusted: bool,
    ) -> Self {
        config.sanitize();
        let descriptors = build_descriptors();
        let mut state = Self {
            working_config: config.clone(),
            baseline_config: config,
            descriptors,
            filtered_indices: Vec::new(),
            scope: SettingsScope::Global,
            workspace_root,
            workspace_trusted,
            selected_category: None,
            search_query: String::new(),
            selected_index: 0,
            scroll_offset: 0,
            editing_key: None,
            editing_buffer: String::new(),
            workspace_overrides: BTreeSet::new(),
            workspace_removals: BTreeSet::new(),
            dirty: false,
            status_message: None,
            error_message: None,
        };
        state.refresh_filtered();
        state
    }

    pub fn config(&self) -> &LumenConfig {
        &self.working_config
    }

    pub fn baseline_config(&self) -> &LumenConfig {
        &self.baseline_config
    }

    pub fn scope(&self) -> SettingsScope {
        self.scope
    }

    pub fn set_scope(&mut self, scope: SettingsScope) -> bool {
        if scope == SettingsScope::Workspace && self.workspace_root.is_none() {
            self.error_message = Some("No workspace folder is open".to_string());
            return false;
        }
        self.scope = scope;
        self.error_message = None;
        self.cancel_edit();
        true
    }

    pub fn workspace_root(&self) -> Option<&Path> {
        self.workspace_root.as_deref()
    }

    pub fn workspace_trusted(&self) -> bool {
        self.workspace_trusted
    }

    pub fn set_workspace_trusted(&mut self, trusted: bool) {
        self.workspace_trusted = trusted;
    }

    pub fn selected_category(&self) -> Option<SettingsCategory> {
        self.selected_category
    }

    pub fn select_category(&mut self, category: Option<SettingsCategory>) {
        self.selected_category = category;
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.refresh_filtered();
    }

    pub fn search_query(&self) -> &str {
        &self.search_query
    }

    pub fn set_search_query(&mut self, query: impl Into<String>) {
        self.search_query = query.into();
        self.selected_index = 0;
        self.scroll_offset = 0;
        self.refresh_filtered();
    }

    pub fn handle_search_text(&mut self, text: &str) {
        let clean: String = text
            .chars()
            .filter(|&ch| ch >= ' ' && ch != '\x7f')
            .collect();
        if !clean.is_empty() {
            self.search_query.push_str(&clean);
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.refresh_filtered();
        }
    }

    pub fn handle_search_backspace(&mut self) {
        if self.search_query.pop().is_some() {
            self.selected_index = 0;
            self.scroll_offset = 0;
            self.refresh_filtered();
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn status_message(&self) -> Option<&str> {
        self.status_message.as_deref()
    }

    pub fn error_message(&self) -> Option<&str> {
        self.error_message.as_deref()
    }

    pub fn descriptors(&self) -> &[SettingDescriptor] {
        &self.descriptors
    }

    pub fn visible_descriptors(&self) -> Vec<&SettingDescriptor> {
        self.filtered_indices
            .iter()
            .filter_map(|&idx| self.descriptors.get(idx))
            .collect()
    }

    pub fn visible_count(&self) -> usize {
        self.filtered_indices.len()
    }

    pub fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub fn scroll_offset(&self) -> usize {
        self.scroll_offset
    }

    pub fn editing_key(&self) -> Option<&str> {
        self.editing_key.as_deref()
    }

    pub fn editing_buffer(&self) -> &str {
        &self.editing_buffer
    }

    pub fn is_setting_locked(&self, key: &str) -> bool {
        if self.scope != SettingsScope::Workspace || self.workspace_trusted {
            return false;
        }
        self.descriptors
            .iter()
            .find(|d| d.key == key)
            .is_some_and(|d| d.restricted_in_workspace)
    }

    pub fn value_display(&self, key: &str) -> String {
        read_config_value_display(&self.working_config, key).unwrap_or_default()
    }

    pub fn is_modified_from_default(&self, key: &str) -> bool {
        let default_cfg = LumenConfig::default();
        read_config_value_display(&self.working_config, key)
            != read_config_value_display(&default_cfg, key)
    }

    pub fn select(&mut self, idx: usize) {
        if self.filtered_indices.is_empty() {
            self.selected_index = 0;
        } else {
            self.selected_index = idx.min(self.filtered_indices.len() - 1);
        }
    }

    pub fn move_up(&mut self) -> bool {
        if self.filtered_indices.is_empty() || self.selected_index == 0 {
            return false;
        }
        self.selected_index -= 1;
        true
    }

    pub fn move_down(&mut self) -> bool {
        if self.filtered_indices.is_empty()
            || self.selected_index + 1 >= self.filtered_indices.len()
        {
            return false;
        }
        self.selected_index += 1;
        true
    }

    pub fn ensure_selected_visible(&mut self, visible_rows: usize) {
        let count = self.filtered_indices.len();
        if count == 0 || visible_rows == 0 {
            self.scroll_offset = 0;
            return;
        }
        if self.selected_index < self.scroll_offset {
            self.scroll_offset = self.selected_index;
        } else if self.selected_index >= self.scroll_offset + visible_rows {
            self.scroll_offset = self.selected_index + 1 - visible_rows;
        }
        let max_scroll = count.saturating_sub(visible_rows);
        if self.scroll_offset > max_scroll {
            self.scroll_offset = max_scroll;
        }
    }

    pub fn scroll_by(&mut self, delta: isize, visible_rows: usize) {
        let count = self.filtered_indices.len();
        if count == 0 || visible_rows == 0 {
            self.scroll_offset = 0;
            return;
        }
        let max_scroll = count.saturating_sub(visible_rows);
        if delta < 0 {
            self.scroll_offset = self.scroll_offset.saturating_sub(delta.unsigned_abs());
        } else {
            self.scroll_offset = self
                .scroll_offset
                .saturating_add(delta as usize)
                .min(max_scroll);
        }
    }

    pub fn toggle_bool(&mut self, key: &str) -> Result<bool, String> {
        self.ensure_editable(key)?;
        let current = match self.value_display(key).as_str() {
            "true" => true,
            "false" => false,
            _ => return Err(format!("Setting '{key}' is not a boolean")),
        };
        let next = !current;
        self.set_value_from_str(key, if next { "true" } else { "false" })?;
        Ok(next)
    }

    pub fn step_value(&mut self, key: &str, delta: isize) -> Result<(), String> {
        self.ensure_editable(key)?;
        let desc = self
            .descriptors
            .iter()
            .find(|d| d.key == key)
            .cloned()
            .ok_or_else(|| format!("Unknown setting '{key}'"))?;

        match desc.kind {
            SettingControlKind::Bool => {
                if delta != 0 {
                    self.toggle_bool(key)?;
                }
            }
            SettingControlKind::Int { min, max, step } => {
                let current: i64 = self
                    .value_display(key)
                    .parse()
                    .map_err(|_| format!("Invalid integer value for '{key}'"))?;
                let next = (current + (delta as i64) * step).clamp(min, max);
                self.set_value_from_str(key, &next.to_string())?;
            }
            SettingControlKind::Float { min, max, step } => {
                let current: f32 = self
                    .value_display(key)
                    .parse()
                    .map_err(|_| format!("Invalid float value for '{key}'"))?;
                let next = (current + (delta as f32) * step).clamp(min, max);
                self.set_value_from_str(key, &format_clean_float(next))?;
            }
            SettingControlKind::Enum { options } => {
                if options.is_empty() {
                    return Ok(());
                }
                let current = self.value_display(key);
                let cur_idx = options.iter().position(|&opt| opt == current).unwrap_or(0);
                let len = options.len() as isize;
                let next_idx = (cur_idx as isize + delta).rem_euclid(len) as usize;
                self.set_value_from_str(key, options[next_idx])?;
            }
            SettingControlKind::Text => {
                return Err(format!("Setting '{key}' cannot be stepped"));
            }
        }
        Ok(())
    }

    pub fn set_value_from_str(&mut self, key: &str, raw: &str) -> Result<(), String> {
        self.ensure_editable(key)?;
        apply_config_value_from_str(&mut self.working_config, key, raw)?;
        self.working_config.sanitize();
        if self.scope == SettingsScope::Workspace {
            self.workspace_overrides.insert(key.to_string());
            self.workspace_removals.remove(key);
        }
        self.dirty = self.working_config != self.baseline_config;
        self.error_message = None;
        self.status_message = Some(format!("Updated {key}"));
        Ok(())
    }

    pub fn begin_edit(&mut self, key: &str) -> Result<(), String> {
        self.ensure_editable(key)?;
        let cur = self.value_display(key);
        self.editing_key = Some(key.to_string());
        self.editing_buffer = cur;
        self.error_message = None;
        Ok(())
    }

    pub fn edit_insert(&mut self, text: &str) {
        if self.editing_key.is_none() {
            return;
        }
        for ch in text.chars() {
            if ch >= ' ' && ch != '\x7f' {
                self.editing_buffer.push(ch);
            }
        }
    }

    pub fn edit_backspace(&mut self) {
        if self.editing_key.is_some() {
            self.editing_buffer.pop();
        }
    }

    pub fn commit_edit(&mut self) -> Result<(), String> {
        let Some(key) = self.editing_key.take() else {
            return Ok(());
        };
        let buf = std::mem::take(&mut self.editing_buffer);
        self.set_value_from_str(&key, &buf)
    }

    pub fn cancel_edit(&mut self) {
        self.editing_key = None;
        self.editing_buffer.clear();
    }

    pub fn reset_setting_to_default(&mut self, key: &str) -> Result<(), String> {
        self.ensure_editable(key)?;
        let defaults = LumenConfig::default();
        let default_val = read_config_value_display(&defaults, key)
            .ok_or_else(|| format!("Unknown setting '{key}'"))?;
        apply_config_value_from_str(&mut self.working_config, key, &default_val)?;
        self.working_config.sanitize();
        if self.scope == SettingsScope::Workspace {
            self.workspace_overrides.remove(key);
            self.workspace_removals.insert(key.to_string());
        }
        self.dirty = self.working_config != self.baseline_config;
        self.error_message = None;
        self.status_message = Some(format!("Reset {key} to default"));
        Ok(())
    }

    pub fn reset_visible_to_defaults(&mut self) -> Result<(), String> {
        let keys: Vec<&'static str> = self
            .filtered_indices
            .iter()
            .filter_map(|&idx| self.descriptors.get(idx))
            .filter(|desc| !self.is_setting_locked(desc.key))
            .map(|desc| desc.key)
            .collect();
        let defaults = LumenConfig::default();
        for key in keys {
            if let Some(default_val) = read_config_value_display(&defaults, key) {
                apply_config_value_from_str(&mut self.working_config, key, &default_val)?;
                if self.scope == SettingsScope::Workspace {
                    self.workspace_overrides.remove(key);
                    self.workspace_removals.insert(key.to_string());
                }
            }
        }
        self.working_config.sanitize();
        self.dirty = self.working_config != self.baseline_config;
        self.error_message = None;
        self.status_message = Some("Reset visible settings to defaults".to_string());
        Ok(())
    }

    pub fn save(&mut self) -> Result<PathBuf, String> {
        let global_path = config_path();
        let ws_root = self.workspace_root.clone();
        self.save_to_paths(global_path.as_deref(), ws_root.as_deref())
    }

    pub fn save_to_paths(
        &mut self,
        global_path: Option<&Path>,
        workspace_root: Option<&Path>,
    ) -> Result<PathBuf, String> {
        self.working_config.sanitize();
        match self.scope {
            SettingsScope::Global => {
                let target = global_path
                    .map(Path::to_path_buf)
                    .or_else(config_path)
                    .ok_or_else(|| "Could not resolve global config.toml path".to_string())?;
                save_config_to_path(&self.working_config, &target)
                    .map_err(|err| format!("Failed to save {}: {err}", target.display()))?;
                self.baseline_config = self.working_config.clone();
                self.dirty = false;
                self.error_message = None;
                self.status_message = Some(format!("Saved {}", target.display()));
                Ok(target)
            }
            SettingsScope::Workspace => {
                let root = workspace_root
                    .or(self.workspace_root.as_deref())
                    .ok_or_else(|| "No workspace folder is open".to_string())?;
                let ws_path = workspace_config_path(root);
                let toml_text = self.render_workspace_override_toml(global_path, &ws_path);
                write_text_atomic(&ws_path, toml_text.as_bytes())
                    .map_err(|err| format!("Failed to save {}: {err}", ws_path.display()))?;
                self.baseline_config = self.working_config.clone();
                self.dirty = false;
                self.error_message = None;
                self.status_message = Some(format!("Saved {}", ws_path.display()));
                Ok(ws_path)
            }
        }
    }

    pub fn trigger_hit(&mut self, target: SettingsHitTarget) -> Result<(), String> {
        match target {
            SettingsHitTarget::ScopeGlobal => {
                self.set_scope(SettingsScope::Global);
                Ok(())
            }
            SettingsHitTarget::ScopeWorkspace => {
                self.set_scope(SettingsScope::Workspace);
                Ok(())
            }
            SettingsHitTarget::SaveButton => self.save().map(|_| ()),
            SettingsHitTarget::ResetVisibleButton => self.reset_visible_to_defaults(),
            SettingsHitTarget::SearchBar => {
                self.cancel_edit();
                Ok(())
            }
            SettingsHitTarget::Category(cat) => {
                self.select_category(cat);
                Ok(())
            }
            SettingsHitTarget::Row(idx) => {
                self.select(idx);
                Ok(())
            }
            SettingsHitTarget::Control(idx) => {
                self.select(idx);
                let Some(desc) = self
                    .filtered_indices
                    .get(idx)
                    .and_then(|&d_idx| self.descriptors.get(d_idx))
                    .cloned()
                else {
                    return Ok(());
                };
                match desc.kind {
                    SettingControlKind::Bool => self.toggle_bool(desc.key).map(|_| ()),
                    SettingControlKind::Enum { .. } => self.step_value(desc.key, 1),
                    SettingControlKind::Int { .. }
                    | SettingControlKind::Float { .. }
                    | SettingControlKind::Text => self.begin_edit(desc.key),
                }
            }
            SettingsHitTarget::Decrement(idx) => {
                self.select(idx);
                if let Some(key) = self
                    .filtered_indices
                    .get(idx)
                    .and_then(|&d_idx| self.descriptors.get(d_idx))
                    .map(|d| d.key)
                {
                    self.step_value(key, -1)
                } else {
                    Ok(())
                }
            }
            SettingsHitTarget::Increment(idx) => {
                self.select(idx);
                if let Some(key) = self
                    .filtered_indices
                    .get(idx)
                    .and_then(|&d_idx| self.descriptors.get(d_idx))
                    .map(|d| d.key)
                {
                    self.step_value(key, 1)
                } else {
                    Ok(())
                }
            }
            SettingsHitTarget::ResetRow(idx) => {
                self.select(idx);
                if let Some(key) = self
                    .filtered_indices
                    .get(idx)
                    .and_then(|&d_idx| self.descriptors.get(d_idx))
                    .map(|d| d.key)
                {
                    self.reset_setting_to_default(key)
                } else {
                    Ok(())
                }
            }
        }
    }

    fn ensure_editable(&mut self, key: &str) -> Result<(), String> {
        if self.is_setting_locked(key) {
            let msg = format!("Trust this workspace before editing restricted setting '{key}'");
            self.error_message = Some(msg.clone());
            return Err(msg);
        }
        Ok(())
    }

    fn refresh_filtered(&mut self) {
        let query = self.search_query.trim();
        let cat_filter = self.selected_category;

        if query.is_empty() {
            self.filtered_indices = self
                .descriptors
                .iter()
                .enumerate()
                .filter(|(_, d)| cat_filter.is_none_or(|c| d.category == c))
                .map(|(idx, _)| idx)
                .collect();
        } else {
            let pattern = Pattern::parse(query, CaseMatching::Smart, Normalization::Smart);
            let mut matcher = Matcher::new(Config::DEFAULT);
            let mut haystack = Vec::new();
            let mut scored: Vec<(usize, u32)> = Vec::new();
            for (idx, desc) in self.descriptors.iter().enumerate() {
                if cat_filter.is_some_and(|c| desc.category != c) {
                    continue;
                }
                let text = format!(
                    "{} {} {} {}",
                    desc.category.label(),
                    desc.key,
                    desc.label,
                    desc.description
                );
                let hay = Utf32Str::new(&text, &mut haystack);
                if let Some(score) = pattern.score(hay, &mut matcher) {
                    scored.push((idx, score));
                }
            }
            scored.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            self.filtered_indices = scored.into_iter().map(|(idx, _)| idx).collect();
        }

        if self.filtered_indices.is_empty() {
            self.selected_index = 0;
            self.scroll_offset = 0;
        } else {
            self.selected_index = self.selected_index.min(self.filtered_indices.len() - 1);
        }
    }

    fn render_workspace_override_toml(&self, global_path: Option<&Path>, ws_path: &Path) -> String {
        let default_cfg = LumenConfig::default();
        let global_cfg = global_path
            .map(|p| load_config_from_path(p).0)
            .unwrap_or_default();

        let (existing_ws_cfg, parsed_ws) = match fs::read_to_string(ws_path) {
            Ok(contents) => {
                let (cfg, warn) = load_config_from_path(ws_path);
                if warn.is_none() {
                    let parsed = parse_existing_workspace_toml(&contents);
                    (Some(cfg), parsed)
                } else {
                    (None, ParsedWorkspaceToml::default())
                }
            }
            Err(_) => (None, ParsedWorkspaceToml::default()),
        };

        let mut by_section: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut descriptor_keys: BTreeSet<&'static str> = BTreeSet::new();

        for desc in &self.descriptors {
            descriptor_keys.insert(desc.key);
            if !self.workspace_trusted && desc.restricted_in_workspace {
                continue;
            }
            let current_disp = read_config_value_display(&self.working_config, desc.key);
            let base_disp = read_config_value_display(&self.baseline_config, desc.key);
            let user_edited = self.workspace_overrides.contains(desc.key);
            let user_reset = self.workspace_removals.contains(desc.key);
            let differs_from_baseline = current_disp != base_disp;
            let in_existing_ws = parsed_ws.present_keys.contains(desc.key)
                || existing_ws_cfg.as_ref().is_some_and(|ws_cfg| {
                    read_config_value_display(ws_cfg, desc.key)
                        != read_config_value_display(&default_cfg, desc.key)
                });

            let source_cfg = if user_edited || (differs_from_baseline && !user_reset) {
                Some(&self.working_config)
            } else if user_reset {
                let global_disp = read_config_value_display(&global_cfg, desc.key);
                if current_disp != global_disp {
                    Some(&self.working_config)
                } else {
                    None
                }
            } else if in_existing_ws {
                Some(existing_ws_cfg.as_ref().unwrap_or(&self.working_config))
            } else {
                None
            };

            let Some(cfg) = source_cfg else {
                continue;
            };
            let Some((section, field)) = desc.key.split_once('.') else {
                continue;
            };
            if let Some(toml_val) = render_toml_value(cfg, desc.key) {
                by_section
                    .entry(section.to_string())
                    .or_default()
                    .push(format!("{field} = {toml_val}"));
            }
        }

        let mut root_extra_lines: Vec<String> = Vec::new();
        for (full_key, section, raw_stmt) in parsed_ws.extra_entries {
            if descriptor_keys.contains(full_key.as_str()) {
                continue;
            }
            if !self.workspace_trusted && is_restricted_workspace_toml_key(&full_key) {
                continue;
            }
            if section.is_empty() {
                if let Some((lhs, rhs)) = split_toml_key_value_outside_quotes(&raw_stmt)
                    && !lhs.contains('"')
                    && !lhs.contains('\'')
                    && let Some((sec, field)) = full_key.rsplit_once('.')
                {
                    by_section
                        .entry(sec.to_string())
                        .or_default()
                        .push(format!("{field} ={}", rhs));
                } else {
                    root_extra_lines.push(raw_stmt);
                }
            } else {
                by_section.entry(section).or_default().push(raw_stmt);
            }
        }

        let mut out = String::from("# Lumen Workspace-Local Configuration\n");
        if root_extra_lines.is_empty() && by_section.is_empty() {
            return out;
        }
        if !root_extra_lines.is_empty() {
            out.push('\n');
            for line in root_extra_lines {
                out.push_str(&line);
                out.push('\n');
            }
        }
        for (section, lines) in by_section {
            out.push('\n');
            out.push_str(&format!("[{section}]\n"));
            for line in lines {
                out.push_str(&line);
                out.push('\n');
            }
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsCategoryItemLayout {
    pub category: Option<SettingsCategory>,
    pub label: &'static str,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub is_selected: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsRowView {
    pub index: usize,
    pub key: &'static str,
    pub category: SettingsCategory,
    pub label: &'static str,
    pub description: &'static str,
    pub value_display: String,
    pub is_modified: bool,
    pub is_locked: bool,
    pub is_selected: bool,
    pub is_editing: bool,
    pub row_rect_px: [f32; 4],
    pub control_rect_px: [f32; 4],
    pub decrement_rect_px: Option<[f32; 4]>,
    pub increment_rect_px: Option<[f32; 4]>,
    pub reset_rect_px: [f32; 4],
    pub label_origin_px: [f32; 2],
    pub description_origin_px: [f32; 2],
    pub control_text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct SettingsPageLayout {
    pub pane_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub title_origin_px: [f32; 2],
    pub scope_global_rect_px: [f32; 4],
    pub scope_workspace_rect_px: [f32; 4],
    pub save_button_rect_px: [f32; 4],
    pub reset_visible_rect_px: [f32; 4],
    pub search_border_rect_px: [f32; 4],
    pub search_rect_px: [f32; 4],
    pub search_text_origin_px: [f32; 2],
    pub category_rail_rect_px: [f32; 4],
    pub category_items: Vec<SettingsCategoryItemLayout>,
    pub list_rect_px: [f32; 4],
    pub list_bounds_px: [i32; 4],
    pub status_origin_px: [f32; 2],
    pub row_height_px: f32,
    pub max_visible_rows: usize,
    pub scroll_offset: usize,
    pub rows: Vec<SettingsRowView>,
}

impl SettingsPageLayout {
    pub fn compute(
        state: &SettingsPageState,
        pane_rect_px: [f32; 4],
        scale_factor: f32,
    ) -> Option<Self> {
        let [px, py, pw, ph] = pane_rect_px;
        if !px.is_finite()
            || !py.is_finite()
            || !pw.is_finite()
            || !ph.is_finite()
            || pw <= 0.0
            || ph <= 0.0
        {
            return None;
        }

        let scale = sanitize_scale(scale_factor);
        let pad = (PAD_LOGICAL * scale).round();
        let header_h = (HEADER_H_LOGICAL * scale).round();
        let search_h = (SEARCH_BAR_H_LOGICAL * scale).round();
        let footer_h = (FOOTER_H_LOGICAL * scale).round();
        let btn_h = (BTN_H_LOGICAL * scale).round();
        let row_h = (ROW_H_LOGICAL * scale).round().max(1.0);
        let rail_w = (CATEGORY_RAIL_W_LOGICAL * scale)
            .round()
            .min((pw * 0.35).max(80.0 * scale));
        let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;

        let header_rect_px = [px, py, pw, header_h];
        let title_origin_px = [
            px + pad,
            py + ((header_h - LINE_HEIGHT_LOGICAL * scale) * 0.5),
        ];

        let btn_y = py + ((header_h - btn_h) * 0.5).max(0.0);
        let save_w = (68.0 * scale).round();
        let reset_w = (76.0 * scale).round();
        let scope_w = (88.0 * scale).round();
        let gap = (6.0 * scale).round();

        let save_button_rect_px = [(px + pw - pad - save_w).max(px), btn_y, save_w, btn_h];
        let reset_visible_rect_px = [
            (save_button_rect_px[0] - gap - reset_w).max(px),
            btn_y,
            reset_w,
            btn_h,
        ];
        let scope_workspace_rect_px = [
            (reset_visible_rect_px[0] - gap - scope_w).max(px),
            btn_y,
            scope_w,
            btn_h,
        ];
        let scope_global_rect_px = [
            (scope_workspace_rect_px[0] - gap - scope_w).max(px),
            btn_y,
            scope_w,
            btn_h,
        ];

        let search_y = py + header_h + (4.0 * scale).round();
        let search_border_rect_px = [px + pad, search_y, (pw - 2.0 * pad).max(1.0), search_h];
        let inset = 1.0_f32.max(scale.round().min(2.0));
        let search_rect_px = [
            search_border_rect_px[0] + inset,
            search_border_rect_px[1] + inset,
            (search_border_rect_px[2] - 2.0 * inset).max(1.0),
            (search_border_rect_px[3] - 2.0 * inset).max(1.0),
        ];
        let search_text_origin_px = [
            search_rect_px[0] + (8.0 * scale).round(),
            search_y + ((search_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
        ];

        let body_y = search_y + search_h + (8.0 * scale).round();
        let body_h = (py + ph - footer_h - body_y).max(0.0);

        let category_rail_rect_px = [px + pad, body_y, rail_w, body_h];
        let cat_item_h = (28.0 * scale).round();
        let mut category_items = Vec::with_capacity(SettingsCategory::ALL.len() + 1);
        let all_entries: Vec<(Option<SettingsCategory>, &'static str)> =
            std::iter::once((None, "All"))
                .chain(SettingsCategory::ALL.iter().map(|&c| (Some(c), c.label())))
                .collect();
        for (idx, (cat, label)) in all_entries.into_iter().enumerate() {
            let cy = body_y + idx as f32 * cat_item_h;
            let rect_px = [px + pad, cy, rail_w, cat_item_h];
            let text_origin_px = [
                rect_px[0] + (8.0 * scale).round(),
                cy + ((cat_item_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
            ];
            category_items.push(SettingsCategoryItemLayout {
                category: cat,
                label,
                rect_px,
                text_origin_px,
                is_selected: state.selected_category == cat,
            });
        }

        let list_x = px + pad + rail_w + pad;
        let list_w = (px + pw - pad - list_x).max(1.0);
        let list_rect_px = [list_x, body_y, list_w, body_h];
        let list_bounds_px = [
            list_x.round() as i32,
            body_y.round() as i32,
            (list_x + list_w).round() as i32,
            (body_y + body_h).round() as i32,
        ];

        let max_visible_rows = (body_h / row_h).floor().max(0.0) as usize;
        let visible_descs = state.visible_descriptors();
        let count = visible_descs.len();
        let (scroll_offset, end_idx) = if max_visible_rows == 0 || count == 0 {
            (0, 0)
        } else {
            let max_scroll = count.saturating_sub(max_visible_rows);
            let start = state.scroll_offset.min(max_scroll);
            let end = (start + max_visible_rows).min(count);
            (start, end)
        };

        let reset_btn_w = (46.0 * scale).round();
        let step_btn_w = (22.0 * scale).round();
        let control_w = (150.0 * scale).round().min((list_w * 0.42).max(60.0));
        let mut rows = Vec::with_capacity(end_idx.saturating_sub(scroll_offset));

        for (vis_idx, desc) in visible_descs[scroll_offset..end_idx].iter().enumerate() {
            let index = scroll_offset + vis_idx;
            let ry = body_y + vis_idx as f32 * row_h;
            let row_rect_px = [list_x, ry, list_w, row_h];

            let reset_rect_px = [
                (list_x + list_w - reset_btn_w).max(list_x),
                ry + ((row_h - btn_h) * 0.5).max(0.0),
                reset_btn_w,
                btn_h,
            ];

            let has_stepper = matches!(
                desc.kind,
                SettingControlKind::Int { .. }
                    | SettingControlKind::Float { .. }
                    | SettingControlKind::Enum { .. }
            );
            let (decrement_rect_px, increment_rect_px, control_right_edge) = if has_stepper {
                let inc_x = (reset_rect_px[0] - gap - step_btn_w).max(list_x);
                let dec_x = (inc_x - 2.0 * scale - step_btn_w).max(list_x);
                let ctrl_y = ry + ((row_h - btn_h) * 0.5).max(0.0);
                (
                    Some([dec_x, ctrl_y, step_btn_w, btn_h]),
                    Some([inc_x, ctrl_y, step_btn_w, btn_h]),
                    (dec_x - 4.0 * scale).max(list_x),
                )
            } else {
                (None, None, (reset_rect_px[0] - gap).max(list_x))
            };

            let ctrl_x = (control_right_edge - control_w).max(list_x);
            let ctrl_y = ry + ((row_h - btn_h) * 0.5).max(0.0);
            let control_rect_px = [
                ctrl_x,
                ctrl_y,
                (control_right_edge - ctrl_x).max(20.0),
                btn_h,
            ];

            let is_editing = state.editing_key.as_deref() == Some(desc.key);
            let value_display = if is_editing {
                state.editing_buffer.clone()
            } else {
                state.value_display(desc.key)
            };

            let label_origin_px = [list_x + (6.0 * scale).round(), ry + (4.0 * scale).round()];
            let description_origin_px = [
                list_x + (6.0 * scale).round(),
                ry + (4.0 * scale).round() + (18.0 * scale).round(),
            ];
            let control_text_origin_px = [
                control_rect_px[0] + (6.0 * scale).round(),
                ctrl_y + ((btn_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
            ];
            let _ = cell_w;

            rows.push(SettingsRowView {
                index,
                key: desc.key,
                category: desc.category,
                label: desc.label,
                description: desc.description,
                value_display,
                is_modified: state.is_modified_from_default(desc.key),
                is_locked: state.is_setting_locked(desc.key),
                is_selected: index == state.selected_index,
                is_editing,
                row_rect_px,
                control_rect_px,
                decrement_rect_px,
                increment_rect_px,
                reset_rect_px,
                label_origin_px,
                description_origin_px,
                control_text_origin_px,
                bounds_px: [
                    list_x.round() as i32,
                    ry.round() as i32,
                    (list_x + list_w).round() as i32,
                    (ry + row_h).round() as i32,
                ],
            });
        }

        let status_origin_px = [
            px + pad,
            (py + ph - footer_h + (2.0 * scale).round()).max(py),
        ];

        Some(Self {
            pane_rect_px,
            header_rect_px,
            title_origin_px,
            scope_global_rect_px,
            scope_workspace_rect_px,
            save_button_rect_px,
            reset_visible_rect_px,
            search_border_rect_px,
            search_rect_px,
            search_text_origin_px,
            category_rail_rect_px,
            category_items,
            list_rect_px,
            list_bounds_px,
            status_origin_px,
            row_height_px: row_h,
            max_visible_rows,
            scroll_offset,
            rows,
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<SettingsHitTarget> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        if rect_contains(self.scope_global_rect_px, x_px, y_px) {
            return Some(SettingsHitTarget::ScopeGlobal);
        }
        if rect_contains(self.scope_workspace_rect_px, x_px, y_px) {
            return Some(SettingsHitTarget::ScopeWorkspace);
        }
        if rect_contains(self.save_button_rect_px, x_px, y_px) {
            return Some(SettingsHitTarget::SaveButton);
        }
        if rect_contains(self.reset_visible_rect_px, x_px, y_px) {
            return Some(SettingsHitTarget::ResetVisibleButton);
        }
        if rect_contains(self.search_border_rect_px, x_px, y_px) {
            return Some(SettingsHitTarget::SearchBar);
        }
        for cat in &self.category_items {
            if rect_contains(cat.rect_px, x_px, y_px) {
                return Some(SettingsHitTarget::Category(cat.category));
            }
        }
        for row in &self.rows {
            if rect_contains(row.reset_rect_px, x_px, y_px) {
                return Some(SettingsHitTarget::ResetRow(row.index));
            }
            if let Some(dec) = row.decrement_rect_px
                && rect_contains(dec, x_px, y_px)
            {
                return Some(SettingsHitTarget::Decrement(row.index));
            }
            if let Some(inc) = row.increment_rect_px
                && rect_contains(inc, x_px, y_px)
            {
                return Some(SettingsHitTarget::Increment(row.index));
            }
            if rect_contains(row.control_rect_px, x_px, y_px) {
                return Some(SettingsHitTarget::Control(row.index));
            }
            if rect_contains(row.row_rect_px, x_px, y_px) {
                return Some(SettingsHitTarget::Row(row.index));
            }
        }
        None
    }
}

fn build_descriptors() -> Vec<SettingDescriptor> {
    let theme_ids: Vec<&'static str> = list_theme_presets().iter().map(|p| p.id).collect();
    vec![
        // Editor
        desc_float(
            "editor.font_size",
            SettingsCategory::Editor,
            "Font Size",
            "Editor font size in logical px (8..48)",
            8.0,
            48.0,
            1.0,
            false,
        ),
        desc_float(
            "editor.line_height",
            SettingsCategory::Editor,
            "Line Height",
            "Editor line height in logical px (10..72)",
            10.0,
            72.0,
            1.0,
            false,
        ),
        desc_int(
            "editor.tab_size",
            SettingsCategory::Editor,
            "Tab Size",
            "Number of spaces per tab stop (1..16)",
            1,
            16,
            1,
            false,
        ),
        desc_bool(
            "editor.insert_spaces",
            SettingsCategory::Editor,
            "Insert Spaces",
            "Insert spaces when pressing Tab",
            false,
        ),
        desc_bool(
            "editor.show_line_numbers",
            SettingsCategory::Editor,
            "Show Line Numbers",
            "Render line numbers in the editor gutter",
            false,
        ),
        desc_bool(
            "editor.word_wrap",
            SettingsCategory::Editor,
            "Word Wrap",
            "Wrap long lines inside the viewport",
            false,
        ),
        desc_bool(
            "editor.format_on_save",
            SettingsCategory::Editor,
            "Format On Save",
            "Format document via LSP when saving",
            false,
        ),
        desc_int(
            "editor.format_timeout_ms",
            SettingsCategory::Editor,
            "Format Timeout (ms)",
            "Maximum wait time for format on save",
            0,
            60_000,
            100,
            false,
        ),
        desc_bool(
            "editor.auto_pairs",
            SettingsCategory::Editor,
            "Auto Pairs",
            "Automatically close brackets and quotes",
            false,
        ),
        desc_bool(
            "editor.auto_indent",
            SettingsCategory::Editor,
            "Auto Indent",
            "Preserve and adjust indentation on Enter",
            false,
        ),
        desc_bool(
            "editor.indent_guides",
            SettingsCategory::Editor,
            "Indent Guides",
            "Render vertical indentation guide lines",
            false,
        ),
        desc_enum(
            "editor.render_whitespace",
            SettingsCategory::Editor,
            "Render Whitespace",
            "When to show whitespace markers",
            vec!["none", "selection", "all"],
            false,
        ),
        desc_bool(
            "editor.trim_trailing_whitespace_on_save",
            SettingsCategory::Editor,
            "Trim Trailing Whitespace",
            "Strip trailing whitespace on save",
            false,
        ),
        desc_bool(
            "editor.insert_final_newline",
            SettingsCategory::Editor,
            "Insert Final Newline",
            "Ensure files end with a trailing newline on save",
            false,
        ),
        desc_text(
            "editor.rulers",
            SettingsCategory::Editor,
            "Column Rulers",
            "Comma-separated ruler columns (e.g. 80, 120)",
            false,
        ),
        desc_enum(
            "editor.default_line_ending",
            SettingsCategory::Editor,
            "Default Line Ending",
            "Line ending used for new files",
            vec!["auto", "lf", "crlf"],
            false,
        ),
        desc_bool(
            "editor.watch_external_changes",
            SettingsCategory::Editor,
            "Watch External Changes",
            "Poll open files and workspace for disk changes",
            false,
        ),
        // UI
        desc_bool(
            "ui.sidebar_visible",
            SettingsCategory::Ui,
            "Sidebar Visible",
            "Show the workspace sidebar on startup",
            false,
        ),
        desc_float(
            "ui.sidebar_width",
            SettingsCategory::Ui,
            "Sidebar Width",
            "Sidebar width in logical px (160..480)",
            160.0,
            480.0,
            10.0,
            false,
        ),
        desc_bool(
            "ui.show_status_bar",
            SettingsCategory::Ui,
            "Show Status Bar",
            "Render the bottom status bar",
            false,
        ),
        desc_bool(
            "ui.breadcrumbs",
            SettingsCategory::Ui,
            "Breadcrumbs",
            "Show path and symbol breadcrumbs above the editor",
            false,
        ),
        desc_bool(
            "ui.sticky_scroll",
            SettingsCategory::Ui,
            "Sticky Scroll",
            "Pin enclosing scopes at the top of the editor",
            false,
        ),
        desc_int(
            "ui.sticky_scroll_max_lines",
            SettingsCategory::Ui,
            "Sticky Scroll Max Lines",
            "Maximum sticky scroll header lines (1..10)",
            1,
            10,
            1,
            false,
        ),
        desc_bool(
            "ui.file_icons",
            SettingsCategory::Ui,
            "File Icons",
            "Show file type badges in the sidebar file tree",
            false,
        ),
        desc_bool(
            "ui.show_dotfiles",
            SettingsCategory::Ui,
            "Show Dotfiles",
            "Display hidden dotfiles in the file tree",
            false,
        ),
        desc_enum(
            "ui.gitignore_mode",
            SettingsCategory::Ui,
            "Gitignore Mode",
            "How .gitignore entries appear in the file tree",
            vec!["hide", "dim", "show"],
            false,
        ),
        // LSP
        desc_bool(
            "lsp.auto_start",
            SettingsCategory::Lsp,
            "LSP Auto Start",
            "Automatically start language servers for workspaces",
            true,
        ),
        desc_text(
            "lsp.rust_analyzer_path",
            SettingsCategory::Lsp,
            "rust-analyzer Path",
            "Executable path for rust-analyzer",
            true,
        ),
        desc_bool(
            "lsp.auto_complete",
            SettingsCategory::Lsp,
            "Auto Complete",
            "Trigger completions automatically while typing",
            false,
        ),
        desc_bool(
            "lsp.hover_on_mouse",
            SettingsCategory::Lsp,
            "Hover On Mouse",
            "Show LSP hover tooltips when dwelling over symbols",
            false,
        ),
        desc_int(
            "lsp.hover_delay_ms",
            SettingsCategory::Lsp,
            "Hover Delay (ms)",
            "Mouse dwell delay before requesting hover",
            0,
            10_000,
            50,
            false,
        ),
        desc_int(
            "lsp.max_completion_items",
            SettingsCategory::Lsp,
            "Max Completion Items",
            "Maximum completion suggestions displayed",
            1,
            2_000,
            10,
            false,
        ),
        desc_bool(
            "lsp.inlay_hints",
            SettingsCategory::Lsp,
            "Inlay Hints",
            "Render inline type and parameter inlay hints",
            false,
        ),
        desc_bool(
            "lsp.semantic_tokens",
            SettingsCategory::Lsp,
            "Semantic Tokens",
            "Enable LSP semantic token highlighting",
            false,
        ),
        desc_bool(
            "lsp.document_highlight",
            SettingsCategory::Lsp,
            "Document Highlight",
            "Highlight matching symbol occurrences under cursor",
            false,
        ),
        desc_bool(
            "lsp.signature_help",
            SettingsCategory::Lsp,
            "Signature Help",
            "Show function parameter hints while typing arguments",
            false,
        ),
        // Git
        desc_bool(
            "git.diff_markers",
            SettingsCategory::Git,
            "Git Diff Markers",
            "Show added/modified/deleted gutter markers",
            false,
        ),
        desc_bool(
            "git.blame_inline",
            SettingsCategory::Git,
            "Inline Git Blame",
            "Show inline blame annotation for the active line",
            false,
        ),
        // Terminal
        desc_text(
            "terminal.shell",
            SettingsCategory::Terminal,
            "Terminal Shell",
            "Custom shell executable path (empty = auto)",
            true,
        ),
        desc_float(
            "terminal.height",
            SettingsCategory::Terminal,
            "Terminal Height",
            "Default terminal drawer height in px (100..800)",
            100.0,
            800.0,
            10.0,
            false,
        ),
        desc_int(
            "terminal.scrollback_lines",
            SettingsCategory::Terminal,
            "Scrollback Lines",
            "Terminal scrollback history capacity (100..50000)",
            100,
            50_000,
            100,
            false,
        ),
        desc_float(
            "terminal.font_size",
            SettingsCategory::Terminal,
            "Terminal Font Size",
            "Terminal font size in logical px (8..48)",
            8.0,
            48.0,
            1.0,
            false,
        ),
        desc_float(
            "terminal.line_height",
            SettingsCategory::Terminal,
            "Terminal Line Height",
            "Terminal line height in logical px (10..72)",
            10.0,
            72.0,
            1.0,
            false,
        ),
        desc_bool(
            "terminal.auto_start",
            SettingsCategory::Terminal,
            "Terminal Auto Start",
            "Open integrated terminal automatically on launch",
            true,
        ),
        // Session
        desc_bool(
            "session.restore_on_startup",
            SettingsCategory::Session,
            "Restore On Startup",
            "Restore open tabs and layout on startup",
            false,
        ),
        desc_bool(
            "session.save_on_exit",
            SettingsCategory::Session,
            "Save On Exit",
            "Persist workspace session state on exit",
            false,
        ),
        // Theme
        desc_enum(
            "theme.preset",
            SettingsCategory::Theme,
            "Theme Preset",
            "Built-in color theme preset",
            theme_ids,
            false,
        ),
        desc_text(
            "theme.canvas_bg",
            SettingsCategory::Theme,
            "Canvas Background",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
        desc_text(
            "theme.surface",
            SettingsCategory::Theme,
            "Surface Color",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
        desc_text(
            "theme.border",
            SettingsCategory::Theme,
            "Border Color",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
        desc_text(
            "theme.text_primary",
            SettingsCategory::Theme,
            "Primary Text",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
        desc_text(
            "theme.text_muted",
            SettingsCategory::Theme,
            "Muted Text",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
        desc_text(
            "theme.accent",
            SettingsCategory::Theme,
            "Accent Color",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
        desc_text(
            "theme.accent_soft",
            SettingsCategory::Theme,
            "Soft Accent Color",
            "Optional #RRGGBB override (empty = preset default)",
            false,
        ),
    ]
}

fn desc_bool(
    key: &'static str,
    category: SettingsCategory,
    label: &'static str,
    description: &'static str,
    restricted_in_workspace: bool,
) -> SettingDescriptor {
    SettingDescriptor {
        key,
        category,
        label,
        description,
        kind: SettingControlKind::Bool,
        restricted_in_workspace,
    }
}

#[allow(clippy::too_many_arguments)]
fn desc_int(
    key: &'static str,
    category: SettingsCategory,
    label: &'static str,
    description: &'static str,
    min: i64,
    max: i64,
    step: i64,
    restricted_in_workspace: bool,
) -> SettingDescriptor {
    SettingDescriptor {
        key,
        category,
        label,
        description,
        kind: SettingControlKind::Int { min, max, step },
        restricted_in_workspace,
    }
}

#[allow(clippy::too_many_arguments)]
fn desc_float(
    key: &'static str,
    category: SettingsCategory,
    label: &'static str,
    description: &'static str,
    min: f32,
    max: f32,
    step: f32,
    restricted_in_workspace: bool,
) -> SettingDescriptor {
    SettingDescriptor {
        key,
        category,
        label,
        description,
        kind: SettingControlKind::Float { min, max, step },
        restricted_in_workspace,
    }
}

fn desc_enum(
    key: &'static str,
    category: SettingsCategory,
    label: &'static str,
    description: &'static str,
    options: Vec<&'static str>,
    restricted_in_workspace: bool,
) -> SettingDescriptor {
    SettingDescriptor {
        key,
        category,
        label,
        description,
        kind: SettingControlKind::Enum { options },
        restricted_in_workspace,
    }
}

fn desc_text(
    key: &'static str,
    category: SettingsCategory,
    label: &'static str,
    description: &'static str,
    restricted_in_workspace: bool,
) -> SettingDescriptor {
    SettingDescriptor {
        key,
        category,
        label,
        description,
        kind: SettingControlKind::Text,
        restricted_in_workspace,
    }
}

fn read_config_value_display(cfg: &LumenConfig, key: &str) -> Option<String> {
    let val = match key {
        "editor.font_size" => format_clean_float(cfg.editor.font_size),
        "editor.line_height" => format_clean_float(cfg.editor.line_height),
        "editor.tab_size" => cfg.editor.tab_size.to_string(),
        "editor.insert_spaces" => cfg.editor.insert_spaces.to_string(),
        "editor.show_line_numbers" => cfg.editor.show_line_numbers.to_string(),
        "editor.word_wrap" => cfg.editor.word_wrap.to_string(),
        "editor.format_on_save" => cfg.editor.format_on_save.to_string(),
        "editor.format_timeout_ms" => cfg.editor.format_timeout_ms.to_string(),
        "editor.auto_pairs" => cfg.editor.auto_pairs.to_string(),
        "editor.auto_indent" => cfg.editor.auto_indent.to_string(),
        "editor.indent_guides" => cfg.editor.indent_guides.to_string(),
        "editor.render_whitespace" => match cfg.editor.render_whitespace {
            lumen_core::WhitespaceRenderMode::None => "none".to_string(),
            lumen_core::WhitespaceRenderMode::Selection => "selection".to_string(),
            lumen_core::WhitespaceRenderMode::All => "all".to_string(),
        },
        "editor.trim_trailing_whitespace_on_save" => {
            cfg.editor.trim_trailing_whitespace_on_save.to_string()
        }
        "editor.insert_final_newline" => cfg.editor.insert_final_newline.to_string(),
        "editor.rulers" => cfg
            .editor
            .rulers
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", "),
        "editor.default_line_ending" => cfg.editor.default_line_ending.clone(),
        "editor.watch_external_changes" => cfg.editor.watch_external_changes.to_string(),

        "ui.sidebar_visible" => cfg.ui.sidebar_visible.to_string(),
        "ui.sidebar_width" => format_clean_float(cfg.ui.sidebar_width),
        "ui.show_status_bar" => cfg.ui.show_status_bar.to_string(),
        "ui.breadcrumbs" => cfg.ui.breadcrumbs.to_string(),
        "ui.sticky_scroll" => cfg.ui.sticky_scroll.to_string(),
        "ui.sticky_scroll_max_lines" => cfg.ui.sticky_scroll_max_lines.to_string(),
        "ui.file_icons" => cfg.ui.file_icons.to_string(),
        "ui.show_dotfiles" => cfg.ui.show_dotfiles.to_string(),
        "ui.gitignore_mode" => cfg.ui.gitignore_mode.clone(),

        "lsp.auto_start" => cfg.lsp.auto_start.to_string(),
        "lsp.rust_analyzer_path" => cfg.lsp.rust_analyzer_path.clone(),
        "lsp.auto_complete" => cfg.lsp.auto_complete.to_string(),
        "lsp.hover_on_mouse" => cfg.lsp.hover_on_mouse.to_string(),
        "lsp.hover_delay_ms" => cfg.lsp.hover_delay_ms.to_string(),
        "lsp.max_completion_items" => cfg.lsp.max_completion_items.to_string(),
        "lsp.inlay_hints" => cfg.lsp.inlay_hints.to_string(),
        "lsp.semantic_tokens" => cfg.lsp.semantic_tokens.to_string(),
        "lsp.document_highlight" => cfg.lsp.document_highlight.to_string(),
        "lsp.signature_help" => cfg.lsp.signature_help.to_string(),

        "git.diff_markers" => cfg.git.diff_markers.to_string(),
        "git.blame_inline" => cfg.git.blame_inline.to_string(),

        "terminal.shell" => cfg.terminal.shell.clone(),
        "terminal.height" => format_clean_float(cfg.terminal.height),
        "terminal.scrollback_lines" => cfg.terminal.scrollback_lines.to_string(),
        "terminal.font_size" => format_clean_float(cfg.terminal.font_size),
        "terminal.line_height" => format_clean_float(cfg.terminal.line_height),
        "terminal.auto_start" => cfg.terminal.auto_start.to_string(),

        "session.restore_on_startup" => cfg.session.restore_on_startup.to_string(),
        "session.save_on_exit" => cfg.session.save_on_exit.to_string(),

        "theme.preset" => cfg.theme.preset.clone(),
        "theme.canvas_bg" => cfg.theme.canvas_bg.clone().unwrap_or_default(),
        "theme.surface" => cfg.theme.surface.clone().unwrap_or_default(),
        "theme.border" => cfg.theme.border.clone().unwrap_or_default(),
        "theme.text_primary" => cfg.theme.text_primary.clone().unwrap_or_default(),
        "theme.text_muted" => cfg.theme.text_muted.clone().unwrap_or_default(),
        "theme.accent" => cfg.theme.accent.clone().unwrap_or_default(),
        "theme.accent_soft" => cfg.theme.accent_soft.clone().unwrap_or_default(),

        _ => return None,
    };
    Some(val)
}

fn apply_config_value_from_str(cfg: &mut LumenConfig, key: &str, raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    match key {
        "editor.font_size" => {
            cfg.editor.font_size = parse_f32(key, trimmed)?;
        }
        "editor.line_height" => {
            cfg.editor.line_height = parse_f32(key, trimmed)?;
        }
        "editor.tab_size" => {
            cfg.editor.tab_size = parse_usize(key, trimmed)?;
        }
        "editor.insert_spaces" => {
            cfg.editor.insert_spaces = parse_bool(key, trimmed)?;
        }
        "editor.show_line_numbers" => {
            cfg.editor.show_line_numbers = parse_bool(key, trimmed)?;
        }
        "editor.word_wrap" => {
            cfg.editor.word_wrap = parse_bool(key, trimmed)?;
        }
        "editor.format_on_save" => {
            cfg.editor.format_on_save = parse_bool(key, trimmed)?;
        }
        "editor.format_timeout_ms" => {
            cfg.editor.format_timeout_ms = parse_u64(key, trimmed)?;
        }
        "editor.auto_pairs" => {
            cfg.editor.auto_pairs = parse_bool(key, trimmed)?;
        }
        "editor.auto_indent" => {
            cfg.editor.auto_indent = parse_bool(key, trimmed)?;
        }
        "editor.indent_guides" => {
            cfg.editor.indent_guides = parse_bool(key, trimmed)?;
        }
        "editor.render_whitespace" => {
            cfg.editor.render_whitespace = match trimmed.to_ascii_lowercase().as_str() {
                "none" => lumen_core::WhitespaceRenderMode::None,
                "selection" => lumen_core::WhitespaceRenderMode::Selection,
                "all" => lumen_core::WhitespaceRenderMode::All,
                _ => {
                    return Err(format!(
                        "Invalid render_whitespace '{trimmed}' (expected none, selection, all)"
                    ));
                }
            };
        }
        "editor.trim_trailing_whitespace_on_save" => {
            cfg.editor.trim_trailing_whitespace_on_save = parse_bool(key, trimmed)?;
        }
        "editor.insert_final_newline" => {
            cfg.editor.insert_final_newline = parse_bool(key, trimmed)?;
        }
        "editor.rulers" => {
            if trimmed.is_empty() {
                cfg.editor.rulers.clear();
            } else {
                let mut cols = Vec::new();
                for part in trimmed.split(',') {
                    let p = part.trim();
                    if p.is_empty() {
                        continue;
                    }
                    let col: usize = p
                        .parse()
                        .map_err(|_| format!("Invalid ruler column '{p}' in '{key}'"))?;
                    cols.push(col);
                }
                cfg.editor.rulers = cols;
            }
        }
        "editor.default_line_ending" => {
            let lower = trimmed.to_ascii_lowercase();
            if !matches!(lower.as_str(), "auto" | "lf" | "crlf") {
                return Err(format!(
                    "Invalid line ending '{trimmed}' (expected auto, lf, crlf)"
                ));
            }
            cfg.editor.default_line_ending = lower;
        }
        "editor.watch_external_changes" => {
            cfg.editor.watch_external_changes = parse_bool(key, trimmed)?;
        }

        "ui.sidebar_visible" => cfg.ui.sidebar_visible = parse_bool(key, trimmed)?,
        "ui.sidebar_width" => cfg.ui.sidebar_width = parse_f32(key, trimmed)?,
        "ui.show_status_bar" => cfg.ui.show_status_bar = parse_bool(key, trimmed)?,
        "ui.breadcrumbs" => cfg.ui.breadcrumbs = parse_bool(key, trimmed)?,
        "ui.sticky_scroll" => cfg.ui.sticky_scroll = parse_bool(key, trimmed)?,
        "ui.sticky_scroll_max_lines" => {
            cfg.ui.sticky_scroll_max_lines = parse_usize(key, trimmed)?;
        }
        "ui.file_icons" => cfg.ui.file_icons = parse_bool(key, trimmed)?,
        "ui.show_dotfiles" => cfg.ui.show_dotfiles = parse_bool(key, trimmed)?,
        "ui.gitignore_mode" => {
            let lower = trimmed.to_ascii_lowercase();
            if !matches!(lower.as_str(), "hide" | "dim" | "show") {
                return Err(format!(
                    "Invalid gitignore_mode '{trimmed}' (expected hide, dim, show)"
                ));
            }
            cfg.ui.gitignore_mode = lower;
        }

        "lsp.auto_start" => cfg.lsp.auto_start = parse_bool(key, trimmed)?,
        "lsp.rust_analyzer_path" => {
            if trimmed.is_empty() {
                return Err("rust_analyzer_path cannot be empty".to_string());
            }
            cfg.lsp.rust_analyzer_path = trimmed.to_string();
        }
        "lsp.auto_complete" => cfg.lsp.auto_complete = parse_bool(key, trimmed)?,
        "lsp.hover_on_mouse" => cfg.lsp.hover_on_mouse = parse_bool(key, trimmed)?,
        "lsp.hover_delay_ms" => cfg.lsp.hover_delay_ms = parse_u64(key, trimmed)?,
        "lsp.max_completion_items" => {
            cfg.lsp.max_completion_items = parse_usize(key, trimmed)?;
        }
        "lsp.inlay_hints" => cfg.lsp.inlay_hints = parse_bool(key, trimmed)?,
        "lsp.semantic_tokens" => cfg.lsp.semantic_tokens = parse_bool(key, trimmed)?,
        "lsp.document_highlight" => cfg.lsp.document_highlight = parse_bool(key, trimmed)?,
        "lsp.signature_help" => cfg.lsp.signature_help = parse_bool(key, trimmed)?,

        "git.diff_markers" => cfg.git.diff_markers = parse_bool(key, trimmed)?,
        "git.blame_inline" => cfg.git.blame_inline = parse_bool(key, trimmed)?,

        "terminal.shell" => cfg.terminal.shell = trimmed.to_string(),
        "terminal.height" => cfg.terminal.height = parse_f32(key, trimmed)?,
        "terminal.scrollback_lines" => {
            cfg.terminal.scrollback_lines = parse_usize(key, trimmed)?;
        }
        "terminal.font_size" => cfg.terminal.font_size = parse_f32(key, trimmed)?,
        "terminal.line_height" => cfg.terminal.line_height = parse_f32(key, trimmed)?,
        "terminal.auto_start" => cfg.terminal.auto_start = parse_bool(key, trimmed)?,

        "session.restore_on_startup" => {
            cfg.session.restore_on_startup = parse_bool(key, trimmed)?;
        }
        "session.save_on_exit" => cfg.session.save_on_exit = parse_bool(key, trimmed)?,

        "theme.preset" => {
            if !list_theme_presets().iter().any(|p| p.id == trimmed) {
                return Err(format!("Unknown theme preset '{trimmed}'"));
            }
            cfg.theme.preset = trimmed.to_string();
        }
        "theme.canvas_bg" => cfg.theme.canvas_bg = parse_optional_hex(key, trimmed)?,
        "theme.surface" => cfg.theme.surface = parse_optional_hex(key, trimmed)?,
        "theme.border" => cfg.theme.border = parse_optional_hex(key, trimmed)?,
        "theme.text_primary" => cfg.theme.text_primary = parse_optional_hex(key, trimmed)?,
        "theme.text_muted" => cfg.theme.text_muted = parse_optional_hex(key, trimmed)?,
        "theme.accent" => cfg.theme.accent = parse_optional_hex(key, trimmed)?,
        "theme.accent_soft" => cfg.theme.accent_soft = parse_optional_hex(key, trimmed)?,

        _ => return Err(format!("Unknown setting '{key}'")),
    }
    Ok(())
}

fn render_toml_value(cfg: &LumenConfig, key: &str) -> Option<String> {
    match key {
        "editor.font_size" => Some(format_toml_float(cfg.editor.font_size)),
        "editor.line_height" => Some(format_toml_float(cfg.editor.line_height)),
        "editor.tab_size" => Some(cfg.editor.tab_size.to_string()),
        "editor.insert_spaces" => Some(cfg.editor.insert_spaces.to_string()),
        "editor.show_line_numbers" => Some(cfg.editor.show_line_numbers.to_string()),
        "editor.word_wrap" => Some(cfg.editor.word_wrap.to_string()),
        "editor.format_on_save" => Some(cfg.editor.format_on_save.to_string()),
        "editor.format_timeout_ms" => Some(cfg.editor.format_timeout_ms.to_string()),
        "editor.auto_pairs" => Some(cfg.editor.auto_pairs.to_string()),
        "editor.auto_indent" => Some(cfg.editor.auto_indent.to_string()),
        "editor.indent_guides" => Some(cfg.editor.indent_guides.to_string()),
        "editor.render_whitespace" => {
            let s = match cfg.editor.render_whitespace {
                lumen_core::WhitespaceRenderMode::None => "none",
                lumen_core::WhitespaceRenderMode::Selection => "selection",
                lumen_core::WhitespaceRenderMode::All => "all",
            };
            Some(format_toml_str(s))
        }
        "editor.trim_trailing_whitespace_on_save" => {
            Some(cfg.editor.trim_trailing_whitespace_on_save.to_string())
        }
        "editor.insert_final_newline" => Some(cfg.editor.insert_final_newline.to_string()),
        "editor.rulers" => {
            let inner = cfg
                .editor
                .rulers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ");
            Some(format!("[{inner}]"))
        }
        "editor.default_line_ending" => Some(format_toml_str(&cfg.editor.default_line_ending)),
        "editor.watch_external_changes" => Some(cfg.editor.watch_external_changes.to_string()),

        "ui.sidebar_visible" => Some(cfg.ui.sidebar_visible.to_string()),
        "ui.sidebar_width" => Some(format_toml_float(cfg.ui.sidebar_width)),
        "ui.show_status_bar" => Some(cfg.ui.show_status_bar.to_string()),
        "ui.breadcrumbs" => Some(cfg.ui.breadcrumbs.to_string()),
        "ui.sticky_scroll" => Some(cfg.ui.sticky_scroll.to_string()),
        "ui.sticky_scroll_max_lines" => Some(cfg.ui.sticky_scroll_max_lines.to_string()),
        "ui.file_icons" => Some(cfg.ui.file_icons.to_string()),
        "ui.show_dotfiles" => Some(cfg.ui.show_dotfiles.to_string()),
        "ui.gitignore_mode" => Some(format_toml_str(&cfg.ui.gitignore_mode)),

        "lsp.auto_start" => Some(cfg.lsp.auto_start.to_string()),
        "lsp.rust_analyzer_path" => Some(format_toml_str(&cfg.lsp.rust_analyzer_path)),
        "lsp.auto_complete" => Some(cfg.lsp.auto_complete.to_string()),
        "lsp.hover_on_mouse" => Some(cfg.lsp.hover_on_mouse.to_string()),
        "lsp.hover_delay_ms" => Some(cfg.lsp.hover_delay_ms.to_string()),
        "lsp.max_completion_items" => Some(cfg.lsp.max_completion_items.to_string()),
        "lsp.inlay_hints" => Some(cfg.lsp.inlay_hints.to_string()),
        "lsp.semantic_tokens" => Some(cfg.lsp.semantic_tokens.to_string()),
        "lsp.document_highlight" => Some(cfg.lsp.document_highlight.to_string()),
        "lsp.signature_help" => Some(cfg.lsp.signature_help.to_string()),

        "git.diff_markers" => Some(cfg.git.diff_markers.to_string()),
        "git.blame_inline" => Some(cfg.git.blame_inline.to_string()),

        "terminal.shell" => Some(format_toml_str(&cfg.terminal.shell)),
        "terminal.height" => Some(format_toml_float(cfg.terminal.height)),
        "terminal.scrollback_lines" => Some(cfg.terminal.scrollback_lines.to_string()),
        "terminal.font_size" => Some(format_toml_float(cfg.terminal.font_size)),
        "terminal.line_height" => Some(format_toml_float(cfg.terminal.line_height)),
        "terminal.auto_start" => Some(cfg.terminal.auto_start.to_string()),

        "session.restore_on_startup" => Some(cfg.session.restore_on_startup.to_string()),
        "session.save_on_exit" => Some(cfg.session.save_on_exit.to_string()),

        "theme.preset" => Some(format_toml_str(&cfg.theme.preset)),
        "theme.canvas_bg" => cfg.theme.canvas_bg.as_deref().map(format_toml_str),
        "theme.surface" => cfg.theme.surface.as_deref().map(format_toml_str),
        "theme.border" => cfg.theme.border.as_deref().map(format_toml_str),
        "theme.text_primary" => cfg.theme.text_primary.as_deref().map(format_toml_str),
        "theme.text_muted" => cfg.theme.text_muted.as_deref().map(format_toml_str),
        "theme.accent" => cfg.theme.accent.as_deref().map(format_toml_str),
        "theme.accent_soft" => cfg.theme.accent_soft.as_deref().map(format_toml_str),

        _ => None,
    }
}

fn parse_bool(key: &str, raw: &str) -> Result<bool, String> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "1" | "yes" | "on" => Ok(true),
        "false" | "0" | "no" | "off" => Ok(false),
        _ => Err(format!("Invalid boolean for '{key}': '{raw}'")),
    }
}

fn parse_usize(key: &str, raw: &str) -> Result<usize, String> {
    raw.parse::<usize>()
        .map_err(|_| format!("Invalid integer for '{key}': '{raw}'"))
}

fn parse_u64(key: &str, raw: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .map_err(|_| format!("Invalid integer for '{key}': '{raw}'"))
}

fn parse_f32(key: &str, raw: &str) -> Result<f32, String> {
    let val = raw
        .parse::<f32>()
        .map_err(|_| format!("Invalid number for '{key}': '{raw}'"))?;
    if !val.is_finite() {
        return Err(format!("Number for '{key}' must be finite"));
    }
    Ok(val)
}

fn parse_optional_hex(key: &str, raw: &str) -> Result<Option<String>, String> {
    if raw.is_empty() {
        return Ok(None);
    }
    if parse_hex_color(raw).is_none() {
        return Err(format!("Invalid #RRGGBB hex color for '{key}': '{raw}'"));
    }
    Ok(Some(raw.to_string()))
}

fn format_clean_float(val: f32) -> String {
    if val.fract() == 0.0 {
        format!("{val:.1}")
    } else {
        format!("{val}")
    }
}

fn format_toml_float(val: f32) -> String {
    format_clean_float(val)
}

fn format_toml_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\n' => out.push_str(r"\n"),
            '\r' => out.push_str(r"\r"),
            '\t' => out.push_str(r"\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn write_text_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "config path must include a file name",
        )
    })?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => {
            fs::create_dir_all(p)?;
            p
        }
        _ => Path::new("."),
    };
    let pid = std::process::id();
    let name_lossy = file_name.to_string_lossy();
    let (mut file, tmp_path) = loop {
        let n = SETTINGS_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{name_lossy}.tmp.{pid}.{n}"));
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

fn rect_contains(rect: [f32; 4], x: f32, y: f32) -> bool {
    x >= rect[0] && x < rect[0] + rect[2] && y >= rect[1] && y < rect[1] + rect[3]
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}

#[derive(Default)]
struct ParsedWorkspaceToml {
    present_keys: BTreeSet<String>,
    extra_entries: Vec<(String, String, String)>,
}

#[derive(Default)]
struct TomlValueScanState {
    in_ml_basic: bool,
    in_ml_literal: bool,
    bracket_depth: usize,
    brace_depth: usize,
}

impl TomlValueScanState {
    fn is_neutral(&self) -> bool {
        !self.in_ml_basic && !self.in_ml_literal && self.bracket_depth == 0 && self.brace_depth == 0
    }

    fn scan_fragment(&mut self, fragment: &str) {
        let bytes = fragment.as_bytes();
        let mut i = 0usize;
        let mut in_basic = false;
        let mut in_literal = false;
        while i < bytes.len() {
            if self.in_ml_basic {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i..].starts_with(b"\"\"\"") {
                    self.in_ml_basic = false;
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            if self.in_ml_literal {
                if bytes[i..].starts_with(b"'''") {
                    self.in_ml_literal = false;
                    i += 3;
                    continue;
                }
                i += 1;
                continue;
            }
            if in_basic {
                if bytes[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if bytes[i] == b'"' {
                    in_basic = false;
                }
                i += 1;
                continue;
            }
            if in_literal {
                if bytes[i] == b'\'' {
                    in_literal = false;
                }
                i += 1;
                continue;
            }

            if bytes[i] == b'#' {
                break;
            }
            if bytes[i..].starts_with(b"\"\"\"") {
                self.in_ml_basic = true;
                i += 3;
                continue;
            }
            if bytes[i..].starts_with(b"'''") {
                self.in_ml_literal = true;
                i += 3;
                continue;
            }
            match bytes[i] {
                b'"' => in_basic = true,
                b'\'' => in_literal = true,
                b'[' => self.bracket_depth += 1,
                b']' => self.bracket_depth = self.bracket_depth.saturating_sub(1),
                b'{' => self.brace_depth += 1,
                b'}' => self.brace_depth = self.brace_depth.saturating_sub(1),
                _ => {}
            }
            i += 1;
        }
    }
}

fn strip_toml_comment_outside_quotes(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_basic = false;
    let mut in_literal = false;
    while i < bytes.len() {
        if in_basic {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_basic = false;
            }
        } else if in_literal {
            if bytes[i] == b'\'' {
                in_literal = false;
            }
        } else if bytes[i] == b'#' {
            return &line[..i];
        } else if bytes[i] == b'"' {
            in_basic = true;
        } else if bytes[i] == b'\'' {
            in_literal = true;
        }
        i += 1;
    }
    line
}

fn split_toml_key_value_outside_quotes(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut in_basic = false;
    let mut in_literal = false;
    while i < bytes.len() {
        if in_basic {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'"' {
                in_basic = false;
            }
        } else if in_literal {
            if bytes[i] == b'\'' {
                in_literal = false;
            }
        } else if bytes[i] == b'#' {
            return None;
        } else if bytes[i] == b'"' {
            in_basic = true;
        } else if bytes[i] == b'\'' {
            in_literal = true;
        } else if bytes[i] == b'=' {
            return Some((&line[..i], &line[i + 1..]));
        }
        i += 1;
    }
    None
}

fn normalize_toml_key_path(raw: &str) -> String {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_basic = false;
    let mut in_literal = false;
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_basic {
            if ch == '\\' {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            } else if ch == '"' {
                in_basic = false;
            } else {
                cur.push(ch);
            }
        } else if in_literal {
            if ch == '\'' {
                in_literal = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' {
            in_basic = true;
        } else if ch == '\'' {
            in_literal = true;
        } else if ch == '.' {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_string());
            }
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    let trimmed = cur.trim();
    if !trimmed.is_empty() {
        parts.push(trimmed.to_string());
    }
    parts.join(".")
}

fn parse_existing_workspace_toml(contents: &str) -> ParsedWorkspaceToml {
    let mut parsed = ParsedWorkspaceToml::default();
    let mut current_table = String::new();
    let mut in_array_table = false;
    let mut scan_state = TomlValueScanState::default();
    let mut pending: Option<(String, String, String)> = None;

    for raw_line in contents.lines() {
        if let Some((full_key, section, mut stmt)) = pending.take() {
            stmt.push('\n');
            stmt.push_str(raw_line.trim_end());
            scan_state.scan_fragment(raw_line);
            if scan_state.is_neutral() {
                parsed.present_keys.insert(full_key.clone());
                parsed.extra_entries.push((full_key, section, stmt));
            } else {
                pending = Some((full_key, section, stmt));
            }
            continue;
        }

        let no_comment = strip_toml_comment_outside_quotes(raw_line).trim();
        if no_comment.is_empty() {
            continue;
        }
        if no_comment.starts_with("[[") && no_comment.ends_with("]]") {
            in_array_table = true;
            continue;
        }
        if no_comment.starts_with('[') && no_comment.ends_with(']') {
            in_array_table = false;
            current_table = normalize_toml_key_path(&no_comment[1..no_comment.len() - 1]);
            continue;
        }
        if in_array_table {
            continue;
        }
        if let Some((lhs, rhs)) = split_toml_key_value_outside_quotes(raw_line) {
            let key_path = normalize_toml_key_path(lhs);
            if key_path.is_empty() {
                continue;
            }
            let full_key = if current_table.is_empty() {
                key_path
            } else {
                format!("{current_table}.{key_path}")
            };
            let stmt = raw_line.trim().to_string();
            scan_state = TomlValueScanState::default();
            scan_state.scan_fragment(rhs);
            if scan_state.is_neutral() {
                parsed.present_keys.insert(full_key.clone());
                parsed
                    .extra_entries
                    .push((full_key, current_table.clone(), stmt));
            } else {
                pending = Some((full_key, current_table.clone(), stmt));
            }
        }
    }

    if let Some((full_key, section, stmt)) = pending {
        parsed.present_keys.insert(full_key.clone());
        parsed.extra_entries.push((full_key, section, stmt));
    }

    parsed
}

fn is_restricted_workspace_toml_key(full_key: &str) -> bool {
    if matches!(
        full_key,
        "terminal.shell" | "terminal.auto_start" | "lsp.auto_start" | "lsp.rust_analyzer_path"
    ) {
        return true;
    }
    if let Some(rest) = full_key.strip_prefix("lsp.servers.")
        && let Some((_server, field)) = rest.rsplit_once('.')
    {
        return matches!(
            field,
            "command" | "args" | "auto_start" | "initialization_options"
        );
    }
    false
}
