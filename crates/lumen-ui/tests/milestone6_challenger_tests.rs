use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::{CommandId, Document, FileTree, ThemeConfig, WorkspaceIndex};
use lumen_ui::editor_view::{EditorView, LayoutMetrics};
use lumen_ui::palette::{PaletteAction, PaletteMode, PaletteState};
use lumen_ui::search_overlay::SearchOverlayState;
use lumen_ui::sidebar::{SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout};
use lumen_ui::tabs::TabBarLayout;
use lumen_ui::theme::{
    ACCENT_SOFT, BORDER, CANVAS_BG, ResolvedTheme, SURFACE, TEXT_MUTED, TEXT_PRIMARY,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_ui_m6_ch_{prefix}_{}_{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn assert_rect_valid(rect: [f32; 4], name: &str) {
    for (i, v) in rect.iter().enumerate() {
        assert!(v.is_finite(), "{name}[{i}] is not finite: {v}");
    }
    assert!(rect[2] >= 0.0, "{name} width negative: {}", rect[2]);
    assert!(rect[3] >= 0.0, "{name} height negative: {}", rect[3]);
}

fn assert_bounds_valid(bounds: [i32; 4], name: &str) {
    assert!(
        bounds[0] <= bounds[2],
        "{name} horizontal TextBounds inverted: left={} > right={}",
        bounds[0],
        bounds[2]
    );
    assert!(
        bounds[1] <= bounds[3],
        "{name} vertical TextBounds inverted: top={} > bottom={}",
        bounds[1],
        bounds[3]
    );
}

#[test]
fn extreme_window_sizes_dpi_and_font_zoom_have_valid_geometry_and_bounds() {
    let dir = TempDirGuard::new("extreme_geo");
    fs::write(dir.path.join("a.rs"), "fn a() {}\n").unwrap();
    fs::write(dir.path.join("b.rs"), "fn b() {}\n").unwrap();
    let tree = FileTree::new(&dir.path);
    let mut index = WorkspaceIndex::new(&dir.path);
    let doc = Document::from_text("hello world\nsecond line");

    let mut palette_files = PaletteState::new();
    palette_files.open(PaletteMode::Files, &mut index);
    let mut palette_cmds = PaletteState::new();
    palette_cmds.open(PaletteMode::Commands, &mut index);
    let mut search = SearchOverlayState::new();
    search.open(&doc);

    let tabs = vec![
        lumen_core::TabInfo {
            index: 0,
            tab_id: 1,
            file_name: "a.rs".to_string(),
            is_dirty: false,
            is_active: true,
        },
        lumen_core::TabInfo {
            index: 1,
            tab_id: 2,
            file_name: "very_long_tab_name_for_small_viewports.rs".to_string(),
            is_dirty: true,
            is_active: false,
        },
    ];

    let sizes = [(0, 0), (1, 1), (100, 80), (320, 200), (3840, 2160)];
    let scales = [1.0, 1.5, 2.0];
    let fonts = [(8.0, 10.0), (18.0, 26.0), (48.0, 72.0)];

    for &(w, h) in &sizes {
        for &scale in &scales {
            for &(font_size, line_height) in &fonts {
                for &sidebar_visible in &[false, true] {
                    for &show_line_numbers in &[false, true] {
                        for &show_status_bar in &[false, true] {
                            let mut view = EditorView::new(w, h, scale);
                            view.set_sidebar(sidebar_visible, 240.0);
                            view.set_show_line_numbers(show_line_numbers);
                            view.set_show_status_bar(show_status_bar, 100);
                            view.set_font_metrics(font_size, line_height, 100);

                            let m: LayoutMetrics = view.metrics(100);
                            assert!(m.editor_bottom_y_px >= m.editor_top_y_px);
                            assert_rect_valid(m.sidebar_rect_px, "sidebar_rect_px");
                            assert_rect_valid(m.sidebar_border_rect_px, "sidebar_border_rect_px");
                            assert_rect_valid(
                                m.sidebar_resize_handle_rect_px,
                                "sidebar_resize_handle_rect_px",
                            );
                            assert_rect_valid(m.tab_bar_rect_px, "tab_bar_rect_px");
                            assert_rect_valid(m.gutter_rect_px, "gutter_rect_px");
                            assert_rect_valid(m.gutter_border_rect_px, "gutter_border_rect_px");
                            assert_rect_valid(m.editor_canvas_rect_px, "editor_canvas_rect_px");
                            assert_rect_valid(m.status_bar_rect_px, "status_bar_rect_px");

                            let tab_layout =
                                TabBarLayout::compute(&tabs, m.screen_w_px, m.scale_factor);
                            assert_rect_valid(tab_layout.bar_rect_px, "tab_layout.bar_rect_px");
                            for item in &tab_layout.items {
                                assert_rect_valid(item.rect_px, "tab_item.rect_px");
                                assert_bounds_valid(item.bounds_px, "tab_item.bounds_px");
                            }

                            if let Some(sb) = SidebarLayout::compute(&tree, &m, None) {
                                assert_rect_valid(sb.panel_rect_px, "sb.panel_rect_px");
                                assert_rect_valid(sb.border_rect_px, "sb.border_rect_px");
                                assert_bounds_valid(sb.bounds_px, "sb.bounds_px");
                                for row in &sb.rows {
                                    assert_rect_valid(row.rect_px, "sb.row.rect_px");
                                    assert!(row.text_origin_px[0].is_finite());
                                    assert!(row.text_origin_px[1].is_finite());
                                }
                            }

                            for pal in [&palette_files, &palette_cmds] {
                                if let Some(pl) =
                                    pal.layout(m.screen_w_px, m.screen_h_px, m.scale_factor)
                                {
                                    assert_rect_valid(pl.panel_rect_px, "pl.panel_rect_px");
                                    assert_rect_valid(pl.border_rect_px, "pl.border_rect_px");
                                    assert_rect_valid(pl.divider_rect_px, "pl.divider_rect_px");
                                    if let Some(bar) = pl.selected_bar_rect_px {
                                        assert_rect_valid(bar, "pl.selected_bar_rect_px");
                                    }
                                    assert_bounds_valid(pl.panel_bounds_px, "pl.panel_bounds_px");
                                }
                            }

                            if let Some(sl) = search.layout(&m) {
                                assert_rect_valid(sl.panel_rect_px, "sl.panel_rect_px");
                                assert_rect_valid(sl.border_rect_px, "sl.border_rect_px");
                                assert_bounds_valid(sl.input_bounds_px, "sl.input_bounds_px");
                                assert_bounds_valid(sl.counter_bounds_px, "sl.counter_bounds_px");
                                assert_bounds_valid(sl.panel_bounds_px, "sl.panel_bounds_px");
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn pixel_to_line_col_and_caret_rect_roundtrip_across_sidebar_resizes_and_scales() {
    let doc = Document::from_text("fn main() {\n    let x = 42;\n    println!(\"{x}\");\n}\n");
    let total_lines = doc.len_lines();

    for &scale in &[1.0, 1.5, 2.0] {
        for &sidebar_width in &[160.0, 240.0, 357.0, 480.0] {
            for &show_line_numbers in &[true, false] {
                for &(font_size, line_height) in &[(14.0, 20.0), (18.0, 26.0), (48.0, 72.0)] {
                    let mut view = EditorView::new(2400, 1600, scale);
                    view.set_sidebar(true, sidebar_width);
                    view.set_show_line_numbers(show_line_numbers);
                    view.set_font_metrics(font_size, line_height, total_lines);

                    let m = view.metrics(total_lines);
                    let cell_w = view.mono_cell_width_logical();

                    // Sidebar border and resize handle boundaries.
                    let border_x = m.sidebar_w_px;
                    assert!(!m.contains_sidebar(border_x, m.editor_top_y_px + 5.0));
                    assert!(!m.contains_editor_area(border_x, m.editor_top_y_px + 5.0));
                    assert!(m.contains_sidebar_resize_handle(border_x, m.editor_top_y_px + 5.0));
                    assert!(m.contains_editor_area(border_x + 1.0, m.editor_top_y_px + 5.0));

                    for line in 0..total_lines {
                        let line_len = doc.line_len_chars(line);
                        for col in 0..=line_len {
                            let adv = col as f32 * cell_w;
                            let caret = view
                                .caret_rect_px(line, adv, total_lines)
                                .expect("caret visible on 2400x1600");
                            let hit_x = caret[0] as f64;
                            let hit_y = (caret[1] + caret[3] * 0.5) as f64;
                            assert_eq!(
                                view.pixel_to_line_col(&doc, hit_x, hit_y),
                                (line, col),
                                "round-trip mismatch at scale={scale}, sb={sidebar_width}, ln={show_line_numbers}, font={font_size}, ({line},{col})"
                            );
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn palette_gt_backspace_gt_roundtrip_and_direct_commands_backspace() {
    let dir = TempDirGuard::new("pal_gt");
    fs::write(dir.path.join("alpha.rs"), "").unwrap();
    let mut index = WorkspaceIndex::new(&dir.path);

    let mut pal = PaletteState::new();
    pal.open(PaletteMode::Files, &mut index);
    assert_eq!(pal.mode(), PaletteMode::Files);

    // `>` switches to Commands, `Backspace` switches back to Files, `>` switches back to Commands.
    assert_eq!(pal.handle_text(">", &mut index), PaletteAction::Redraw);
    assert_eq!(pal.mode(), PaletteMode::Commands);
    assert!(pal.entered_commands_via_gt());

    assert_eq!(pal.handle_backspace(&mut index), PaletteAction::Redraw);
    assert_eq!(pal.mode(), PaletteMode::Files);
    assert!(!pal.entered_commands_via_gt());

    assert_eq!(pal.handle_text(">quit", &mut index), PaletteAction::Redraw);
    assert_eq!(pal.mode(), PaletteMode::Commands);
    assert_eq!(pal.query(), "quit");
    assert_eq!(pal.command_matches()[0].entry.id, CommandId::AppQuit);

    // Direct Ctrl+Shift+P Commands mode does NOT switch to Files on Backspace when empty.
    pal.open(PaletteMode::Commands, &mut index);
    assert!(!pal.entered_commands_via_gt());
    assert_eq!(pal.handle_backspace(&mut index), PaletteAction::None);
    assert_eq!(pal.mode(), PaletteMode::Commands);
}

#[test]
fn resolved_theme_rejects_spaces_and_bad_hex_per_field() {
    let cfg = ThemeConfig {
        canvas_bg: Some("#123".to_string()),
        surface: Some("#12345678".to_string()),
        border: Some("123456".to_string()),
        text_primary: Some("#GGGGGG".to_string()),
        text_muted: Some("#64748B".to_string()),
        accent: Some("#112233".to_string()),
        accent_soft: Some("#FDE68A".to_string()),
        ..Default::default()
    };
    let (resolved, warnings) = ResolvedTheme::from_config_with_warnings(&cfg);
    assert_eq!(warnings.len(), 4);
    assert_eq!(resolved.canvas_bg, CANVAS_BG);
    assert_eq!(resolved.surface, SURFACE);
    assert_eq!(resolved.border, BORDER);
    assert_eq!(resolved.text_primary, TEXT_PRIMARY);
    assert_eq!(resolved.text_muted, TEXT_MUTED);
    assert_eq!(resolved.accent.to_srgb_bytes(), [0x11, 0x22, 0x33]);
    assert_eq!(resolved.accent_soft, ACCENT_SOFT);

    // Sidebar row height constant sanity
    assert_eq!(SIDEBAR_ROW_HEIGHT_LOGICAL, 22.0);
}
