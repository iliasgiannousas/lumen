use lumen_core::BufferId;
use lumen_lsp::{ParameterInfo, SignatureHelpInfo, SignatureInfo};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

const SIG_MIN_W_LOGICAL: f32 = 180.0;
const SIG_MAX_W_LOGICAL: f32 = 540.0;
const SIG_PAD_X_LOGICAL: f32 = 10.0;
const SIG_PAD_Y_LOGICAL: f32 = 6.0;
const SIG_MAX_DOC_LINES: usize = 3;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SignatureHelpState {
    pub visible: bool,
    pub generation: u64,
    pub buffer_id: Option<BufferId>,
    pub pane_id: usize,
    pub anchor_pos: (usize, usize),
    pub info: Option<SignatureHelpInfo>,
    pub active_signature: usize,
    pub active_parameter: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SignatureHelpLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub panel_bounds_px: [i32; 4],
    pub signature_origin_px: [f32; 2],
    pub signature_max_w_px: f32,
    pub active_param_highlight_rect_px: Option<[f32; 4]>,
    pub doc_origin_px: Option<[f32; 2]>,
    pub doc_max_w_px: f32,
    pub line_height_px: f32,
    pub placed_above: bool,
    pub visible_doc_lines: usize,
}

impl SignatureHelpState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible && self.active_signature_info().is_some()
    }

    pub fn open(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        anchor_pos: (usize, usize),
        info: SignatureHelpInfo,
    ) {
        if info.signatures.is_empty() {
            self.close();
            return;
        }
        let sig_count = info.signatures.len();
        let active_sig = info
            .active_signature
            .map(|i| (i as usize).min(sig_count - 1))
            .unwrap_or(0);
        let active_param = info.signatures[active_sig]
            .active_parameter
            .or(info.active_parameter)
            .map(|i| i as usize);

        self.visible = true;
        self.generation = generation;
        self.buffer_id = Some(buffer_id);
        self.pane_id = pane_id;
        self.anchor_pos = anchor_pos;
        self.active_signature = active_sig;
        self.active_parameter = active_param;
        self.info = Some(info);
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.generation = 0;
        self.buffer_id = None;
        self.info = None;
        self.active_signature = 0;
        self.active_parameter = None;
    }

    pub fn next_signature(&mut self) {
        let Some(info) = &self.info else {
            return;
        };
        if info.signatures.is_empty() {
            return;
        }
        self.active_signature = (self.active_signature + 1) % info.signatures.len();
        self.active_parameter = info.signatures[self.active_signature]
            .active_parameter
            .or(info.active_parameter)
            .map(|i| i as usize);
    }

    pub fn prev_signature(&mut self) {
        let Some(info) = &self.info else {
            return;
        };
        if info.signatures.is_empty() {
            return;
        }
        self.active_signature = if self.active_signature == 0 {
            info.signatures.len() - 1
        } else {
            self.active_signature - 1
        };
        self.active_parameter = info.signatures[self.active_signature]
            .active_parameter
            .or(info.active_parameter)
            .map(|i| i as usize);
    }

    pub fn active_signature_info(&self) -> Option<&SignatureInfo> {
        let info = self.info.as_ref()?;
        info.signatures.get(self.active_signature)
    }

    pub fn active_parameter_index(&self) -> Option<usize> {
        let sig = self.active_signature_info()?;
        let idx = self
            .active_parameter
            .or_else(|| sig.active_parameter.map(|v| v as usize))
            .or_else(|| {
                self.info
                    .as_ref()
                    .and_then(|i| i.active_parameter.map(|v| v as usize))
            })?;
        (idx < sig.parameters.len()).then_some(idx)
    }

    pub fn active_parameter_info(&self) -> Option<&ParameterInfo> {
        let sig = self.active_signature_info()?;
        let idx = self.active_parameter_index()?;
        sig.parameters.get(idx)
    }

    pub fn signature_counter_label(&self) -> Option<String> {
        let info = self.info.as_ref()?;
        if info.signatures.len() <= 1 {
            return None;
        }
        Some(format!(
            "{}/{}",
            self.active_signature + 1,
            info.signatures.len()
        ))
    }

    /// Returns the `(start_char, end_char)` range of the active parameter within
    /// the active signature's `label`.
    pub fn active_param_char_range(&self) -> Option<(usize, usize)> {
        let sig = self.active_signature_info()?;
        let param = self.active_parameter_info()?;
        if param.label.is_empty() {
            return None;
        }
        let byte_start = find_param_byte_start(&sig.label, &param.label)?;
        let start_char = sig.label[..byte_start].chars().count();
        let param_chars = param.label.chars().count();
        Some((start_char, start_char + param_chars))
    }

    pub fn doc_lines(&self, max_chars: usize) -> Vec<String> {
        let max_chars = max_chars.max(12);
        let mut lines = Vec::new();
        if let Some(param) = self.active_parameter_info()
            && let Some(doc) = &param.documentation
        {
            push_wrapped_doc(doc, max_chars, &mut lines);
        }
        if lines.is_empty()
            && let Some(sig) = self.active_signature_info()
            && let Some(doc) = &sig.documentation
        {
            push_wrapped_doc(doc, max_chars, &mut lines);
        }
        if lines.len() > SIG_MAX_DOC_LINES {
            lines.truncate(SIG_MAX_DOC_LINES);
        }
        lines
    }

    pub fn layout(
        &self,
        caret_rect_px: [f32; 4],
        pane_editor_rect_px: [f32; 4],
        scale: f32,
    ) -> SignatureHelpLayout {
        let scale = sanitize_scale(scale);
        let pane_left = pane_editor_rect_px[0];
        let pane_top = pane_editor_rect_px[1];
        let pane_w = pane_editor_rect_px[2].max(0.0);
        let pane_h = pane_editor_rect_px[3].max(0.0);
        let pane_right = pane_left + pane_w;
        let pane_bottom = pane_top + pane_h;
        let margin = 4.0 * scale;

        let sig_chars = self
            .active_signature_info()
            .map(|s| s.label.chars().count())
            .unwrap_or(20);
        let counter_extra = if self.signature_counter_label().is_some() {
            6
        } else {
            0
        };
        let avail_w_px = (pane_w - 2.0 * margin).max(1.0);
        let max_w_px = (SIG_MAX_W_LOGICAL * scale).min(avail_w_px);
        let min_w_px = (SIG_MIN_W_LOGICAL * scale).min(max_w_px);
        let desired_w_px = ((sig_chars + counter_extra) as f32 * MONO_CELL_WIDTH_LOGICAL
            + 2.0 * SIG_PAD_X_LOGICAL)
            * scale;
        let w_px = desired_w_px.clamp(min_w_px, max_w_px).round().max(1.0);

        let pad_x_px = (SIG_PAD_X_LOGICAL * scale).round();
        let pad_y_px = (SIG_PAD_Y_LOGICAL * scale).round();
        let inner_w_px = (w_px - 2.0 * pad_x_px).max(1.0);
        let max_chars = (inner_w_px / (MONO_CELL_WIDTH_LOGICAL * scale))
            .floor()
            .max(12.0) as usize;
        let doc_lines = self.doc_lines(max_chars);
        let visible_doc_lines = doc_lines.len();

        let line_height_px = LINE_HEIGHT_LOGICAL * scale;
        let divider_gap = if visible_doc_lines > 0 {
            (4.0 * scale).round()
        } else {
            0.0
        };
        let total_lines = 1 + visible_doc_lines;
        let raw_h_px = (total_lines as f32 * line_height_px + 2.0 * pad_y_px + divider_gap).round();
        let max_h_px = (pane_h - 2.0 * margin).max(line_height_px);
        let h_px = raw_h_px.min(max_h_px).max(1.0);

        let x_px = caret_rect_px[0]
            .min(pane_right - w_px - margin)
            .max(pane_left + margin)
            .round();
        let above_y = caret_rect_px[1] - h_px - margin;
        let below_y = caret_rect_px[1] + caret_rect_px[3] + margin;
        let (y_px, placed_above) = if above_y >= pane_top + margin {
            (above_y.round(), true)
        } else if below_y + h_px <= pane_bottom - margin {
            (below_y.round(), false)
        } else {
            let clamped = below_y
                .min(pane_bottom - h_px - margin)
                .max(pane_top + margin)
                .round();
            (clamped, clamped < caret_rect_px[1])
        };

        let panel_rect_px = [x_px, y_px, w_px, h_px];
        let sig_origin_x = x_px + pad_x_px;
        let sig_origin_y = y_px + pad_y_px;
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;

        let active_param_highlight_rect_px = self.active_param_char_range().and_then(|(s, e)| {
            if s >= e {
                return None;
            }
            let hl_x = sig_origin_x + s as f32 * cell_w_px;
            let hl_end = (sig_origin_x + e as f32 * cell_w_px).min(sig_origin_x + inner_w_px);
            let hl_w = hl_end - hl_x;
            (hl_w > 0.0).then_some([hl_x, sig_origin_y, hl_w, line_height_px])
        });

        let doc_origin_px = (visible_doc_lines > 0
            && h_px >= 2.0 * line_height_px + 2.0 * pad_y_px)
            .then_some([sig_origin_x, sig_origin_y + line_height_px + divider_gap]);

        SignatureHelpLayout {
            border_rect_px: panel_rect_px,
            panel_rect_px,
            panel_bounds_px: [
                panel_rect_px[0].round() as i32,
                panel_rect_px[1].round() as i32,
                (panel_rect_px[0] + panel_rect_px[2]).round() as i32,
                (panel_rect_px[1] + panel_rect_px[3]).round() as i32,
            ],
            signature_origin_px: [sig_origin_x, sig_origin_y],
            signature_max_w_px: inner_w_px,
            active_param_highlight_rect_px,
            doc_origin_px,
            doc_max_w_px: inner_w_px,
            line_height_px,
            placed_above,
            visible_doc_lines,
        }
    }
}

