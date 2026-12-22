use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use lumen_core::Document;
use lumen_ui::editor_view::{
    EditorView, LINE_HEIGHT_LOGICAL, LspStatus, MONO_CELL_WIDTH_LOGICAL, TEXT_PAD_X_LOGICAL,
    TOP_PAD_LOGICAL, compute_underline_rect_px, format_status_bar, format_status_bar_with_lsp,
    resolve_workspace_root, sanitize_single_line_message, virtual_text_fits_viewport,
};
use lumen_ui::theme::{
    DIAG_ERROR, DIAG_INFO, DIAG_VIRTUAL_ERROR, DIAG_VIRTUAL_WARNING, DIAG_WARNING, ThemeColor,
    srgb_channel_to_linear,
};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(1);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_ui_lsp_int_{prefix}_{}_{}",
            std::process::id(),
            id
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

#[test]
fn lsp_status_labels_and_status_bar_formatting_preserve_legacy_contract() {
    assert_eq!(LspStatus::default(), LspStatus::Off);

    let label_cases = [
        (LspStatus::Off, "LSP: off"),
        (LspStatus::Starting, "LSP: starting"),
        (LspStatus::Ready { error_count: 0 }, "LSP: ready"),
        (LspStatus::Ready { error_count: 1 }, "LSP: err (1)"),
        (LspStatus::Ready { error_count: 12 }, "LSP: err (12)"),
        (LspStatus::Error, "LSP: err"),
    ];
    for (status, expected) in label_cases {
        assert_eq!(status.label(), expected);
    }

    let dir = TempDirGuard::new("status_bar");
    let file = dir.path.join("sample.rs");
    fs::write(&file, "fn main() {\n    let x = 1;\n}\n").unwrap();
    let mut doc = Document::open_file(&file).unwrap();
    doc.set_cursor_line_col(1, 4);

    // Exact backward-compatible format_status_bar output untouched.
    assert_eq!(
        format_status_bar(&doc),
        "LUMEN | sample.rs | Rust | Ln 2, Col 5 | UTF-8"
    );

    // Without fallback diagnostic.
    assert_eq!(
        format_status_bar_with_lsp(&doc, &LspStatus::Off, None),
        "LUMEN | sample.rs | Rust | Ln 2, Col 5 | UTF-8 | LSP: off"
    );
    assert_eq!(
        format_status_bar_with_lsp(&doc, &LspStatus::Ready { error_count: 0 }, None),
        "LUMEN | sample.rs | Rust | Ln 2, Col 5 | UTF-8 | LSP: ready"
    );

    // With fallback diagnostic sanitized onto a single line.
    assert_eq!(
        format_status_bar_with_lsp(
            &doc,
            &LspStatus::Ready { error_count: 3 },
            Some("  mismatched types\r\n\texpected `u32`, found `&str`  ")
        ),
        "LUMEN | sample.rs | Rust | Ln 2, Col 5 | UTF-8 | LSP: err (3) | mismatched types expected `u32`, found `&str`"
    );

    // Whitespace-only fallback diagnostic is omitted.
    assert_eq!(
        format_status_bar_with_lsp(&doc, &LspStatus::Error, Some(" \r\n\t ")),
        "LUMEN | sample.rs | Rust | Ln 2, Col 5 | UTF-8 | LSP: err"
    );
}

#[test]
fn center_on_line_handles_top_middle_bottom_and_hidpi_clamping() {
    // 1x scale: 800x254 -> tab=28px, status=26px, editor_height_logical = 200.0
    let mut view = EditorView::new(800, 254, 1.0);
    let total_lines = 100;

    // Top clamping: line 0 centers above 0 -> clamped to 0.0
    view.center_on_line(0, total_lines);
    assert_eq!(view.scroll_y_logical(), 0.0);
    assert!(view.visible_line_range(total_lines).contains(&0));

    // Middle centering: line 50 centered in 200px viewport
    view.center_on_line(50, total_lines);
    let expected_mid =
        TOP_PAD_LOGICAL + 50.5 * LINE_HEIGHT_LOGICAL - view.editor_height_logical() * 0.5;
    assert!((view.scroll_y_logical() - expected_mid).abs() < 1e-4);
    let range = view.visible_line_range(total_lines);
    assert!(range.contains(&50));
    assert!(range.start < 50 && range.end > 51);

    // Bottom clamping: last line (and beyond-EOF line) clamped to max_scroll_logical
    let max_scroll = view.max_scroll_logical(total_lines);
    view.center_on_line(99, total_lines);
    assert_eq!(view.scroll_y_logical(), max_scroll);
    assert!(view.visible_line_range(total_lines).contains(&99));

    view.center_on_line(9999, total_lines);
    assert_eq!(view.scroll_y_logical(), max_scroll);

    // HiDPI 2x scale: 1600x508 -> tab=56px, status=52px, editor_height_logical = 200.0
    let mut hidpi_view = EditorView::new(1600, 508, 2.0);
    hidpi_view.center_on_line(40, total_lines);
    let expected_hidpi =
        TOP_PAD_LOGICAL + 40.5 * LINE_HEIGHT_LOGICAL - hidpi_view.editor_height_logical() * 0.5;
    assert!((hidpi_view.scroll_y_logical() - expected_hidpi).abs() < 1e-4);
    assert!(hidpi_view.visible_line_range(total_lines).contains(&40));
}

