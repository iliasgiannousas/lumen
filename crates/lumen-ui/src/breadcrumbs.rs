use std::path::{Component, Path, PathBuf};

use lumen_core::OutlineSymbol;

use crate::editor_view::{LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL};

pub const BREADCRUMBS_HEIGHT_LOGICAL: f32 = 22.0;
pub const BREADCRUMBS_PAD_X_LOGICAL: f32 = 10.0;
pub const BREADCRUMBS_SEG_PAD_X_LOGICAL: f32 = 4.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreadcrumbSegmentKind {
    Directory,
    File,
    Symbol,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbSegment {
    pub label: String,
    pub kind: BreadcrumbSegmentKind,
    pub path: Option<PathBuf>,
    pub line: Option<usize>,
    pub utf16_col: Option<u32>,
    pub rect_px: [f32; 4],
    pub text_origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbSeparator {
    pub text: &'static str,
    pub origin_px: [f32; 2],
    pub bounds_px: [i32; 4],
}

#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbsLayout {
    pub bar_rect_px: [f32; 4],
    pub bottom_border_rect_px: [f32; 4],
    pub segments: Vec<BreadcrumbSegment>,
    pub separators: Vec<BreadcrumbSeparator>,
    pub formatted_text: String,
}

impl BreadcrumbsLayout {
    pub fn compute(
        bar_rect_px: [f32; 4],
        file_path: Option<&Path>,
        workspace_root: Option<&Path>,
        enclosing_symbols: &[&OutlineSymbol],
        scale_factor: f32,
    ) -> Option<Self> {
        let scale = sanitize_scale(scale_factor);
        let [bx, by, bw, bh] = sanitize_rect(bar_rect_px);
        if bw <= 0.0 || bh <= 0.0 {
            return None;
        }
        let border_h = if bh >= 1.0 { 1.0 } else { bh };
        let bottom_border_rect_px = [bx, by + (bh - border_h).max(0.0), bw, border_h];

        let mut raw_segments = build_raw_segments(file_path, workspace_root, enclosing_symbols);
        if raw_segments.is_empty() {
            return Some(Self {
                bar_rect_px: [bx, by, bw, bh],
                bottom_border_rect_px,
                segments: Vec::new(),
                separators: Vec::new(),
                formatted_text: String::new(),
            });
        }

        let pad_x_px = (BREADCRUMBS_PAD_X_LOGICAL * scale).round();
        let seg_pad_x_px = (BREADCRUMBS_SEG_PAD_X_LOGICAL * scale).round();
        let cell_w_px = MONO_CELL_WIDTH_LOGICAL * scale;
        let sep_w_px = 3.0 * cell_w_px; // " > "
        let avail_w_px = (bw - 2.0 * pad_x_px).max(0.0);

        let segment_width =
            |label: &str| -> f32 { label.chars().count() as f32 * cell_w_px + 2.0 * seg_pad_x_px };

        // Elide leading directory segments if total width exceeds available bar width,
        // keeping the file segment and enclosing symbol chain intact whenever possible.
        while raw_segments.len() > 1 {
            let total_w: f32 = raw_segments
                .iter()
                .map(|s| segment_width(&s.label))
                .sum::<f32>()
                + (raw_segments.len().saturating_sub(1) as f32) * sep_w_px;
            if total_w <= avail_w_px {
                break;
            }
            if raw_segments[0].kind == BreadcrumbSegmentKind::Directory {
                raw_segments.remove(0);
            } else if raw_segments.len() > 2
                && raw_segments[1].kind == BreadcrumbSegmentKind::Symbol
            {
                // Drop outermost symbol if path was already dropped.
                raw_segments.remove(0);
            } else {
                break;
            }
        }

        let text_top_px = by + ((bh - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
        let max_right_px = (bx + bw - pad_x_px).max(bx);

        let mut cursor_x = bx + pad_x_px;
        let mut segments = Vec::with_capacity(raw_segments.len());
        let mut separators = Vec::with_capacity(raw_segments.len().saturating_sub(1));
        let mut formatted_parts = Vec::with_capacity(raw_segments.len());

        for (idx, seg) in raw_segments.into_iter().enumerate() {
            if idx > 0 {
                let sep_x = cursor_x;
                let sep_end = (sep_x + sep_w_px).min(max_right_px);
                if sep_end <= sep_x {
                    break;
                }
                let origin_x = (sep_x + cell_w_px).min(sep_end);
                separators.push(BreadcrumbSeparator {
                    text: ">",
                    origin_px: [origin_x, text_top_px],
                    bounds_px: rect_bounds(sep_x, by, sep_end, by + bh),
                });
                cursor_x = sep_end;
            }

            let avail_for_seg = (max_right_px - cursor_x).max(0.0);
            if avail_for_seg <= 2.0 * seg_pad_x_px {
                break;
            }
            let max_chars = ((avail_for_seg - 2.0 * seg_pad_x_px) / cell_w_px)
                .floor()
                .max(0.0) as usize;
            if max_chars == 0 {
                break;
            }
            let label = truncate_label(&seg.label, max_chars);
            let seg_w =
                (label.chars().count() as f32 * cell_w_px + 2.0 * seg_pad_x_px).min(avail_for_seg);
            let seg_end = (cursor_x + seg_w).min(max_right_px);
            let text_origin_x = (cursor_x + seg_pad_x_px).min(seg_end);

            formatted_parts.push(label.clone());
            segments.push(BreadcrumbSegment {
                label,
                kind: seg.kind,
                path: seg.path,
                line: seg.line,
                utf16_col: seg.utf16_col,
                rect_px: [cursor_x, by, (seg_end - cursor_x).max(0.0), bh],
                text_origin_px: [text_origin_x, text_top_px],
                bounds_px: rect_bounds(cursor_x, by, seg_end, by + bh),
            });
            cursor_x = seg_end;
        }

        Some(Self {
            bar_rect_px: [bx, by, bw, bh],
            bottom_border_rect_px,
            segments,
            separators,
            formatted_text: formatted_parts.join(" > "),
        })
    }

    pub fn hit_test(&self, x_px: f32, y_px: f32) -> Option<usize> {
        if !x_px.is_finite() || !y_px.is_finite() {
            return None;
        }
        for (idx, seg) in self.segments.iter().enumerate() {
            let [rx, ry, rw, rh] = seg.rect_px;
            if rw > 0.0 && rh > 0.0 && x_px >= rx && x_px < rx + rw && y_px >= ry && y_px < ry + rh
            {
                return Some(idx);
            }
        }
        None
    }
}

struct RawSegment {
    label: String,
    kind: BreadcrumbSegmentKind,
    path: Option<PathBuf>,
    line: Option<usize>,
    utf16_col: Option<u32>,
}

fn build_raw_segments(
    file_path: Option<&Path>,
    workspace_root: Option<&Path>,
    enclosing_symbols: &[&OutlineSymbol],
) -> Vec<RawSegment> {
    let mut out = Vec::new();
    match file_path {
        Some(path) => {
            let (mut acc_path, display_rel) = match workspace_root
                .and_then(|root| path.strip_prefix(root).ok().map(|rel| (root, rel)))
            {
                Some((root, rel)) => (root.to_path_buf(), rel),
                None => (PathBuf::new(), path),
            };

            let mut normal_parts: Vec<(String, PathBuf)> = Vec::new();
            for comp in display_rel.components() {
                match comp {
                    Component::Normal(part) => {
                        acc_path.push(part);
                        normal_parts.push((part.to_string_lossy().into_owned(), acc_path.clone()));
                    }
                    Component::Prefix(_)
                    | Component::RootDir
                    | Component::CurDir
                    | Component::ParentDir => {
                        acc_path.push(comp.as_os_str());
                    }
                }
            }

            if normal_parts.is_empty() {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                out.push(RawSegment {
                    label: name,
                    kind: BreadcrumbSegmentKind::File,
                    path: Some(path.to_path_buf()),
                    line: None,
                    utf16_col: None,
                });
            } else {
                // If path wasn't under workspace_root and is deep, keep up to last 3 segments.
                let start = if workspace_root.is_none() && normal_parts.len() > 3 {
                    normal_parts.len() - 3
                } else {
                    0
                };
                let last_idx = normal_parts.len() - 1;
                for (idx, (part, seg_path)) in normal_parts.into_iter().enumerate() {
                    if idx < start {
                        continue;
                    }
                    let is_file = idx == last_idx;
                    out.push(RawSegment {
                        label: part,
                        kind: if is_file {
                            BreadcrumbSegmentKind::File
                        } else {
                            BreadcrumbSegmentKind::Directory
                        },
                        path: Some(if is_file {
                            path.to_path_buf()
                        } else {
                            seg_path
                        }),
                        line: None,
                        utf16_col: None,
                    });
                }
            }
        }
        None => {
            out.push(RawSegment {
                label: "untitled".to_string(),
                kind: BreadcrumbSegmentKind::File,
                path: None,
                line: None,
                utf16_col: None,
            });
        }
    }

    for sym in enclosing_symbols {
        if sym.name.is_empty() {
            continue;
        }
        out.push(RawSegment {
            label: sym.name.clone(),
            kind: BreadcrumbSegmentKind::Symbol,
            path: file_path.map(Path::to_path_buf),
            line: Some(sym.line),
            utf16_col: Some(sym.utf16_col),
        });
    }

    out
}

fn truncate_label(label: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if label.chars().count() <= max_chars {
        return label.to_string();
    }
    if max_chars <= 3 {
        return label.chars().take(max_chars).collect();
    }
    let mut out: String = label.chars().take(max_chars - 3).collect();
    out.push_str("...");
    out
}

fn sanitize_scale(scale_factor: f32) -> f32 {
    if !scale_factor.is_finite() || scale_factor <= 0.0 {
        1.0
    } else {
        scale_factor.clamp(0.1, 16.0)
    }
}

fn sanitize_rect(rect: [f32; 4]) -> [f32; 4] {
    let x = if rect[0].is_finite() { rect[0] } else { 0.0 };
    let y = if rect[1].is_finite() { rect[1] } else { 0.0 };
    let w = if rect[2].is_finite() && rect[2] > 0.0 {
        rect[2]
    } else {
        0.0
    };
    let h = if rect[3].is_finite() && rect[3] > 0.0 {
        rect[3]
    } else {
        0.0
    };
    [x, y, w, h]
}

fn rect_bounds(left: f32, top: f32, right: f32, bottom: f32) -> [i32; 4] {
    let l = left.round() as i32;
    let t = top.round() as i32;
    let r = (right.round() as i32).max(l);
    let b = (bottom.round() as i32).max(t);
    [l, t, r, b]
}
