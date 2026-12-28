use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{CommandId, Document, FileTree, ThemeConfig, WorkspaceIndex};
use lumen_ui::editor_view::{
    EditorView, FONT_SIZE_LOGICAL, FocusTarget, LINE_HEIGHT_LOGICAL, MONO_CELL_WIDTH_LOGICAL,
    STATUS_BAR_HEIGHT_LOGICAL, TAB_BAR_HEIGHT_LOGICAL, TEXT_PAD_X_LOGICAL, TOP_PAD_LOGICAL,
    compute_highlight_rect_px, compute_underline_rect_px,
};
use lumen_ui::palette::{MAX_PALETTE_RESULTS, PaletteAction, PaletteMode, PaletteState};
use lumen_ui::quick_open::{QuickOpenAction, QuickOpenState};
use lumen_ui::sidebar::{
    SIDEBAR_DEFAULT_WIDTH_LOGICAL, SIDEBAR_MAX_WIDTH_LOGICAL, SIDEBAR_MIN_WIDTH_LOGICAL,
    SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout, SidebarRowRole,
};
use lumen_ui::theme::{
    ACCENT, ACCENT_SOFT, BORDER, CANVAS_BG, ResolvedTheme, SURFACE, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("lumen_ui_m6_{prefix}_{}_{id}", std::process::id()));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

#[test]
fn layout_metrics_and_editor_view_sidebar_gutter_statusbar_and_dpi() {
    let mut view = EditorView::new(1280, 720, 1.0);
    assert_eq!(FocusTarget::default(), FocusTarget::Editor);
    assert_eq!(view.font_size_logical(), FONT_SIZE_LOGICAL);
    assert_eq!(view.line_height_logical(), LINE_HEIGHT_LOGICAL);
    assert!((view.mono_cell_width_logical() - MONO_CELL_WIDTH_LOGICAL).abs() < 1e-6);
    assert!(!view.sidebar_visible());
    assert_eq!(view.sidebar_width_logical(), SIDEBAR_DEFAULT_WIDTH_LOGICAL);
    assert!(view.show_line_numbers());
    assert!(view.show_status_bar());

    // Default closed sidebar: editor starts at x=0.
    let m_closed = view.metrics(100);
    assert!(!m_closed.sidebar_visible);
    assert_eq!(m_closed.sidebar_w_px, 0.0);
    assert_eq!(m_closed.gutter_rect_px[0], 0.0);
    assert!(!m_closed.contains_sidebar(10.0, 100.0));
    assert!(!m_closed.contains_sidebar_resize_handle(0.0, 100.0));
    assert!(m_closed.contains_editor_area(10.0, 100.0));
    assert!(view.is_in_editor_area(100, 10.0, 100.0));

    // Width clamping below min and above max.
    view.set_sidebar(true, 50.0);
    assert_eq!(view.sidebar_width_logical(), SIDEBAR_MIN_WIDTH_LOGICAL);
    view.set_sidebar(true, 999.0);
    assert_eq!(view.sidebar_width_logical(), SIDEBAR_MAX_WIDTH_LOGICAL);
    view.set_sidebar(true, f32::NAN);
    assert_eq!(view.sidebar_width_logical(), SIDEBAR_DEFAULT_WIDTH_LOGICAL);

    // Open sidebar at 240px @ 1.5x DPI.
    let mut hidpi = EditorView::new(1920, 1080, 1.5);
    hidpi.set_sidebar(true, 240.0);
    hidpi.set_font_metrics(18.0, 26.0, 100);
    let m = hidpi.metrics(100);
    assert_eq!(m.sidebar_w_px, 360.0);
    assert_eq!(
        m.sidebar_rect_px,
        [
            0.0,
            m.editor_top_y_px,
            360.0,
            m.editor_bottom_y_px - m.editor_top_y_px
        ]
    );
    assert_eq!(
        m.sidebar_border_rect_px,
        [
            360.0,
            m.editor_top_y_px,
            1.0,
            m.editor_bottom_y_px - m.editor_top_y_px
        ]
    );
    assert_eq!(m.gutter_rect_px[0], 361.0);
    assert_eq!(
        m.text_origin_x_px,
        m.gutter_rect_px[0] + m.gutter_w_px + 1.0 + (TEXT_PAD_X_LOGICAL * 1.5).round()
    );

    // Hit-test boundaries around sidebar, resize handle, and editor area.
    assert!(m.contains_sidebar(100.0, m.editor_top_y_px + 10.0));
    assert!(!m.contains_sidebar(360.0, m.editor_top_y_px + 10.0));
    assert!(!m.contains_editor_area(100.0, m.editor_top_y_px + 10.0));
    assert!(!m.contains_editor_area(360.0, m.editor_top_y_px + 10.0));
    assert!(m.contains_editor_area(361.0, m.editor_top_y_px + 10.0));
    assert!(m.contains_sidebar_resize_handle(359.0, m.editor_top_y_px + 10.0));
    assert!(m.contains_sidebar_resize_handle(361.0, m.editor_top_y_px + 10.0));
    assert!(!m.contains_sidebar_resize_handle(350.0, m.editor_top_y_px + 10.0));
    assert!(!m.contains_sidebar(100.0, 5.0)); // tab bar excluded

    // Hide line numbers and status bar.
    hidpi.set_show_line_numbers(false);
    hidpi.set_show_status_bar(false, 100);
    let m_clean = hidpi.metrics(100);
    assert_eq!(m_clean.gutter_w_px, 0.0);
    assert_eq!(m_clean.gutter_border_rect_px[2], 0.0);
    assert_eq!(m_clean.editor_canvas_rect_px[0], 361.0);
    assert_eq!(
        m_clean.text_origin_x_px,
        361.0 + (TEXT_PAD_X_LOGICAL * 1.5).round()
    );
    assert_eq!(m_clean.status_h_px, 0.0);
    assert_eq!(m_clean.editor_bottom_y_px, 1080.0);
    assert!(
        (hidpi.editor_height_logical() - (1080.0 - TAB_BAR_HEIGHT_LOGICAL * 1.5) / 1.5).abs()
            < 1e-4
    );

    // Dynamic font metrics drive pixel_to_line_col, caret_rect_px, highlight, and underline rects.
    let doc = Document::from_text("abcdef\n012345\nxyz");
    let cell_w = hidpi.mono_cell_width_logical();
    assert!((cell_w - 10.8).abs() < 1e-5);
    let caret = hidpi.caret_rect_px(1, 2.0 * cell_w, 3).unwrap();
    assert!((caret[0] - (m_clean.text_origin_x_px + 2.0 * cell_w * 1.5)).abs() < 1e-4);
    assert!((caret[1] - (m_clean.editor_top_y_px + (TOP_PAD_LOGICAL + 26.0) * 1.5)).abs() < 1e-4);
    assert!((caret[3] - 26.0 * 1.5).abs() < 1e-4);

    let click_x = (m_clean.text_origin_x_px + 3.0 * cell_w * 1.5) as f64;
    let click_y = (m_clean.editor_top_y_px + (TOP_PAD_LOGICAL + 1.5 * 26.0) * 1.5) as f64;
    assert_eq!(hidpi.pixel_to_line_col(&doc, click_x, click_y), (1, 3));

    let hl = compute_highlight_rect_px(&hidpi, 1, 0.0, 2.0 * cell_w, 3).unwrap();
    assert!((hl[3] - 26.0 * 1.5).abs() < 1e-4);
    let ul = compute_underline_rect_px(&hidpi, 1, 0.0, 0.0, 3).unwrap();
    assert!((ul[2] - cell_w * 1.5).abs() < 1e-4);
}