#[test]
fn compute_underline_rect_px_handles_scaling_clipping_offscreen_and_min_width() {
    // 1x scale: height=254 -> tab=28, status=26, editor_bottom=228
    let view_1x = EditorView::new(800, 254, 1.0);
    let m1 = view_1x.metrics(20);
    let r1 = compute_underline_rect_px(&view_1x, 0, 10.0, 40.0, 20).unwrap();
    assert!((r1[0] - (m1.text_origin_x_px + 10.0)).abs() < 1e-4);
    assert!(
        (r1[1] - (m1.editor_top_y_px + TOP_PAD_LOGICAL + LINE_HEIGHT_LOGICAL - 2.0)).abs() < 1e-4
    );
    assert!((r1[2] - 30.0).abs() < 1e-4);
    assert_eq!(r1[3], 2.0); // 2px physical height at 1x

    // 2x HiDPI scale: height=508 -> tab=56, status=52, editor_bottom=456
    let mut view_2x = EditorView::new(800, 508, 2.0);
    let m2 = view_2x.metrics(20);
    let r2 = compute_underline_rect_px(&view_2x, 1, 5.0, 25.0, 20).unwrap();
    assert!((r2[0] - (m2.text_origin_x_px + 10.0)).abs() < 1e-4);
    assert!(
        (r2[1] - (m2.editor_top_y_px + (TOP_PAD_LOGICAL + 2.0 * LINE_HEIGHT_LOGICAL) * 2.0 - 4.0))
            .abs()
            < 1e-4
    );
    assert!((r2[2] - 40.0).abs() < 1e-4);
    assert_eq!(r2[3], 4.0); // (2.0 * 2.0).round()

    // Zero-width / EOL span enforces minimum 1-cell width (MONO_CELL_WIDTH_LOGICAL * scale)
    let r_zero = compute_underline_rect_px(&view_2x, 0, 12.0, 12.0, 20).unwrap();
    assert!((r_zero[2] - MONO_CELL_WIDTH_LOGICAL * 2.0).abs() < 1e-4);

    // Horizontal viewport right-edge clipping
    let avail_logical = (m2.screen_w_px - m2.text_origin_x_px) / 2.0;
    let r_hclip =
        compute_underline_rect_px(&view_2x, 0, avail_logical - 5.0, avail_logical + 50.0, 20)
            .unwrap();
    assert!((r_hclip[0] + r_hclip[2] - m2.screen_w_px).abs() < 1e-4);
    assert!((r_hclip[2] - 10.0).abs() < 1e-4);

    // Vertical clipping at editor_bottom_y_px:
    // Line 10: line_top_logical = 8 + 200 = 208; underline_top = 208 + 18 = 226.
    // With scroll_y_logical = 27.0, underline_top_px = 56 + (226 - 27)*2 = 454..458, clipped to 454..456 (h=2.0).
    let mut tall_view = EditorView::new(800, 508, 2.0);
    tall_view.scroll_by_logical(27.0, 50);
    let r_vclip = compute_underline_rect_px(&tall_view, 10, 0.0, 10.0, 50).unwrap();
    assert!((r_vclip[1] - 454.0).abs() < 1e-4);
    assert!((r_vclip[3] - 2.0).abs() < 1e-4);

    // Offscreen horizontally (past right edge) and vertically (above/below viewport) -> None
    assert!(
        compute_underline_rect_px(&view_2x, 0, avail_logical + 1.0, avail_logical + 20.0, 20)
            .is_none()
    );
    assert!(compute_underline_rect_px(&view_2x, 15, 0.0, 10.0, 20).is_none());
    view_2x.scroll_by_logical(60.0, 20);
    assert!(compute_underline_rect_px(&view_2x, 0, 0.0, 10.0, 20).is_none());

    // Non-finite inputs return None safely
    assert!(compute_underline_rect_px(&view_1x, 0, f32::NAN, 10.0, 20).is_none());
    assert!(compute_underline_rect_px(&view_1x, 0, 0.0, f32::INFINITY, 20).is_none());
}

