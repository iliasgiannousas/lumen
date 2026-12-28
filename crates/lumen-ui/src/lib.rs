pub mod breadcrumbs;
pub mod cli;
pub mod code_action_popup;
pub mod completion_popup;
pub mod confirm_modal;
pub mod diff_view;
pub mod drag_overlay;
pub mod editing_overlay;
pub mod editor_view;
pub mod file_icons;
pub mod hierarchy_popup;
pub mod hover_tooltip;
pub mod outline_panel;
pub mod palette;
pub mod path_input;
pub mod peek_widget;
pub mod problems_panel;
pub mod project_search_ui;
pub mod projects_panel;
pub mod quick_open;
pub mod recent_workspaces_ui;
pub mod rename_popup;
pub mod scm_panel;
pub mod search_overlay;
pub mod settings_panel;
pub mod sidebar;
pub mod signature_help;
pub mod sticky_scroll;
pub mod tabs;
pub mod terminal_view;
pub mod theme;

pub use cli::{CliAction, CliArgs, CliError, format_help, format_version, parse_cli_args};
pub use code_action_popup::CodeActionPopupState;
pub use completion_popup::{
    CompletionPopupLayout, CompletionPopupState, MAX_VISIBLE_COMPLETION_ROWS,
};
pub use confirm_modal::{
    ConfirmDecision, ConfirmModalLayout, ConfirmModalState, MAX_LISTED_DIRTY_FILES,
    PendingConfirmAction,
};
pub use drag_overlay::{DragOverlayLayout, DragOverlayState};
pub use editor_view::{
    ChooserLayout, DRAG_AUTOSCROLL_INTERVAL_MS, EditorHScrollbarLayout, EditorScrollbarLayout,
    EditorView, FocusTarget, LayoutMetrics, OccurrenceHighlight, PaneRect, SelectionLineSegment,
    SplitDividerMetrics, compute_drag_auto_scroll_delta, compute_highlight_rect_px,
    compute_highlight_rect_px_in_pane, compute_highlight_rect_px_in_pane_scrolled,
    compute_selection_line_segments, compute_selection_line_segments_for_range,
    compute_selection_occurrence_highlights, compute_underline_rect_px,
    compute_underline_rect_px_in_pane, compute_underline_rect_px_in_pane_scrolled,
    editor_text_clip_bounds_px, format_diff_summary, format_status_bar_with_git_diff,
    max_scroll_x_logical_for_pane, virtual_text_fits_pane, virtual_text_fits_viewport,
};
pub use file_icons::{FileIconSpec, IconColorRole, file_icon_for_path};
pub use hover_tooltip::{
    HoverDiagnosticHeader, HoverDisplayLine, HoverInlineStyle, HoverLineSpan, HoverTooltipLayout,
    HoverTooltipState, language_from_fence,
};
pub use path_input::{PathInputLayout, PathInputMode, PathInputState};
pub use project_search_ui::{
    ProjectSearchAction, ProjectSearchHitTarget, ProjectSearchLayout, ProjectSearchPanelState,
    ProjectSearchRowView, SearchResultRow, SidebarMode, SidebarModeSwitcherLayout,
};
pub use projects_panel::{
    ProjectRowView, ProjectsHitTarget, ProjectsPanelLayout, ProjectsPanelState,
};
pub use rename_popup::{RenamePopupLayout, RenamePopupState};
pub use sidebar::{
    SIDEBAR_DEFAULT_WIDTH_LOGICAL, SIDEBAR_HEADER_HEIGHT_LOGICAL, SIDEBAR_MAX_WIDTH_LOGICAL,
    SIDEBAR_MIN_WIDTH_LOGICAL, SIDEBAR_ROW_HEIGHT_LOGICAL, SidebarLayout, SidebarRowRole,
    SidebarRowView,
};
pub use tabs::{TabBarLayout, TabItemLayout};
pub use terminal_view::{
    TerminalGridMetrics, TerminalScrollbarLayout, TerminalSelection, is_terminal_toggle_shortcut,
    winit_key_to_term_bytes,
};