#[test]
fn editor_view_status_bar_toggle_clamps_scroll_and_preserves_2x_metrics() {
    let mut view = EditorView::new(1000, 400, 2.0);
    view.set_font_metrics(18.0, 26.0, 40);
    view.set_scroll_y_logical(10_000.0, 40);
    let max_with_status = view.max_scroll_logical(40);
    assert_eq!(view.scroll_y_logical(), max_with_status);

    // Hiding status bar increases editor height, decreasing max_scroll -> scroll clamps down.
    view.set_show_status_bar(false, 40);
    let max_without_status = view.max_scroll_logical(40);
    assert!(max_without_status < max_with_status);
    assert!((max_with_status - max_without_status - STATUS_BAR_HEIGHT_LOGICAL).abs() < 0.6);
    assert_eq!(view.scroll_y_logical(), max_without_status);
}

#[test]
fn sidebar_layout_prefixes_roles_slicing_and_hit_testing() {
    let dir = TempDirGuard::new("sidebar");
    let src_dir = dir.path.join("src");
    fs::create_dir_all(&src_dir).unwrap();
    let main_rs = src_dir.join("main.rs");
    let lib_rs = src_dir.join("lib.rs");
    let readme = dir.path.join("README.md");
    fs::write(&main_rs, "fn main() {}").unwrap();
    fs::write(&lib_rs, "pub fn x() {}").unwrap();
    fs::write(&readme, "# Lumen").unwrap();

    let mut tree = FileTree::new(&dir.path);
    // Initially collapsed: row 0 is `src`, row 1 is `README.md`.
    let mut view = EditorView::new(1280, 720, 1.5);
    assert!(SidebarLayout::compute(&tree, &view.metrics(10), Some(&main_rs)).is_none());

    view.set_sidebar(true, 240.0);
    let metrics = view.metrics(10);
    let layout = SidebarLayout::compute(&tree, &metrics, Some(&readme)).unwrap();
    assert_eq!(layout.rows.len(), 2);
    assert_eq!(layout.rows[0].prefix, "▸ ");
    assert_eq!(layout.rows[0].role, SidebarRowRole::Directory);
    assert!(layout.rows[0].is_selected);
    assert!(layout.selected_bg_rect_px.is_some());
    assert!(layout.selected_accent_rect_px.is_some());
    assert_eq!(layout.rows[1].prefix, "  ");
    assert_eq!(layout.rows[1].role, SidebarRowRole::ActiveFile);

    // Expand `src` and select `main.rs` via reveal_path.
    assert!(tree.reveal_path(&main_rs));
    let layout_exp = SidebarLayout::compute(&tree, &metrics, Some(&main_rs)).unwrap();
    assert_eq!(layout_exp.rows[0].prefix, "▾ ");
    assert_eq!(layout_exp.rows[0].role, SidebarRowRole::Directory);
    let main_row = layout_exp
        .rows
        .iter()
        .find(|r| r.name == "main.rs")
        .unwrap();
    assert_eq!(main_row.prefix, "  ");
    assert_eq!(main_row.role, SidebarRowRole::ActiveFile);
    assert!(main_row.is_selected);
    assert!(main_row.text_origin_px[0] > layout_exp.rows[0].text_origin_px[0]);

    // Hit testing maps y_px accurately at 1.5x DPI.
    let row_h = SIDEBAR_ROW_HEIGHT_LOGICAL * 1.5;
    assert_eq!(
        SidebarLayout::row_at_y(
            &metrics,
            tree.scroll_offset(),
            tree.rows().len(),
            metrics.editor_top_y_px + 2.0
        ),
        Some(0)
    );
    assert_eq!(
        SidebarLayout::row_at_y(
            &metrics,
            tree.scroll_offset(),
            tree.rows().len(),
            metrics.editor_top_y_px + row_h + 2.0
        ),
        Some(1)
    );
    assert_eq!(
        SidebarLayout::row_at_y(
            &metrics,
            tree.scroll_offset(),
            tree.rows().len(),
            metrics.editor_top_y_px - 1.0
        ),
        None
    );
    assert_eq!(
        SidebarLayout::row_at_y(
            &metrics,
            tree.scroll_offset(),
            tree.rows().len(),
            metrics.editor_bottom_y_px
        ),
        None
    );

    // Small viewport slicing & scroll offset clamping.
    let mut many_dir = TempDirGuard::new("sidebar_scroll");
    for i in 0..30 {
        fs::write(many_dir.path.join(format!("f_{i:02}.txt")), "").unwrap();
    }
    let mut many_tree = FileTree::new(&many_dir.path);
    let mut small_view = EditorView::new(800, 142, 1.0); // 28 tab + 26 status = 54 -> 88px editor -> 4 rows
    small_view.set_sidebar(true, 200.0);
    let small_m = small_view.metrics(1);
    assert_eq!(SidebarLayout::max_visible_rows(&small_m), 4);
    many_tree.select(10);
    many_tree.ensure_selected_visible(4);
    let small_layout = SidebarLayout::compute(&many_tree, &small_m, None).unwrap();
    assert_eq!(small_layout.rows.len(), 4);
    assert_eq!(small_layout.scroll_offset, 7);
    assert_eq!(
        SidebarLayout::row_at_y(
            &small_m,
            many_tree.scroll_offset(),
            many_tree.rows().len(),
            small_m.editor_top_y_px + 1.0
        ),
        Some(7)
    );
    // Row 4 is outside max_visible_rows (88px fits 4*22=88px).
    assert_eq!(
        SidebarLayout::row_at_y(
            &small_m,
            many_tree.scroll_offset(),
            many_tree.rows().len(),
            small_m.editor_top_y_px + 89.0
        ),
        None
    );
    let _ = &mut many_dir;
}