#[test]
fn virtual_text_fits_viewport_and_sanitize_single_line_message() {
    let view = EditorView::new(500, 300, 1.5);
    let m = view.metrics(25);
    let avail_logical = (m.screen_w_px - m.text_origin_x_px) / m.scale_factor;

    // Exact boundary: line_end + virtual_width + TEXT_PAD_X_LOGICAL <= avail_logical
    let fitting_w = (avail_logical - TEXT_PAD_X_LOGICAL - 50.0).max(0.0);
    assert!(virtual_text_fits_viewport(&m, 50.0, fitting_w));
    assert!(!virtual_text_fits_viewport(&m, 50.0, fitting_w + 1.0));

    // Degenerate / non-finite values fail safely (triggering status bar fallback)
    assert!(!virtual_text_fits_viewport(&m, f32::NAN, 10.0));
    assert!(!virtual_text_fits_viewport(&m, 10.0, f32::INFINITY));

    let tiny_view = EditorView::new(10, 300, 1.0);
    assert!(!virtual_text_fits_viewport(
        &tiny_view.metrics(10),
        0.0,
        1.0
    ));

    // sanitize_single_line_message collapses \r/\n/\t runs to single spaces and trims outer spaces
    assert_eq!(
        sanitize_single_line_message("  error:\r\n\t\texpected `;`\n\nfound `}`  "),
        "error: expected `;` found `}`"
    );
    assert_eq!(sanitize_single_line_message("\r\n\t  \n"), "");
}

#[test]
fn resolve_workspace_root_handles_repo_and_all_fallback_tiers() {
    // 1) Real workspace file in this repo resolves to the Cargo workspace root.
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")); // .../crates/lumen-ui
    let repo_root = manifest_dir.parent().unwrap().parent().unwrap();
    let main_rs = manifest_dir.join("src/main.rs");
    assert_eq!(resolve_workspace_root(&main_rs), repo_root);

    // 2) Isolated temp directory covering every priority tier:
    //    [workspace] Cargo.toml > nearest Cargo.toml/.git > parent directory.
    let guard = TempDirGuard::new("ws_root");
    let ws = guard.path.join("ws");
    let pkg = ws.join("crates/pkg");
    let nested = pkg.join("src/bin");
    fs::create_dir_all(&nested).unwrap();

    fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/pkg\"]\n",
    )
    .unwrap();
    fs::write(pkg.join("Cargo.toml"), "[package]\nname = \"pkg\"\n").unwrap();
    let target_file = nested.join("app.rs");
    fs::write(&target_file, "fn main() {}\n").unwrap();

    // Tier 1: [workspace] Cargo.toml wins over nested package Cargo.toml
    assert_eq!(resolve_workspace_root(&target_file), ws);
    assert_eq!(resolve_workspace_root(&nested), ws);

    // Tier 2a: without [workspace], nearest package Cargo.toml wins
    fs::write(ws.join("Cargo.toml"), "[package]\nname = \"root\"\n").unwrap();
    assert_eq!(resolve_workspace_root(&target_file), pkg);

    // Tier 2b: without any Cargo.toml, .git directory wins
    fs::remove_file(pkg.join("Cargo.toml")).unwrap();
    fs::remove_file(ws.join("Cargo.toml")).unwrap();
    fs::create_dir_all(ws.join(".git")).unwrap();
    assert_eq!(resolve_workspace_root(&target_file), ws);

    // Tier 3: without Cargo.toml or .git, falls back to file's parent directory
    fs::remove_dir_all(ws.join(".git")).unwrap();
    assert_eq!(resolve_workspace_root(&target_file), nested);
}

#[test]
fn diagnostic_theme_colors_match_hex_spec_and_gpu_conversions() {
    let expected: [(&str, ThemeColor, [u8; 3]); 5] = [
        ("DIAG_ERROR", DIAG_ERROR, [0xEF, 0x44, 0x44]),
        ("DIAG_WARNING", DIAG_WARNING, [0xF5, 0x9E, 0x0B]),
        ("DIAG_INFO", DIAG_INFO, [0x94, 0xA3, 0xB8]),
        ("DIAG_VIRTUAL_ERROR", DIAG_VIRTUAL_ERROR, [0xFC, 0xA5, 0xA5]),
        (
            "DIAG_VIRTUAL_WARNING",
            DIAG_VIRTUAL_WARNING,
            [0x94, 0xA3, 0xB8],
        ),
    ];

    for (name, color, [r, g, b]) in expected {
        assert_eq!(color.to_srgb_bytes(), [r, g, b], "{name} hex bytes");
        assert_eq!(
            color.to_glyphon(),
            glyphon::Color::rgba(r, g, b, 255),
            "{name} glyphon color"
        );

        let gpu_srgb = color.to_gpu_rgba(true);
        assert!((gpu_srgb[0] - srgb_channel_to_linear(r)).abs() < 1e-6);
        assert!((gpu_srgb[1] - srgb_channel_to_linear(g)).abs() < 1e-6);
        assert!((gpu_srgb[2] - srgb_channel_to_linear(b)).abs() < 1e-6);
        assert!((gpu_srgb[3] - 1.0).abs() < 1e-6);

        let gpu_linear = color.to_gpu_rgba(false);
        assert!((gpu_linear[0] - r as f32 / 255.0).abs() < 1e-6);
        assert!((gpu_linear[1] - g as f32 / 255.0).abs() < 1e-6);
        assert!((gpu_linear[2] - b as f32 / 255.0).abs() < 1e-6);
        assert!((gpu_linear[3] - 1.0).abs() < 1e-6);
    }
}