fn is_ident_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn find_param_byte_start(sig_label: &str, param_label: &str) -> Option<usize> {
    if param_label.is_empty() {
        return None;
    }
    let (search_start, search_end) = if let Some(open_idx) = sig_label.find('(') {
        let start = open_idx + 1;
        let mut depth = 1usize;
        let mut end = sig_label.len();
        for (rel_idx, ch) in sig_label[start..].char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = start + rel_idx;
                        break;
                    }
                }
                _ => {}
            }
        }
        (start, end)
    } else {
        (0, sig_label.len())
    };

    let slice = &sig_label[search_start..search_end];
    let check_left = param_label.chars().next().is_some_and(is_ident_char);
    let check_right = param_label.chars().next_back().is_some_and(is_ident_char);

    let mut offset = 0usize;
    while let Some(rel) = slice[offset..].find(param_label) {
        let match_start = offset + rel;
        let match_end = match_start + param_label.len();
        let left_ok = !check_left
            || slice[..match_start]
                .chars()
                .next_back()
                .is_none_or(|c| !is_ident_char(c));
        let right_ok = !check_right
            || slice[match_end..]
                .chars()
                .next()
                .is_none_or(|c| !is_ident_char(c));
        if left_ok && right_ok {
            return Some(search_start + match_start);
        }
        let step = slice[match_start..]
            .chars()
            .next()
            .map_or(1, char::len_utf8);
        offset = match_start + step;
    }

    slice.find(param_label).map(|rel| search_start + rel)
}

fn push_wrapped_doc(raw: &str, max_chars: usize, out: &mut Vec<String>) {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let chars: Vec<char> = trimmed.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            let end = (i + max_chars).min(chars.len());
            out.push(chars[i..end].iter().collect());
            i = end;
        }
    }
}

fn sanitize_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0.0 {
        scale.clamp(0.1, 16.0)
    } else {
        1.0
    }
}