#[test]
fn palette_state_modes_gt_switching_execution_and_quick_open_compat() {
    let dir = TempDirGuard::new("palette");
    fs::write(dir.path.join("alpha.rs"), "").unwrap();
    fs::write(dir.path.join("beta.rs"), "").unwrap();
    let mut index = WorkspaceIndex::new(&dir.path);

    let mut palette = PaletteState::new();
    assert!(!palette.is_open());

    // Ctrl+P opens Files mode.
    assert_eq!(
        palette.toggle_mode(PaletteMode::Files, &mut index),
        PaletteAction::Redraw
    );
    assert_eq!(palette.mode(), PaletteMode::Files);
    assert_eq!(palette.file_matches().len(), 2);

    // Typing `>` switches seamlessly to Commands mode; typing query filters commands.
    assert_eq!(
        palette.handle_text(">zoom in", &mut index),
        PaletteAction::Redraw
    );
    assert_eq!(palette.mode(), PaletteMode::Commands);
    assert!(palette.entered_commands_via_gt());
    assert_eq!(palette.query(), "zoom in");
    assert_eq!(palette.command_matches()[0].entry.id, CommandId::ViewZoomIn);

    // Clearing query back to empty and pressing Backspace switches back to Files mode.
    for _ in 0.."zoom in".len() {
        assert_eq!(palette.handle_backspace(&mut index), PaletteAction::Redraw);
    }
    assert_eq!(palette.mode(), PaletteMode::Commands);
    assert_eq!(palette.query(), "");
    assert_eq!(palette.handle_backspace(&mut index), PaletteAction::Redraw);
    assert_eq!(palette.mode(), PaletteMode::Files);
    assert!(!palette.entered_commands_via_gt());

    // Ctrl+Shift+P switches from Files directly to Commands mode; pressing again closes.
    assert_eq!(
        palette.toggle_mode(PaletteMode::Commands, &mut index),
        PaletteAction::Redraw
    );
    assert_eq!(palette.mode(), PaletteMode::Commands);
    assert_eq!(
        palette.command_matches().len(),
        lumen_core::builtin_commands().len()
    );
    assert_eq!(
        palette.toggle_mode(PaletteMode::Commands, &mut index),
        PaletteAction::Closed
    );
    assert!(!palette.is_open());

    // Executing a command via Enter closes palette BEFORE returning ExecuteCommand.
    palette.open(PaletteMode::Commands, &mut index);
    assert_eq!(
        palette.handle_text("Quick Open", &mut index),
        PaletteAction::Redraw
    );
    assert_eq!(
        palette.handle_enter(),
        PaletteAction::ExecuteCommand(CommandId::FileQuickOpen)
    );
    assert!(!palette.is_open());

    // QuickOpenState compatibility wrapper ignores `>` mode switching.
    let mut qo = QuickOpenState::new();
    qo.open(&mut index);
    assert_eq!(qo.handle_text(">", &mut index), QuickOpenAction::Redraw);
    assert_eq!(qo.query(), ">");
    assert_eq!(MAX_PALETTE_RESULTS, 10);
}

