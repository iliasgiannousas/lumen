use std::path::{Path, PathBuf};

use lumen_core::BufferId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathInputMode {
    SaveAs {
        buffer_id: BufferId,
        close_after_save: bool,
        quit_after_save: bool,
        switch_workspace_after: Option<PathBuf>,
    },
    OpenFolder,
    AddFolder,
    NewFolder,
    TerminalShell,
    SaveProject {
        workspace_root: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathInputState {
    pub mode: PathInputMode,
    pub value: String,
    pub base_dir: PathBuf,
    pub error: Option<String>,
}

impl PathInputState {
    pub fn new(mode: PathInputMode, initial_value: String, base_dir: PathBuf) -> Self {
        let mut state = Self {
            mode,
            value: initial_value,
            base_dir,
            error: None,
        };
        state.validate();
        state
    }

    pub fn prompt_label(&self) -> &'static str {
        match self.mode {
            PathInputMode::SaveAs { .. } => "Save As",
            PathInputMode::OpenFolder => "Open Folder",
            PathInputMode::AddFolder => "Add Folder to Workspace",
            PathInputMode::NewFolder => "New Folder",
            PathInputMode::TerminalShell => "Terminal Shell Path (empty = default)",
            PathInputMode::SaveProject { .. } => "Save Current Project As",
        }
    }

    pub fn hints_text(&self) -> &'static str {
        "[Enter] Confirm   ·   [Esc] Cancel"
    }

    pub fn resolve_path(&self) -> PathBuf {
        let raw = self.value.trim();
        let candidate = Path::new(raw);
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            self.base_dir.join(candidate)
        }
    }

    pub fn insert_text(&mut self, text: &str) {
        self.value.push_str(text);
        self.validate();
    }

    pub fn backspace(&mut self) {
        self.value.pop();
        self.validate();
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.validate();
    }

    pub fn validate(&mut self) -> Option<PathBuf> {
        let raw = self.value.trim();
        if matches!(self.mode, PathInputMode::SaveProject { .. }) {
            if raw.is_empty() {
                self.error = Some("Project name cannot be empty".to_string());
                return None;
            }
            self.error = None;
            return Some(PathBuf::from(raw));
        }
        if matches!(self.mode, PathInputMode::TerminalShell) {
            if raw.is_empty() {
                self.error = None;
                return Some(PathBuf::new());
            }
            if raw.contains('/') || raw.contains('\\') {
                let path = PathBuf::from(raw);
                if !path.is_file() {
                    self.error = Some("Shell executable not found".to_string());
                    return None;
                }
                if lumen_term::is_gui_terminal_emulator(raw) {
                    let name = lumen_term::shell_display_name(raw);
                    self.error = Some(format!(
                        "'{name}' is a GUI terminal emulator; choose a CLI shell (e.g. /bin/bash)"
                    ));
                    return None;
                }
                self.error = None;
                return Some(path);
            }
            if lumen_term::is_gui_terminal_emulator(raw) {
                let name = lumen_term::shell_display_name(raw);
                self.error = Some(format!(
                    "'{name}' is a GUI terminal emulator; choose a CLI shell (e.g. /bin/bash)"
                ));
                return None;
            }
            self.error = None;
            return Some(PathBuf::from(raw));
        }
        if raw.is_empty() {
            self.error = Some("Path cannot be empty".to_string());
            return None;
        }
        let resolved = self.resolve_path();
        match &self.mode {
            PathInputMode::SaveAs { .. } => {
                if resolved.is_dir() {
                    self.error = Some("Path is an existing directory".to_string());
                    return None;
                }
                if resolved.file_name().is_none() {
                    self.error = Some("Path must include a file name".to_string());
                    return None;
                }
                if let Some(parent) = resolved.parent()
                    && !parent.as_os_str().is_empty()
                    && !parent.exists()
                {
                    self.error = Some("Parent directory does not exist".to_string());
                    return None;
                }
                self.error = None;
                Some(resolved)
            }
            PathInputMode::OpenFolder | PathInputMode::AddFolder => {
                if !resolved.exists() {
                    self.error = Some("Folder does not exist".to_string());
                    return None;
                }
                if !resolved.is_dir() {
                    self.error = Some("Path is not a directory".to_string());
                    return None;
                }
                self.error = None;
                Some(resolved)
            }
            PathInputMode::NewFolder => {
                if resolved.exists() {
                    self.error = Some("Folder or file already exists".to_string());
                    return None;
                }
                if resolved.file_name().is_none() {
                    self.error = Some("Path must include a folder name".to_string());
                    return None;
                }
                self.error = None;
                Some(resolved)
            }
            PathInputMode::TerminalShell | PathInputMode::SaveProject { .. } => {
                unreachable!("handled above")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathInputLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub divider_rect_px: [f32; 4],
    pub label_origin_px: [f32; 2],
    pub input_origin_px: [f32; 2],
    pub footer_origin_px: [f32; 2],
    pub max_text_w_px: f32,
    pub panel_bounds_px: [i32; 4],
}

impl PathInputLayout {
    pub fn compute(viewport_w_px: f32, viewport_h_px: f32, scale_factor: f32) -> Self {
        let sf = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor
        } else {
            1.0
        };
        let panel_w = (540.0 * sf).min((viewport_w_px - 32.0 * sf).max(220.0));
        let pad_x = 14.0 * sf;
        let pad_y = 10.0 * sf;
        let label_h = 20.0 * sf;
        let input_h = 28.0 * sf;
        let footer_h = 20.0 * sf;
        let gap = 6.0 * sf;
        let border_w = 1.0_f32.max(sf.round());

        let panel_h = pad_y + label_h + gap + input_h + gap + 1.0 + gap + footer_h + pad_y;
        let x = ((viewport_w_px - panel_w) * 0.5).max(0.0).round();
        let y = (viewport_h_px * 0.14).max(24.0 * sf).round();

        let label_y = y + pad_y;
        let input_y = label_y + label_h + gap;
        let divider_y = input_y + input_h + gap * 0.5;
        let footer_y = divider_y + 1.0 + gap;

        Self {
            border_rect_px: [
                x - border_w,
                y - border_w,
                panel_w + border_w * 2.0,
                panel_h + border_w * 2.0,
            ],
            panel_rect_px: [x, y, panel_w, panel_h],
            divider_rect_px: [x + pad_x, divider_y, panel_w - pad_x * 2.0, 1.0],
            label_origin_px: [x + pad_x, label_y],
            input_origin_px: [x + pad_x, input_y],
            footer_origin_px: [x + pad_x, footer_y],
            max_text_w_px: (panel_w - pad_x * 2.0).max(80.0),
            panel_bounds_px: [
                x.floor() as i32,
                y.floor() as i32,
                (x + panel_w).ceil() as i32,
                (y + panel_h).ceil() as i32,
            ],
        }
    }
}
