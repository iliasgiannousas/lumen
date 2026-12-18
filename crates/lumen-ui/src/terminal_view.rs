use lumen_term::{TermInputMode, TermKey, TermModifiers, TermSnapshot, encode_key};
use winit::keyboard::{Key, KeyCode, ModifiersState, NamedKey, PhysicalKey};

use crate::editor_view::{FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

pub const TERMINAL_PAD_X_LOGICAL: f32 = 8.0;
pub const TERMINAL_PAD_Y_LOGICAL: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerminalGridMetrics {
    pub rows: u16,
    pub cols: u16,
    pub font_size_logical: f32,
    pub line_height_logical: f32,
    pub cell_w_logical: f32,
    pub cell_w_px: f32,
    pub cell_h_px: f32,
    pub origin_x_px: f32,
    pub origin_y_px: f32,
    pub body_rect_px: [f32; 4],
    pub body_bounds_px: [i32; 4],
}

impl TerminalGridMetrics {
    pub fn default_cell_width_logical(font_size_logical: f32) -> f32 {
        let fs = if font_size_logical.is_finite() && font_size_logical > 0.0 {
            font_size_logical
        } else {
            FONT_SIZE_LOGICAL
        };
        fs * (MONO_CELL_WIDTH_LOGICAL / FONT_SIZE_LOGICAL)
    }

    pub fn compute(
        body_rect_px: [f32; 4],
        font_size_logical: f32,
        line_height_logical: f32,
        measured_cell_w_logical: Option<f32>,
        scale_factor: f32,
    ) -> Self {
        let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
            scale_factor.clamp(0.1, 16.0)
        } else {
            1.0
        };
        let fs = if font_size_logical.is_finite() && font_size_logical > 0.0 {
            font_size_logical.clamp(8.0, 48.0)
        } else {
            FONT_SIZE_LOGICAL
        };
        let lh = if line_height_logical.is_finite() && line_height_logical > 0.0 {
            line_height_logical.clamp(10.0, 72.0)
        } else {
            LINE_HEIGHT_LOGICAL
        };
        let cell_w_logical = measured_cell_w_logical
            .filter(|w| w.is_finite() && *w > 0.0)
            .unwrap_or_else(|| Self::default_cell_width_logical(fs));

        let bx = if body_rect_px[0].is_finite() {
            body_rect_px[0]
        } else {
            0.0
        };
        let by = if body_rect_px[1].is_finite() {
            body_rect_px[1]
        } else {
            0.0
        };
        let bw = if body_rect_px[2].is_finite() && body_rect_px[2] > 0.0 {
            body_rect_px[2]
        } else {
            0.0
        };
        let bh = if body_rect_px[3].is_finite() && body_rect_px[3] > 0.0 {
            body_rect_px[3]
        } else {
            0.0
        };
        let clean_rect = [bx, by, bw, bh];

        let pad_x_px = (TERMINAL_PAD_X_LOGICAL * scale).round();
        let pad_y_px = (TERMINAL_PAD_Y_LOGICAL * scale).round();
        let origin_x_px = bx + pad_x_px;
        let origin_y_px = by + pad_y_px;

        let cell_w_px = (cell_w_logical * scale).max(1.0);
        let cell_h_px = (lh * scale).max(1.0);

        let inner_w_px = (bw - 2.0 * pad_x_px).max(0.0);
        let inner_h_px = (bh - 2.0 * pad_y_px).max(0.0);

        let cols = ((inner_w_px / cell_w_px).floor().max(1.0)).min(u16::MAX as f32) as u16;
        let rows = ((inner_h_px / cell_h_px).floor().max(1.0)).min(u16::MAX as f32) as u16;

        let b_left = bx.round() as i32;
        let b_top = by.round() as i32;
        let b_right = ((bx + bw).round() as i32).max(b_left);
        let b_bottom = ((by + bh).round() as i32).max(b_top);

        Self {
            rows: rows.max(1),
            cols: cols.max(1),
            font_size_logical: fs,
            line_height_logical: lh,
            cell_w_logical,
            cell_w_px,
            cell_h_px,
            origin_x_px,
            origin_y_px,
            body_rect_px: clean_rect,
            body_bounds_px: [b_left, b_top, b_right, b_bottom],
        }
    }

    pub fn pixel_to_cell(&self, x_px: f32, y_px: f32) -> Option<(u16, u16)> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let grid_w = self.cols as f32 * self.cell_w_px;
        let grid_h = self.rows as f32 * self.cell_h_px;
        if x_px < self.origin_x_px
            || x_px >= self.origin_x_px + grid_w
            || y_px < self.origin_y_px
            || y_px >= self.origin_y_px + grid_h
        {
            return None;
        }
        let col = ((x_px - self.origin_x_px) / self.cell_w_px)
            .floor()
            .clamp(0.0, (self.cols - 1) as f32) as u16;
        let row = ((y_px - self.origin_y_px) / self.cell_h_px)
            .floor()
            .clamp(0.0, (self.rows - 1) as f32) as u16;
        Some((row, col))
    }

    pub fn pixel_to_cell_clamped(&self, x_px: f32, y_px: f32) -> Option<(u16, u16)> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        let [bx, by, bw, bh] = self.body_rect_px;
        if bw <= 0.0 || bh <= 0.0 || x_px < bx || x_px >= bx + bw || y_px < by || y_px >= by + bh {
            return None;
        }
        let col = ((x_px - self.origin_x_px) / self.cell_w_px)
            .floor()
            .clamp(0.0, (self.cols - 1) as f32) as u16;
        let row = ((y_px - self.origin_y_px) / self.cell_h_px)
            .floor()
            .clamp(0.0, (self.rows - 1) as f32) as u16;
        Some((row, col))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TerminalSelection {
    anchor: Option<(u16, u16)>,
    cursor: Option<(u16, u16)>,
}