#[test]
fn resolved_theme_valid_hex_and_partial_invalid_fallback() {
    let default_theme = ResolvedTheme::from_config(&ThemeConfig::default());
    assert_eq!(default_theme.canvas_bg, CANVAS_BG);
    assert_eq!(default_theme.surface, SURFACE);
    assert_eq!(default_theme.border, BORDER);
    assert_eq!(default_theme.text_primary, TEXT_PRIMARY);
    assert_eq!(default_theme.text_muted, TEXT_MUTED);
    assert_eq!(default_theme.text_secondary, TEXT_SECONDARY);
    assert_eq!(default_theme.accent, ACCENT);
    assert_eq!(default_theme.accent_soft, ACCENT_SOFT);

    let custom = ThemeConfig {
        canvas_bg: Some("#112233".to_string()),
        surface: Some("not-a-hex".to_string()),
        border: Some("#AABBCC".to_string()),
        text_primary: Some("#FFF".to_string()), // invalid short hex -> fallback
        text_muted: Some("#12345678".to_string()), // invalid alpha hex -> fallback
        accent: Some("#00FFAA".to_string()),
        accent_soft: Some("".to_string()),
        ..Default::default()
    };
    let resolved = ResolvedTheme::from_config(&custom);
    assert_eq!(resolved.canvas_bg.to_srgb_bytes(), [0x11, 0x22, 0x33]);
    assert_eq!(resolved.surface, SURFACE);
    assert_eq!(resolved.border.to_srgb_bytes(), [0xAA, 0xBB, 0xCC]);
    assert_eq!(resolved.text_primary, TEXT_PRIMARY);
    assert_eq!(resolved.text_muted, TEXT_MUTED);
    assert_eq!(resolved.accent.to_srgb_bytes(), [0x00, 0xFF, 0xAA]);
    assert_eq!(resolved.accent_soft, ACCENT_SOFT);
    assert_eq!(
        resolved.highlight_color(lumen_core::HighlightKind::Keyword),
        resolved.accent
    );
    assert_eq!(
        resolved.highlight_color(lumen_core::HighlightKind::Type),
        resolved.accent_soft
    );
    assert_eq!(
        resolved.highlight_color(lumen_core::HighlightKind::Comment),
        resolved.text_muted
    );
    assert_eq!(
        resolved.highlight_color(lumen_core::HighlightKind::Variable),
        resolved.text_primary
    );
}
