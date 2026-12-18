pub mod code_action_popup;
pub mod completion_popup;
pub mod editor_view;
pub mod hover_tooltip;
pub mod palette;
pub mod project_search_ui;
pub mod quick_open;
pub mod rename_popup;
pub mod search_overlay;
pub mod sidebar;
pub mod tabs;
pub mod terminal_view;
pub mod theme;

pub use code_action_popup::CodeActionPopupState;
pub use completion_popup::{
    CompletionPopupLayout, CompletionPopupState, MAX_VISIBLE_COMPLETION_ROWS,
};
pub use rename_popup::{RenamePopupLayout, RenamePopupState};
pub use hover_tooltip::{
    HoverDiagnosticHeader, HoverDisplayLine, HoverInlineStyle, HoverLineSpan, HoverTooltipLayout,
    HoverTooltipState, language_from_fence,
};
pub use editor_view::{
    EditorView, FocusTarget, LayoutMetrics, PaneRect, SelectionLineSegment, SplitDividerMetrics,
    compute_highlight_rect_px, compute_highlight_rect_px_in_pane, compute_selection_line_segments,
    compute_selection_line_segments_for_range, compute_underline_rect_px,
    compute_underline_rect_px_in_pane, format_diff_summary, format_status_bar_with_git_diff,
    virtual_text_fits_pane, virtual_text_fits_viewport,
};
pub use terminal_view::{
    TerminalGridMetrics, TerminalSelection, is_terminal_toggle_shortcut, winit_key_to_term_bytes,
};
pub use project_search_ui::{
    ProjectSearchAction, ProjectSearchHitTarget, ProjectSearchLayout, ProjectSearchPanelState,
    ProjectSearchRowView, SearchResultRow, SidebarMode, SidebarModeSwitcherLayout,
};
pub use sidebar::{
    SIDEBAR_DEFAULT_WIDTH_LOGICAL, SIDEBAR_HEADER_HEIGHT_LOGICAL, SIDEBAR_MAX_WIDTH_LOGICAL,
    SIDEBAR_MIN_WIDTH_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout, SidebarRowRole,
    SidebarRowView,
};
pub use tabs::{TabBarLayout, TabItemLayout};