impl TerminalSelection {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.anchor = None;
        self.cursor = None;
    }

    pub fn start(&mut self, row: u16, col: u16) {
        self.anchor = Some((row, col));
        self.cursor = Some((row, col));
    }

    pub fn update(&mut self, row: u16, col: u16) {
        if self.anchor.is_some() {
            self.cursor = Some((row, col));
        }
    }

    pub fn anchor(&self) -> Option<(u16, u16)> {
        self.anchor
    }

    pub fn cursor(&self) -> Option<(u16, u16)> {
        self.cursor
    }

    pub fn is_active(&self) -> bool {
        self.normalized_range().is_some()
    }

    pub fn normalized_range(&self) -> Option<((u16, u16), (u16, u16))> {
        let a = self.anchor?;
        let b = self.cursor?;
        if a == b {
            return None;
        }
        if a <= b {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    pub fn selection_quads(&self, grid: &TerminalGridMetrics) -> Vec<[f32; 4]> {
        let Some(((r0, c0), (r1, c1))) = self.normalized_range() else {
            return Vec::new();
        };
        if grid.rows == 0 || grid.cols == 0 {
            return Vec::new();
        }
        let r0 = r0.min(grid.rows - 1);
        let r1 = r1.min(grid.rows - 1);
        let [bx, by, bw, bh] = grid.body_rect_px;
        if bw <= 0.0 || bh <= 0.0 {
            return Vec::new();
        }

        let mut quads = Vec::with_capacity((r1 - r0 + 1) as usize);
        for r in r0..=r1 {
            let cs = if r == r0 { c0.min(grid.cols) } else { 0 };
            let ce = if r == r1 { c1.min(grid.cols) } else { grid.cols };
            if ce > cs {
                let x = grid.origin_x_px + cs as f32 * grid.cell_w_px;
                let y = grid.origin_y_px + r as f32 * grid.cell_h_px;
                let w = (ce - cs) as f32 * grid.cell_w_px;
                let h = grid.cell_h_px;

                let x0 = x.max(bx);
                let y0 = y.max(by);
                let x1 = (x + w).min(bx + bw);
                let y1 = (y + h).min(by + bh);
                if x1 > x0 && y1 > y0 {
                    quads.push([x0, y0, x1 - x0, y1 - y0]);
                }
            }
        }
        quads
    }

    pub fn extract_selected_text(
        snapshot: &TermSnapshot,
        range: ((u16, u16), (u16, u16)),
    ) -> String {
        if snapshot.rows == 0 || snapshot.cols == 0 || snapshot.lines.is_empty() {
            return String::new();
        }
        let ((r0, c0), (r1, c1)) = if range.0 <= range.1 {
            range
        } else {
            (range.1, range.0)
        };
        if (r0, c0) == (r1, c1) {
            return String::new();
        }

        let max_row = (snapshot.lines.len() - 1) as u16;
        if r0 > max_row {
            return String::new();
        }
        let r1_clamped = r1.min(max_row);

        let mut extracted_lines = Vec::with_capacity((r1_clamped - r0 + 1) as usize);
        for r in r0..=r1_clamped {
            let cs = if r == r0 { c0.min(snapshot.cols) } else { 0 };
            let ce = if r == r1_clamped {
                c1.min(snapshot.cols)
            } else {
                snapshot.cols
            };
            if let Some(row_snap) = snapshot.lines.get(r as usize) {
                extracted_lines.push(row_snap.slice_columns(cs, ce));
            } else {
                extracted_lines.push(String::new());
            }
        }
        extracted_lines.join("\n")
    }
}

pub fn is_terminal_toggle_shortcut(
    logical_key: &Key,
    physical_key: Option<PhysicalKey>,
    mods: ModifiersState,
) -> bool {
    mods.control_key()
        && !mods.alt_key()
        && !mods.super_key()
        && !mods.shift_key()
        && (physical_key == Some(PhysicalKey::Code(KeyCode::Backquote))
            || matches!(logical_key, Key::Character(c) if c.as_str() == "`"))
}

pub fn winit_key_to_term_bytes(
    logical_key: &Key,
    _physical_key: Option<PhysicalKey>,
    text: Option<&str>,
    mods: ModifiersState,
    mode: TermInputMode,
) -> Option<Vec<u8>> {
    if mods.super_key() {
        return None;
    }

    let term_mods = TermModifiers {
        shift: mods.shift_key(),
        ctrl: mods.control_key(),
        alt: mods.alt_key(),
    };

    let mapped_named = match logical_key {
        Key::Named(NamedKey::Space) => Some(TermKey::Char(' ')),
        Key::Named(NamedKey::Enter) => Some(TermKey::Enter),
        Key::Named(NamedKey::Backspace) => Some(TermKey::Backspace),
        Key::Named(NamedKey::Tab) => Some(TermKey::Tab),
        Key::Named(NamedKey::Escape) => Some(TermKey::Escape),
        Key::Named(NamedKey::ArrowUp) => Some(TermKey::Up),
        Key::Named(NamedKey::ArrowDown) => Some(TermKey::Down),
        Key::Named(NamedKey::ArrowLeft) => Some(TermKey::Left),
        Key::Named(NamedKey::ArrowRight) => Some(TermKey::Right),
        Key::Named(NamedKey::Home) => Some(TermKey::Home),
        Key::Named(NamedKey::End) => Some(TermKey::End),
        Key::Named(NamedKey::PageUp) => Some(TermKey::PageUp),
        Key::Named(NamedKey::PageDown) => Some(TermKey::PageDown),
        Key::Named(NamedKey::Delete) => Some(TermKey::Delete),
        Key::Named(NamedKey::Insert) => Some(TermKey::Insert),
        Key::Named(NamedKey::F1) => Some(TermKey::F(1)),
        Key::Named(NamedKey::F2) => Some(TermKey::F(2)),
        Key::Named(NamedKey::F3) => Some(TermKey::F(3)),
        Key::Named(NamedKey::F4) => Some(TermKey::F(4)),
        Key::Named(NamedKey::F5) => Some(TermKey::F(5)),
        Key::Named(NamedKey::F6) => Some(TermKey::F(6)),
        Key::Named(NamedKey::F7) => Some(TermKey::F(7)),
        Key::Named(NamedKey::F8) => Some(TermKey::F(8)),
        Key::Named(NamedKey::F9) => Some(TermKey::F(9)),
        Key::Named(NamedKey::F10) => Some(TermKey::F(10)),
        Key::Named(NamedKey::F11) => Some(TermKey::F(11)),
        Key::Named(NamedKey::F12) => Some(TermKey::F(12)),
        _ => None,
    };

    if let Some(term_key) = mapped_named {
        return encode_key(term_key, term_mods, mode);
    }

    if mods.control_key() || mods.alt_key() {
        if let Key::Character(s) = logical_key
            && let Some(ch) = s.chars().next()
        {
            return encode_key(TermKey::Char(ch), term_mods, mode);
        }
        return None;
    }

    if let Some(t) = text
        && !t.is_empty()
    {
        return Some(t.as_bytes().to_vec());
    }

    if let Key::Character(s) = logical_key
        && !s.is_empty()
    {
        return Some(s.as_bytes().to_vec());
    }

    None
}
