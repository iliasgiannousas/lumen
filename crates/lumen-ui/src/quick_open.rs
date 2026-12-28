use std::path::PathBuf;

use lumen_core::{SearchMatch, WorkspaceIndex};

pub use crate::palette::{MAX_PALETTE_RESULTS, PaletteLayout};
use crate::palette::{PaletteAction, PaletteMode, PaletteState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuickOpenAction {
    None,
    Redraw,
    OpenFile(PathBuf),
    Closed,
}

impl From<PaletteAction> for QuickOpenAction {
    fn from(action: PaletteAction) -> Self {
        match action {
            PaletteAction::None => Self::None,
            PaletteAction::Redraw => Self::Redraw,
            PaletteAction::OpenFile(path) => Self::OpenFile(path),
            PaletteAction::ExecuteCommand(_)
            | PaletteAction::GoToLine { .. }
            | PaletteAction::OpenSymbol { .. }
            | PaletteAction::OpenWorkspaceSymbol { .. }
            | PaletteAction::OpenRecentWorkspace(_)
            | PaletteAction::PreviewTheme(_)
            | PaletteAction::CommitTheme(_)
            | PaletteAction::RevertTheme
            | PaletteAction::Closed => Self::Closed,
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuickOpenState {
    inner: PaletteState,
}

impl Default for QuickOpenState {
    fn default() -> Self {
        Self::new()
    }
}

impl QuickOpenState {
    pub fn new() -> Self {
        Self {
            inner: PaletteState::new_quick_open_compat(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.inner.is_open()
    }

    pub fn query(&self) -> &str {
        self.inner.query()
    }

    pub fn matches(&self) -> &[SearchMatch] {
        self.inner.file_matches()
    }

    pub fn selected(&self) -> usize {
        self.inner.selected()
    }

    pub fn scroll_offset(&self) -> usize {
        self.inner.scroll_offset()
    }

    pub fn visible_rows_limit(&self) -> usize {
        self.inner.visible_rows_limit()
    }

    pub fn open(&mut self, index: &mut WorkspaceIndex) {
        self.inner.open(PaletteMode::Files, index);
    }

    pub fn close(&mut self) {
        self.inner.close();
    }

    pub fn toggle(&mut self, index: &mut WorkspaceIndex) -> QuickOpenAction {
        self.inner.toggle_mode(PaletteMode::Files, index).into()
    }

    pub fn max_visible_rows(screen_h_px: f32, scale_factor: f32) -> usize {
        PaletteState::max_visible_rows(screen_h_px, scale_factor)
    }

    pub fn set_visible_rows_limit(&mut self, max_rows: usize) {
        self.inner.set_visible_rows_limit(max_rows);
    }

    pub fn visible_matches(&self) -> &[SearchMatch] {
        self.inner.visible_matches()
    }

    pub fn visible_window(&self, max_rows: usize) -> (usize, &[SearchMatch]) {
        self.inner.visible_window(max_rows)
    }

    pub fn handle_escape(&mut self) -> QuickOpenAction {
        self.inner.handle_escape().into()
    }

    pub fn handle_move_up(&mut self) -> QuickOpenAction {
        self.inner.handle_move_up().into()
    }

    pub fn handle_move_down(&mut self) -> QuickOpenAction {
        self.inner.handle_move_down().into()
    }

    pub fn handle_enter(&mut self) -> QuickOpenAction {
        self.inner.handle_enter().into()
    }

    pub fn handle_backspace(&mut self, index: &mut WorkspaceIndex) -> QuickOpenAction {
        self.inner.handle_backspace(index).into()
    }

    pub fn handle_text(&mut self, text: &str, index: &mut WorkspaceIndex) -> QuickOpenAction {
        self.inner.handle_text(text, index).into()
    }

    pub fn layout(
        &self,
        screen_w_px: f32,
        screen_h_px: f32,
        scale_factor: f32,
    ) -> Option<PaletteLayout> {
        self.inner.layout(screen_w_px, screen_h_px, scale_factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor_view::LINE_HEIGHT_LOGICAL;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("lumen_qo_{prefix}_{}_{id}", std::process::id()));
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
    fn open_filter_navigation_and_enter_flow() {
        let dir = TempDirGuard::new("flow");
        for i in 0..15 {
            fs::write(dir.path.join(format!("file_{i:02}.rs")), "").unwrap();
        }
        let mut index = WorkspaceIndex::new(&dir.path);
        let mut qo = QuickOpenState::new();
        assert!(!qo.is_open());
        assert!(qo.layout(1280.0, 720.0, 1.0).is_none());

        assert_eq!(qo.toggle(&mut index), QuickOpenAction::Redraw);
        assert!(qo.is_open());
        assert_eq!(qo.matches().len(), 15);
        assert_eq!(qo.selected(), 0);

        // Move down past MAX_PALETTE_RESULTS to exercise scroll windowing.
        for _ in 0..12 {
            assert_eq!(qo.handle_move_down(), QuickOpenAction::Redraw);
        }
        assert_eq!(qo.selected(), 12);
        assert_eq!(qo.scroll_offset(), 3);
        assert_eq!(qo.visible_matches().len(), MAX_PALETTE_RESULTS);

        // Move back up past scroll_offset.
        for _ in 0..10 {
            assert_eq!(qo.handle_move_up(), QuickOpenAction::Redraw);
        }
        assert_eq!(qo.selected(), 2);
        assert_eq!(qo.scroll_offset(), 2);

        // Filter query narrows results and resets selection.
        assert_eq!(
            qo.handle_text("file_07", &mut index),
            QuickOpenAction::Redraw
        );
        assert_eq!(qo.query(), "file_07");
        assert_eq!(qo.selected(), 0);
        assert_eq!(qo.matches()[0].relative_path, "file_07.rs");

        // Enter opens the selected file and closes the palette.
        assert_eq!(
            qo.handle_enter(),
            QuickOpenAction::OpenFile(dir.path.join("file_07.rs"))
        );
        assert!(!qo.is_open());
    }

    #[test]
    fn empty_matches_and_minimum_320x200_layout_do_not_overflow() {
        let dir = TempDirGuard::new("empty");
        fs::write(dir.path.join("alpha.rs"), "").unwrap();
        let mut index = WorkspaceIndex::new(&dir.path);
        let mut qo = QuickOpenState::new();
        qo.open(&mut index);

        // Typing a non-matching query leaves empty matches.
        assert_eq!(
            qo.handle_text("zzzzzz", &mut index),
            QuickOpenAction::Redraw
        );
        assert!(qo.matches().is_empty());
        assert_eq!(qo.handle_move_up(), QuickOpenAction::None);
        assert_eq!(qo.handle_move_down(), QuickOpenAction::None);

        let layout = qo.layout(320.0, 200.0, 1.0).expect("layout present");
        assert!(layout.selected_bar_rect_px.is_none());
        assert!(layout.panel_rect_px[0] >= 0.0);
        assert!(layout.panel_rect_px[0] + layout.panel_rect_px[2] <= 320.0);
        assert!(layout.panel_rect_px[1] + layout.panel_rect_px[3] <= 200.0 - 16.0);
        assert_eq!(layout.list_row_height_px, LINE_HEIGHT_LOGICAL);

        // Backspace back to empty string restores matches; extra backspace is a no-op.
        for _ in 0..6 {
            assert_eq!(qo.handle_backspace(&mut index), QuickOpenAction::Redraw);
        }
        assert_eq!(qo.handle_backspace(&mut index), QuickOpenAction::None);
        assert_eq!(qo.matches().len(), 1);

        assert_eq!(qo.handle_escape(), QuickOpenAction::Closed);
        assert!(!qo.is_open());
    }

    #[test]
    fn control_chars_ignored_and_hidpi_layout_scales() {
        let dir = TempDirGuard::new("hidpi");
        for i in 0..12 {
            fs::write(dir.path.join(format!("item_{i}.toml")), "").unwrap();
        }
        let mut index = WorkspaceIndex::new(&dir.path);
        let mut qo = QuickOpenState::new();
        qo.open(&mut index);
        assert_eq!(
            qo.handle_text("\n\t\x7f", &mut index),
            QuickOpenAction::None
        );

        // 320x200 logical at 2x scale (640x400 px).
        let max_rows = QuickOpenState::max_visible_rows(400.0, 2.0);
        assert!((1..MAX_PALETTE_RESULTS).contains(&max_rows));
        qo.set_visible_rows_limit(max_rows);
        let layout = qo.layout(640.0, 400.0, 2.0).expect("layout present");
        assert_eq!(layout.list_row_height_px, LINE_HEIGHT_LOGICAL * 2.0);
        assert!(layout.panel_rect_px[1] + layout.panel_rect_px[3] <= 400.0 - 32.0);
        assert!(layout.selected_bar_rect_px.is_some());
    }
}
