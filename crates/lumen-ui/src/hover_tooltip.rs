use lumen_core::{BufferId, DiagnosticSeverity, HoverBlock, HoverSpan, Language};

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

const TOOLTIP_MAX_W_LOGICAL: f32 = 560.0;
const TOOLTIP_MIN_W_LOGICAL: f32 = 220.0;
const TOOLTIP_MAX_H_LOGICAL: f32 = 260.0;
const TOOLTIP_PAD_Y_LOGICAL: f32 = 8.0;
const TOOLTIP_ACCENT_W_LOGICAL: f32 = 2.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverDiagnosticHeader {
    pub severity: DiagnosticSeverity,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HoverInlineStyle {
    Plain,
    Bold,
    InlineCode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverLineSpan {
    pub text: String,
    pub style: HoverInlineStyle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HoverDisplayLine {
    pub spans: Vec<HoverLineSpan>,
    pub is_code_block: bool,
    pub code_language: Option<Language>,
    pub is_divider: bool,
    pub diagnostic: Option<DiagnosticSeverity>,
}

impl HoverDisplayLine {
    pub fn plain_text(&self) -> String {
        self.spans.iter().map(|s| s.text.as_str()).collect()
    }

    pub fn char_len(&self) -> usize {
        self.spans.iter().map(|s| s.text.chars().count()).sum()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HoverTooltipState {
    pub visible: bool,
    pub generation: u64,
    pub buffer_id: Option<BufferId>,
    pub pane_id: usize,
    pub anchor: (usize, usize),
    pub blocks: Vec<HoverBlock>,
    pub scroll_y: f32,
    pub diagnostic_header: Option<HoverDiagnosticHeader>,
    pub width_hint_chars: usize,
}

impl Default for HoverTooltipState {
    fn default() -> Self {
        Self {
            visible: false,
            generation: 0,
            buffer_id: None,
            pane_id: 0,
            anchor: (0, 0),
            blocks: Vec::new(),
            scroll_y: 0.0,
            diagnostic_header: None,
            width_hint_chars: 32,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct HoverTooltipLayout {
    pub border_rect_px: [f32; 4],
    pub panel_rect_px: [f32; 4],
    pub accent_rect_px: [f32; 4],
    pub content_rect_px: [f32; 4],
    pub content_bounds_px: [i32; 4],
    pub line_height_px: f32,
    pub chars_per_line: usize,
    pub visible_lines: usize,
    pub start_line: usize,
    pub total_lines: usize,
    pub max_scroll_lines: f32,
    pub is_error_diagnostic: bool,
}

pub fn language_from_fence(lang: Option<&str>) -> Option<Language> {
    let lang = lang?.trim().to_ascii_lowercase();
    match lang.as_str() {
        "rust" | "rs" => Some(Language::Rust),
        "php" | "phtml" => Some(Language::Php),
        "python" | "py" | "pyi" => Some(Language::Python),
        "javascript" | "js" | "jsx" | "mjs" | "cjs" => Some(Language::JavaScript),
        "typescript" | "ts" | "mts" | "cts" => Some(Language::TypeScript),
        "tsx" => Some(Language::Tsx),
        "json" => Some(Language::Json),
        "toml" => Some(Language::Toml),
        "go" | "golang" => Some(Language::Go),
        "sh" | "bash" | "zsh" | "shell" => Some(Language::Bash),
        "c" | "h" => Some(Language::C),
        "cpp" | "cc" | "cxx" | "hpp" | "c++" => Some(Language::Cpp),
        "java" => Some(Language::Java),
        "cs" | "csharp" | "c#" => Some(Language::CSharp),
        "rb" | "ruby" => Some(Language::Ruby),
        "html" | "htm" => Some(Language::Html),
        "css" => Some(Language::Css),
        "yaml" | "yml" => Some(Language::Yaml),
        "md" | "markdown" => Some(Language::Markdown),
        _ => None,
    }
}

fn push_wrapped_span_lines(spans: &[HoverSpan], max_chars: usize, out: &mut Vec<HoverDisplayLine>) {
    let max_chars = max_chars.max(8);
    let mut current: Vec<HoverLineSpan> = Vec::new();
    let mut current_len = 0usize;

    let flush = |current: &mut Vec<HoverLineSpan>, out: &mut Vec<HoverDisplayLine>| {
        if !current.is_empty() {
            out.push(HoverDisplayLine {
                spans: std::mem::take(current),
                is_code_block: false,
                code_language: None,
                is_divider: false,
                diagnostic: None,
            });
        }
    };

    for span in spans {
        let (text, style) = match span {
            HoverSpan::Plain(t) => (t.as_str(), HoverInlineStyle::Plain),
            HoverSpan::Bold(t) => (t.as_str(), HoverInlineStyle::Bold),
            HoverSpan::InlineCode(t) => (t.as_str(), HoverInlineStyle::InlineCode),
        };
        for (line_idx, part) in text.split('\n').enumerate() {
            if line_idx > 0 {
                flush(&mut current, out);
                current_len = 0;
            }
            for ch in part.chars() {
                if current_len >= max_chars {
                    flush(&mut current, out);
                    current_len = 0;
                }
                if let Some(last) = current.last_mut()
                    && last.style == style
                {
                    last.text.push(ch);
                } else {
                    current.push(HoverLineSpan {
                        text: ch.to_string(),
                        style,
                    });
                }
                current_len += 1;
            }
        }
    }
    flush(&mut current, out);
    if out.is_empty() {
        out.push(HoverDisplayLine {
            spans: Vec::new(),
            is_code_block: false,
            code_language: None,
            is_divider: false,
            diagnostic: None,
        });
    }
}

impl HoverTooltipState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn open(
        &mut self,
        generation: u64,
        buffer_id: BufferId,
        pane_id: usize,
        anchor: (usize, usize),
        blocks: Vec<HoverBlock>,
        diagnostic_header: Option<HoverDiagnosticHeader>,
    ) {
        self.visible = true;
        self.generation = generation;
        self.buffer_id = Some(buffer_id);
        self.pane_id = pane_id;
        self.anchor = anchor;
        self.blocks = blocks;
        self.scroll_y = 0.0;
        self.diagnostic_header = diagnostic_header;
        self.width_hint_chars = 24;
    }

    pub fn close(&mut self) {
        self.visible = false;
        self.buffer_id = None;
        self.blocks.clear();
        self.scroll_y = 0.0;
        self.diagnostic_header = None;
        self.generation = 0;
    }

    pub fn scroll_by(&mut self, delta_lines: f32, max_scroll_lines: f32) {
        if !delta_lines.is_finite() {
            return;
        }
        let max_scroll = if max_scroll_lines.is_finite() {
            max_scroll_lines.max(0.0)
        } else {
            0.0
        };
        let next = self.scroll_y + delta_lines;
        self.scroll_y = if next.is_finite() {
            next.clamp(0.0, max_scroll)
        } else {
            0.0
        };
    }

    pub fn display_lines(&self, max_chars: usize) -> Vec<HoverDisplayLine> {
        let max_chars = max_chars.max(8);
        let mut lines = Vec::new();
        if let Some(header) = &self.diagnostic_header {
            let message = header.message.replace(['\r', '\n'], " ");
            let chars: Vec<char> = message.chars().collect();
            if chars.is_empty() {
                lines.push(HoverDisplayLine {
                    spans: vec![HoverLineSpan {
                        text: String::new(),
                        style: HoverInlineStyle::Plain,
                    }],
                    is_code_block: false,
                    code_language: None,
                    is_divider: false,
                    diagnostic: Some(header.severity),
                });
            } else {
                let mut pos = 0usize;
                while pos < chars.len() {
                    let end = (pos + max_chars).min(chars.len());
                    let head: String = chars[pos..end].iter().collect();
                    lines.push(HoverDisplayLine {
                        spans: vec![HoverLineSpan {
                            text: head,
                            style: HoverInlineStyle::Plain,
                        }],
                        is_code_block: false,
                        code_language: None,
                        is_divider: false,
                        diagnostic: Some(header.severity),
                    });
                    pos = end;
                }
            }
            if !self.blocks.is_empty() {
                lines.push(HoverDisplayLine {
                    spans: Vec::new(),
                    is_code_block: false,
                    code_language: None,
                    is_divider: true,
                    diagnostic: None,
                });
            }
        }
        for (block_idx, block) in self.blocks.iter().enumerate() {
            if block_idx > 0 && !self.blocks.is_empty() {
                // Subtle separation between blocks.
                let prev = lines.last();
                let need_gap = !matches!(prev, Some(l) if l.is_divider);
                if need_gap
                    && matches!(
                        block,
                        HoverBlock::Paragraph(_) | HoverBlock::CodeBlock { .. }
                    )
                {
                    lines.push(HoverDisplayLine {
                        spans: Vec::new(),
                        is_code_block: false,
                        code_language: None,
                        is_divider: false,
                        diagnostic: None,
                    });
                }
            }
            match block {
                HoverBlock::Paragraph(spans) => {
                    push_wrapped_span_lines(spans, max_chars, &mut lines);
                }
                HoverBlock::CodeBlock { lang, code } => {
                    let language = language_from_fence(lang.as_deref());
                    let code_lines: Vec<&str> = if code.is_empty() {
                        vec![""]
                    } else {
                        code.split('\n').collect()
                    };
                    for code_line in code_lines {
                        lines.push(HoverDisplayLine {
                            spans: vec![HoverLineSpan {
                                text: code_line.to_string(),
                                style: HoverInlineStyle::Plain,
                            }],
                            is_code_block: true,
                            code_language: language,
                            is_divider: false,
                            diagnostic: None,
                        });
                    }
                }
                HoverBlock::Divider => lines.push(HoverDisplayLine {
                    spans: Vec::new(),
                    is_code_block: false,
                    code_language: None,
                    is_divider: true,
                    diagnostic: None,
                }),
            }
        }
        if lines.is_empty() {
            lines.push(HoverDisplayLine {
                spans: Vec::new(),
                is_code_block: false,
                code_language: None,
                is_divider: false,
                diagnostic: None,
            });
        }
        lines
    }

    pub fn layout(
        &self,
        anchor_rect_px: [f32; 4],
        pane_editor_rect_px: [f32; 4],
        scale: f32,
    ) -> HoverTooltipLayout {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let pane_left = pane_editor_rect_px[0];
        let pane_top = pane_editor_rect_px[1];
        let pane_right = pane_editor_rect_px[0] + pane_editor_rect_px[2];
        let pane_bottom = pane_editor_rect_px[1] + pane_editor_rect_px[3];
        let max_w_px = TOOLTIP_MAX_W_LOGICAL
            .mul_add(scale, 0.0)
            .min((pane_editor_rect_px[2] - 8.0 * scale).max(TOOLTIP_MIN_W_LOGICAL * scale));

        // First estimate natural width from all blocks.
        let initial_lines = self.display_lines(200);
        let longest = initial_lines
            .iter()
            .map(HoverDisplayLine::char_len)
            .max()
            .unwrap_or(12)
            .max(18);
        let width_logical = ((longest as f32 * MONO_CELL_WIDTH_LOGICAL) + 24.0)
            .clamp(TOOLTIP_MIN_W_LOGICAL, TOOLTIP_MAX_W_LOGICAL);
        let w_px = (width_logical * scale).min(max_w_px);
        let chars_per_line = ((w_px / scale - 24.0) / MONO_CELL_WIDTH_LOGICAL)
            .floor()
            .max(8.0) as usize;
        let lines = self.display_lines(chars_per_line);
        let total_lines = lines.len();
        let line_h_px = LINE_HEIGHT_LOGICAL * scale;
        let pad_y_px = TOOLTIP_PAD_Y_LOGICAL * scale;
        let max_h_px = TOOLTIP_MAX_H_LOGICAL * scale;
        let max_visible = (((max_h_px - 2.0 * pad_y_px) / line_h_px).floor() as usize).max(1);
        let visible_lines = total_lines.min(max_visible).max(1);
        let h_px = (visible_lines as f32 * line_h_px + 2.0 * pad_y_px)
            .min(max_h_px)
            .round();
        let margin = 4.0 * scale;
        let x = anchor_rect_px[0]
            .min(pane_right - w_px - margin)
            .max(pane_left + margin)
            .round();
        let above_y = anchor_rect_px[1] - h_px - margin;
        let below_y = anchor_rect_px[1] + anchor_rect_px[3] + margin;
        let y = if above_y >= pane_top + margin {
            above_y
        } else if below_y + h_px <= pane_bottom - margin {
            below_y
        } else {
            below_y
                .min(pane_bottom - h_px - margin)
                .max(pane_top + margin)
        }
        .round();
        let panel_rect_px = [x, y, w_px.round().max(1.0), h_px.max(1.0)];
        let accent_rect_px = [x, y, TOOLTIP_ACCENT_W_LOGICAL * scale, panel_rect_px[3]];
        let content_x = x + (TOOLTIP_ACCENT_W_LOGICAL + 8.0) * scale;
        let content_y = y + pad_y_px;
        let content_w = (panel_rect_px[2] - (TOOLTIP_ACCENT_W_LOGICAL + 16.0) * scale).max(1.0);
        let content_h = (panel_rect_px[3] - 2.0 * pad_y_px).max(1.0);
        let start_line = (self.scroll_y.max(0.0).floor() as usize)
            .min(total_lines.saturating_sub(visible_lines));
        let max_scroll_lines = total_lines.saturating_sub(visible_lines) as f32;
        HoverTooltipLayout {
            border_rect_px: panel_rect_px,
            panel_rect_px,
            accent_rect_px,
            content_rect_px: [content_x, content_y, content_w, content_h],
            content_bounds_px: [
                content_x.round() as i32,
                content_y.round() as i32,
                (content_x + content_w).round() as i32,
                (content_y + content_h).round() as i32,
            ],
            line_height_px: line_h_px,
            chars_per_line,
            visible_lines,
            start_line,
            total_lines,
            max_scroll_lines,
            is_error_diagnostic: self
                .diagnostic_header
                .as_ref()
                .is_some_and(|h| h.severity == DiagnosticSeverity::Error),
        }
    }

    pub fn contains_px(&self, layout: &HoverTooltipLayout, x_px: f32, y_px: f32) -> bool {
        let [x, y, w, h] = layout.panel_rect_px;
        x_px >= x && x_px < x + w && y_px >= y && y_px < y + h
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lumen_core::{HoverBlock, HoverSpan};

    #[test]
    fn display_lines_wrap_paragraphs_and_highlight_metadata() {
        let mut tip = HoverTooltipState::new();
        tip.open(
            3,
            BufferId(1),
            0,
            (5, 2),
            vec![
                HoverBlock::Paragraph(vec![
                    HoverSpan::Bold("bold".to_string()),
                    HoverSpan::Plain(" and ".to_string()),
                    HoverSpan::InlineCode("code".to_string()),
                ]),
                HoverBlock::CodeBlock {
                    lang: Some("rust".to_string()),
                    code: "fn main() {}".to_string(),
                },
                HoverBlock::Divider,
            ],
            Some(HoverDiagnosticHeader {
                severity: DiagnosticSeverity::Error,
                message: "mismatched types".to_string(),
            }),
        );
        let lines = tip.display_lines(20);
        assert_eq!(lines[0].diagnostic, Some(DiagnosticSeverity::Error));
        assert!(
            lines
                .iter()
                .any(|l| l.is_code_block && l.code_language == Some(Language::Rust))
        );
        assert!(lines.iter().any(|l| l.is_divider));
        assert!(lines.iter().any(|l| {
            l.spans
                .iter()
                .any(|s| s.style == HoverInlineStyle::InlineCode && s.text.contains("code"))
        }));
    }

    #[test]
    fn layout_clamps_size_and_scrolling() {
        let mut tip = HoverTooltipState::new();
        let long_paragraph: String = (0..300).map(|i| format!("word{i} ")).collect();
        tip.open(
            1,
            BufferId(1),
            0,
            (10, 4),
            vec![HoverBlock::Paragraph(vec![HoverSpan::Plain(
                long_paragraph,
            )])],
            None,
        );
        let pane_editor = [0.0, 0.0, 1000.0, 600.0];
        let anchor = [100.0, 10.0, 40.0, 18.0];
        let layout = tip.layout(anchor, pane_editor, 1.0);
        assert!(layout.panel_rect_px[2] <= 560.0);
        assert!(layout.panel_rect_px[3] <= 260.0);
        // Near tab bar flips below the anchor.
        assert!(layout.panel_rect_px[1] >= anchor[1] + anchor[3]);
        assert!(layout.max_scroll_lines > 0.0);
        tip.scroll_by(5.0, layout.max_scroll_lines);
        assert!(tip.scroll_y > 0.0);
        tip.scroll_by(f32::NAN, layout.max_scroll_lines);
        assert!(tip.scroll_y.is_finite());
        tip.scroll_by(9999.0, layout.max_scroll_lines);
        assert_eq!(tip.scroll_y, layout.max_scroll_lines);
    }
}
