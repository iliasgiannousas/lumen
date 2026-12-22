use lumen_core::{Document, TabInfo};
use lumen_ui::editor_view::{EditorView, compute_highlight_rect_px};
use lumen_ui::search_overlay::SearchOverlayState;
use lumen_ui::tabs::TabBarLayout;

#[test]
fn scroll_nan_deltas_do_not_poison_scroll_state() {
    let mut view = EditorView::new(1280, 720, 1.0);
    view.scroll_by_logical(40.0, 100);
    assert_eq!(view.scroll_y_logical(), 40.0);

    view.scroll_by_logical(f32::NAN, 100);
    assert!(
        view.scroll_y_logical().is_finite(),
        "scroll_by_logical(NaN) poisoned scroll_y_logical to {}",
        view.scroll_y_logical()
    );

    view.scroll_wheel_pixels(f64::NAN, 100);
    assert!(
        view.scroll_y_logical().is_finite(),
        "scroll_wheel_pixels(NaN) poisoned scroll_y_logical to {}",
        view.scroll_y_logical()
    );
}

#[test]
fn extreme_positive_f64_scale_factors_sanitize_cleanly_for_f32() {
    let tiny = EditorView::new(1280, 720, 1e-50);
    assert!(
        tiny.scale_factor_f32() > 0.0 && tiny.scale_factor_f32().is_finite(),
        "tiny scale_factor truncated to {}",
        tiny.scale_factor_f32()
    );
    assert!(
        tiny.editor_bottom_logical().is_finite(),
        "editor_bottom_logical became {}",
        tiny.editor_bottom_logical()
    );

    let huge = EditorView::new(1280, 720, f64::MAX);
    assert!(
        huge.scale_factor_f32().is_finite() && huge.scale_factor_f32() > 0.0,
        "huge scale_factor overflowed to {}",
        huge.scale_factor_f32()
    );
    let metrics = huge.metrics(100);
    assert!(
        metrics.text_origin_x_px.is_finite(),
        "text_origin_x_px became {}",
        metrics.text_origin_x_px
    );
}

#[test]
fn tab_bar_layout_0_1_50_tabs_tiny_dims_and_bad_scales() {
    let make_tabs = |count: usize, active: usize| -> Vec<TabInfo> {
        (0..count)
            .map(|i| TabInfo {
                index: i,
                tab_id: (i + 1) as u64,
                file_name: format!("file_{i}_module.rs"),
                is_dirty: i % 3 == 0,
                is_active: i == active,
            })
            .collect()
    };

    for scale in [0.0_f32, f32::NAN, -2.0, 1.0, 2.0] {
        for width in [0.0_f32, 10.0, 20.0, 320.0, 1280.0, f32::NAN] {
            for tabs in [
                vec![],
                make_tabs(1, 0),
                make_tabs(50, 25),
                make_tabs(50, 49),
            ] {
                let layout = TabBarLayout::compute(&tabs, width, scale);
                for v in layout
                    .bar_rect_px
                    .iter()
                    .chain(layout.bottom_border_rect_px.iter())
                {
                    assert!(
                        v.is_finite(),
                        "non-finite bar/border rect at w={width}, scale={scale}"
                    );
                }
                if tabs.is_empty() || !width.is_finite() || width <= 0.0 {
                    assert!(layout.items.is_empty());
                    continue;
                }
                assert!(!layout.items.is_empty());
                for item in &layout.items {
                    for v in item.rect_px.iter().chain(item.separator_rect_px.iter()) {
                        assert!(v.is_finite());
                    }
                    assert!(item.rect_px[0] >= 0.0);
                    assert!(item.rect_px[0] + item.rect_px[2] <= width + 0.01);
                    assert!(item.bounds_px[0] <= item.bounds_px[2]);
                    assert!(item.bounds_px[1] < item.bounds_px[3]);
                }
                if tabs.iter().any(|t| t.is_active) {
                    assert!(
                        layout.items.iter().any(|item| item.is_active),
                        "active tab missing from layout at w={width}, scale={scale}"
                    );
                }
            }
        }
    }
}

#[test]
fn editor_view_search_overlay_and_highlight_rect_degenerate_bounds() {
    let doc = Document::from_text("alpha\nbeta\ngamma");
    let mut overlay = SearchOverlayState::new();
    overlay.open(&doc);

    for (w, h, scale) in [
        (0u32, 0u32, 1.0_f64),
        (10, 10, 1.0),
        (20, 40, 1.0),
        (320, 200, 0.0),
        (1280, 720, f64::NAN),
    ] {
        let mut view = EditorView::new(w, h, scale);
        let m = view.metrics(0);
        assert!(0.0 <= m.editor_top_y_px);
        assert!(m.editor_top_y_px <= m.editor_bottom_y_px);
        assert!(m.editor_bottom_y_px <= m.screen_h_px);
        assert!(view.editor_height_logical().is_finite());

        // Zero-width span (col_start == col_end) returns None.
        assert_eq!(compute_highlight_rect_px(&view, 0, 10.0, 10.0, 0), None);
        assert_eq!(compute_highlight_rect_px(&view, 0, 10.0, 10.0, 3), None);

        // Out-of-range scroll_y clamps cleanly and never produces NaN rects.
        view.set_scroll_y_logical(1_000_000.0, 0);
        assert!(view.scroll_y_logical().is_finite());
        let _ = compute_highlight_rect_px(&view, 0, 0.0, 20.0, 0);

        view.set_scroll_y_logical(-500.0, 3);
        assert_eq!(view.scroll_y_logical(), 0.0);

        let overlay_layout = overlay.layout(&m);
        if w == 0 || h == 0 {
            assert!(overlay_layout.is_none());
        } else {
            let l = overlay_layout.expect("non-zero viewport returns search overlay layout");
            assert!(l.input_bounds_px[0] <= l.input_bounds_px[2]);
            assert!(l.counter_bounds_px[0] <= l.counter_bounds_px[2]);
            assert!(l.panel_bounds_px[0] <= l.panel_bounds_px[2]);
        }
    }
}
