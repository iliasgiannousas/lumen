use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use glyphon::{
    Attrs, Buffer, Cache, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping, Style,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, Wrap,
    cosmic_text::Align,
};
use lumen_core::folding::{FoldState, VisualLineMap};
use lumen_core::git::GitFileStatusKind;
use lumen_core::git_diff::{DiffHunkLineKind, SideBySideCellKind};
use lumen_core::merge_conflict::ConflictRegion;
use lumen_core::project_search::ReplaceDiffLineKind;
use lumen_core::semantic_tokens::{
    DocumentHighlightItem, DocumentHighlightKind, InlayHintItem, InlayHintKind, SemanticTokenSpan,
};
use lumen_core::symbols_fallback::StickyScrollHeader;
use lumen_core::{
    DiagnosticItem, DiagnosticSeverity, DiffMarkers, Document, FileTree, HighlightKind,
    LineDiffKind, OutlineSymbol, Selection, SyntaxHighlighter, TabInfo, TabMeta,
    WhitespaceRenderMode, utf16_to_char_col,
};
use lumen_term::TermSnapshot;
use lumen_ui::breadcrumbs::{BREADCRUMBS_HEIGHT_LOGICAL, BreadcrumbsLayout};
use lumen_ui::code_action_popup::CodeActionPopupState;
use lumen_ui::editing_overlay::{
    FoldIndicatorLayout, FoldInlinePillLayout, IndentGuideRect, OverlayViewportParams,
    WhitespaceGlyphPlacement, compute_bracket_match_highlights, compute_fold_indicators,
    compute_fold_inline_pills, compute_indent_guides, compute_whitespace_glyphs,
};
use lumen_ui::file_icons::IconColorRole;
use lumen_ui::hierarchy_popup::{HierarchyDirection, HierarchyPopupState};
use lumen_ui::outline_panel::{OutlinePanelLayout, OutlinePanelState};
use lumen_ui::peek_widget::PeekWidgetState;
use lumen_ui::problems_panel::{BottomPanelTab, ProblemsPanelState};
use lumen_ui::rename_popup::RenamePopupState;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::quad_pipeline::{QuadInstance, QuadPipeline};
use lumen_ui::completion_popup::CompletionPopupState;
use lumen_ui::confirm_modal::{ConfirmModalLayout, ConfirmModalState};
use lumen_ui::diff_view::{
    InlineHunkDiffLayout, InlineHunkDiffState, SideBySideDiffLayout, SideBySideDiffState,
};
use lumen_ui::drag_overlay::{DragOverlayLayout, DragOverlayState};
use lumen_ui::editor_view::{
    self, ChooserLayout, EditorHScrollbarLayout, EditorScrollbarLayout, EditorView,
    FONT_SIZE_LOGICAL, FocusTarget, GUTTER_DIFF_BAR_W_LOGICAL, GUTTER_DIFF_DELETE_TICK_H_LOGICAL,
    GUTTER_DIFF_DELETE_TICK_W_LOGICAL, GUTTER_PAD_X_LOGICAL, LINE_HEIGHT_LOGICAL, LayoutMetrics,
    LineSpanKind, LspStatus, MONO_CELL_WIDTH_LOGICAL, PaneRect, RenderedInlayHint,
    SCROLL_BUFFER_LINES, STATUS_TEXT_PAD_X_LOGICAL, TOP_PAD_LOGICAL,
};
use lumen_ui::hover_tooltip::{HoverDisplayLine, HoverInlineStyle, HoverTooltipState};
use lumen_ui::palette::{PaletteMode, PaletteState};
use lumen_ui::path_input::{PathInputLayout, PathInputState};
use lumen_ui::project_search_ui::{
    ProjectReplacePreviewRow, ProjectSearchLayout, ProjectSearchPanelState, SearchResultRow,
    SidebarMode, SidebarModeSwitcherLayoutV2,
};
use lumen_ui::projects_panel::{ProjectsPanelLayout, ProjectsPanelState};
use lumen_ui::scm_panel::{
    SourceControlPanelLayout, SourceControlPanelState, SourceControlRowViewKind,
};
use lumen_ui::search_overlay::SearchOverlayState;
use lumen_ui::settings_panel::{SettingsPageLayout, SettingsPageState};
use lumen_ui::sidebar::{SidebarLayout, SidebarRichLayout, SidebarRichOptions, SidebarRowRole};
use lumen_ui::signature_help::SignatureHelpState;
use lumen_ui::sticky_scroll::StickyScrollLayout;
use lumen_ui::tabs::{SplitBadgeLayout, TabBarLayout, TabDragVisual, split_badge_partition};
use lumen_ui::terminal_view::{TerminalGridMetrics, TerminalScrollbarLayout, TerminalSelection};
use lumen_ui::theme::{ResolvedTheme, ThemeColor};

#[derive(Debug)]
pub enum RenderOutcome {
    Rendered,
    SkippedZeroSize,
    SkippedOccludedOrTimeout,
    NeedsRecoveryRedraw,
    Fatal(String),
}

pub struct PaneRenderInput<'a> {
    pub doc: &'a Document,
    pub tabs: &'a [TabInfo],
    pub tab_metas: &'a [TabMeta],
    pub tab_drag_visual: Option<&'a TabDragVisual>,
    pub scroll_y: f32,
    pub cursor_char: usize,
    pub selection_anchor: Option<usize>,
    pub selections: &'a [Selection],
    pub primary_index: usize,
    pub diagnostics: &'a [DiagnosticItem],
    pub diff_markers: Option<&'a DiffMarkers>,
    pub show_diff_markers: bool,
    pub show_search_highlights: bool,
    pub is_active_pane: bool,
    pub pane_number: Option<usize>,
    #[allow(dead_code)]
    pub buffer_id: u64,
    pub max_scroll_logical: f32,
    pub scrollbar_hovered: bool,
    pub scrollbar_dragging: bool,
    pub scroll_x: f32,
    pub max_scroll_x_logical: f32,
    pub hscrollbar_hovered: bool,
    pub hscrollbar_dragging: bool,
    pub fold_state: Option<&'a FoldState>,
    pub fold_map: Option<&'a VisualLineMap>,
    pub inlay_hints: &'a [InlayHintItem],
    pub document_highlights: &'a [DocumentHighlightItem],
    pub semantic_tokens: &'a [SemanticTokenSpan],
    pub bookmarks: &'a [usize],
    pub snippet_ranges: &'a [(usize, usize)],
    pub enclosing_symbols: Vec<OutlineSymbol>,
    pub sticky_headers: Vec<StickyScrollHeader>,
    pub show_breadcrumbs: bool,
    pub show_sticky_scroll: bool,
    pub show_file_icons: bool,
    pub indent_guides: bool,
    pub render_whitespace: WhitespaceRenderMode,
    pub tab_size: usize,
    pub rulers: &'a [usize],
    pub inline_blame: Option<&'a str>,
    pub conflicts: &'a [ConflictRegion],
}

pub struct DiffPaneRenderInput<'a> {
    pub pane_rect_px: [f32; 4],
    pub state: &'a SideBySideDiffState,
    pub focused: bool,
}

pub struct SettingsPaneRenderInput<'a> {
    pub pane_rect_px: [f32; 4],
    pub state: &'a SettingsPageState,
    pub focused: bool,
}

pub struct BranchPickerRenderInfo<'a> {
    pub title: &'a str,
    pub query: &'a str,
    pub placeholder: &'a str,
    pub items: &'a [(String, String, bool)],
    pub selected: usize,
}

pub struct ActionInputRenderInfo<'a> {
    pub title: &'a str,
    pub value: &'a str,
    pub placeholder: &'a str,
    pub hint: &'a str,
    pub error: Option<&'a str>,
}

pub struct ActionConfirmRenderInfo<'a> {
    pub title: &'a str,
    pub message: &'a str,
    pub confirm_label: &'a str,
    pub cancel_label: &'a str,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ConflictLensButtonRects {
    pub conflict_start_line: usize,
    pub current_rect_px: [f32; 4],
    pub incoming_rect_px: [f32; 4],
    pub both_rect_px: [f32; 4],
}

pub fn compute_conflict_lens_buttons(
    pane_rect: &PaneRect,
    scroll_y_logical: f32,
    line_height_logical: f32,
    scale_factor: f32,
    vis_line: usize,
    conflict_start_line: usize,
    line_end_logical: f32,
) -> Option<ConflictLensButtonRects> {
    let scale = if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor.clamp(0.1, 16.0)
    } else {
        1.0
    };
    let line_h_px = line_height_logical * scale;
    let y_px = pane_rect.editor_top_y_px
        + (TOP_PAD_LOGICAL + vis_line as f32 * line_height_logical - scroll_y_logical) * scale;
    if y_px + line_h_px <= pane_rect.editor_top_y_px || y_px >= pane_rect.editor_bottom_y_px {
        return None;
    }
    let pill_h = (line_h_px - 2.0 * scale).max(12.0).min(line_h_px);
    let pill_y = y_px + ((line_h_px - pill_h) * 0.5).max(0.0);
    let cell_w = MONO_CELL_WIDTH_LOGICAL * scale;
    let pad_x = (6.0 * scale).round();
    let gap = (4.0 * scale).round();
    let w_cur = (14.0 * cell_w + pad_x * 2.0).round();
    let w_inc = (15.0 * cell_w + pad_x * 2.0).round();
    let w_both = (11.0 * cell_w + pad_x * 2.0).round();
    let total_w = w_cur + w_inc + w_both + gap * 2.0;

    let max_right = pane_rect.editor[0] + pane_rect.editor[2] - (8.0 * scale).round();
    let preferred_x = pane_rect.text_origin_x_px + (line_end_logical + 16.0) * scale;
    let start_x = preferred_x
        .min((max_right - total_w).max(pane_rect.text_origin_x_px))
        .max(pane_rect.text_origin_x_px);
    if start_x + total_w > pane_rect.editor[0] + pane_rect.editor[2] {
        return None;
    }
    let current_rect_px = [start_x, pill_y, w_cur, pill_h];
    let incoming_rect_px = [start_x + w_cur + gap, pill_y, w_inc, pill_h];
    let both_rect_px = [start_x + w_cur + gap + w_inc + gap, pill_y, w_both, pill_h];
    Some(ConflictLensButtonRects {
        conflict_start_line,
        current_rect_px,
        incoming_rect_px,
        both_rect_px,
    })
}

pub struct RenderAux<'a> {
    pub workspace_root: &'a Path,
    pub signature_help: &'a SignatureHelpState,
    pub peek_widget: &'a PeekWidgetState,
    pub hierarchy_popup: &'a HierarchyPopupState,
    pub bottom_panel_tab: BottomPanelTab,
    pub problems_panel: &'a ProblemsPanelState,
    pub outline_panel: &'a OutlinePanelState,
    pub outline_symbols: &'a [OutlineSymbol],
    #[allow(dead_code)]
    pub zen_mode: bool,
    pub scm_panel: Option<&'a SourceControlPanelState>,
    pub inline_hunk_diff: Option<(&'a InlineHunkDiffState, usize)>,
    pub git_tree_statuses:
        Option<&'a std::collections::HashMap<std::path::PathBuf, GitFileStatusKind>>,
    pub file_tree_filter_active: bool,
    pub tree_drop_target: Option<&'a Path>,
    pub show_file_icons: bool,
    pub diff_panes: &'a [DiffPaneRenderInput<'a>],
    pub settings_panes: &'a [SettingsPaneRenderInput<'a>],
    pub branch_picker: Option<BranchPickerRenderInfo<'a>>,
    pub action_input: Option<ActionInputRenderInfo<'a>>,
    pub action_confirm: Option<ActionConfirmRenderInfo<'a>>,
}

pub struct TerminalRenderInput<'a> {
    pub pane_number: usize,
    #[allow(dead_code)]
    pub pane_rect_px: [f32; 4],
    pub header_rect_px: [f32; 4],
    pub snapshot: &'a TermSnapshot,
    pub grid: &'a TerminalGridMetrics,
    pub selection: &'a TerminalSelection,
    pub shell_label: &'a str,
    pub cwd_label: &'a str,
    pub exit_code: Option<Option<u32>>,
    pub font_size: f32,
    pub line_height: f32,
    pub focused: bool,
    pub resizing: bool,
    pub scrollbar_hovered: bool,
    pub scrollbar_dragging: bool,
}

type HoverCodeLineSpans = Vec<(Range<usize>, HighlightKind)>;

struct HoverRenderCache {
    generation: u64,
    chars_per_line: usize,
    lines: Vec<HoverDisplayLine>,
    code_spans: Vec<Option<HoverCodeLineSpans>>,
}

struct TerminalPaneRenderBuffers {
    header_buffer: Buffer,
    row_buffers: Vec<Buffer>,
}

#[derive(Debug, Clone)]
struct SyncedPaneLayout {
    effective_pane_rect: PaneRect,
    breadcrumbs_layout: Option<BreadcrumbsLayout>,
    sticky_layout: Option<StickyScrollLayout>,
    text_top_px: f32,
    visible_vis_start: usize,
    visible_vis_end: usize,
    shaped_vis_start: usize,
    shaped_vis_end: usize,
    shaped_doc_lines: Vec<usize>,
    rendered_inlay_hints: Vec<RenderedInlayHint>,
    indent_guides: Vec<IndentGuideRect>,
    whitespace_glyphs: Vec<WhitespaceGlyphPlacement>,
    fold_indicators: Vec<FoldIndicatorLayout>,
    fold_pills: Vec<FoldInlinePillLayout>,
    show_virtual_text: bool,
    virtual_text_left_px: f32,
    virtual_text_top_px: f32,
    virtual_text_color: ThemeColor,
    wrap_layout: Option<editor_view::WrapLayout>,
}

struct PaneRenderBuffers {
    gutter_buffer: Buffer,
    editor_buffer: Buffer,
    virtual_text_buffer: Buffer,
    split_badge_buffer: Buffer,
    breadcrumbs_buffer: Buffer,
    sticky_scroll_buffer: Buffer,
    fold_gutter_buffers: Vec<Buffer>,
    fold_pill_buffers: Vec<Buffer>,
    whitespace_buffer: Buffer,
    tab_buffers: Vec<Buffer>,
    tab_icon_buffers: Vec<Buffer>,
}

impl PaneRenderBuffers {
    fn new(font_system: &mut FontSystem, text_metrics: Metrics) -> Self {
        let chrome_metrics = Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL);
        let mut gutter_buffer = Buffer::new(font_system, text_metrics);
        let mut editor_buffer = Buffer::new(font_system, text_metrics);
        let mut virtual_text_buffer = Buffer::new(font_system, text_metrics);
        let mut split_badge_buffer = Buffer::new(font_system, chrome_metrics);
        let mut breadcrumbs_buffer = Buffer::new(font_system, chrome_metrics);
        let mut sticky_scroll_buffer = Buffer::new(font_system, text_metrics);
        let mut whitespace_buffer = Buffer::new(font_system, text_metrics);
        gutter_buffer.set_wrap(Wrap::None);
        editor_buffer.set_wrap(Wrap::None);
        virtual_text_buffer.set_wrap(Wrap::None);
        split_badge_buffer.set_wrap(Wrap::None);
        breadcrumbs_buffer.set_wrap(Wrap::None);
        sticky_scroll_buffer.set_wrap(Wrap::None);
        whitespace_buffer.set_wrap(Wrap::None);
        Self {
            gutter_buffer,
            editor_buffer,
            virtual_text_buffer,
            split_badge_buffer,
            breadcrumbs_buffer,
            sticky_scroll_buffer,
            fold_gutter_buffers: Vec::new(),
            fold_pill_buffers: Vec::new(),
            whitespace_buffer,
            tab_buffers: Vec::new(),
            tab_icon_buffers: Vec::new(),
        }
    }

    fn set_editor_metrics(&mut self, editor_metrics: Metrics) {
        self.editor_buffer.set_metrics(editor_metrics);
        self.gutter_buffer.set_metrics(editor_metrics);
        self.virtual_text_buffer.set_metrics(editor_metrics);
        self.sticky_scroll_buffer.set_metrics(editor_metrics);
        self.whitespace_buffer.set_metrics(editor_metrics);
        for b in &mut self.fold_gutter_buffers {
            b.set_metrics(editor_metrics);
        }
        for b in &mut self.fold_pill_buffers {
            b.set_metrics(editor_metrics);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ChooserRenderInput {
    pub pane_rect_px: [f32; 4],
    pub pane_number: Option<usize>,
    pub focused: bool,
    pub selected_index: usize,
    pub hovered_index: Option<usize>,
}

struct ChooserRenderBuffers {
    title_buffer: Buffer,
    opt0_buffer: Buffer,
    opt1_buffer: Buffer,
    hint_buffer: Buffer,
}

impl ChooserRenderBuffers {
    fn new(font_system: &mut FontSystem, metrics: Metrics) -> Self {
        let mut title_buffer = Buffer::new(font_system, metrics);
        title_buffer.set_wrap(Wrap::None);
        let mut opt0_buffer = Buffer::new(font_system, metrics);
        opt0_buffer.set_wrap(Wrap::None);
        let mut opt1_buffer = Buffer::new(font_system, metrics);
        opt1_buffer.set_wrap(Wrap::None);
        let mut hint_buffer = Buffer::new(font_system, metrics);
        hint_buffer.set_wrap(Wrap::None);
        Self {
            title_buffer,
            opt0_buffer,
            opt1_buffer,
            hint_buffer,
        }
    }
}

pub struct GpuRenderer {
    instance: wgpu::Instance,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    surface_is_srgb: bool,
    surface_configured: bool,

    quad_pipeline: QuadPipeline,
    modal_quad_pipeline: QuadPipeline,

    font_system: FontSystem,
    swash_cache: SwashCache,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    modal_text_renderer: TextRenderer,
    viewport: Viewport,
    pane_buffers: Vec<PaneRenderBuffers>,
    chooser_buffers: Vec<ChooserRenderBuffers>,
    status_buffer: Buffer,
    sidebar_switcher_buffers: [Buffer; 5],
    sidebar_row_buffers: Vec<Buffer>,
    sidebar_filter_buffer: Buffer,
    sidebar_icon_buffers: Vec<Buffer>,
    sidebar_badge_buffers: Vec<Buffer>,
    scm_branch_buffer: Buffer,
    scm_pull_buffer: Buffer,
    scm_push_buffer: Buffer,
    scm_refresh_buffer: Buffer,
    scm_commit_input_buffer: Buffer,
    scm_commit_btn_buffer: Buffer,
    scm_empty_buffer: Buffer,
    scm_badge_buffers: Vec<Buffer>,
    scm_action_buffers: Vec<Buffer>,
    conflict_lens_buffers: Vec<Buffer>,
    pane_overlay_buffers: Vec<Buffer>,
    modal_dynamic_buffers: Vec<Buffer>,
    projects_save_btn_buffer: Buffer,
    projects_status_buffer: Buffer,
    projects_delete_buffer: Buffer,
    project_search_input_buffer: Buffer,
    project_search_case_buffer: Buffer,
    project_search_regex_buffer: Buffer,
    project_search_word_buffer: Buffer,
    project_search_rep_mode_buffer: Buffer,
    project_search_replace_input_buffer: Buffer,
    project_search_replace_all_buffer: Buffer,
    project_search_file_replace_buffer: Buffer,
    project_search_status_buffer: Buffer,
    outline_filter_buffer: Buffer,
    search_input_buffer: Buffer,
    search_counter_buffer: Buffer,
    search_case_buffer: Buffer,
    search_regex_buffer: Buffer,
    search_word_buffer: Buffer,
    search_error_buffer: Buffer,
    search_replace_input_buffer: Buffer,
    search_replace_btn_buffer: Buffer,
    search_replace_all_btn_buffer: Buffer,
    palette_input_buffer: Buffer,
    palette_list_buffer: Buffer,
    palette_hint_buffer: Buffer,
    completion_buffer: Buffer,
    completion_detail_buffer: Buffer,
    code_action_buffer: Buffer,
    code_action_detail_buffer: Buffer,
    hover_buffer: Buffer,
    hover_cache: Option<HoverRenderCache>,
    rename_input_buffer: Buffer,
    rename_error_buffer: Buffer,
    signature_help_buffer: Buffer,
    signature_doc_buffer: Buffer,
    peek_header_buffer: Buffer,
    peek_preview_buffer: Buffer,
    peek_list_buffer: Buffer,
    hierarchy_header_buffer: Buffer,
    hierarchy_tabs_buffers: [Buffer; 2],
    hierarchy_list_buffer: Buffer,
    problems_tab_buffers: [Buffer; 2],
    problems_filter_buffers: [Buffer; 4],
    problems_row_buffers: Vec<Buffer>,
    ws_space_buffer: Buffer,
    ws_tab_buffer: Buffer,
    tab_pin_buffer: Buffer,
    tab_close_buffer: Buffer,
    drag_label_buffer: Buffer,
    confirm_title_buffer: Buffer,
    confirm_list_buffer: Buffer,
    confirm_hints_buffer: Buffer,
    path_label_buffer: Buffer,
    path_input_buffer: Buffer,
    path_footer_buffer: Buffer,
    terminal_pane_buffers: Vec<TerminalPaneRenderBuffers>,
    terminal_measure_buffer: Buffer,
    current_editor_font_size: f32,
    current_editor_line_height: f32,
    current_terminal_font_size: f32,
    current_terminal_line_height: f32,
    cached_terminal_cell_width: Option<(f32, f32, f32)>,
    frame_count: u64,
    term_line_scratch: String,
    term_spans_scratch: Vec<(Range<usize>, Attrs<'static>)>,
    quads_scratch: Vec<QuadInstance>,

    // Keep Window as the final field so `surface` drops before `window`.
    window: Arc<Window>,
}

impl GpuRenderer {
    pub fn new(window: Arc<Window>, display_handle: OwnedDisplayHandle) -> Result<Self, String> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(display_handle),
        ));

        let surface = instance
            .create_surface(window.clone())
            .map_err(|e| format!("failed to create wgpu surface: {e}"))?;

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|e| format!("failed to find suitable GPU adapter: {e}"))?;

        let adapter_limits = adapter.limits();
        let mut required_limits = wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter_limits.clone())
            .using_alignment(adapter_limits.clone());
        required_limits.max_inter_stage_shader_variables = required_limits
            .max_inter_stage_shader_variables
            .min(adapter_limits.max_inter_stage_shader_variables);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("lumen_device"),
            required_features: wgpu::Features::empty(),
            required_limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| format!("failed to create GPU device: {e}"))?;

        let caps = surface.get_capabilities(&adapter);
        let surface_format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reported zero supported texture formats".to_string())?;

        let alpha_mode = caps
            .alpha_modes
            .iter()
            .copied()
            .find(|m| *m == wgpu::CompositeAlphaMode::Opaque)
            .or_else(|| caps.alpha_modes.first().copied())
            .ok_or_else(|| "surface reported zero supported alpha modes".to_string())?;

        let present_mode = caps
            .present_modes
            .iter()
            .copied()
            .find(|m| *m == wgpu::PresentMode::Fifo)
            .or_else(|| caps.present_modes.first().copied())
            .unwrap_or(wgpu::PresentMode::Fifo);

        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format: surface_format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: size.width,
            height: size.height,
            present_mode,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };

        let surface_configured = if size.width > 0 && size.height > 0 {
            surface.configure(&device, &config);
            true
        } else {
            false
        };

        let surface_is_srgb = surface_format.is_srgb();
        let quad_pipeline = QuadPipeline::new(&device, surface_format);
        let modal_quad_pipeline = QuadPipeline::new(&device, surface_format);

        let mut font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let cache = Cache::new(&device);
        let color_mode = if surface_is_srgb {
            ColorMode::Accurate
        } else {
            ColorMode::Web
        };
        let mut atlas =
            TextAtlas::with_color_mode(&device, &queue, &cache, surface_format, color_mode);
        let text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let modal_text_renderer =
            TextRenderer::new(&mut atlas, &device, wgpu::MultisampleState::default(), None);
        let viewport = Viewport::new(&device, &cache);

        let text_metrics = Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL);
        let pane_buffers = vec![
            PaneRenderBuffers::new(&mut font_system, text_metrics),
            PaneRenderBuffers::new(&mut font_system, text_metrics),
        ];
        let mut status_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut sw_files_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut sw_search_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut sw_git_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut sw_outline_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut sw_projects_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut projects_save_btn_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut projects_status_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut projects_delete_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_case_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_regex_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_word_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_rep_mode_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_replace_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_replace_all_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_file_replace_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_status_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut outline_filter_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut sidebar_filter_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_branch_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_pull_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_push_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_refresh_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_commit_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_commit_btn_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut scm_empty_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_counter_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_case_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_regex_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_word_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_error_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_replace_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_replace_btn_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_replace_all_btn_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut palette_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut palette_list_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut palette_hint_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut completion_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut completion_detail_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut code_action_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut code_action_detail_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut hover_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut rename_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut rename_error_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut signature_help_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut signature_doc_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut peek_header_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut peek_preview_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut peek_list_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut hierarchy_header_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut hierarchy_tab0_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut hierarchy_tab1_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut hierarchy_list_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut problems_tab0_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut problems_tab1_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut problems_filter0_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut problems_filter1_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut problems_filter2_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut problems_filter3_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut ws_space_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut ws_tab_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut tab_pin_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut tab_close_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut terminal_measure_buffer = Buffer::new(&mut font_system, text_metrics);

        status_buffer.set_wrap(Wrap::None);
        sw_files_buffer.set_wrap(Wrap::None);
        sw_search_buffer.set_wrap(Wrap::None);
        sw_git_buffer.set_wrap(Wrap::None);
        sw_outline_buffer.set_wrap(Wrap::None);
        sw_projects_buffer.set_wrap(Wrap::None);
        projects_save_btn_buffer.set_wrap(Wrap::None);
        projects_status_buffer.set_wrap(Wrap::None);
        projects_delete_buffer.set_wrap(Wrap::None);
        project_search_input_buffer.set_wrap(Wrap::None);
        project_search_case_buffer.set_wrap(Wrap::None);
        project_search_regex_buffer.set_wrap(Wrap::None);
        project_search_word_buffer.set_wrap(Wrap::None);
        project_search_rep_mode_buffer.set_wrap(Wrap::None);
        project_search_replace_input_buffer.set_wrap(Wrap::None);
        project_search_replace_all_buffer.set_wrap(Wrap::None);
        project_search_file_replace_buffer.set_wrap(Wrap::None);
        project_search_status_buffer.set_wrap(Wrap::None);
        outline_filter_buffer.set_wrap(Wrap::None);
        sidebar_filter_buffer.set_wrap(Wrap::None);
        scm_branch_buffer.set_wrap(Wrap::None);
        scm_pull_buffer.set_wrap(Wrap::None);
        scm_push_buffer.set_wrap(Wrap::None);
        scm_refresh_buffer.set_wrap(Wrap::None);
        scm_commit_input_buffer.set_wrap(Wrap::None);
        scm_commit_btn_buffer.set_wrap(Wrap::None);
        scm_empty_buffer.set_wrap(Wrap::None);
        search_input_buffer.set_wrap(Wrap::None);
        search_counter_buffer.set_wrap(Wrap::None);
        search_case_buffer.set_wrap(Wrap::None);
        search_regex_buffer.set_wrap(Wrap::None);
        search_word_buffer.set_wrap(Wrap::None);
        search_error_buffer.set_wrap(Wrap::None);
        search_replace_input_buffer.set_wrap(Wrap::None);
        search_replace_btn_buffer.set_wrap(Wrap::None);
        search_replace_all_btn_buffer.set_wrap(Wrap::None);
        palette_input_buffer.set_wrap(Wrap::None);
        palette_list_buffer.set_wrap(Wrap::None);
        palette_hint_buffer.set_wrap(Wrap::None);
        completion_buffer.set_wrap(Wrap::None);
        completion_detail_buffer.set_wrap(Wrap::None);
        code_action_buffer.set_wrap(Wrap::None);
        code_action_detail_buffer.set_wrap(Wrap::None);
        hover_buffer.set_wrap(Wrap::None);
        rename_input_buffer.set_wrap(Wrap::None);
        rename_error_buffer.set_wrap(Wrap::None);
        signature_help_buffer.set_wrap(Wrap::None);
        signature_doc_buffer.set_wrap(Wrap::None);
        peek_header_buffer.set_wrap(Wrap::None);
        peek_preview_buffer.set_wrap(Wrap::None);
        peek_list_buffer.set_wrap(Wrap::None);
        hierarchy_header_buffer.set_wrap(Wrap::None);
        hierarchy_tab0_buffer.set_wrap(Wrap::None);
        hierarchy_tab1_buffer.set_wrap(Wrap::None);
        hierarchy_list_buffer.set_wrap(Wrap::None);
        problems_tab0_buffer.set_wrap(Wrap::None);
        problems_tab1_buffer.set_wrap(Wrap::None);
        problems_filter0_buffer.set_wrap(Wrap::None);
        problems_filter1_buffer.set_wrap(Wrap::None);
        problems_filter2_buffer.set_wrap(Wrap::None);
        problems_filter3_buffer.set_wrap(Wrap::None);
        ws_space_buffer.set_wrap(Wrap::None);
        ws_tab_buffer.set_wrap(Wrap::None);
        tab_pin_buffer.set_wrap(Wrap::None);
        tab_close_buffer.set_wrap(Wrap::None);
        terminal_measure_buffer.set_wrap(Wrap::None);
        let mut drag_label_buffer = Buffer::new(
            &mut font_system,
            Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL),
        );
        let mut confirm_title_buffer = Buffer::new(
            &mut font_system,
            Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL),
        );
        let mut confirm_list_buffer = Buffer::new(&mut font_system, Metrics::new(14.0, 22.0));
        let mut confirm_hints_buffer = Buffer::new(&mut font_system, Metrics::new(13.0, 20.0));
        let mut path_label_buffer = Buffer::new(&mut font_system, Metrics::new(13.0, 18.0));
        let mut path_input_buffer = Buffer::new(
            &mut font_system,
            Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL),
        );
        let mut path_footer_buffer = Buffer::new(&mut font_system, Metrics::new(13.0, 18.0));
        drag_label_buffer.set_wrap(Wrap::None);
        confirm_title_buffer.set_wrap(Wrap::None);
        confirm_list_buffer.set_wrap(Wrap::None);
        confirm_hints_buffer.set_wrap(Wrap::None);
        path_label_buffer.set_wrap(Wrap::None);
        path_input_buffer.set_wrap(Wrap::None);
        path_footer_buffer.set_wrap(Wrap::None);

        Ok(Self {
            instance,
            surface,
            device,
            queue,
            config,
            surface_is_srgb,
            surface_configured,
            quad_pipeline,
            modal_quad_pipeline,
            font_system,
            swash_cache,
            atlas,
            text_renderer,
            modal_text_renderer,
            viewport,
            pane_buffers,
            chooser_buffers: Vec::new(),
            status_buffer,
            sidebar_switcher_buffers: [
                sw_files_buffer,
                sw_search_buffer,
                sw_git_buffer,
                sw_outline_buffer,
                sw_projects_buffer,
            ],
            sidebar_row_buffers: Vec::new(),
            sidebar_filter_buffer,
            sidebar_icon_buffers: Vec::new(),
            sidebar_badge_buffers: Vec::new(),
            scm_branch_buffer,
            scm_pull_buffer,
            scm_push_buffer,
            scm_refresh_buffer,
            scm_commit_input_buffer,
            scm_commit_btn_buffer,
            scm_empty_buffer,
            scm_badge_buffers: Vec::new(),
            scm_action_buffers: Vec::new(),
            conflict_lens_buffers: Vec::new(),
            pane_overlay_buffers: Vec::new(),
            modal_dynamic_buffers: Vec::new(),
            projects_save_btn_buffer,
            projects_status_buffer,
            projects_delete_buffer,
            project_search_input_buffer,
            project_search_case_buffer,
            project_search_regex_buffer,
            project_search_word_buffer,
            project_search_rep_mode_buffer,
            project_search_replace_input_buffer,
            project_search_replace_all_buffer,
            project_search_file_replace_buffer,
            project_search_status_buffer,
            outline_filter_buffer,
            search_input_buffer,
            search_counter_buffer,
            search_case_buffer,
            search_regex_buffer,
            search_word_buffer,
            search_error_buffer,
            search_replace_input_buffer,
            search_replace_btn_buffer,
            search_replace_all_btn_buffer,
            palette_input_buffer,
            palette_list_buffer,
            palette_hint_buffer,
            completion_buffer,
            completion_detail_buffer,
            code_action_buffer,
            code_action_detail_buffer,
            hover_buffer,
            hover_cache: None,
            rename_input_buffer,
            rename_error_buffer,
            signature_help_buffer,
            signature_doc_buffer,
            peek_header_buffer,
            peek_preview_buffer,
            peek_list_buffer,
            hierarchy_header_buffer,
            hierarchy_tabs_buffers: [hierarchy_tab0_buffer, hierarchy_tab1_buffer],
            hierarchy_list_buffer,
            problems_tab_buffers: [problems_tab0_buffer, problems_tab1_buffer],
            problems_filter_buffers: [
                problems_filter0_buffer,
                problems_filter1_buffer,
                problems_filter2_buffer,
                problems_filter3_buffer,
            ],
            problems_row_buffers: Vec::new(),
            ws_space_buffer,
            ws_tab_buffer,
            tab_pin_buffer,
            tab_close_buffer,
            drag_label_buffer,
            confirm_title_buffer,
            confirm_list_buffer,
            confirm_hints_buffer,
            path_label_buffer,
            path_input_buffer,
            path_footer_buffer,
            terminal_pane_buffers: Vec::new(),
            terminal_measure_buffer,
            current_editor_font_size: FONT_SIZE_LOGICAL,
            current_editor_line_height: LINE_HEIGHT_LOGICAL,
            current_terminal_font_size: FONT_SIZE_LOGICAL,
            current_terminal_line_height: LINE_HEIGHT_LOGICAL,
            cached_terminal_cell_width: None,
            frame_count: 0,
            term_line_scratch: String::with_capacity(256),
            term_spans_scratch: Vec::with_capacity(64),
            quads_scratch: Vec::with_capacity(256),
            window,
        })
    }

    pub fn window(&self) -> &Window {
        &self.window
    }

    pub fn measure_terminal_cell_width_logical(&mut self, font_size: f32, line_height: f32) -> f32 {
        let fs = if font_size.is_finite() && font_size > 0.0 {
            font_size.clamp(8.0, 48.0)
        } else {
            FONT_SIZE_LOGICAL
        };
        let lh = if line_height.is_finite() && line_height > 0.0 {
            line_height.clamp(10.0, 72.0)
        } else {
            LINE_HEIGHT_LOGICAL
        };
        if let Some((cached_fs, cached_lh, cached_w)) = self.cached_terminal_cell_width
            && (cached_fs - fs).abs() <= f32::EPSILON
            && (cached_lh - lh).abs() <= f32::EPSILON
        {
            return cached_w;
        }

        let metrics = Metrics::new(fs, lh);
        self.terminal_measure_buffer.set_metrics(metrics);
        self.terminal_measure_buffer
            .set_size(Some(10_000.0), Some(lh));
        let attrs = Attrs::new().family(Family::Monospace);
        self.terminal_measure_buffer
            .set_text("MMMMMMMMMM", &attrs, Shaping::Advanced, None);
        self.terminal_measure_buffer
            .shape_until_scroll(&mut self.font_system, false);

        let mut measured = None;
        for run in self.terminal_measure_buffer.layout_runs() {
            if run.line_i == 0 {
                let mut max_x = 0.0f32;
                for glyph in run.glyphs {
                    max_x = max_x.max(glyph.x + glyph.w);
                }
                if max_x.is_finite() && max_x > 0.0 {
                    measured = Some(max_x / 10.0);
                }
                break;
            }
        }
        let cell_w =
            measured.unwrap_or_else(|| TerminalGridMetrics::default_cell_width_logical(fs));
        self.cached_terminal_cell_width = Some((fs, lh, cell_w));
        cell_w
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface_configured = false;
            return;
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        self.surface_configured = true;
    }

    fn reconfigure_surface(&mut self) {
        if self.config.width > 0 && self.config.height > 0 {
            self.surface.configure(&self.device, &self.config);
            self.surface_configured = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn sync_pane(
        &mut self,
        pane_idx: usize,
        input: &PaneRenderInput<'_>,
        raw_pane_rect: &PaneRect,
        view: &EditorView,
        highlighter: &mut SyntaxHighlighter,
        resolved_theme: &ResolvedTheme,
        workspace_root: &Path,
    ) -> (SyncedPaneLayout, Option<String>) {
        let scale = view.scale_factor_f32();
        let line_height_logical = view.line_height_logical();
        let cell_w_logical = view.mono_cell_width_logical();

        let bc_h_px = if input.show_breadcrumbs {
            (BREADCRUMBS_HEIGHT_LOGICAL * scale).round()
        } else {
            0.0
        };
        let tentative_insets = editor_view::pane_with_top_insets(*raw_pane_rect, bc_h_px, 0.0);
        let sticky_layout = if input.show_sticky_scroll && !input.sticky_headers.is_empty() {
            StickyScrollLayout::compute_for_pane(
                &tentative_insets.content_pane,
                &input.sticky_headers,
                line_height_logical,
                scale,
            )
        } else {
            None
        };
        let sticky_h_px = sticky_layout
            .as_ref()
            .map_or(0.0, StickyScrollLayout::height_px);
        let insets = editor_view::pane_with_top_insets(*raw_pane_rect, bc_h_px, sticky_h_px);
        let pane_rect = &insets.content_pane;

        let breadcrumbs_layout = insets.breadcrumbs_rect_px.and_then(|bc_rect| {
            let sym_refs: Vec<&OutlineSymbol> = input.enclosing_symbols.iter().collect();
            BreadcrumbsLayout::compute(
                bc_rect,
                input.doc.path(),
                Some(workspace_root),
                &sym_refs,
                scale,
            )
        });

        let total_lines = input.doc.len_lines();
        let visible_range = view.visible_line_range_for_pane_with_folds(
            input.scroll_y,
            pane_rect,
            total_lines,
            input.fold_map,
        );
        let vis_total = input
            .fold_map
            .map_or(total_lines, VisualLineMap::visual_line_count);
        let shaped_range =
            editor_view::buffered_line_range(visible_range.clone(), vis_total, SCROLL_BUFFER_LINES);
        let shaped_doc_lines = editor_view::visible_doc_lines_for_visual_range(
            shaped_range.clone(),
            total_lines,
            input.fold_map,
        );

        let gutter_logical_w = (pane_rect.gutter_w_px / scale).max(1.0);
        let pane_right_x = pane_rect.editor[0] + pane_rect.editor[2];
        let editor_logical_w = ((pane_right_x - pane_rect.text_origin_x_px).max(1.0)) / scale;
        let max_cols = editor_view::max_shaped_cols(editor_logical_w, cell_w_logical);

        let (
            gutter_text,
            body_text,
            rich_spans,
            rendered_inlay_hints,
            wrap_layout,
            visual_row_count,
        ) = if view.word_wrap() && input.fold_map.is_none() && input.inlay_hints.is_empty() {
            let wrap_cols = editor_view::wrap_cols_for_pane(pane_rect, scale, cell_w_logical);
            let (g, b, s, wl) = editor_view::build_visible_rich_spans_wrapped(
                input.doc,
                shaped_range.clone(),
                highlighter,
                wrap_cols,
            );
            let rows = wl.total_visual_rows;
            let mapped = s
                .into_iter()
                .map(|(r, k)| (r, LineSpanKind::Syntax(k)))
                .collect();
            (g, b, mapped, Vec::new(), Some(wl), rows)
        } else {
            let (g, b, s, hints) = editor_view::build_visible_rich_spans_ex(
                input.doc,
                &shaped_doc_lines,
                highlighter,
                input.semantic_tokens,
                input.inlay_hints,
                max_cols,
            );
            let rows = shaped_doc_lines.len();
            (g, b, s, hints, None, rows)
        };
        let editor_logical_h =
            (visual_row_count.max(1) as f32) * line_height_logical + line_height_logical;

        let gutter_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.text_muted.to_glyphon());
        let default_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.text_primary.to_glyphon());
        let inlay_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.inlay_hint_fg.to_glyphon());

        let overlay_params = OverlayViewportParams {
            tab_size: input.tab_size.clamp(1, 16),
            scroll_y_logical: input.scroll_y,
            scroll_x_logical: input.scroll_x,
            line_height_logical,
            cell_w_logical,
            scale_factor: scale,
        };
        let indent_guides = if input.indent_guides {
            compute_indent_guides(
                input.doc,
                input.fold_state,
                input.fold_map,
                visible_range.clone(),
                pane_rect,
                &overlay_params,
            )
        } else {
            Vec::new()
        };
        let whitespace_glyphs = compute_whitespace_glyphs(
            input.doc,
            input.render_whitespace,
            input.fold_map,
            visible_range.clone(),
            pane_rect,
            &overlay_params,
        );
        let fold_indicators = match (input.fold_state, input.fold_map) {
            (Some(fs), Some(fm)) => {
                compute_fold_indicators(fs, fm, visible_range.clone(), pane_rect, &overlay_params)
            }
            _ => Vec::new(),
        };
        let fold_pills = match (input.fold_state, input.fold_map) {
            (Some(fs), Some(fm)) => compute_fold_inline_pills(
                input.doc,
                fs,
                fm,
                visible_range.clone(),
                pane_rect,
                &overlay_params,
            ),
            _ => Vec::new(),
        };

        let pb = &mut self.pane_buffers[pane_idx];
        if view.show_line_numbers() && pane_rect.gutter_w_px > 0.0 {
            pb.gutter_buffer
                .set_size(Some(gutter_logical_w), Some(editor_logical_h));
            pb.gutter_buffer
                .set_text(&gutter_text, &gutter_attrs, Shaping::Advanced, None);
            pb.gutter_buffer
                .shape_until_scroll(&mut self.font_system, false);
        }

        pb.editor_buffer
            .set_size(Some(editor_logical_w), Some(editor_logical_h));
        pb.editor_buffer.set_rich_text(
            rich_spans.iter().map(|(range, kind)| {
                let attrs = match kind {
                    LineSpanKind::Syntax(hk) => Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.highlight_color(*hk).to_glyphon()),
                    LineSpanKind::InlayHint(_) => inlay_attrs.clone(),
                };
                (&body_text[range.clone()], attrs)
            }),
            &default_attrs,
            Shaping::Advanced,
            None,
        );
        pb.editor_buffer
            .shape_until_scroll(&mut self.font_system, false);

        if let Some(ref bc) = breadcrumbs_layout {
            let bc_w = (bc.bar_rect_px[2] / scale).max(1.0);
            pb.breadcrumbs_buffer
                .set_size(Some(bc_w), Some(BREADCRUMBS_HEIGHT_LOGICAL));
            let bc_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_muted.to_glyphon());
            pb.breadcrumbs_buffer
                .set_text(&bc.formatted_text, &bc_attrs, Shaping::Advanced, None);
            pb.breadcrumbs_buffer
                .shape_until_scroll(&mut self.font_system, false);
        }

        if let Some(ref st) = sticky_layout {
            let st_w = (st.panel_rect_px[2] / scale).max(1.0);
            let st_h = (st.panel_rect_px[3] / scale).max(line_height_logical);
            let mut st_text = String::new();
            for (idx, row) in st.rows.iter().enumerate() {
                if idx > 0 {
                    st_text.push('\n');
                }
                st_text.push_str(&row.text);
            }
            pb.sticky_scroll_buffer.set_size(Some(st_w), Some(st_h));
            pb.sticky_scroll_buffer.set_text(
                &st_text,
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_secondary.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            pb.sticky_scroll_buffer
                .shape_until_scroll(&mut self.font_system, false);
        }

        let editor_metrics = Metrics::new(view.font_size_logical(), line_height_logical);
        while pb.fold_gutter_buffers.len() < fold_indicators.len() {
            let mut b = Buffer::new(&mut self.font_system, editor_metrics);
            b.set_wrap(Wrap::None);
            pb.fold_gutter_buffers.push(b);
        }
        for (i, ind) in fold_indicators.iter().enumerate() {
            let w = (ind.rect_px[2] / scale).max(1.0);
            pb.fold_gutter_buffers[i].set_size(Some(w), Some(line_height_logical));
            pb.fold_gutter_buffers[i].set_text(ind.label, &gutter_attrs, Shaping::Advanced, None);
            pb.fold_gutter_buffers[i].shape_until_scroll(&mut self.font_system, false);
        }

        while pb.fold_pill_buffers.len() < fold_pills.len() {
            let mut b = Buffer::new(&mut self.font_system, editor_metrics);
            b.set_wrap(Wrap::None);
            pb.fold_pill_buffers.push(b);
        }
        for (i, pill) in fold_pills.iter().enumerate() {
            let w = (pill.rect_px[2] / scale).max(1.0);
            pb.fold_pill_buffers[i].set_size(Some(w), Some(line_height_logical));
            pb.fold_pill_buffers[i].set_text(&pill.label, &gutter_attrs, Shaping::Advanced, None);
            pb.fold_pill_buffers[i].shape_until_scroll(&mut self.font_system, false);
        }

        let clamped_cursor = input.cursor_char.min(input.doc.len_chars());
        let cursor_line = input.doc.rope().char_to_line(clamped_cursor);
        let mut show_virtual_text = false;
        let mut virtual_text_left_px = 0.0f32;
        let mut virtual_text_top_px = 0.0f32;
        let mut virtual_text_color = resolved_theme.diag_virtual_warning;
        let mut fallback_diag: Option<String> = None;

        if input.is_active_pane && !view.word_wrap() {
            if let Some(diag) = input.diagnostics.iter().find(|d| d.line == cursor_line) {
                let sanitized = editor_view::sanitize_single_line_message(&diag.message);
                if !sanitized.is_empty() {
                    let vt_color = match diag.severity {
                        DiagnosticSeverity::Error => resolved_theme.diag_virtual_error,
                        _ => resolved_theme.diag_virtual_warning,
                    };
                    let vt_text = format!("  {sanitized}");
                    let vt_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(vt_color.to_glyphon());
                    let measure_w = editor_logical_w.max(10_000.0);
                    pb.virtual_text_buffer
                        .set_size(Some(measure_w), Some(line_height_logical));
                    pb.virtual_text_buffer
                        .set_text(&vt_text, &vt_attrs, Shaping::Advanced, None);
                    pb.virtual_text_buffer
                        .shape_until_scroll(&mut self.font_system, false);

                    let vt_width_logical = measure_buffer_line_width(
                        &pb.virtual_text_buffer,
                        &vt_text,
                        cell_w_logical,
                    );

                    let cursor_vis_line = input
                        .fold_map
                        .map_or(Some(cursor_line), |fm| fm.doc_to_visual(cursor_line));
                    if let Some(vis_line) = cursor_vis_line
                        && visible_range.contains(&vis_line)
                        && let Some(buf_row) =
                            shaped_doc_lines.iter().position(|&d| d == cursor_line)
                    {
                        let line_str = input.doc.line_str(cursor_line).unwrap_or_default();
                        let line_char_len = line_str.chars().count();
                        let extra_cols = editor_view::inlay_hint_extra_cols_before_for_line(
                            input.inlay_hints,
                            cursor_line,
                            Some(line_str.as_str()),
                            line_char_len + 1,
                        );
                        let line_end_logical = measure_cursor_advance(
                            &pb.editor_buffer,
                            buf_row,
                            line_str.len(),
                            line_char_len + extra_cols,
                            cell_w_logical,
                        ) + extra_cols as f32 * cell_w_logical;

                        if editor_view::virtual_text_fits_pane(
                            pane_rect,
                            scale,
                            line_end_logical,
                            vt_width_logical,
                        ) {
                            show_virtual_text = true;
                            virtual_text_left_px =
                                pane_rect.text_origin_x_px + line_end_logical * scale;
                            virtual_text_top_px = pane_rect.editor_top_y_px
                                + (TOP_PAD_LOGICAL + vis_line as f32 * line_height_logical
                                    - input.scroll_y)
                                    * scale;
                            virtual_text_color = vt_color;
                        } else {
                            fallback_diag = Some(sanitized);
                        }
                    } else {
                        fallback_diag = Some(sanitized);
                    }
                }
            }
            if !show_virtual_text && let Some(blame_raw) = input.inline_blame {
                let sanitized = editor_view::sanitize_single_line_message(blame_raw);
                if !sanitized.is_empty() {
                    let vt_color = resolved_theme.text_muted;
                    let vt_text = format!("    {sanitized}");
                    let vt_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(vt_color.to_glyphon());
                    let measure_w = editor_logical_w.max(10_000.0);
                    pb.virtual_text_buffer
                        .set_size(Some(measure_w), Some(line_height_logical));
                    pb.virtual_text_buffer
                        .set_text(&vt_text, &vt_attrs, Shaping::Advanced, None);
                    pb.virtual_text_buffer
                        .shape_until_scroll(&mut self.font_system, false);
                    let vt_width_logical = measure_buffer_line_width(
                        &pb.virtual_text_buffer,
                        &vt_text,
                        cell_w_logical,
                    );
                    let cursor_vis_line = input
                        .fold_map
                        .map_or(Some(cursor_line), |fm| fm.doc_to_visual(cursor_line));
                    if let Some(vis_line) = cursor_vis_line
                        && visible_range.contains(&vis_line)
                        && let Some(buf_row) =
                            shaped_doc_lines.iter().position(|&d| d == cursor_line)
                    {
                        let line_str = input.doc.line_str(cursor_line).unwrap_or_default();
                        let line_char_len = line_str.chars().count();
                        let extra_cols = editor_view::inlay_hint_extra_cols_before_for_line(
                            input.inlay_hints,
                            cursor_line,
                            Some(line_str.as_str()),
                            line_char_len + 1,
                        );
                        let line_end_logical = measure_cursor_advance(
                            &pb.editor_buffer,
                            buf_row,
                            line_str.len(),
                            line_char_len + extra_cols,
                            cell_w_logical,
                        ) + extra_cols as f32 * cell_w_logical;
                        if editor_view::virtual_text_fits_pane(
                            pane_rect,
                            scale,
                            line_end_logical,
                            vt_width_logical,
                        ) {
                            show_virtual_text = true;
                            virtual_text_left_px =
                                pane_rect.text_origin_x_px + line_end_logical * scale;
                            virtual_text_top_px = pane_rect.editor_top_y_px
                                + (TOP_PAD_LOGICAL + vis_line as f32 * line_height_logical
                                    - input.scroll_y)
                                    * scale;
                            virtual_text_color = vt_color;
                        }
                    }
                }
            }
        }

        let text_top_px =
            view.text_area_top_px_for_pane(input.scroll_y, pane_rect, shaped_range.start);

        (
            SyncedPaneLayout {
                effective_pane_rect: *pane_rect,
                breadcrumbs_layout,
                sticky_layout,
                text_top_px,
                visible_vis_start: visible_range.start,
                visible_vis_end: visible_range.end,
                shaped_vis_start: shaped_range.start,
                shaped_vis_end: shaped_range.end,
                shaped_doc_lines,
                rendered_inlay_hints,
                indent_guides,
                whitespace_glyphs,
                fold_indicators,
                fold_pills,
                show_virtual_text,
                virtual_text_left_px,
                virtual_text_top_px,
                virtual_text_color,
                wrap_layout,
            },
            fallback_diag,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        panes: &[PaneRenderInput<'_>],
        metrics: &LayoutMetrics,
        view: &EditorView,
        highlighter: &mut SyntaxHighlighter,
        search_overlay: &SearchOverlayState,
        palette: &PaletteState,
        completion_popup: &CompletionPopupState,
        hover_tooltip: &HoverTooltipState,
        code_action_popup: &CodeActionPopupState,
        file_tree: &FileTree,
        active_file: Option<&Path>,
        sidebar_mode: SidebarMode,
        project_search: &ProjectSearchPanelState,
        projects: &[lumen_core::SavedProject],
        projects_panel: &ProjectsPanelState,
        rename_popup: &RenamePopupState,
        code_actions_supported: bool,
        split_dragging: bool,
        focus_target: FocusTarget,
        lsp_status: &LspStatus,
        git_branch: Option<&str>,
        diff_counts: Option<(usize, usize, usize)>,
        terminals: &[TerminalRenderInput<'_>],
        terminal_dividers: &[[f32; 4]],
        pane_rects: &[PaneRect],
        workspace_dividers: &[lumen_core::WorkspaceDividerLayout],
        choosers: &[ChooserRenderInput],
        resolved_theme: &ResolvedTheme,
        keymap: &lumen_core::Keymap,
        status_flash: Option<&str>,
        status_flash_is_error: bool,
        drag_overlay: &DragOverlayState,
        confirm_modal: Option<&ConfirmModalState>,
        path_input: Option<&PathInputState>,
        aux: &RenderAux<'_>,
    ) -> RenderOutcome {
        let size = self.window.inner_size();
        if size.width == 0 || size.height == 0 {
            self.surface_configured = false;
            return RenderOutcome::SkippedZeroSize;
        }
        if !self.surface_configured
            || self.config.width != size.width
            || self.config.height != size.height
        {
            self.resize(size.width, size.height);
        }

        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(frame) => frame,
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => {
                drop(frame);
                self.reconfigure_surface();
                return RenderOutcome::NeedsRecoveryRedraw;
            }
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.reconfigure_surface();
                return RenderOutcome::NeedsRecoveryRedraw;
            }
            wgpu::CurrentSurfaceTexture::Lost => {
                match self.instance.create_surface(self.window.clone()) {
                    Ok(new_surface) => {
                        self.surface = new_surface;
                        self.reconfigure_surface();
                        return RenderOutcome::NeedsRecoveryRedraw;
                    }
                    Err(err) => {
                        return RenderOutcome::Fatal(format!(
                            "failed to recreate lost surface: {err}"
                        ));
                    }
                }
            }
            wgpu::CurrentSurfaceTexture::Occluded | wgpu::CurrentSurfaceTexture::Timeout => {
                return RenderOutcome::SkippedOccludedOrTimeout;
            }
            wgpu::CurrentSurfaceTexture::Validation => {
                return RenderOutcome::Fatal("wgpu surface validation error".to_string());
            }
        };

        self.viewport.update(
            &self.queue,
            Resolution {
                width: self.config.width,
                height: self.config.height,
            },
        );

        let font_size_logical = view.font_size_logical();
        let line_height_logical = view.line_height_logical();
        let pane_count = panes.len().min(pane_rects.len());
        let editor_metrics = Metrics::new(font_size_logical, line_height_logical);
        while self.pane_buffers.len() < pane_count {
            self.pane_buffers.push(PaneRenderBuffers::new(
                &mut self.font_system,
                editor_metrics,
            ));
        }
        if (font_size_logical - self.current_editor_font_size).abs() > f32::EPSILON
            || (line_height_logical - self.current_editor_line_height).abs() > f32::EPSILON
        {
            for pb in &mut self.pane_buffers {
                pb.set_editor_metrics(editor_metrics);
            }
            self.current_editor_font_size = font_size_logical;
            self.current_editor_line_height = line_height_logical;
        }

        let scale = metrics.scale_factor;
        let cell_w_logical = view.mono_cell_width_logical();

        let mut synced_panes: Vec<Option<SyncedPaneLayout>> = vec![None; pane_count];
        let mut active_fallback_diag: Option<String> = None;

        for pane_idx in 0..pane_count {
            let (synced, fallback) = self.sync_pane(
                pane_idx,
                &panes[pane_idx],
                &pane_rects[pane_idx],
                view,
                highlighter,
                resolved_theme,
                aux.workspace_root,
            );
            synced_panes[pane_idx] = Some(synced);
            if panes[pane_idx].is_active_pane && fallback.is_some() {
                active_fallback_diag = fallback;
            }
        }

        // Status bar text for the active pane.
        let active_pane_idx = panes
            .iter()
            .take(pane_count)
            .position(|p| p.is_active_pane)
            .unwrap_or(0);

        if metrics.show_status_bar && metrics.status_h_px > 0.0 {
            let status_text = if pane_count > 0 {
                let active_doc = panes[active_pane_idx].doc;
                let trailing = status_flash.or(active_fallback_diag.as_deref());
                let mut text = editor_view::format_status_bar_with_git_diff_ex(
                    active_doc,
                    git_branch,
                    diff_counts,
                    lsp_status,
                    trailing,
                );
                if trailing.is_none()
                    && matches!(lsp_status, LspStatus::Off)
                    && lumen_lsp::server_kind_for_language(active_doc.language()).is_some()
                {
                    text.push_str(" (Ctrl+Shift+L)");
                }
                if code_actions_supported {
                    let cursor_line = active_doc.line_col().0;
                    if panes[active_pane_idx]
                        .diagnostics
                        .iter()
                        .any(|d| d.line == cursor_line)
                    {
                        text.push_str(" | [fix: Ctrl+.]");
                    }
                }
                text
            } else {
                let mode_label = match focus_target {
                    FocusTarget::PaneChooser => "NEW SPLIT",
                    FocusTarget::WorkspaceTerminal | FocusTarget::Terminal => "TERMINAL",
                    _ => "LUMEN",
                };
                let mut parts = vec![mode_label.to_string()];
                if let Some(branch) = git_branch {
                    parts.push(format!("git:{branch}"));
                }
                if let Some(flash) = status_flash {
                    parts.push(flash.to_string());
                } else if matches!(focus_target, FocusTarget::PaneChooser) {
                    parts.push(
                        "Ctrl+P Open | Ctrl+Shift+P Commands | Ctrl+B Files | Drag & drop to open"
                            .to_string(),
                    );
                }
                parts.join(" | ")
            };
            let status_color = if status_flash_is_error && status_flash.is_some() {
                resolved_theme.diag_error
            } else {
                resolved_theme.accent
            };
            let status_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(status_color.to_glyphon());
            let status_logical_w = (metrics.screen_w_px / scale).max(1.0);
            let status_logical_h = (metrics.status_h_px / scale).max(LINE_HEIGHT_LOGICAL);
            self.status_buffer
                .set_size(Some(status_logical_w), Some(status_logical_h));
            self.status_buffer
                .set_text(&status_text, &status_attrs, Shaping::Advanced, None);
            self.status_buffer
                .shape_until_scroll(&mut self.font_system, false);
        }

        let mut split_badges: Vec<Option<SplitBadgeLayout>> = Vec::with_capacity(pane_count);
        let mut tab_layouts: Vec<TabBarLayout> = Vec::with_capacity(pane_count);
        for idx in 0..pane_count {
            let (badge, tabs_rect) =
                split_badge_partition(pane_rects[idx].tab_bar, panes[idx].pane_number, scale);
            split_badges.push(badge);
            let tab_layout = if !panes[idx].tab_metas.is_empty() {
                TabBarLayout::compute_meta_in_rect(
                    panes[idx].tab_metas,
                    tabs_rect,
                    scale,
                    panes[idx].show_file_icons,
                )
            } else {
                TabBarLayout::compute_in_rect(panes[idx].tabs, tabs_rect, scale)
            };
            tab_layouts.push(tab_layout);
        }

        let switcher_layout = SidebarModeSwitcherLayoutV2::compute(metrics, sidebar_mode);
        let content_top_y_px = switcher_layout
            .as_ref()
            .map_or(metrics.editor_top_y_px, |sw| sw.content_top_y_px());

        let sidebar_layout: Option<SidebarRichLayout> = if sidebar_mode == SidebarMode::Files {
            SidebarLayout::compute_rich(
                file_tree,
                metrics,
                &SidebarRichOptions {
                    active_file,
                    content_top_y_px,
                    show_file_icons: aux.show_file_icons,
                    filter_active: aux.file_tree_filter_active,
                    git_statuses: aux.git_tree_statuses,
                    drop_target_path: aux.tree_drop_target,
                },
            )
        } else {
            None
        };
        let scm_layout = if sidebar_mode == SidebarMode::SourceControl {
            aux.scm_panel.and_then(|scm| {
                SourceControlPanelLayout::compute_below_y(
                    scm,
                    metrics,
                    content_top_y_px,
                    focus_target == FocusTarget::SidebarSourceControl,
                )
            })
        } else {
            None
        };
        let project_search_layout = match sidebar_mode {
            SidebarMode::Search => ProjectSearchLayout::compute_below_y(
                project_search,
                metrics,
                content_top_y_px,
                focus_target,
            ),
            _ => None,
        };
        let outline_layout = if sidebar_mode == SidebarMode::Outline {
            OutlinePanelLayout::compute_below_y(
                aux.outline_symbols,
                aux.outline_panel,
                metrics,
                content_top_y_px,
                focus_target == FocusTarget::SidebarOutline,
            )
        } else {
            None
        };
        let projects_layout = if sidebar_mode == SidebarMode::Projects {
            ProjectsPanelLayout::compute_below_y(
                projects,
                projects_panel,
                metrics,
                file_tree.root(),
                content_top_y_px,
                focus_target == FocusTarget::SidebarProjects,
            )
        } else {
            None
        };
        let sidebar_group_state: Option<&ProjectSearchPanelState> = match sidebar_mode {
            SidebarMode::Search => Some(project_search),
            _ => None,
        };
        let sidebar_group_status: String = match sidebar_mode {
            SidebarMode::Search => project_search.status_label(),
            _ => String::new(),
        };

        let canvas_bg_color = resolved_theme.canvas_bg.to_gpu_rgba(self.surface_is_srgb);
        let surface_color = resolved_theme.surface.to_gpu_rgba(self.surface_is_srgb);
        let border_color = resolved_theme.border.to_gpu_rgba(self.surface_is_srgb);
        let accent_color = resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb);
        let accent_soft_color = resolved_theme.accent_soft.to_gpu_rgba(self.surface_is_srgb);
        let muted_color = resolved_theme.text_muted.to_gpu_rgba(self.surface_is_srgb);
        let search_match_color = resolved_theme
            .search_match_bg
            .to_gpu_rgba(self.surface_is_srgb);
        let search_active_color = resolved_theme
            .search_active_match_bg
            .to_gpu_rgba(self.surface_is_srgb);
        let ps_match_bg_color = ThemeColor::rgba(
            resolved_theme.accent.r,
            resolved_theme.accent.g,
            resolved_theme.accent.b,
            64,
        )
        .to_gpu_rgba(self.surface_is_srgb);

        let chrome_metrics = Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL);
        let mut quads = std::mem::take(&mut self.quads_scratch);
        quads.clear();
        quads.reserve(32 + tab_layouts.iter().map(|t| t.items.len() * 2).sum::<usize>());

        // 0. Sidebar background, switcher, and active mode chrome.
        if metrics.sidebar_visible && metrics.sidebar_w_px > 0.0 {
            quads.push(QuadInstance::new(metrics.sidebar_rect_px, surface_color));
            if metrics.sidebar_border_rect_px[2] > 0.0 && metrics.sidebar_border_rect_px[3] > 0.0 {
                quads.push(QuadInstance::new(
                    metrics.sidebar_border_rect_px,
                    border_color,
                ));
            }

            if metrics.pane_count > 1
                && metrics.sidebar_top_filler_rect_px[2] > 0.0
                && metrics.sidebar_top_filler_rect_px[3] > 0.0
            {
                let filler = metrics.sidebar_top_filler_rect_px;
                quads.push(QuadInstance::new(filler, surface_color));
                quads.push(QuadInstance::new(
                    [filler[0] + filler[2], filler[1], 1.0, filler[3]],
                    border_color,
                ));
                quads.push(QuadInstance::new(
                    [
                        filler[0],
                        filler[1] + (filler[3] - 1.0).max(0.0),
                        filler[2],
                        1.0,
                    ],
                    border_color,
                ));
            }

            if let Some(ref sw) = switcher_layout {
                quads.push(QuadInstance::new(sw.bar_rect_px, surface_color));
                quads.push(QuadInstance::new(sw.bottom_border_rect_px, border_color));
                quads.push(QuadInstance::new(sw.active_underline_rect_px, accent_color));
            }

            if let Some(ref sb) = sidebar_layout {
                if let Some(filter) = &sb.filter_bar {
                    let fborder = if filter.is_focused {
                        accent_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(filter.border_rect_px, fborder));
                    quads.push(QuadInstance::new(filter.rect_px, canvas_bg_color));
                }
                if let Some(bg_rect) = sb.selected_bg_rect_px {
                    quads.push(QuadInstance::new(bg_rect, border_color));
                }
                if let Some(bar_rect) = sb.selected_accent_rect_px {
                    quads.push(QuadInstance::new(bar_rect, accent_color));
                }
                if let Some(drop_rect) = sb.drop_target_rect_px {
                    let drop_bg = ThemeColor::rgba(
                        resolved_theme.accent.r,
                        resolved_theme.accent.g,
                        resolved_theme.accent.b,
                        48,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    quads.push(QuadInstance::new(drop_rect, drop_bg));
                }
                for row in &sb.rows {
                    if let Some(ind_rect) = row.drop_indicator_rect_px {
                        quads.push(QuadInstance::new(ind_rect, accent_color));
                    }
                }
            }

            if let Some(ref scm) = scm_layout {
                quads.push(QuadInstance::new(scm.branch_button_rect_px, border_color));
                quads.push(QuadInstance::new(scm.pull_button_rect_px, border_color));
                quads.push(QuadInstance::new(scm.push_button_rect_px, border_color));
                quads.push(QuadInstance::new(scm.refresh_button_rect_px, border_color));
                let input_border = if focus_target == FocusTarget::SidebarSourceControl
                    && aux.scm_panel.is_some_and(|s| s.is_commit_input_focused())
                {
                    accent_color
                } else {
                    border_color
                };
                quads.push(QuadInstance::new(
                    scm.commit_input_border_rect_px,
                    input_border,
                ));
                quads.push(QuadInstance::new(scm.commit_input_rect_px, canvas_bg_color));
                if let Some(cursor_rect) = scm.commit_cursor_rect_px {
                    quads.push(QuadInstance::new(cursor_rect, accent_color));
                }
                let commit_btn_bg = if scm.commit_button_enabled {
                    accent_color
                } else {
                    border_color
                };
                quads.push(QuadInstance::new(scm.commit_button_rect_px, commit_btn_bg));
                for row in &scm.rows {
                    if row.is_selected {
                        quads.push(QuadInstance::new(row.rect_px, border_color));
                    }
                    if let Some(bar_rect) = row.accent_bar_rect_px {
                        quads.push(QuadInstance::new(bar_rect, accent_color));
                    }
                    if let Some(act_rect) = row.primary_action_rect_px {
                        quads.push(QuadInstance::new(act_rect, surface_color));
                    }
                    if let Some(disc_rect) = row.discard_action_rect_px {
                        quads.push(QuadInstance::new(disc_rect, surface_color));
                    }
                }
            }

            if let Some(ref ps) = project_search_layout {
                if sidebar_mode == SidebarMode::Search {
                    let input_border = if ps.input_focused {
                        accent_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(ps.input_border_rect_px, input_border));
                    quads.push(QuadInstance::new(ps.input_rect_px, canvas_bg_color));

                    let case_border = if ps.case_sensitive_active {
                        accent_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(
                        ps.case_toggle_border_rect_px,
                        case_border,
                    ));
                    quads.push(QuadInstance::new(ps.case_toggle_rect_px, canvas_bg_color));

                    let regex_border = if ps.regex_active {
                        accent_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(
                        ps.regex_toggle_border_rect_px,
                        regex_border,
                    ));
                    quads.push(QuadInstance::new(ps.regex_toggle_rect_px, canvas_bg_color));

                    let word_border = if ps.whole_word_active {
                        accent_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(
                        ps.whole_word_toggle_border_rect_px,
                        word_border,
                    ));
                    quads.push(QuadInstance::new(
                        ps.whole_word_toggle_rect_px,
                        canvas_bg_color,
                    ));

                    let rep_toggle_bg = if ps.replace_mode {
                        accent_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(
                        ps.replace_mode_toggle_rect_px,
                        rep_toggle_bg,
                    ));
                    if ps.replace_mode {
                        if let Some(rb) = ps.replace_input_border_rect_px {
                            let rborder = if ps.replace_input_focused {
                                accent_color
                            } else {
                                border_color
                            };
                            quads.push(QuadInstance::new(rb, rborder));
                        }
                        if let Some(rr) = ps.replace_input_rect_px {
                            quads.push(QuadInstance::new(rr, canvas_bg_color));
                        }
                        if let Some(btn) = ps.replace_all_btn_rect_px {
                            quads.push(QuadInstance::new(btn, border_color));
                        }
                    }
                }

                if ps.replace_mode && !ps.preview_rows.is_empty() {
                    let add_tint = ThemeColor::rgba(
                        resolved_theme.diff_added.r,
                        resolved_theme.diff_added.g,
                        resolved_theme.diff_added.b,
                        32,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    let del_tint = ThemeColor::rgba(
                        resolved_theme.diff_deleted.r,
                        resolved_theme.diff_deleted.g,
                        resolved_theme.diff_deleted.b,
                        32,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    let all_preview = project_search.preview_rows();
                    for prow in &ps.preview_rows {
                        if let Some(btn) = prow.replace_btn_rect_px {
                            quads.push(QuadInstance::new(btn, border_color));
                        }
                        if let Some(ProjectReplacePreviewRow::DiffLine { kind, .. }) =
                            all_preview.get(prow.index)
                        {
                            let bg = match kind {
                                ReplaceDiffLineKind::Insert => Some(add_tint),
                                ReplaceDiffLineKind::Delete => Some(del_tint),
                                ReplaceDiffLineKind::Context => None,
                            };
                            if let Some(c) = bg {
                                quads.push(QuadInstance::new(prow.rect_px, c));
                            }
                        }
                    }
                } else {
                    for row in &ps.rows {
                        if row.is_selected && (ps.results_focused || !row.is_header) {
                            quads.push(QuadInstance::new(row.rect_px, border_color));
                            if ps.results_focused {
                                let bar_w = (2.0 * scale).round().max(2.0);
                                quads.push(QuadInstance::new(
                                    [row.rect_px[0], row.rect_px[1], bar_w, row.rect_px[3]],
                                    accent_color,
                                ));
                            }
                        }
                    }
                }
            }

            if let Some(ref ol) = outline_layout {
                quads.push(QuadInstance::new(ol.filter_rect_px, canvas_bg_color));
                quads.push(QuadInstance::new(ol.filter_border_rect_px, border_color));
                for row in &ol.rows {
                    if row.is_selected {
                        quads.push(QuadInstance::new(row.rect_px, border_color));
                    }
                    if let Some(bar_rect) = row.accent_bar_rect_px {
                        quads.push(QuadInstance::new(bar_rect, accent_color));
                    }
                }
            }

            if let Some(ref pl) = projects_layout {
                quads.push(QuadInstance::new(
                    pl.save_button_border_rect_px,
                    accent_color,
                ));
                quads.push(QuadInstance::new(pl.save_button_rect_px, canvas_bg_color));
                for row in &pl.rows {
                    if row.is_selected {
                        quads.push(QuadInstance::new(row.rect_px, border_color));
                    }
                    if let Some(bar_rect) = row.accent_bar_rect_px {
                        quads.push(QuadInstance::new(bar_rect, accent_color));
                    }
                }
            }
        }

        // Shape sidebar text buffers (and collect any match highlight quads for project search).
        if let Some(ref sw) = switcher_layout {
            for idx in 0..5 {
                let color = if sidebar_mode == sw.tab_modes[idx] {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_muted
                };
                let w = ((sw.tab_rects_px[idx][2] / scale) - 2.0).max(1.0);
                self.sidebar_switcher_buffers[idx].set_size(Some(w), Some(LINE_HEIGHT_LOGICAL));
                self.sidebar_switcher_buffers[idx].set_text(
                    sw.tab_labels[idx],
                    &Attrs::new()
                        .family(Family::Monospace)
                        .color(color.to_glyphon()),
                    Shaping::Advanced,
                    None,
                );
                self.sidebar_switcher_buffers[idx].shape_until_scroll(&mut self.font_system, false);
            }
        }

        if let Some(ref sb) = sidebar_layout {
            if let Some(ref filter) = sb.filter_bar {
                let f_w =
                    ((filter.bounds_px[2] - filter.bounds_px[0]).max(1) as f32 / scale).max(1.0);
                self.sidebar_filter_buffer
                    .set_size(Some(f_w), Some(LINE_HEIGHT_LOGICAL));
                let (ftext, fcolor) = if filter.query.is_empty() {
                    (filter.placeholder, resolved_theme.text_muted)
                } else {
                    (filter.query.as_str(), resolved_theme.text_primary)
                };
                self.sidebar_filter_buffer.set_text(
                    ftext,
                    &Attrs::new()
                        .family(Family::Monospace)
                        .color(fcolor.to_glyphon()),
                    Shaping::Advanced,
                    None,
                );
                self.sidebar_filter_buffer
                    .shape_until_scroll(&mut self.font_system, false);
            }
            while self.sidebar_row_buffers.len() < sb.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            while self.sidebar_icon_buffers.len() < sb.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_icon_buffers.push(buf);
            }
            while self.sidebar_badge_buffers.len() < sb.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_badge_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(sb.rows.len().max(16));
            self.sidebar_icon_buffers.truncate(sb.rows.len().max(16));
            self.sidebar_badge_buffers.truncate(sb.rows.len().max(16));
            for (idx, row) in sb.rows.iter().enumerate() {
                let mut color = match row.base.role {
                    SidebarRowRole::Directory => resolved_theme.text_secondary,
                    SidebarRowRole::ActiveFile => resolved_theme.accent_soft,
                    SidebarRowRole::File => resolved_theme.text_primary,
                };
                if row.is_dimmed && row.base.role != SidebarRowRole::ActiveFile {
                    color = resolved_theme.text_muted;
                } else if let Some(badge) = row.git_badge
                    && row.base.role != SidebarRowRole::ActiveFile
                {
                    color = git_status_color(badge.kind, resolved_theme);
                }
                let row_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(color.to_glyphon());
                let row_logical_w =
                    (((row.text_bounds_px[2] - row.text_bounds_px[0]).max(1) as f32) / scale)
                        .max(1.0);
                let buf = &mut self.sidebar_row_buffers[idx];
                buf.set_size(Some(row_logical_w), Some(LINE_HEIGHT_LOGICAL));
                buf.set_text(&row.base.display_text, &row_attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(&mut self.font_system, false);

                if row.icon_text_origin_px.is_some() {
                    let icon_color = if row.is_dimmed {
                        resolved_theme.text_muted
                    } else {
                        icon_role_color(row.icon.color_role, resolved_theme)
                    };
                    let ibuf = &mut self.sidebar_icon_buffers[idx];
                    ibuf.set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
                    ibuf.set_text(
                        row.icon.tag,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(icon_color.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                    ibuf.shape_until_scroll(&mut self.font_system, false);
                }

                if let Some(badge) = row.git_badge {
                    let bcolor = git_status_color(badge.kind, resolved_theme);
                    let mut btext = [0u8; 4];
                    let bstr = badge.code.encode_utf8(&mut btext);
                    let bbuf = &mut self.sidebar_badge_buffers[idx];
                    bbuf.set_size(Some(20.0), Some(LINE_HEIGHT_LOGICAL));
                    bbuf.set_text(
                        bstr,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(bcolor.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                    bbuf.shape_until_scroll(&mut self.font_system, false);
                }
            }
        } else if let Some(ref scm) = scm_layout {
            let primary_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_primary.to_glyphon());
            let muted_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_muted.to_glyphon());
            let accent_soft_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.accent_soft.to_glyphon());
            let canvas_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.canvas_bg.to_glyphon());

            let branch_w = ((scm.branch_bounds_px[2] - scm.branch_bounds_px[0]).max(1) as f32
                / scale)
                .max(1.0);
            self.scm_branch_buffer
                .set_size(Some(branch_w), Some(LINE_HEIGHT_LOGICAL));
            self.scm_branch_buffer.set_text(
                &scm.branch_text,
                &accent_soft_attrs,
                Shaping::Advanced,
                None,
            );
            self.scm_branch_buffer
                .shape_until_scroll(&mut self.font_system, false);

            self.scm_pull_buffer
                .set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
            self.scm_pull_buffer
                .set_text("↓", &primary_attrs, Shaping::Advanced, None);
            self.scm_pull_buffer
                .shape_until_scroll(&mut self.font_system, false);

            self.scm_push_buffer
                .set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
            self.scm_push_buffer
                .set_text("↑", &primary_attrs, Shaping::Advanced, None);
            self.scm_push_buffer
                .shape_until_scroll(&mut self.font_system, false);

            self.scm_refresh_buffer
                .set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
            self.scm_refresh_buffer
                .set_text("↻", &primary_attrs, Shaping::Advanced, None);
            self.scm_refresh_buffer
                .shape_until_scroll(&mut self.font_system, false);

            let input_w = ((scm.commit_input_bounds_px[2] - scm.commit_input_bounds_px[0]).max(1)
                as f32
                / scale)
                .max(1.0);
            self.scm_commit_input_buffer
                .set_size(Some(input_w), Some(LINE_HEIGHT_LOGICAL));
            let input_attrs = if scm.commit_input_is_placeholder {
                &muted_attrs
            } else {
                &primary_attrs
            };
            self.scm_commit_input_buffer.set_text(
                &scm.commit_input_text,
                input_attrs,
                Shaping::Advanced,
                None,
            );
            self.scm_commit_input_buffer
                .shape_until_scroll(&mut self.font_system, false);

            let btn_w = ((scm.commit_button_bounds_px[2] - scm.commit_button_bounds_px[0]).max(1)
                as f32
                / scale)
                .max(1.0);
            self.scm_commit_btn_buffer
                .set_size(Some(btn_w), Some(LINE_HEIGHT_LOGICAL));
            let cbtn_attrs = if scm.commit_button_enabled {
                &canvas_attrs
            } else {
                &muted_attrs
            };
            self.scm_commit_btn_buffer.set_text(
                &scm.commit_button_label,
                cbtn_attrs,
                Shaping::Advanced,
                None,
            );
            self.scm_commit_btn_buffer
                .shape_until_scroll(&mut self.font_system, false);

            if let Some(ref msg) = scm.empty_message {
                let list_w = ((scm.list_bounds_px[2] - scm.list_bounds_px[0]).max(1) as f32
                    / scale)
                    .max(1.0);
                self.scm_empty_buffer
                    .set_size(Some(list_w), Some(LINE_HEIGHT_LOGICAL));
                self.scm_empty_buffer
                    .set_text(msg, &muted_attrs, Shaping::Advanced, None);
                self.scm_empty_buffer
                    .shape_until_scroll(&mut self.font_system, false);
            }

            while self.sidebar_row_buffers.len() < scm.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            while self.scm_badge_buffers.len() < scm.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.scm_badge_buffers.push(buf);
            }
            while self.scm_action_buffers.len() < scm.rows.len() * 2 {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.scm_action_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(scm.rows.len().max(16));
            self.scm_badge_buffers.truncate(scm.rows.len().max(16));
            self.scm_action_buffers
                .truncate((scm.rows.len() * 2).max(32));

            for (idx, row) in scm.rows.iter().enumerate() {
                let row_w = ((row.label_bounds_px[2] - row.label_bounds_px[0]).max(1) as f32
                    / scale)
                    .max(1.0);
                let label_color = match row.kind {
                    SourceControlRowViewKind::SectionHeader { .. } => resolved_theme.text_secondary,
                    SourceControlRowViewKind::FileEntry { .. } => {
                        if row.is_selected {
                            resolved_theme.accent_soft
                        } else {
                            resolved_theme.text_primary
                        }
                    }
                };
                let lbuf = &mut self.sidebar_row_buffers[idx];
                lbuf.set_size(Some(row_w), Some(LINE_HEIGHT_LOGICAL));
                lbuf.set_text(
                    &row.label_text,
                    &Attrs::new()
                        .family(Family::Monospace)
                        .color(label_color.to_glyphon()),
                    Shaping::Advanced,
                    None,
                );
                lbuf.shape_until_scroll(&mut self.font_system, false);

                if !row.badge_text.is_empty() {
                    let bcolor = row.badge_kind.map_or(resolved_theme.text_muted, |k| {
                        git_status_color(k, resolved_theme)
                    });
                    let bbuf = &mut self.scm_badge_buffers[idx];
                    bbuf.set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
                    bbuf.set_text(
                        &row.badge_text,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(bcolor.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                    bbuf.shape_until_scroll(&mut self.font_system, false);
                }

                if row.primary_action_rect_px.is_some() {
                    let abuf = &mut self.scm_action_buffers[idx * 2];
                    abuf.set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
                    abuf.set_text(
                        row.primary_action_label,
                        &accent_soft_attrs,
                        Shaping::Advanced,
                        None,
                    );
                    abuf.shape_until_scroll(&mut self.font_system, false);
                }
                if row.discard_action_rect_px.is_some() {
                    let dbuf = &mut self.scm_action_buffers[idx * 2 + 1];
                    dbuf.set_size(Some(24.0), Some(LINE_HEIGHT_LOGICAL));
                    dbuf.set_text(
                        row.discard_action_label,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(resolved_theme.diff_deleted.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                    dbuf.shape_until_scroll(&mut self.font_system, false);
                }
            }
        } else if let Some(ref pl) = projects_layout {
            let btn_w = ((pl.save_button_bounds_px[2] - pl.save_button_bounds_px[0]).max(1) as f32
                / scale)
                .max(1.0);
            self.projects_save_btn_buffer
                .set_size(Some(btn_w), Some(LINE_HEIGHT_LOGICAL));
            self.projects_save_btn_buffer.set_text(
                "+ Save Current Project",
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.accent_soft.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.projects_save_btn_buffer
                .shape_until_scroll(&mut self.font_system, false);

            let status_w =
                ((pl.status_bounds_px[2] - pl.status_bounds_px[0]).max(1) as f32 / scale).max(1.0);
            self.projects_status_buffer
                .set_size(Some(status_w), Some(LINE_HEIGHT_LOGICAL));
            self.projects_status_buffer.set_text(
                &pl.status_text,
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_muted.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.projects_status_buffer
                .shape_until_scroll(&mut self.font_system, false);

            self.projects_delete_buffer
                .set_size(Some(20.0), Some(LINE_HEIGHT_LOGICAL));
            self.projects_delete_buffer.set_text(
                "×",
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_muted.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.projects_delete_buffer
                .shape_until_scroll(&mut self.font_system, false);

            while self.sidebar_row_buffers.len() < pl.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(pl.rows.len().max(16));
            for (idx, row) in pl.rows.iter().enumerate() {
                let color = if !row.exists {
                    resolved_theme.text_muted
                } else if row.is_active {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_primary
                };
                let avail_px = (row.delete_rect_px[0] - row.text_origin_px[0]).max(1.0);
                let row_logical_w = (avail_px / scale).max(1.0);
                let buf = &mut self.sidebar_row_buffers[idx];
                buf.set_size(Some(row_logical_w), Some(LINE_HEIGHT_LOGICAL));
                buf.set_text(
                    &row.display_text,
                    &Attrs::new()
                        .family(Family::Monospace)
                        .color(color.to_glyphon()),
                    Shaping::Advanced,
                    None,
                );
                buf.shape_until_scroll(&mut self.font_system, false);
            }
        } else if let Some(ref ps) = project_search_layout {
            let primary_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_primary.to_glyphon());
            let muted_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_muted.to_glyphon());
            let accent_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.accent.to_glyphon());
            let accent_soft_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.accent_soft.to_glyphon());

            if sidebar_mode == SidebarMode::Search {
                let input_w = ((ps.input_bounds_px[2] - ps.input_bounds_px[0]).max(1) as f32
                    / scale)
                    .max(1.0);
                self.project_search_input_buffer
                    .set_size(Some(input_w), Some(LINE_HEIGHT_LOGICAL));
                if project_search.query().is_empty() {
                    self.project_search_input_buffer.set_text(
                        "Search in files...",
                        &muted_attrs,
                        Shaping::Advanced,
                        None,
                    );
                } else {
                    self.project_search_input_buffer.set_text(
                        project_search.query(),
                        &primary_attrs,
                        Shaping::Advanced,
                        None,
                    );
                }
                self.project_search_input_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                if ps.input_focused {
                    let caret_w = (2.0 * scale).round().max(1.0);
                    let caret_h = (LINE_HEIGHT_LOGICAL * scale).round().max(1.0);
                    let advance_logical = if project_search.query().is_empty() {
                        0.0
                    } else {
                        measure_cursor_advance(
                            &self.project_search_input_buffer,
                            0,
                            project_search.cursor_byte_offset(),
                            project_search.cursor_char(),
                            cell_w_logical,
                        )
                    };
                    let max_caret_x =
                        (ps.input_bounds_px[2] as f32 - caret_w).max(ps.input_text_origin_px[0]);
                    let caret_x = (ps.input_text_origin_px[0] + advance_logical * scale)
                        .clamp(ps.input_text_origin_px[0], max_caret_x);
                    quads.push(QuadInstance::new(
                        [caret_x, ps.input_text_origin_px[1], caret_w, caret_h],
                        accent_color,
                    ));
                }

                let case_w = ((ps.case_toggle_bounds_px[2] - ps.case_toggle_bounds_px[0]).max(1)
                    as f32
                    / scale)
                    .max(1.0);
                self.project_search_case_buffer
                    .set_size(Some(case_w), Some(LINE_HEIGHT_LOGICAL));
                self.project_search_case_buffer.set_text(
                    "Aa",
                    if ps.case_sensitive_active {
                        &accent_attrs
                    } else {
                        &muted_attrs
                    },
                    Shaping::Advanced,
                    None,
                );
                self.project_search_case_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let regex_w = ((ps.regex_toggle_bounds_px[2] - ps.regex_toggle_bounds_px[0]).max(1)
                    as f32
                    / scale)
                    .max(1.0);
                self.project_search_regex_buffer
                    .set_size(Some(regex_w), Some(LINE_HEIGHT_LOGICAL));
                self.project_search_regex_buffer.set_text(
                    ".*",
                    if ps.regex_active {
                        &accent_attrs
                    } else {
                        &muted_attrs
                    },
                    Shaping::Advanced,
                    None,
                );
                self.project_search_regex_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let word_w = ((ps.whole_word_toggle_bounds_px[2]
                    - ps.whole_word_toggle_bounds_px[0])
                    .max(1) as f32
                    / scale)
                    .max(1.0);
                self.project_search_word_buffer
                    .set_size(Some(word_w), Some(LINE_HEIGHT_LOGICAL));
                self.project_search_word_buffer.set_text(
                    "\\b",
                    if ps.whole_word_active {
                        &accent_attrs
                    } else {
                        &muted_attrs
                    },
                    Shaping::Advanced,
                    None,
                );
                self.project_search_word_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let rep_mode_w = (ps.replace_mode_toggle_rect_px[2] / scale).max(1.0);
                self.project_search_rep_mode_buffer
                    .set_size(Some(rep_mode_w), Some(LINE_HEIGHT_LOGICAL));
                self.project_search_rep_mode_buffer.set_text(
                    if ps.replace_mode { "▾" } else { "▸" },
                    &primary_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.project_search_rep_mode_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                if ps.replace_mode {
                    if let (Some(rb), Some(ro)) =
                        (ps.replace_input_bounds_px, ps.replace_input_text_origin_px)
                    {
                        let rw = ((rb[2] - rb[0]).max(1) as f32 / scale).max(1.0);
                        self.project_search_replace_input_buffer
                            .set_size(Some(rw), Some(LINE_HEIGHT_LOGICAL));
                        if project_search.replace_query().is_empty() {
                            self.project_search_replace_input_buffer.set_text(
                                "Replace...",
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        } else {
                            self.project_search_replace_input_buffer.set_text(
                                project_search.replace_query(),
                                &primary_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        }
                        self.project_search_replace_input_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        if ps.replace_input_focused {
                            let caret_w = (2.0 * scale).round().max(1.0);
                            let caret_h = (LINE_HEIGHT_LOGICAL * scale).round().max(1.0);
                            let adv = if project_search.replace_query().is_empty() {
                                0.0
                            } else {
                                measure_cursor_advance(
                                    &self.project_search_replace_input_buffer,
                                    0,
                                    project_search.replace_cursor_byte_offset(),
                                    project_search.replace_cursor_char(),
                                    cell_w_logical,
                                )
                            };
                            let max_cx = (rb[2] as f32 - caret_w).max(ro[0]);
                            let cx = (ro[0] + adv * scale).clamp(ro[0], max_cx);
                            quads.push(QuadInstance::new(
                                [cx, ro[1], caret_w, caret_h],
                                accent_color,
                            ));
                        }
                    }
                    if let Some(ab) = ps.replace_all_btn_bounds_px {
                        let aw = ((ab[2] - ab[0]).max(1) as f32 / scale).max(1.0);
                        self.project_search_replace_all_buffer
                            .set_size(Some(aw), Some(LINE_HEIGHT_LOGICAL));
                        self.project_search_replace_all_buffer.set_text(
                            "All",
                            &accent_soft_attrs,
                            Shaping::Advanced,
                            None,
                        );
                        self.project_search_replace_all_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                    }
                    self.project_search_file_replace_buffer
                        .set_size(Some(32.0), Some(LINE_HEIGHT_LOGICAL));
                    self.project_search_file_replace_buffer.set_text(
                        "Rep",
                        &accent_soft_attrs,
                        Shaping::Advanced,
                        None,
                    );
                    self.project_search_file_replace_buffer
                        .shape_until_scroll(&mut self.font_system, false);
                }
            }

            let status_color =
                if sidebar_mode == SidebarMode::Search && project_search.error().is_some() {
                    resolved_theme.diag_error
                } else {
                    resolved_theme.text_muted
                };
            let status_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(status_color.to_glyphon());
            let status_w =
                ((ps.status_bounds_px[2] - ps.status_bounds_px[0]).max(1) as f32 / scale).max(1.0);
            self.project_search_status_buffer
                .set_size(Some(status_w), Some(LINE_HEIGHT_LOGICAL));
            self.project_search_status_buffer.set_text(
                &sidebar_group_status,
                &status_attrs,
                Shaping::Advanced,
                None,
            );
            self.project_search_status_buffer
                .shape_until_scroll(&mut self.font_system, false);

            let needed_rows = if ps.replace_mode && !ps.preview_rows.is_empty() {
                ps.preview_rows.len()
            } else {
                ps.rows.len()
            };
            while self.sidebar_row_buffers.len() < needed_rows {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(needed_rows.max(16));

            if ps.replace_mode && !ps.preview_rows.is_empty() {
                let all_preview = project_search.preview_rows();
                for (vis_idx, prow) in ps.preview_rows.iter().enumerate() {
                    let row_w =
                        ((prow.bounds_px[2] - prow.bounds_px[0]).max(1) as f32 / scale).max(1.0);
                    let buf = &mut self.sidebar_row_buffers[vis_idx];
                    buf.set_size(Some(row_w), Some(LINE_HEIGHT_LOGICAL));
                    match all_preview.get(prow.index) {
                        Some(ProjectReplacePreviewRow::FileHeader {
                            relative_path,
                            match_count,
                            collapsed,
                            ..
                        }) => {
                            let chevron = if *collapsed { "▸ " } else { "▾ " };
                            buf.set_rich_text(
                                [
                                    (chevron, muted_attrs.clone()),
                                    (relative_path.as_str(), accent_soft_attrs.clone()),
                                    (&format!(" ({match_count})"), muted_attrs.clone()),
                                ],
                                &accent_soft_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        }
                        Some(ProjectReplacePreviewRow::DiffLine {
                            kind,
                            old_line,
                            new_line,
                            text,
                            ..
                        }) => {
                            let (prefix, color) = match kind {
                                ReplaceDiffLineKind::Insert => (
                                    format!("+{} ", new_line.unwrap_or(0)),
                                    resolved_theme.diff_added,
                                ),
                                ReplaceDiffLineKind::Delete => (
                                    format!("-{} ", old_line.unwrap_or(0)),
                                    resolved_theme.diff_deleted,
                                ),
                                ReplaceDiffLineKind::Context => (
                                    format!(" {} ", old_line.or(*new_line).unwrap_or(0)),
                                    resolved_theme.text_muted,
                                ),
                            };
                            let line_attrs = Attrs::new()
                                .family(Family::Monospace)
                                .color(color.to_glyphon());
                            buf.set_text(
                                &format!("{prefix}{text}"),
                                &line_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        }
                        None => {
                            buf.set_text("", &primary_attrs, Shaping::Advanced, None);
                        }
                    }
                    buf.shape_until_scroll(&mut self.font_system, false);
                }
            } else {
                let all_ps_rows: &[SearchResultRow] =
                    sidebar_group_state.map(|state| state.rows()).unwrap_or(&[]);
                for (vis_idx, row_view) in ps.rows.iter().enumerate() {
                    let row_logical_w =
                        ((row_view.bounds_px[2] - row_view.bounds_px[0]).max(1) as f32 / scale)
                            .max(1.0);
                    let buf = &mut self.sidebar_row_buffers[vis_idx];
                    buf.set_size(Some(row_logical_w), Some(LINE_HEIGHT_LOGICAL));

                    match all_ps_rows.get(row_view.index) {
                        Some(SearchResultRow::FileHeader {
                            group_idx,
                            relative_path,
                            match_count,
                            ..
                        }) => {
                            let collapsed = sidebar_group_state
                                .is_some_and(|state| state.is_group_collapsed(*group_idx));
                            let chevron = if collapsed { "▸ " } else { "▾ " };
                            let header_label = format!("{chevron}{relative_path}");
                            let count_label = format!("  {match_count}");
                            buf.set_rich_text(
                                [
                                    (header_label.as_str(), accent_soft_attrs.clone()),
                                    (count_label.as_str(), muted_attrs.clone()),
                                ],
                                &accent_soft_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            buf.shape_until_scroll(&mut self.font_system, false);
                        }
                        Some(SearchResultRow::Hit {
                            line,
                            preview,
                            preview_match_range,
                            ..
                        }) => {
                            let line_prefix = format!("{}: ", line + 1);
                            let m_start = preview_match_range.start.min(preview.len());
                            let m_end = preview_match_range.end.min(preview.len()).max(m_start);
                            let (m_start, m_end) = if preview.is_char_boundary(m_start)
                                && preview.is_char_boundary(m_end)
                            {
                                (m_start, m_end)
                            } else {
                                (0, 0)
                            };
                            let before = &preview[..m_start];
                            let matched = &preview[m_start..m_end];
                            let after = &preview[m_end..];

                            buf.set_rich_text(
                                [
                                    (line_prefix.as_str(), muted_attrs.clone()),
                                    (before, primary_attrs.clone()),
                                    (matched, accent_attrs.clone()),
                                    (after, primary_attrs.clone()),
                                ],
                                &primary_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            buf.shape_until_scroll(&mut self.font_system, false);

                            if m_end > m_start {
                                let prefix_and_before_bytes = line_prefix.len() + before.len();
                                let prefix_and_end_bytes = prefix_and_before_bytes + matched.len();
                                let prefix_chars =
                                    line_prefix.chars().count() + before.chars().count();
                                let end_chars = prefix_chars + matched.chars().count();
                                let start_adv = measure_cursor_advance(
                                    buf,
                                    0,
                                    prefix_and_before_bytes,
                                    prefix_chars,
                                    cell_w_logical,
                                );
                                let end_adv = measure_cursor_advance(
                                    buf,
                                    0,
                                    prefix_and_end_bytes,
                                    end_chars,
                                    cell_w_logical,
                                );
                                let x_start = (row_view.text_origin_px[0] + start_adv * scale)
                                    .max(row_view.bounds_px[0] as f32);
                                let x_end = (row_view.text_origin_px[0] + end_adv * scale)
                                    .min(row_view.bounds_px[2] as f32);
                                if x_end > x_start {
                                    quads.push(QuadInstance::new(
                                        [
                                            x_start,
                                            row_view.rect_px[1],
                                            x_end - x_start,
                                            row_view.rect_px[3],
                                        ],
                                        ps_match_bg_color,
                                    ));
                                }
                            }
                        }
                        None => {
                            buf.set_text("", &primary_attrs, Shaping::Advanced, None);
                            buf.shape_until_scroll(&mut self.font_system, false);
                        }
                    }
                }
            }
        } else if let Some(ref ol) = outline_layout {
            let filter_w =
                ((ol.filter_bounds_px[2] - ol.filter_bounds_px[0]).max(1) as f32 / scale).max(1.0);
            self.outline_filter_buffer
                .set_size(Some(filter_w), Some(LINE_HEIGHT_LOGICAL));
            let f_attrs = Attrs::new().family(Family::Monospace).color(
                if ol.filter_is_placeholder {
                    resolved_theme.text_muted
                } else {
                    resolved_theme.text_primary
                }
                .to_glyphon(),
            );
            self.outline_filter_buffer.set_text(
                &ol.filter_display_text,
                &f_attrs,
                Shaping::Advanced,
                None,
            );
            self.outline_filter_buffer
                .shape_until_scroll(&mut self.font_system, false);
            while self.sidebar_row_buffers.len() < ol.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(ol.rows.len().max(16));
            for (idx, row) in ol.rows.iter().enumerate() {
                let row_w = ((row.bounds_px[2] - row.bounds_px[0]).max(1) as f32 / scale).max(1.0);
                let buf = &mut self.sidebar_row_buffers[idx];
                buf.set_size(Some(row_w), Some(LINE_HEIGHT_LOGICAL));
                let color = if row.is_selected {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_primary
                };
                buf.set_text(
                    &row.display_text,
                    &Attrs::new()
                        .family(Family::Monospace)
                        .color(color.to_glyphon()),
                    Shaping::Advanced,
                    None,
                );
                buf.shape_until_scroll(&mut self.font_system, false);
            }
        }

        // 1..6. Per-pane gutters, selections, search highlights, underlines, carets, and tab bars.
        struct ConflictLensRenderPill {
            rect_px: [f32; 4],
            label: &'static str,
            color: ThemeColor,
            bounds: [i32; 4],
        }
        let mut conflict_lens_pills: Vec<ConflictLensRenderPill> = Vec::new();
        for pane_idx in 0..pane_count {
            let Some(ref synced) = synced_panes[pane_idx] else {
                continue;
            };
            let raw_pane_rect = &pane_rects[pane_idx];
            let pane_rect = &synced.effective_pane_rect;
            let input = &panes[pane_idx];
            let pb = &self.pane_buffers[pane_idx];
            let pane_editor_h_px =
                (pane_rect.editor_bottom_y_px - pane_rect.editor_top_y_px).max(0.0);
            let visible_range = synced.visible_vis_start..synced.visible_vis_end;
            let shaped_range = synced.shaped_vis_start..synced.shaped_vis_end;
            let doc_to_vis_opt = |doc_line: usize| -> Option<usize> {
                match input.fold_map {
                    Some(fm) => fm.doc_to_visual(doc_line),
                    None => Some(doc_line),
                }
            };
            let buf_row_for_doc_line = |doc_line: usize| -> Option<usize> {
                if synced.wrap_layout.is_some() {
                    shaped_range
                        .contains(&doc_line)
                        .then(|| doc_line - shaped_range.start)
                } else {
                    synced.shaped_doc_lines.iter().position(|&d| d == doc_line)
                }
            };
            let line_col_advance = |buf_row: usize,
                                    line_str: &str,
                                    doc_line: usize,
                                    doc_col: usize|
             -> f32 {
                let extra = editor_view::inlay_hint_extra_cols_before_for_line(
                    input.inlay_hints,
                    doc_line,
                    Some(line_str),
                    doc_col,
                );
                let mut buffer_byte_offset = editor_view::line_local_byte_offset(line_str, doc_col);
                if !input.inlay_hints.is_empty() {
                    for hint in editor_view::sorted_line_inlay_hints(input.inlay_hints, doc_line) {
                        let text = editor_view::inlay_hint_display_text(hint);
                        if text.is_empty() {
                            continue;
                        }
                        let hcol = editor_view::inlay_hint_char_col(Some(line_str), hint.col_utf16);
                        let shifts = match hint.kind {
                            InlayHintKind::Type => hcol < doc_col,
                            InlayHintKind::Parameter | InlayHintKind::Other => hcol <= doc_col,
                        };
                        if shifts {
                            buffer_byte_offset += text.len();
                        }
                    }
                }
                measure_cursor_advance(
                    &pb.editor_buffer,
                    buf_row,
                    buffer_byte_offset,
                    doc_col + extra,
                    cell_w_logical,
                )
            };

            if metrics.show_line_numbers && pane_rect.gutter_w_px > 0.0 && pane_editor_h_px > 0.0 {
                quads.push(QuadInstance::new(pane_rect.gutter, surface_color));
            }
            if metrics.show_line_numbers
                && pane_rect.gutter_border[2] > 0.0
                && pane_editor_h_px > 0.0
            {
                quads.push(QuadInstance::new(pane_rect.gutter_border, border_color));
            }
            if metrics.show_line_numbers
                && pane_rect.gutter_w_px > 0.0
                && pane_editor_h_px > 0.0
                && !input.bookmarks.is_empty()
            {
                let bm_color = resolved_theme
                    .bookmark_marker
                    .to_gpu_rgba(self.surface_is_srgb);
                let line_h_px = view.line_height_logical() * scale;
                let bm_w = (4.0 * scale).round().max(3.0);
                let bm_x = pane_rect.gutter[0] + (2.0 * scale).round();
                for &bm_line in input.bookmarks {
                    let Some(vis_line) = doc_to_vis_opt(bm_line) else {
                        continue;
                    };
                    if !visible_range.contains(&vis_line) {
                        continue;
                    }
                    let y_unclipped = pane_rect.editor_top_y_px
                        + (TOP_PAD_LOGICAL + vis_line as f32 * view.line_height_logical()
                            - input.scroll_y)
                            * scale;
                    let y0 = (y_unclipped + (3.0 * scale).round()).max(pane_rect.editor_top_y_px);
                    let y1 = (y_unclipped + line_h_px - (3.0 * scale).round())
                        .min(pane_rect.editor_bottom_y_px);
                    if y1 > y0 {
                        quads.push(QuadInstance::new([bm_x, y0, bm_w, y1 - y0], bm_color));
                    }
                }
            }
            if metrics.show_line_numbers
                && pane_rect.gutter_w_px > 0.0
                && pane_editor_h_px > 0.0
                && input.show_diff_markers
                && let Some(markers) = input.diff_markers
            {
                let gutter_border_x = pane_rect.gutter_border[0];
                let bar_w_px = (GUTTER_DIFF_BAR_W_LOGICAL * scale).round().max(2.0);
                let tick_w_px = (GUTTER_DIFF_DELETE_TICK_W_LOGICAL * scale).round().max(4.0);
                let tick_h_px = (GUTTER_DIFF_DELETE_TICK_H_LOGICAL * scale).round().max(2.0);
                let added_color = resolved_theme.diff_added.to_gpu_rgba(self.surface_is_srgb);
                let modified_color = resolved_theme
                    .diff_modified
                    .to_gpu_rgba(self.surface_is_srgb);
                let deleted_color = resolved_theme
                    .diff_deleted
                    .to_gpu_rgba(self.surface_is_srgb);
                let line_h_px = view.line_height_logical() * scale;

                for vis_line in visible_range.clone() {
                    let doc_line = input
                        .fold_map
                        .and_then(|fm| fm.visual_to_doc(vis_line))
                        .unwrap_or(vis_line);
                    let y_unclipped = pane_rect.editor_top_y_px
                        + (TOP_PAD_LOGICAL + vis_line as f32 * view.line_height_logical()
                            - input.scroll_y)
                            * scale;
                    let y_start = y_unclipped.max(pane_rect.editor_top_y_px);
                    let y_end = (y_unclipped + line_h_px).min(pane_rect.editor_bottom_y_px);
                    if y_end > y_start {
                        match markers.lines.get(&doc_line) {
                            Some(LineDiffKind::Added) => {
                                quads.push(QuadInstance::new(
                                    [
                                        gutter_border_x - bar_w_px,
                                        y_start,
                                        bar_w_px,
                                        y_end - y_start,
                                    ],
                                    added_color,
                                ));
                            }
                            Some(LineDiffKind::Modified) => {
                                quads.push(QuadInstance::new(
                                    [
                                        gutter_border_x - bar_w_px,
                                        y_start,
                                        bar_w_px,
                                        y_end - y_start,
                                    ],
                                    modified_color,
                                ));
                            }
                            Some(LineDiffKind::Deleted) => {
                                let tick_y_end =
                                    (y_start + tick_h_px).min(pane_rect.editor_bottom_y_px);
                                if tick_y_end > y_start {
                                    quads.push(QuadInstance::new(
                                        [
                                            gutter_border_x - tick_w_px,
                                            y_start,
                                            tick_w_px,
                                            tick_y_end - y_start,
                                        ],
                                        deleted_color,
                                    ));
                                }
                            }
                            None => {}
                        }
                    }
                    if markers.deleted_after.contains(&doc_line) {
                        let tick_y_unclipped = y_unclipped + line_h_px - tick_h_px * 0.5;
                        let tick_y_start = tick_y_unclipped.max(pane_rect.editor_top_y_px);
                        let tick_y_end =
                            (tick_y_unclipped + tick_h_px).min(pane_rect.editor_bottom_y_px);
                        if tick_y_end > tick_y_start {
                            quads.push(QuadInstance::new(
                                [
                                    gutter_border_x - tick_w_px,
                                    tick_y_start,
                                    tick_w_px,
                                    tick_y_end - tick_y_start,
                                ],
                                deleted_color,
                            ));
                        }
                    }
                }
            }

            // Indent guides & column rulers.
            if !synced.indent_guides.is_empty() {
                let guide_color = resolved_theme
                    .indent_guide
                    .to_gpu_rgba(self.surface_is_srgb);
                let active_guide_color = ThemeColor::rgba(
                    resolved_theme.accent.r,
                    resolved_theme.accent.g,
                    resolved_theme.accent.b,
                    90,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                for g in &synced.indent_guides {
                    quads.push(QuadInstance::new(
                        g.rect_px,
                        if g.is_active {
                            active_guide_color
                        } else {
                            guide_color
                        },
                    ));
                }
            }
            if !input.rulers.is_empty() && pane_editor_h_px > 0.0 {
                let ruler_color = resolved_theme
                    .indent_guide
                    .to_gpu_rgba(self.surface_is_srgb);
                let ruler_w = scale.round().max(1.0);
                let [ex, ey, ew, eh] = pane_rect.editor;
                for &col in input.rulers {
                    if col == 0 {
                        continue;
                    }
                    let rx = (pane_rect.text_origin_x_px
                        + (col as f32 * cell_w_logical - input.scroll_x.max(0.0)) * scale)
                        .round();
                    if rx >= ex && rx + ruler_w <= ex + ew {
                        quads.push(QuadInstance::new([rx, ey, ruler_w, eh], ruler_color));
                    }
                }
            }

            // Inlay hint background pills.
            if !synced.rendered_inlay_hints.is_empty() {
                let hint_bg = resolved_theme
                    .inlay_hint_bg
                    .to_gpu_rgba(self.surface_is_srgb);
                let line_h_px = view.line_height_logical() * scale;
                let pad_y = (2.0 * scale).round();
                for hint in &synced.rendered_inlay_hints {
                    let Some(vis_line) = doc_to_vis_opt(hint.doc_line) else {
                        continue;
                    };
                    if !visible_range.contains(&vis_line) {
                        continue;
                    }
                    let start_adv = hint.visual_col_start as f32 * cell_w_logical;
                    let end_adv = hint.visual_col_end as f32 * cell_w_logical;
                    if let Some(mut rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                        view,
                        pane_rect,
                        input.scroll_y,
                        input.scroll_x,
                        vis_line,
                        start_adv,
                        end_adv,
                    ) {
                        rect[1] += pad_y;
                        rect[3] = (line_h_px - 2.0 * pad_y).max(2.0).min(rect[3]);
                        quads.push(QuadInstance::new(rect, hint_bg));
                    }
                }
            }

            // Fold inline "..." pills.
            if !synced.fold_pills.is_empty() {
                let pill_bg = resolved_theme
                    .inlay_hint_bg
                    .to_gpu_rgba(self.surface_is_srgb);
                for pill in &synced.fold_pills {
                    quads.push(QuadInstance::new(pill.rect_px, pill_bg));
                }
            }

            // Merge conflict bands & inline resolver lens pills.
            if !input.conflicts.is_empty() {
                let cur_bg = resolved_theme
                    .conflict_current_bg
                    .to_gpu_rgba(self.surface_is_srgb);
                let inc_bg = resolved_theme
                    .conflict_incoming_bg
                    .to_gpu_rgba(self.surface_is_srgb);
                let sep_bg = ThemeColor::rgba(
                    resolved_theme.border.r,
                    resolved_theme.border.g,
                    resolved_theme.border.b,
                    110,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                let pill_bg = surface_color;
                let line_h_px = view.line_height_logical() * scale;
                let shade_doc_line =
                    |quads: &mut Vec<QuadInstance>, doc_line: usize, color: [f32; 4]| {
                        let Some(vis_line) = doc_to_vis_opt(doc_line) else {
                            return;
                        };
                        if !visible_range.contains(&vis_line) {
                            return;
                        }
                        let y_unclipped = pane_rect.editor_top_y_px
                            + (TOP_PAD_LOGICAL + vis_line as f32 * view.line_height_logical()
                                - input.scroll_y)
                                * scale;
                        let y0 = y_unclipped.max(pane_rect.editor_top_y_px);
                        let y1 = (y_unclipped + line_h_px).min(pane_rect.editor_bottom_y_px);
                        if y1 > y0 {
                            quads.push(QuadInstance::new(
                                [pane_rect.editor[0], y0, pane_rect.editor[2], y1 - y0],
                                color,
                            ));
                        }
                    };
                let pane_ebounds = [
                    pane_rect.editor[0].round() as i32,
                    pane_rect.editor[1].round() as i32,
                    (pane_rect.editor[0] + pane_rect.editor[2]).round() as i32,
                    (pane_rect.editor[1] + pane_rect.editor[3]).round() as i32,
                ];
                for conflict in input.conflicts {
                    for l in conflict.start_line..conflict.separator_line {
                        shade_doc_line(&mut quads, l, cur_bg);
                    }
                    shade_doc_line(&mut quads, conflict.separator_line, sep_bg);
                    for l in (conflict.separator_line + 1)..=conflict.end_line {
                        shade_doc_line(&mut quads, l, inc_bg);
                    }
                    if let Some(vis_start) = doc_to_vis_opt(conflict.start_line)
                        && visible_range.contains(&vis_start)
                    {
                        let line_str = input.doc.line_str(conflict.start_line).unwrap_or_default();
                        let line_end_logical = line_str.chars().count() as f32 * cell_w_logical;
                        if let Some(btns) = compute_conflict_lens_buttons(
                            pane_rect,
                            input.scroll_y,
                            view.line_height_logical(),
                            scale,
                            vis_start,
                            conflict.start_line,
                            line_end_logical,
                        ) {
                            for (rect, label, color) in [
                                (
                                    btns.current_rect_px,
                                    "Accept Current",
                                    resolved_theme.diff_added,
                                ),
                                (
                                    btns.incoming_rect_px,
                                    "Accept Incoming",
                                    resolved_theme.accent_soft,
                                ),
                                (
                                    btns.both_rect_px,
                                    "Accept Both",
                                    resolved_theme.text_primary,
                                ),
                            ] {
                                quads.push(QuadInstance::new(rect, pill_bg));
                                conflict_lens_pills.push(ConflictLensRenderPill {
                                    rect_px: rect,
                                    label,
                                    color,
                                    bounds: pane_ebounds,
                                });
                            }
                        }
                    }
                }
            }

            // Bracket match highlights.
            {
                let overlay_params = OverlayViewportParams {
                    tab_size: input.tab_size.clamp(1, 16),
                    scroll_y_logical: input.scroll_y,
                    scroll_x_logical: input.scroll_x,
                    line_height_logical: view.line_height_logical(),
                    cell_w_logical,
                    scale_factor: scale,
                };
                let brackets = compute_bracket_match_highlights(
                    input.doc,
                    input.fold_map,
                    pane_rect,
                    &overlay_params,
                );
                if !brackets.is_empty() {
                    let bm_bg = resolved_theme
                        .bracket_match_bg
                        .to_gpu_rgba(self.surface_is_srgb);
                    for bm in brackets {
                        quads.push(QuadInstance::new(bm.rect_px, bm_bg));
                    }
                }
            }

            // Active snippet tabstop highlights.
            if input.is_active_pane && !input.snippet_ranges.is_empty() {
                let doc_len = input.doc.len_chars();
                let snip_bg = ThemeColor::rgba(
                    resolved_theme.accent.r,
                    resolved_theme.accent.g,
                    resolved_theme.accent.b,
                    48,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                for &(rs, re) in input.snippet_ranges {
                    let s = rs.min(doc_len);
                    let e = re.min(doc_len);
                    if e <= s {
                        continue;
                    }
                    let line = input.doc.rope().char_to_line(s);
                    let end_line = input.doc.rope().char_to_line(e);
                    if line != end_line {
                        continue;
                    }
                    let Some(vis_line) = doc_to_vis_opt(line) else {
                        continue;
                    };
                    if !visible_range.contains(&vis_line) {
                        continue;
                    }
                    let Some(buf_row) = buf_row_for_doc_line(line) else {
                        continue;
                    };
                    let line_start = input.doc.rope().line_to_char(line);
                    let line_str = input.doc.line_str(line).unwrap_or_default();
                    let cs = s - line_start;
                    let ce = e - line_start;
                    let start_adv = line_col_advance(buf_row, &line_str, line, cs);
                    let end_adv = line_col_advance(buf_row, &line_str, line, ce);
                    if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                        view,
                        pane_rect,
                        input.scroll_y,
                        input.scroll_x,
                        vis_line,
                        start_adv,
                        end_adv,
                    ) {
                        quads.push(QuadInstance::new(rect, snip_bg));
                    }
                }
            }

            // Document highlights (Read / Write / Text).
            if input.is_active_pane && !input.document_highlights.is_empty() {
                let read_bg = ThemeColor::rgba(
                    resolved_theme.text_primary.r,
                    resolved_theme.text_primary.g,
                    resolved_theme.text_primary.b,
                    34,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                let write_bg = ThemeColor::rgba(
                    resolved_theme.accent.r,
                    resolved_theme.accent.g,
                    resolved_theme.accent.b,
                    56,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                for hl in input.document_highlights {
                    let line = hl.start_line;
                    if hl.end_line != line {
                        continue;
                    }
                    let Some(vis_line) = doc_to_vis_opt(line) else {
                        continue;
                    };
                    if !visible_range.contains(&vis_line) {
                        continue;
                    }
                    let Some(buf_row) = buf_row_for_doc_line(line) else {
                        continue;
                    };
                    let line_str = input.doc.line_str(line).unwrap_or_default();
                    let cs = utf16_to_char_col(&line_str, hl.start_utf16);
                    let ce = utf16_to_char_col(&line_str, hl.end_utf16).max(cs);
                    if ce <= cs {
                        continue;
                    }
                    let start_adv = line_col_advance(buf_row, &line_str, line, cs);
                    let end_adv = line_col_advance(buf_row, &line_str, line, ce);
                    let bg = match hl.kind {
                        DocumentHighlightKind::Write => write_bg,
                        _ => read_bg,
                    };
                    if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                        view,
                        pane_rect,
                        input.scroll_y,
                        input.scroll_x,
                        vis_line,
                        start_adv,
                        end_adv,
                    ) {
                        quads.push(QuadInstance::new(rect, bg));
                    }
                }
            }

            let doc_len = input.doc.len_chars();
            let fallback_selection = [Selection::new(
                input
                    .selection_anchor
                    .unwrap_or(input.cursor_char)
                    .min(doc_len),
                input.cursor_char.min(doc_len),
            )];
            let selections: &[Selection] = if input.selections.is_empty() {
                &fallback_selection
            } else {
                input.selections
            };
            let primary_index = input.primary_index.min(selections.len().saturating_sub(1));
            let selection_color = if input.is_active_pane && focus_target == FocusTarget::Editor {
                resolved_theme.selection_active_bg
            } else {
                resolved_theme.selection_inactive_bg
            }
            .to_gpu_rgba(self.surface_is_srgb);

            let vis_doc_start = synced.shaped_doc_lines.first().copied().unwrap_or(0);
            let vis_doc_end = synced
                .shaped_doc_lines
                .last()
                .map_or(input.doc.len_lines(), |&l| l + 1);
            let doc_vis_range = if synced.wrap_layout.is_some() {
                visible_range.clone()
            } else {
                vis_doc_start..vis_doc_end
            };

            for seg in selections
                .iter()
                .filter(|sel| !sel.is_empty())
                .flat_map(|sel| {
                    let (s, e) = sel.range();
                    let s = s.min(doc_len);
                    let e = e.min(doc_len);
                    let range = (s < e).then_some((s, e));
                    editor_view::compute_selection_line_segments_for_range(
                        input.doc,
                        range,
                        doc_vis_range.clone(),
                    )
                })
            {
                let Some(buf_row) = buf_row_for_doc_line(seg.line) else {
                    continue;
                };
                let line_str = input.doc.line_str(seg.line).unwrap_or_default();
                if let Some(ref wl) = synced.wrap_layout {
                    let line_offset = seg.line - shaped_range.start;
                    let mapped = wl.map_span(line_offset, seg.col_start, seg.col_end);
                    let last_idx = mapped.len().saturating_sub(1);
                    for (idx, (vrow, lstart, lend)) in mapped.into_iter().enumerate() {
                        let slice = wl.row_byte_slice(&line_str, line_offset, vrow);
                        let start_byte = editor_view::line_local_byte_offset(slice, lstart);
                        let end_byte = editor_view::line_local_byte_offset(slice, lend);
                        let start_adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            vrow,
                            start_byte,
                            lstart,
                            cell_w_logical,
                        );
                        let mut end_adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            vrow,
                            end_byte,
                            lend,
                            cell_w_logical,
                        );
                        if seg.extends_past_eol && idx == last_idx {
                            end_adv += cell_w_logical * 0.5;
                        }
                        if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                            view,
                            pane_rect,
                            input.scroll_y,
                            input.scroll_x,
                            shaped_range.start + vrow,
                            start_adv,
                            end_adv,
                        ) {
                            quads.push(QuadInstance::new(rect, selection_color));
                        }
                    }
                    continue;
                }
                let Some(vis_line) = doc_to_vis_opt(seg.line) else {
                    continue;
                };
                let start_adv = line_col_advance(buf_row, &line_str, seg.line, seg.col_start);
                let mut end_adv = line_col_advance(buf_row, &line_str, seg.line, seg.col_end);
                if seg.extends_past_eol {
                    end_adv += cell_w_logical * 0.5;
                }
                if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                    view,
                    pane_rect,
                    input.scroll_y,
                    input.scroll_x,
                    vis_line,
                    start_adv,
                    end_adv,
                ) {
                    quads.push(QuadInstance::new(rect, selection_color));
                }
            }

            if input.is_active_pane
                && focus_target == FocusTarget::Editor
                && !doc_vis_range.is_empty()
            {
                let occurrences = editor_view::compute_selection_occurrence_highlights(
                    input.doc,
                    selections,
                    primary_index,
                    doc_vis_range.clone(),
                );
                if !occurrences.is_empty() {
                    let (fill_alpha, border_alpha) = if resolved_theme.is_light {
                        (26u8, 56u8)
                    } else {
                        (32u8, 64u8)
                    };
                    let occ_base = resolved_theme.text_primary;
                    let occ_fill = ThemeColor::rgba(occ_base.r, occ_base.g, occ_base.b, fill_alpha)
                        .to_gpu_rgba(self.surface_is_srgb);
                    let occ_border =
                        ThemeColor::rgba(occ_base.r, occ_base.g, occ_base.b, border_alpha)
                            .to_gpu_rgba(self.surface_is_srgb);
                    let border_px = scale.max(1.0);
                    let push_occ_rect = |quads: &mut Vec<QuadInstance>, rect: [f32; 4]| {
                        let [x, y, w, h] = rect;
                        if w <= 0.0 || h <= 0.0 {
                            return;
                        }
                        quads.push(QuadInstance::new(rect, occ_fill));
                        let b = border_px.min(w * 0.5).min(h * 0.5);
                        quads.push(QuadInstance::new([x, y, w, b], occ_border));
                        quads.push(QuadInstance::new([x, y + h - b, w, b], occ_border));
                        let inner_h = (h - 2.0 * b).max(0.0);
                        if inner_h > 0.0 {
                            quads.push(QuadInstance::new([x, y + b, b, inner_h], occ_border));
                            quads.push(QuadInstance::new(
                                [x + w - b, y + b, b, inner_h],
                                occ_border,
                            ));
                        }
                    };

                    let mut cached_line_idx: Option<usize> = None;
                    let mut cached_line_str = String::new();

                    for occ in occurrences {
                        let Some(buf_row) = buf_row_for_doc_line(occ.line) else {
                            continue;
                        };
                        if cached_line_idx != Some(occ.line) {
                            cached_line_str = input.doc.line_str(occ.line).unwrap_or_default();
                            cached_line_idx = Some(occ.line);
                        }
                        let line_char_len = cached_line_str.chars().count();
                        let clamped_start = occ.col_start.min(line_char_len);
                        let clamped_end = occ.col_end.min(line_char_len).max(clamped_start);
                        if clamped_end <= clamped_start {
                            continue;
                        }
                        if let Some(ref wl) = synced.wrap_layout {
                            let line_offset = occ.line - shaped_range.start;
                            for (vrow, lstart, lend) in
                                wl.map_span(line_offset, clamped_start, clamped_end)
                            {
                                let slice = wl.row_byte_slice(&cached_line_str, line_offset, vrow);
                                let start_byte = editor_view::line_local_byte_offset(slice, lstart);
                                let end_byte = editor_view::line_local_byte_offset(slice, lend);
                                let start_adv = measure_cursor_advance(
                                    &pb.editor_buffer,
                                    vrow,
                                    start_byte,
                                    lstart,
                                    cell_w_logical,
                                );
                                let end_adv = measure_cursor_advance(
                                    &pb.editor_buffer,
                                    vrow,
                                    end_byte,
                                    lend,
                                    cell_w_logical,
                                );
                                if let Some(rect) =
                                    editor_view::compute_highlight_rect_px_in_pane_scrolled(
                                        view,
                                        pane_rect,
                                        input.scroll_y,
                                        input.scroll_x,
                                        shaped_range.start + vrow,
                                        start_adv,
                                        end_adv,
                                    )
                                {
                                    push_occ_rect(&mut quads, rect);
                                }
                            }
                            continue;
                        }
                        let Some(vis_line) = doc_to_vis_opt(occ.line) else {
                            continue;
                        };
                        let start_adv =
                            line_col_advance(buf_row, &cached_line_str, occ.line, clamped_start);
                        let end_adv =
                            line_col_advance(buf_row, &cached_line_str, occ.line, clamped_end);
                        if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                            view,
                            pane_rect,
                            input.scroll_y,
                            input.scroll_x,
                            vis_line,
                            start_adv,
                            end_adv,
                        ) {
                            push_occ_rect(&mut quads, rect);
                        }
                    }
                }
            }

            if input.show_search_highlights && search_overlay.is_open() && !doc_vis_range.is_empty()
            {
                let matches = search_overlay.matches();
                let start_idx = matches.partition_point(|m| m.line < doc_vis_range.start);
                let active_match_idx = search_overlay.active_index();
                let mut cached_line_idx: Option<usize> = None;
                let mut cached_line_str = String::new();

                for (offset, m) in matches[start_idx..].iter().enumerate() {
                    if m.line >= doc_vis_range.end {
                        break;
                    }
                    let Some(buf_row) = buf_row_for_doc_line(m.line) else {
                        continue;
                    };
                    if cached_line_idx != Some(m.line) {
                        cached_line_str = input.doc.line_str(m.line).unwrap_or_default();
                        cached_line_idx = Some(m.line);
                    }
                    let line_char_len = cached_line_str.chars().count();
                    let clamped_start = m.col_start.min(line_char_len);
                    let clamped_end = m.col_end.min(line_char_len).max(clamped_start);
                    if clamped_end <= clamped_start {
                        continue;
                    }
                    let match_idx = start_idx + offset;
                    let color = if active_match_idx == Some(match_idx) {
                        search_active_color
                    } else {
                        search_match_color
                    };
                    if let Some(ref wl) = synced.wrap_layout {
                        let line_offset = m.line - shaped_range.start;
                        for (vrow, lstart, lend) in
                            wl.map_span(line_offset, clamped_start, clamped_end)
                        {
                            let slice = wl.row_byte_slice(&cached_line_str, line_offset, vrow);
                            let start_byte = editor_view::line_local_byte_offset(slice, lstart);
                            let end_byte = editor_view::line_local_byte_offset(slice, lend);
                            let start_adv = measure_cursor_advance(
                                &pb.editor_buffer,
                                vrow,
                                start_byte,
                                lstart,
                                cell_w_logical,
                            );
                            let end_adv = measure_cursor_advance(
                                &pb.editor_buffer,
                                vrow,
                                end_byte,
                                lend,
                                cell_w_logical,
                            );
                            if let Some(rect) =
                                editor_view::compute_highlight_rect_px_in_pane_scrolled(
                                    view,
                                    pane_rect,
                                    input.scroll_y,
                                    input.scroll_x,
                                    shaped_range.start + vrow,
                                    start_adv,
                                    end_adv,
                                )
                            {
                                quads.push(QuadInstance::new(rect, color));
                            }
                        }
                        continue;
                    }
                    let Some(vis_line) = doc_to_vis_opt(m.line) else {
                        continue;
                    };
                    let start_adv =
                        line_col_advance(buf_row, &cached_line_str, m.line, clamped_start);
                    let end_adv = line_col_advance(buf_row, &cached_line_str, m.line, clamped_end);
                    if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                        view,
                        pane_rect,
                        input.scroll_y,
                        input.scroll_x,
                        vis_line,
                        start_adv,
                        end_adv,
                    ) {
                        quads.push(QuadInstance::new(rect, color));
                    }
                }
            }

            for diag in input.diagnostics {
                let Some(vis_line) = doc_to_vis_opt(diag.line) else {
                    continue;
                };
                if !visible_range.contains(&vis_line) {
                    continue;
                }
                let Some(buf_row) = buf_row_for_doc_line(diag.line) else {
                    continue;
                };
                let line_str = input.doc.line_str(diag.line).unwrap_or_default();
                let line_char_len = line_str.chars().count();
                let clamped_start = diag.col_start.min(line_char_len);
                let clamped_end = diag.col_end.min(line_char_len).max(clamped_start);
                let color = match diag.severity {
                    DiagnosticSeverity::Error => resolved_theme.diag_error,
                    DiagnosticSeverity::Warning => resolved_theme.diag_warning,
                    DiagnosticSeverity::Info | DiagnosticSeverity::Hint => resolved_theme.diag_info,
                };
                if let Some(ref wl) = synced.wrap_layout {
                    let line_offset = diag.line - shaped_range.start;
                    for (vrow, lstart, lend) in wl.map_span(line_offset, clamped_start, clamped_end)
                    {
                        let slice = wl.row_byte_slice(&line_str, line_offset, vrow);
                        let start_byte = editor_view::line_local_byte_offset(slice, lstart);
                        let end_byte = editor_view::line_local_byte_offset(slice, lend);
                        let start_adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            vrow,
                            start_byte,
                            lstart,
                            cell_w_logical,
                        );
                        let end_adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            vrow,
                            end_byte,
                            lend,
                            cell_w_logical,
                        );
                        if let Some(rect) = editor_view::compute_underline_rect_px_in_pane_scrolled(
                            view,
                            pane_rect,
                            input.scroll_y,
                            input.scroll_x,
                            shaped_range.start + vrow,
                            start_adv,
                            end_adv,
                        ) {
                            quads.push(QuadInstance::new(
                                rect,
                                color.to_gpu_rgba(self.surface_is_srgb),
                            ));
                        }
                    }
                    continue;
                }
                let start_adv = line_col_advance(buf_row, &line_str, diag.line, clamped_start);
                let end_adv = line_col_advance(buf_row, &line_str, diag.line, clamped_end);
                if let Some(rect) = editor_view::compute_underline_rect_px_in_pane_scrolled(
                    view,
                    pane_rect,
                    input.scroll_y,
                    input.scroll_x,
                    vis_line,
                    start_adv,
                    end_adv,
                ) {
                    quads.push(QuadInstance::new(
                        rect,
                        color.to_gpu_rgba(self.surface_is_srgb),
                    ));
                }
            }

            let focused_editor = input.is_active_pane && focus_target == FocusTarget::Editor;
            for (idx, sel) in selections.iter().enumerate() {
                let head = sel.head.min(doc_len);
                let line = input.doc.rope().char_to_line(head);
                let col = head - input.doc.rope().line_to_char(line);
                let Some(vis_line) = doc_to_vis_opt(line) else {
                    continue;
                };
                let line_str = input.doc.line_str(line).unwrap_or_default();
                let (caret_vis_line, advance_logical) =
                    if let Some(buf_row) = buf_row_for_doc_line(line) {
                        if let Some(ref wl) = synced.wrap_layout {
                            let line_offset = line - shaped_range.start;
                            let (vrow, local_col) = wl.map_col(line_offset, col);
                            let slice = wl.row_byte_slice(&line_str, line_offset, vrow);
                            let byte_offset = editor_view::line_local_byte_offset(slice, local_col);
                            let adv = measure_cursor_advance(
                                &pb.editor_buffer,
                                vrow,
                                byte_offset,
                                local_col,
                                cell_w_logical,
                            );
                            (shaped_range.start + vrow, adv)
                        } else {
                            (vis_line, line_col_advance(buf_row, &line_str, line, col))
                        }
                    } else {
                        let extra = editor_view::inlay_hint_extra_cols_before_for_line(
                            input.inlay_hints,
                            line,
                            Some(line_str.as_str()),
                            col,
                        );
                        (vis_line, (col + extra) as f32 * cell_w_logical)
                    };
                let caret_color = if idx == primary_index {
                    if focused_editor {
                        accent_color
                    } else {
                        muted_color
                    }
                } else if focused_editor {
                    accent_soft_color
                } else {
                    muted_color
                };
                if let Some(caret_rect) = view.caret_rect_px_in_pane_scrolled(
                    input.scroll_y,
                    input.scroll_x,
                    pane_rect,
                    caret_vis_line,
                    advance_logical,
                    2.0,
                ) {
                    quads.push(QuadInstance::new(caret_rect, caret_color));
                }
            }

            // Breadcrumbs bar & Sticky Scroll background + borders.
            if let Some(ref bc) = synced.breadcrumbs_layout {
                quads.push(QuadInstance::new(bc.bar_rect_px, surface_color));
                quads.push(QuadInstance::new(bc.bottom_border_rect_px, border_color));
            }
            if let Some(ref st) = synced.sticky_layout {
                quads.push(QuadInstance::new(st.panel_rect_px, surface_color));
                quads.push(QuadInstance::new(st.bottom_border_rect_px, border_color));
            }

            // Always-visible code editor vertical scrollbar track and thumb.
            let editor_hsb_layout = EditorHScrollbarLayout::compute(
                pane_rect.editor,
                input.scroll_x,
                input.max_scroll_x_logical,
                scale,
            );
            let hsb_reserve_px = if editor_hsb_layout.is_some() {
                ((editor_view::EDITOR_HSCROLLBAR_HEIGHT_LOGICAL
                    + 2.0 * editor_view::EDITOR_HSCROLLBAR_MARGIN_LOGICAL)
                    * scale)
                    .round()
            } else {
                0.0
            };
            let v_editor_rect = [
                pane_rect.editor[0],
                pane_rect.editor[1],
                pane_rect.editor[2],
                (pane_rect.editor[3] - hsb_reserve_px).max(0.0),
            ];
            let editor_sb_layout = EditorScrollbarLayout::compute(
                v_editor_rect,
                input.scroll_y,
                input.max_scroll_logical,
                scale,
            );
            if let Some(track_rect) = editor_sb_layout
                .map(|sb| sb.track_rect_px)
                .or_else(|| EditorScrollbarLayout::track_rect(v_editor_rect, scale))
            {
                let [ex, ey, ew, eh] = v_editor_rect;
                let border_w = (1.0 * scale).round().max(1.0);
                let sep_x = (track_rect[0] - (2.0 * scale).round()).max(ex);
                let track_color = ThemeColor::rgba(
                    resolved_theme.text_muted.r,
                    resolved_theme.text_muted.g,
                    resolved_theme.text_muted.b,
                    56,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                let sep_color = ThemeColor::rgba(
                    resolved_theme.border.r,
                    resolved_theme.border.g,
                    resolved_theme.border.b,
                    200,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                quads.push(QuadInstance::new(
                    [sep_x, ey, (ex + ew - sep_x).max(0.0), eh],
                    canvas_bg_color,
                ));
                quads.push(QuadInstance::new([sep_x, ey, border_w, eh], sep_color));
                quads.push(QuadInstance::new(track_rect, track_color));

                if let Some(sb) = editor_sb_layout {
                    let thumb_color = if input.scrollbar_dragging {
                        ThemeColor::rgba(
                            resolved_theme.accent.r,
                            resolved_theme.accent.g,
                            resolved_theme.accent.b,
                            245,
                        )
                    } else if input.scrollbar_hovered {
                        ThemeColor::rgba(
                            resolved_theme.text_primary.r,
                            resolved_theme.text_primary.g,
                            resolved_theme.text_primary.b,
                            225,
                        )
                    } else {
                        ThemeColor::rgba(
                            resolved_theme.text_secondary.r,
                            resolved_theme.text_secondary.g,
                            resolved_theme.text_secondary.b,
                            195,
                        )
                    }
                    .to_gpu_rgba(self.surface_is_srgb);
                    quads.push(QuadInstance::new(sb.thumb_rect_px, thumb_color));
                } else {
                    let idle_thumb_color = ThemeColor::rgba(
                        resolved_theme.text_muted.r,
                        resolved_theme.text_muted.g,
                        resolved_theme.text_muted.b,
                        72,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    quads.push(QuadInstance::new(track_rect, idle_thumb_color));
                }
            }

            // Horizontal code editor scrollbar when content overflows horizontally.
            if let Some(hsb) = editor_hsb_layout {
                let [ex, ey, ew, eh] = pane_rect.editor;
                let border_h = (1.0 * scale).round().max(1.0);
                let sep_y = (hsb.track_rect_px[1] - (2.0 * scale).round()).max(ey);
                let track_color = ThemeColor::rgba(
                    resolved_theme.text_muted.r,
                    resolved_theme.text_muted.g,
                    resolved_theme.text_muted.b,
                    56,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                let sep_color = ThemeColor::rgba(
                    resolved_theme.border.r,
                    resolved_theme.border.g,
                    resolved_theme.border.b,
                    200,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                quads.push(QuadInstance::new(
                    [ex, sep_y, ew, (ey + eh - sep_y).max(0.0)],
                    canvas_bg_color,
                ));
                quads.push(QuadInstance::new([ex, sep_y, ew, border_h], sep_color));
                quads.push(QuadInstance::new(hsb.track_rect_px, track_color));

                let thumb_color = if input.hscrollbar_dragging {
                    ThemeColor::rgba(
                        resolved_theme.accent.r,
                        resolved_theme.accent.g,
                        resolved_theme.accent.b,
                        245,
                    )
                } else if input.hscrollbar_hovered {
                    ThemeColor::rgba(
                        resolved_theme.text_primary.r,
                        resolved_theme.text_primary.g,
                        resolved_theme.text_primary.b,
                        225,
                    )
                } else {
                    ThemeColor::rgba(
                        resolved_theme.text_secondary.r,
                        resolved_theme.text_secondary.g,
                        resolved_theme.text_secondary.b,
                        195,
                    )
                }
                .to_gpu_rgba(self.surface_is_srgb);
                quads.push(QuadInstance::new(hsb.thumb_rect_px, thumb_color));
            }

            let tab_layout = &tab_layouts[pane_idx];
            if raw_pane_rect.tab_bar[2] > 0.0 && raw_pane_rect.tab_bar[3] > 0.0 {
                quads.push(QuadInstance::new(raw_pane_rect.tab_bar, surface_color));
                if let Some(ref badge) = split_badges[pane_idx] {
                    quads.push(QuadInstance::new(badge.separator_rect_px, border_color));
                }
                let border_h = if raw_pane_rect.tab_bar[3] >= 1.0 {
                    1.0
                } else {
                    raw_pane_rect.tab_bar[3].max(0.0)
                };
                quads.push(QuadInstance::new(
                    [
                        raw_pane_rect.tab_bar[0],
                        raw_pane_rect.tab_bar[1] + (raw_pane_rect.tab_bar[3] - border_h).max(0.0),
                        raw_pane_rect.tab_bar[2],
                        border_h,
                    ],
                    border_color,
                ));
                for item in &tab_layout.items {
                    quads.push(QuadInstance::new(item.separator_rect_px, border_color));
                }
                let underline_color = if input.is_active_pane && focus_target == FocusTarget::Editor
                {
                    accent_color
                } else {
                    muted_color
                };
                for item in &tab_layout.items {
                    if let Some(underline_rect) = item.underline_rect_px {
                        quads.push(QuadInstance::new(underline_rect, underline_color));
                    }
                }
                if let Some(drag_vis) = input.tab_drag_visual {
                    let ghost_bg = ThemeColor::rgba(
                        resolved_theme.accent.r,
                        resolved_theme.accent.g,
                        resolved_theme.accent.b,
                        40,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    quads.push(QuadInstance::new(drag_vis.ghost_rect_px, ghost_bg));
                    quads.push(QuadInstance::new(drag_vis.indicator_rect_px, accent_color));
                }
            }
        }

        // Workspace split dividers (1px #242938, or #F59E0B while actively dragging).
        for divider in workspace_dividers {
            let divider_color = if split_dragging {
                accent_color
            } else {
                border_color
            };
            quads.push(QuadInstance::new(divider.line_rect_px, divider_color));
        }

        // Workspace Chooser Panes (empty split choice: 1. Code, 2. Terminal).
        let mut active_choosers: Vec<ChooserLayout> = Vec::with_capacity(choosers.len());
        if !choosers.is_empty() {
            while self.chooser_buffers.len() < choosers.len() {
                self.chooser_buffers.push(ChooserRenderBuffers::new(
                    &mut self.font_system,
                    chrome_metrics,
                ));
            }
            let bg_color = resolved_theme.canvas_bg.to_gpu_rgba(self.surface_is_srgb);
            let card_bg_color = resolved_theme.surface.to_gpu_rgba(self.surface_is_srgb);
            let opt_bg_color = resolved_theme.canvas_bg.to_gpu_rgba(self.surface_is_srgb);
            let opt_selected_bg = ThemeColor::rgba(
                resolved_theme.accent.r,
                resolved_theme.accent.g,
                resolved_theme.accent.b,
                38,
            )
            .to_gpu_rgba(self.surface_is_srgb);
            let title_attrs = Attrs::new()
                .family(Family::Monospace)
                .weight(Weight::BOLD)
                .color(resolved_theme.text_primary.to_glyphon());
            let opt_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_primary.to_glyphon());
            let opt_accent_attrs = Attrs::new()
                .family(Family::Monospace)
                .weight(Weight::BOLD)
                .color(resolved_theme.accent.to_glyphon());
            let hint_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_muted.to_glyphon());

            for (idx, chooser) in choosers.iter().enumerate() {
                let cl = ChooserLayout::compute(chooser.pane_rect_px, scale);
                quads.push(QuadInstance::new(cl.pane_rect_px, bg_color));
                if cl.card_rect_px[2] > 0.0 && cl.card_rect_px[3] > 0.0 {
                    quads.push(QuadInstance::new(cl.card_rect_px, card_bg_color));
                    let card_border = if chooser.focused {
                        accent_color
                    } else {
                        border_color
                    };
                    let [cx, cy, cw, ch] = cl.card_rect_px;
                    quads.push(QuadInstance::new([cx, cy, cw, 1.0], card_border));
                    quads.push(QuadInstance::new([cx, cy + ch - 1.0, cw, 1.0], card_border));
                    quads.push(QuadInstance::new([cx, cy, 1.0, ch], card_border));
                    quads.push(QuadInstance::new([cx + cw - 1.0, cy, 1.0, ch], card_border));
                }

                for (opt_idx, &opt_rect) in cl.options.iter().enumerate() {
                    if opt_rect[2] > 0.0 && opt_rect[3] > 0.0 {
                        let is_selected = chooser.selected_index == opt_idx
                            || chooser.hovered_index == Some(opt_idx);
                        let fill = if is_selected {
                            opt_selected_bg
                        } else {
                            opt_bg_color
                        };
                        quads.push(QuadInstance::new(opt_rect, fill));
                        let oborder = if is_selected && chooser.focused {
                            accent_color
                        } else {
                            border_color
                        };
                        let [ox, oy, ow, oh] = opt_rect;
                        quads.push(QuadInstance::new([ox, oy, ow, 1.0], oborder));
                        quads.push(QuadInstance::new([ox, oy + oh - 1.0, ow, 1.0], oborder));
                        quads.push(QuadInstance::new([ox, oy, 1.0, oh], oborder));
                        quads.push(QuadInstance::new([ox + ow - 1.0, oy, 1.0, oh], oborder));
                    }
                }

                let cb = &mut self.chooser_buffers[idx];
                let title_w = (cl.title_rect_px[2] / scale).max(1.0);
                cb.title_buffer
                    .set_size(Some(title_w), Some(LINE_HEIGHT_LOGICAL));
                if let Some(pane_num) = chooser.pane_number {
                    let num_tag = format!("#{pane_num}  ");
                    let num_attrs = if chooser.focused {
                        opt_accent_attrs.clone()
                    } else {
                        hint_attrs.clone()
                    };
                    cb.title_buffer.set_rich_text(
                        [
                            (num_tag.as_str(), num_attrs),
                            ("New Split", title_attrs.clone()),
                        ],
                        &title_attrs,
                        Shaping::Advanced,
                        None,
                    );
                } else {
                    cb.title_buffer
                        .set_text("Lumen", &title_attrs, Shaping::Advanced, None);
                }
                cb.title_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let opt0_w = ((cl.options[0][2] / scale) - 16.0).max(1.0);
                cb.opt0_buffer
                    .set_size(Some(opt0_w), Some(LINE_HEIGHT_LOGICAL));
                cb.opt0_buffer.set_rich_text(
                    [
                        ("1  ", opt_accent_attrs.clone()),
                        ("Code      ", opt_attrs.clone()),
                        ("Empty file", hint_attrs.clone()),
                    ],
                    &opt_attrs,
                    Shaping::Advanced,
                    None,
                );
                cb.opt0_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let opt1_w = ((cl.options[1][2] / scale) - 16.0).max(1.0);
                cb.opt1_buffer
                    .set_size(Some(opt1_w), Some(LINE_HEIGHT_LOGICAL));
                cb.opt1_buffer.set_rich_text(
                    [
                        ("2  ", opt_accent_attrs.clone()),
                        ("Terminal  ", opt_attrs.clone()),
                        ("Shell session", hint_attrs.clone()),
                    ],
                    &opt_attrs,
                    Shaping::Advanced,
                    None,
                );
                cb.opt1_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let hint_w = (cl.hint_rect_px[2] / scale).max(1.0);
                cb.hint_buffer
                    .set_size(Some(hint_w), Some(LINE_HEIGHT_LOGICAL));
                let hint_text = if chooser.pane_number.is_some() {
                    "1 / 2 or Click  •  Esc to close"
                } else {
                    "Ctrl+P Open  •  Ctrl+Shift+P Commands  •  Ctrl+B Files  •  Drag & drop"
                };
                cb.hint_buffer
                    .set_text(hint_text, &hint_attrs, Shaping::Advanced, None);
                cb.hint_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                active_choosers.push(cl);
            }
        }

        let show_problems_panel = metrics.terminal_visible
            && metrics.terminal_rect_px[2] > 0.0
            && metrics.terminal_rect_px[3] > 0.0
            && aux.bottom_panel_tab == BottomPanelTab::Problems;
        let problems_layout = if show_problems_panel {
            Some(aux.problems_panel.layout(metrics.terminal_rect_px, scale))
        } else {
            None
        };

        // Embedded / Workspace Terminal Pane(s) or Problems bottom panel quads & text shaping.
        let mut active_terminal_panes: Vec<(bool, usize)> = Vec::new();
        if let Some(ref pl) = problems_layout {
            let term_bg_color = resolved_theme.terminal_bg.to_gpu_rgba(self.surface_is_srgb);
            quads.push(QuadInstance::new(pl.panel_rect_px, term_bg_color));
            quads.push(QuadInstance::new(pl.top_border_rect_px, border_color));
            quads.push(QuadInstance::new(pl.header_rect_px, surface_color));
            quads.push(QuadInstance::new(pl.header_border_rect_px, border_color));
            quads.push(QuadInstance::new(
                pl.active_tab_underline_rect_px,
                accent_color,
            ));
            for &(filter, rect) in &pl.filter_rects_px {
                if rect[2] > 0.0 && rect[3] > 0.0 {
                    let is_active = aux.problems_panel.severity_filter == filter;
                    quads.push(QuadInstance::new(
                        rect,
                        if is_active {
                            ThemeColor::rgba(
                                resolved_theme.accent.r,
                                resolved_theme.accent.g,
                                resolved_theme.accent.b,
                                56,
                            )
                            .to_gpu_rgba(self.surface_is_srgb)
                        } else {
                            canvas_bg_color
                        },
                    ));
                }
            }
            if let Some(sel_rect) = pl.selected_row_rect_px {
                quads.push(QuadInstance::new(sel_rect, border_color));
            }

            let muted_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_muted.to_glyphon());
            let accent_soft_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.accent_soft.to_glyphon());
            let primary_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_primary.to_glyphon());

            let term_tab_w = (pl.terminal_tab_rect_px[2] / scale).max(1.0);
            self.problems_tab_buffers[0].set_size(Some(term_tab_w), Some(LINE_HEIGHT_LOGICAL));
            self.problems_tab_buffers[0].set_text(
                "Terminal",
                &muted_attrs,
                Shaping::Advanced,
                None,
            );
            self.problems_tab_buffers[0].shape_until_scroll(&mut self.font_system, false);

            let prob_tab_w = (pl.problems_tab_rect_px[2] / scale).max(1.0);
            self.problems_tab_buffers[1].set_size(Some(prob_tab_w), Some(LINE_HEIGHT_LOGICAL));
            self.problems_tab_buffers[1].set_text(
                &aux.problems_panel.problems_tab_label(),
                &accent_soft_attrs,
                Shaping::Advanced,
                None,
            );
            self.problems_tab_buffers[1].shape_until_scroll(&mut self.font_system, false);

            let filter_labels = ["All", "Err", "Warn", "Info"];
            for (i, &(filter, rect)) in pl.filter_rects_px.iter().enumerate() {
                let fw = (rect[2] / scale).max(1.0);
                let is_active = aux.problems_panel.severity_filter == filter;
                self.problems_filter_buffers[i].set_size(Some(fw), Some(LINE_HEIGHT_LOGICAL));
                self.problems_filter_buffers[i].set_text(
                    filter_labels[i],
                    if is_active {
                        &accent_soft_attrs
                    } else {
                        &muted_attrs
                    },
                    Shaping::Advanced,
                    None,
                );
                self.problems_filter_buffers[i].shape_until_scroll(&mut self.font_system, false);
            }

            let visible_entries = aux.problems_panel.visible_entries(pl.visible_rows);
            let row_count = visible_entries.len().max(1);
            while self.problems_row_buffers.len() < row_count {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.problems_row_buffers.push(buf);
            }
            self.problems_row_buffers.truncate(row_count.max(16));
            let list_w = (pl.list_rect_px[2] / scale).max(1.0);
            if visible_entries.is_empty() {
                self.problems_row_buffers[0].set_size(Some(list_w), Some(LINE_HEIGHT_LOGICAL));
                self.problems_row_buffers[0].set_text(
                    "No problems in workspace",
                    &muted_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.problems_row_buffers[0].shape_until_scroll(&mut self.font_system, false);
            } else {
                for (row_idx, (_fi, entry)) in visible_entries.iter().enumerate() {
                    let (sev_tag, sev_color) = match entry.item.severity {
                        DiagnosticSeverity::Error => ("[E] ", resolved_theme.diag_error),
                        DiagnosticSeverity::Warning => ("[W] ", resolved_theme.diag_warning),
                        DiagnosticSeverity::Info => ("[I] ", resolved_theme.diag_info),
                        DiagnosticSeverity::Hint => ("[H] ", resolved_theme.text_muted),
                    };
                    let sev_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(sev_color.to_glyphon());
                    let rel = entry
                        .path
                        .strip_prefix(aux.workspace_root)
                        .unwrap_or(&entry.path)
                        .to_string_lossy();
                    let loc = format!(
                        "  {rel}:{}:{}",
                        entry.item.line + 1,
                        entry.item.col_start + 1
                    );
                    let buf = &mut self.problems_row_buffers[row_idx];
                    buf.set_size(Some(list_w), Some(LINE_HEIGHT_LOGICAL));
                    buf.set_rich_text(
                        [
                            (sev_tag, sev_attrs),
                            (entry.item.message.as_str(), primary_attrs.clone()),
                            (loc.as_str(), muted_attrs.clone()),
                        ],
                        &primary_attrs,
                        Shaping::Advanced,
                        None,
                    );
                    buf.shape_until_scroll(&mut self.font_system, false);
                }
            }
        } else if !terminals.is_empty()
            || (metrics.terminal_visible
                && metrics.terminal_rect_px[2] > 0.0
                && metrics.terminal_rect_px[3] > 0.0)
        {
            let term_bg_color = resolved_theme.terminal_bg.to_gpu_rgba(self.surface_is_srgb);
            if metrics.terminal_visible
                && metrics.terminal_rect_px[2] > 0.0
                && metrics.terminal_rect_px[3] > 0.0
            {
                quads.push(QuadInstance::new(metrics.terminal_rect_px, term_bg_color));

                let any_focused_or_resizing = terminals.iter().any(|t| t.focused || t.resizing);
                let term_border_color = if any_focused_or_resizing {
                    accent_color
                } else {
                    border_color
                };
                if metrics.terminal_border_rect_px[2] > 0.0
                    && metrics.terminal_border_rect_px[3] > 0.0
                {
                    quads.push(QuadInstance::new(
                        metrics.terminal_border_rect_px,
                        term_border_color,
                    ));
                }
            }

            let term_text_metrics = Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL);
            while self.terminal_pane_buffers.len() < terminals.len() {
                let mut header_buffer = Buffer::new(&mut self.font_system, term_text_metrics);
                header_buffer.set_wrap(Wrap::None);
                self.terminal_pane_buffers.push(TerminalPaneRenderBuffers {
                    header_buffer,
                    row_buffers: Vec::new(),
                });
            }
            self.terminal_pane_buffers.truncate(terminals.len().max(1));

            for (pane_idx, term) in terminals.iter().enumerate() {
                if term.pane_rect_px[2] > 0.0 && term.pane_rect_px[3] > 0.0 {
                    quads.push(QuadInstance::new(term.pane_rect_px, term_bg_color));
                }
                let hdr = term.header_rect_px;
                let has_header = hdr[2] > 0.0 && hdr[3] > 0.0;
                if has_header {
                    quads.push(QuadInstance::new(hdr, surface_color));
                    if term.focused {
                        let indicator_h = (2.0 * scale).round().max(1.0).min(hdr[3]);
                        quads.push(QuadInstance::new(
                            [hdr[0], hdr[1] + hdr[3] - indicator_h, hdr[2], indicator_h],
                            accent_color,
                        ));
                    }

                    let header_logical_w = ((hdr[2] / scale) - 20.0).max(1.0);
                    let primary_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.text_primary.to_glyphon());
                    let accent_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.accent.to_glyphon());
                    let muted_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.text_muted.to_glyphon());
                    let exited_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.diag_error.to_glyphon());

                    let exit_badge = match term.exit_code {
                        Some(Some(code)) => Some(format!("exited ({code})")),
                        Some(None) => Some("exited".to_string()),
                        None => None,
                    };
                    let pane_tag = format!("#{} ", term.pane_number);
                    let pane_tag_attrs = if term.focused {
                        accent_attrs
                    } else {
                        muted_attrs.clone()
                    };

                    let prob_badge = format!(" | {}", aux.problems_panel.problems_tab_label());
                    let header_buf = &mut self.terminal_pane_buffers[pane_idx].header_buffer;
                    header_buf.set_size(Some(header_logical_w), Some(LINE_HEIGHT_LOGICAL));
                    if let Some(ref badge) = exit_badge {
                        header_buf.set_rich_text(
                            [
                                (pane_tag.as_str(), pane_tag_attrs),
                                ("TERMINAL", primary_attrs.clone()),
                                (prob_badge.as_str(), muted_attrs.clone()),
                                (" | ", muted_attrs.clone()),
                                (term.shell_label, primary_attrs.clone()),
                                (" | ", muted_attrs.clone()),
                                (term.cwd_label, muted_attrs.clone()),
                                (" | ", muted_attrs.clone()),
                                (badge.as_str(), exited_attrs),
                            ],
                            &primary_attrs,
                            Shaping::Advanced,
                            None,
                        );
                    } else {
                        header_buf.set_rich_text(
                            [
                                (pane_tag.as_str(), pane_tag_attrs),
                                ("TERMINAL", primary_attrs.clone()),
                                (prob_badge.as_str(), muted_attrs.clone()),
                                (" | ", muted_attrs.clone()),
                                (term.shell_label, primary_attrs.clone()),
                                (" | ", muted_attrs.clone()),
                                (term.cwd_label, muted_attrs),
                            ],
                            &primary_attrs,
                            Shaping::Advanced,
                            None,
                        );
                    }
                    header_buf.shape_until_scroll(&mut self.font_system, false);
                }

                let mut pane_rows = 0usize;
                if term.grid.body_rect_px[2] > 0.0 && term.grid.body_rect_px[3] > 0.0 {
                    let grid = term.grid;
                    let [bx, by, bw, bh] = grid.body_rect_px;

                    // Merged cell background runs.
                    for row_snap in &term.snapshot.lines {
                        for bg_run in &row_snap.bg_runs {
                            let x = grid.origin_x_px + bg_run.col_start as f32 * grid.cell_w_px;
                            let y = grid.origin_y_px + bg_run.row as f32 * grid.cell_h_px;
                            let w = (bg_run.col_end.saturating_sub(bg_run.col_start)) as f32
                                * grid.cell_w_px;
                            let h = grid.cell_h_px;
                            let x0 = x.max(bx);
                            let y0 = y.max(by);
                            let x1 = (x + w).min(bx + bw);
                            let y1 = (y + h).min(by + bh);
                            if x1 > x0 && y1 > y0 {
                                let bg_color =
                                    ThemeColor::rgb(bg_run.bg[0], bg_run.bg[1], bg_run.bg[2])
                                        .to_gpu_rgba(self.surface_is_srgb);
                                quads.push(QuadInstance::new([x0, y0, x1 - x0, y1 - y0], bg_color));
                            }
                        }
                    }

                    // Selection highlight quads.
                    let sel_color = resolved_theme
                        .selection_active_bg
                        .to_gpu_rgba(self.surface_is_srgb);
                    for sel_rect in term.selection.selection_quads(grid) {
                        quads.push(QuadInstance::new(sel_rect, sel_color));
                    }

                    // Always-visible terminal scrollbar track and thumb.
                    let scrollbar_layout = TerminalScrollbarLayout::compute(
                        grid.body_rect_px,
                        term.snapshot.scrollback_len,
                        term.snapshot.scrollback_offset,
                        term.snapshot.rows as usize,
                        scale,
                    );
                    if let Some(track_rect) = scrollbar_layout
                        .map(|sb| sb.track_rect_px)
                        .or_else(|| TerminalScrollbarLayout::track_rect(grid.body_rect_px, scale))
                    {
                        let border_w = (1.0 * scale).round().max(1.0);
                        let sep_x = (track_rect[0] - (2.0 * scale).round()).max(bx);
                        let track_color = ThemeColor::rgba(
                            resolved_theme.text_muted.r,
                            resolved_theme.text_muted.g,
                            resolved_theme.text_muted.b,
                            56,
                        )
                        .to_gpu_rgba(self.surface_is_srgb);
                        let sep_color = ThemeColor::rgba(
                            resolved_theme.border.r,
                            resolved_theme.border.g,
                            resolved_theme.border.b,
                            200,
                        )
                        .to_gpu_rgba(self.surface_is_srgb);
                        quads.push(QuadInstance::new([sep_x, by, border_w, bh], sep_color));
                        quads.push(QuadInstance::new(track_rect, track_color));

                        if let Some(sb) = scrollbar_layout {
                            let thumb_color = if term.scrollbar_dragging {
                                ThemeColor::rgba(
                                    resolved_theme.accent.r,
                                    resolved_theme.accent.g,
                                    resolved_theme.accent.b,
                                    245,
                                )
                            } else if term.scrollbar_hovered {
                                ThemeColor::rgba(
                                    resolved_theme.text_primary.r,
                                    resolved_theme.text_primary.g,
                                    resolved_theme.text_primary.b,
                                    225,
                                )
                            } else {
                                ThemeColor::rgba(
                                    resolved_theme.text_secondary.r,
                                    resolved_theme.text_secondary.g,
                                    resolved_theme.text_secondary.b,
                                    195,
                                )
                            }
                            .to_gpu_rgba(self.surface_is_srgb);
                            quads.push(QuadInstance::new(sb.thumb_rect_px, thumb_color));
                        } else {
                            // Subtle full-height thumb indicator when there is no scrollback history yet.
                            let idle_thumb_color = ThemeColor::rgba(
                                resolved_theme.text_muted.r,
                                resolved_theme.text_muted.g,
                                resolved_theme.text_muted.b,
                                95,
                            )
                            .to_gpu_rgba(self.surface_is_srgb);
                            quads.push(QuadInstance::new(track_rect, idle_thumb_color));
                        }
                    }

                    // Non-blinking Warm Amber cursor (solid when focused, hollow when unfocused, hidden on DECTCEM hide).
                    if term.snapshot.cursor.visible {
                        let cx =
                            grid.origin_x_px + term.snapshot.cursor.col as f32 * grid.cell_w_px;
                        let cy =
                            grid.origin_y_px + term.snapshot.cursor.row as f32 * grid.cell_h_px;
                        let x0 = cx.max(bx);
                        let y0 = cy.max(by);
                        let x1 = (cx + grid.cell_w_px).min(bx + bw);
                        let y1 = (cy + grid.cell_h_px).min(by + bh);
                        if x1 > x0 && y1 > y0 {
                            let cw = x1 - x0;
                            let ch = y1 - y0;
                            if term.focused {
                                quads.push(QuadInstance::new([x0, y0, cw, ch], accent_color));
                            } else {
                                let t = (1.0 * scale).round().max(1.0).min(cw).min(ch);
                                quads.push(QuadInstance::new([x0, y0, cw, t], accent_color));
                                quads.push(QuadInstance::new([x0, y1 - t, cw, t], accent_color));
                                quads.push(QuadInstance::new([x0, y0, t, ch], accent_color));
                                quads.push(QuadInstance::new([x1 - t, y0, t, ch], accent_color));
                            }
                        }
                    }

                    // Terminal row text buffers.
                    let term_metrics = Metrics::new(term.font_size, term.line_height);
                    let metrics_changed = (term.font_size - self.current_terminal_font_size).abs()
                        > f32::EPSILON
                        || (term.line_height - self.current_terminal_line_height).abs()
                            > f32::EPSILON;
                    if metrics_changed {
                        for pane_bufs in &mut self.terminal_pane_buffers {
                            for buf in &mut pane_bufs.row_buffers {
                                buf.set_metrics(term_metrics);
                            }
                        }
                        self.current_terminal_font_size = term.font_size;
                        self.current_terminal_line_height = term.line_height;
                    }

                    let row_count = term.snapshot.lines.len();
                    let row_bufs = &mut self.terminal_pane_buffers[pane_idx].row_buffers;
                    while row_bufs.len() < row_count {
                        let mut buf = Buffer::new(&mut self.font_system, term_metrics);
                        buf.set_wrap(Wrap::None);
                        row_bufs.push(buf);
                    }
                    row_bufs.truncate(row_count.max(32));

                    let row_logical_w = (bw / scale).max(1.0);
                    let default_term_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.terminal_fg.to_glyphon());
                    pane_rows = row_count;

                    for (row_idx, row_snap) in term.snapshot.lines.iter().enumerate() {
                        if row_snap.text_runs.is_empty() {
                            continue;
                        }
                        let buf = &mut self.terminal_pane_buffers[pane_idx].row_buffers[row_idx];
                        buf.set_size(Some(row_logical_w), Some(term.line_height));

                        let line_text = &mut self.term_line_scratch;
                        line_text.clear();
                        let spans = &mut self.term_spans_scratch;
                        spans.clear();
                        let mut cur_col: u16 = 0;

                        for run in &row_snap.text_runs {
                            if run.col_start > cur_col {
                                let gap_start = line_text.len();
                                let gap = (run.col_start - cur_col) as usize;
                                line_text.extend(std::iter::repeat_n(' ', gap));
                                let gap_end = line_text.len();
                                spans.push((gap_start..gap_end, default_term_attrs.clone()));
                            }
                            let start = line_text.len();
                            line_text.push_str(&run.text);
                            let end = line_text.len();
                            if end > start {
                                let fg = ThemeColor::rgb(
                                    run.style.fg[0],
                                    run.style.fg[1],
                                    run.style.fg[2],
                                );
                                let mut attrs = Attrs::new()
                                    .family(Family::Monospace)
                                    .color(fg.to_glyphon());
                                if run.style.bold {
                                    attrs = attrs.weight(Weight::BOLD);
                                }
                                if run.style.italic {
                                    attrs = attrs.style(Style::Italic);
                                }
                                spans.push((start..end, attrs));
                            }
                            if run.style.underline {
                                let ux = grid.origin_x_px + run.col_start as f32 * grid.cell_w_px;
                                let uw = run.col_len as f32 * grid.cell_w_px;
                                let uy = grid.origin_y_px + (row_idx as f32 + 1.0) * grid.cell_h_px
                                    - 1.0;
                                let ux0 = ux.max(bx);
                                let ux1 = (ux + uw).min(bx + bw);
                                let uy0 = uy.max(by);
                                let uy1 = (uy + 1.0).min(by + bh);
                                if ux1 > ux0 && uy1 > uy0 {
                                    let ul_color = ThemeColor::rgb(
                                        run.style.fg[0],
                                        run.style.fg[1],
                                        run.style.fg[2],
                                    )
                                    .to_gpu_rgba(self.surface_is_srgb);
                                    quads.push(QuadInstance::new(
                                        [ux0, uy0, ux1 - ux0, uy1 - uy0],
                                        ul_color,
                                    ));
                                }
                            }
                            cur_col = run.col_start.saturating_add(run.col_len);
                        }

                        buf.set_rich_text(
                            spans
                                .iter()
                                .map(|(range, attrs)| (&line_text[range.clone()], attrs.clone())),
                            &default_term_attrs,
                            Shaping::Advanced,
                            None,
                        );
                        buf.shape_until_scroll(&mut self.font_system, false);
                    }
                }
                active_terminal_panes.push((has_header, pane_rows));
            }

            // Terminal split dividers.
            for &div_rect in terminal_dividers {
                quads.push(QuadInstance::new(div_rect, border_color));
            }
        }

        // Diff & Settings workspace panes.
        let diff_layouts: Vec<(&DiffPaneRenderInput<'_>, SideBySideDiffLayout)> = aux
            .diff_panes
            .iter()
            .filter_map(|dp| {
                SideBySideDiffLayout::compute(dp.state, dp.pane_rect_px, scale)
                    .map(|layout| (dp, layout))
            })
            .collect();
        let settings_layouts: Vec<(&SettingsPaneRenderInput<'_>, SettingsPageLayout)> = aux
            .settings_panes
            .iter()
            .filter_map(|sp| {
                SettingsPageLayout::compute(sp.state, sp.pane_rect_px, scale)
                    .map(|layout| (sp, layout))
            })
            .collect();

        if !diff_layouts.is_empty() {
            let add_tint = ThemeColor::rgba(
                resolved_theme.diff_added.r,
                resolved_theme.diff_added.g,
                resolved_theme.diff_added.b,
                34,
            )
            .to_gpu_rgba(self.surface_is_srgb);
            let del_tint = ThemeColor::rgba(
                resolved_theme.diff_deleted.r,
                resolved_theme.diff_deleted.g,
                resolved_theme.diff_deleted.b,
                34,
            )
            .to_gpu_rgba(self.surface_is_srgb);
            let mod_tint = ThemeColor::rgba(
                resolved_theme.diff_modified.r,
                resolved_theme.diff_modified.g,
                resolved_theme.diff_modified.b,
                34,
            )
            .to_gpu_rgba(self.surface_is_srgb);
            let sel_tint = ThemeColor::rgba(
                resolved_theme.accent.r,
                resolved_theme.accent.g,
                resolved_theme.accent.b,
                28,
            )
            .to_gpu_rgba(self.surface_is_srgb);
            let filler_tint = ThemeColor::rgba(
                resolved_theme.border.r,
                resolved_theme.border.g,
                resolved_theme.border.b,
                60,
            )
            .to_gpu_rgba(self.surface_is_srgb);

            for (dp, dl) in &diff_layouts {
                quads.push(QuadInstance::new(dl.pane_rect_px, canvas_bg_color));
                quads.push(QuadInstance::new(dl.header_rect_px, surface_color));
                let hdr_line_color = if dp.focused {
                    accent_color
                } else {
                    border_color
                };
                quads.push(QuadInstance::new(
                    [
                        dl.header_rect_px[0],
                        dl.header_rect_px[1] + (dl.header_rect_px[3] - 1.0).max(0.0),
                        dl.header_rect_px[2],
                        1.0,
                    ],
                    hdr_line_color,
                ));
                quads.push(QuadInstance::new(dl.subheader_rect_px, surface_color));
                quads.push(QuadInstance::new(dl.prev_button_rect_px, border_color));
                quads.push(QuadInstance::new(dl.next_button_rect_px, border_color));
                quads.push(QuadInstance::new(dl.close_button_rect_px, border_color));
                for row in &dl.rows {
                    let cell_bg = |kind: SideBySideCellKind| match kind {
                        SideBySideCellKind::Added => Some(add_tint),
                        SideBySideCellKind::Removed => Some(del_tint),
                        SideBySideCellKind::Modified => Some(mod_tint),
                        SideBySideCellKind::Empty => Some(filler_tint),
                        SideBySideCellKind::Context => None,
                    };
                    if let Some(bg) = cell_bg(row.left_kind) {
                        quads.push(QuadInstance::new(row.left_rect_px, bg));
                    }
                    if let Some(bg) = cell_bg(row.right_kind) {
                        quads.push(QuadInstance::new(row.right_rect_px, bg));
                    }
                    quads.push(QuadInstance::new(row.left_gutter_rect_px, surface_color));
                    quads.push(QuadInstance::new(row.right_gutter_rect_px, surface_color));
                    if row.is_selected {
                        quads.push(QuadInstance::new(row.row_rect_px, sel_tint));
                    }
                }
                quads.push(QuadInstance::new(dl.divider_rect_px, border_color));
            }
        }

        if !settings_layouts.is_empty() {
            for (sp, sl) in &settings_layouts {
                quads.push(QuadInstance::new(sl.pane_rect_px, canvas_bg_color));
                quads.push(QuadInstance::new(sl.header_rect_px, surface_color));
                let global_bg =
                    if sp.state.scope() == lumen_ui::settings_panel::SettingsScope::Global {
                        accent_color
                    } else {
                        border_color
                    };
                let ws_bg =
                    if sp.state.scope() == lumen_ui::settings_panel::SettingsScope::Workspace {
                        accent_color
                    } else {
                        border_color
                    };
                quads.push(QuadInstance::new(sl.scope_global_rect_px, global_bg));
                quads.push(QuadInstance::new(sl.scope_workspace_rect_px, ws_bg));
                let save_bg = if sp.state.is_dirty() {
                    accent_color
                } else {
                    border_color
                };
                quads.push(QuadInstance::new(sl.save_button_rect_px, save_bg));
                quads.push(QuadInstance::new(sl.reset_visible_rect_px, border_color));
                quads.push(QuadInstance::new(
                    sl.search_border_rect_px,
                    if sp.focused {
                        accent_color
                    } else {
                        border_color
                    },
                ));
                quads.push(QuadInstance::new(sl.search_rect_px, canvas_bg_color));
                quads.push(QuadInstance::new(sl.category_rail_rect_px, surface_color));
                for cat in &sl.category_items {
                    if cat.is_selected {
                        quads.push(QuadInstance::new(cat.rect_px, border_color));
                        let bar_w = (2.0 * scale).round().max(2.0);
                        quads.push(QuadInstance::new(
                            [cat.rect_px[0], cat.rect_px[1], bar_w, cat.rect_px[3]],
                            accent_color,
                        ));
                    }
                }
                for row in &sl.rows {
                    if row.is_selected {
                        quads.push(QuadInstance::new(row.row_rect_px, surface_color));
                    }
                    let ctrl_bg = if row.is_editing {
                        accent_soft_color
                    } else {
                        border_color
                    };
                    quads.push(QuadInstance::new(row.control_rect_px, ctrl_bg));
                    if let Some(dec) = row.decrement_rect_px {
                        quads.push(QuadInstance::new(dec, border_color));
                    }
                    if let Some(inc) = row.increment_rect_px {
                        quads.push(QuadInstance::new(inc, border_color));
                    }
                    quads.push(QuadInstance::new(row.reset_rect_px, surface_color));
                }
            }
        }

        // Status bar background and 1px top border.
        if metrics.show_status_bar && metrics.status_h_px > 0.0 && metrics.screen_w_px > 0.0 {
            quads.push(QuadInstance::new(metrics.status_bar_rect_px, surface_color));
            quads.push(QuadInstance::new(
                [0.0, metrics.editor_bottom_y_px, metrics.screen_w_px, 1.0],
                border_color,
            ));
        }

        self.quad_pipeline.prepare(
            &self.device,
            &self.queue,
            metrics.screen_w_px,
            metrics.screen_h_px,
            &quads,
        );

        // Shape static 1-char whitespace & tab badge buffers.
        let ws_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.text_muted.to_glyphon());
        self.ws_space_buffer.set_size(
            Some(cell_w_logical.max(4.0) * 2.0),
            Some(line_height_logical),
        );
        self.ws_space_buffer
            .set_text("·", &ws_attrs, Shaping::Advanced, None);
        self.ws_space_buffer
            .shape_until_scroll(&mut self.font_system, false);
        self.ws_tab_buffer.set_size(
            Some(cell_w_logical.max(4.0) * 2.0),
            Some(line_height_logical),
        );
        self.ws_tab_buffer
            .set_text("→", &ws_attrs, Shaping::Advanced, None);
        self.ws_tab_buffer
            .shape_until_scroll(&mut self.font_system, false);
        self.tab_pin_buffer
            .set_size(Some(20.0), Some(LINE_HEIGHT_LOGICAL));
        self.tab_pin_buffer.set_text(
            "•",
            &Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.accent.to_glyphon()),
            Shaping::Advanced,
            None,
        );
        self.tab_pin_buffer
            .shape_until_scroll(&mut self.font_system, false);
        self.tab_close_buffer
            .set_size(Some(20.0), Some(LINE_HEIGHT_LOGICAL));
        self.tab_close_buffer
            .set_text("×", &ws_attrs, Shaping::Advanced, None);
        self.tab_close_buffer
            .shape_until_scroll(&mut self.font_system, false);

        // Shape tab text buffers per pane.
        let dirty_dot_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.accent.to_glyphon());
        for (pane_idx, tab_layout) in tab_layouts.iter().enumerate() {
            let pb = &mut self.pane_buffers[pane_idx];
            while pb.tab_buffers.len() < tab_layout.items.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                pb.tab_buffers.push(buf);
            }
            while pb.tab_icon_buffers.len() < tab_layout.items.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                pb.tab_icon_buffers.push(buf);
            }
            pb.tab_buffers.truncate(tab_layout.items.len().max(8));
            pb.tab_icon_buffers.truncate(tab_layout.items.len().max(8));

            let is_focused_pane =
                panes[pane_idx].is_active_pane && focus_target == FocusTarget::Editor;
            if let Some(ref badge) = split_badges[pane_idx] {
                let badge_color = if is_focused_pane {
                    resolved_theme.accent
                } else {
                    resolved_theme.text_muted
                };
                let badge_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .weight(if is_focused_pane {
                        Weight::BOLD
                    } else {
                        Weight::NORMAL
                    })
                    .color(badge_color.to_glyphon());
                let badge_logical_w = (badge.rect_px[2] / scale).max(1.0);
                pb.split_badge_buffer
                    .set_size(Some(badge_logical_w), Some(LINE_HEIGHT_LOGICAL));
                pb.split_badge_buffer
                    .set_text(&badge.label, &badge_attrs, Shaping::Advanced, None);
                pb.split_badge_buffer
                    .shape_until_scroll(&mut self.font_system, false);
            }
            for (idx, item) in tab_layout.items.iter().enumerate() {
                let tab_logical_w = (item.rect_px[2] / scale).max(1.0);
                let label_color = if item.is_active && is_focused_pane {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_muted
                };
                let mut label_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(label_color.to_glyphon());
                if item.is_preview {
                    label_attrs = label_attrs.style(Style::Italic);
                }
                let buf = &mut pb.tab_buffers[idx];
                buf.set_size(Some(tab_logical_w), Some(LINE_HEIGHT_LOGICAL));
                if item.is_dirty {
                    buf.set_rich_text(
                        [
                            (item.truncated_name.as_str(), label_attrs.clone()),
                            (" \u{2022}", dirty_dot_attrs.clone()),
                        ],
                        &label_attrs,
                        Shaping::Advanced,
                        None,
                    );
                } else {
                    buf.set_text(&item.truncated_name, &label_attrs, Shaping::Advanced, None);
                }
                buf.shape_until_scroll(&mut self.font_system, false);

                if let Some(icon) = item.icon {
                    let icon_color = icon_role_color(icon.color_role, resolved_theme);
                    let ibuf = &mut pb.tab_icon_buffers[idx];
                    let icon_logical_w = item
                        .icon_rect_px
                        .map_or(24.0, |ir| (ir[2] / scale).max(1.0));
                    ibuf.set_size(Some(icon_logical_w), Some(LINE_HEIGHT_LOGICAL));
                    ibuf.set_text(
                        icon.tag,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(icon_color.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                    ibuf.shape_until_scroll(&mut self.font_system, false);
                }
            }
        }

        struct OverlayTextEntry {
            buf_idx: usize,
            left: f32,
            top: f32,
            bounds: TextBounds,
            color: glyphon::Color,
        }
        let mut overlay_text_entries: Vec<OverlayTextEntry> = Vec::new();
        {
            let push_overlay_text = |font_system: &mut FontSystem,
                                     buffers: &mut Vec<Buffer>,
                                     entries: &mut Vec<OverlayTextEntry>,
                                     text: &str,
                                     left: f32,
                                     top: f32,
                                     logical_w: f32,
                                     bounds: TextBounds,
                                     color: ThemeColor,
                                     align: Option<Align>| {
                if text.is_empty() {
                    return;
                }
                let idx = entries.len();
                if buffers.len() <= idx {
                    let mut buf = Buffer::new(font_system, chrome_metrics);
                    buf.set_wrap(Wrap::None);
                    buffers.push(buf);
                }
                let buf = &mut buffers[idx];
                buf.set_size(Some(logical_w.max(1.0)), Some(LINE_HEIGHT_LOGICAL));
                buf.set_text(
                    text,
                    &Attrs::new()
                        .family(Family::Monospace)
                        .color(color.to_glyphon()),
                    Shaping::Advanced,
                    align,
                );
                buf.shape_until_scroll(font_system, false);
                entries.push(OverlayTextEntry {
                    buf_idx: idx,
                    left,
                    top,
                    bounds,
                    color: color.to_glyphon(),
                });
            };

            for (dp, dl) in &diff_layouts {
                let pane_bounds = TextBounds {
                    left: dl.pane_rect_px[0].round() as i32,
                    top: dl.pane_rect_px[1].round() as i32,
                    right: (dl.pane_rect_px[0] + dl.pane_rect_px[2]).round() as i32,
                    bottom: (dl.pane_rect_px[1] + dl.pane_rect_px[3]).round() as i32,
                };
                push_overlay_text(
                    &mut self.font_system,
                    &mut self.pane_overlay_buffers,
                    &mut overlay_text_entries,
                    &dl.title_text,
                    dl.title_origin_px[0],
                    dl.title_origin_px[1],
                    (dl.title_bounds_px[2] - dl.title_bounds_px[0]).max(1) as f32 / scale,
                    TextBounds {
                        left: dl.title_bounds_px[0],
                        top: dl.title_bounds_px[1],
                        right: dl.title_bounds_px[2],
                        bottom: dl.title_bounds_px[3],
                    },
                    resolved_theme.accent_soft,
                    None,
                );
                for (rect, origin, label) in [
                    (dl.prev_button_rect_px, dl.prev_button_origin_px, "Prev"),
                    (dl.next_button_rect_px, dl.next_button_origin_px, "Next"),
                    (dl.close_button_rect_px, dl.close_button_origin_px, "×"),
                ] {
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        label,
                        origin[0],
                        origin[1],
                        (rect[2] / scale).max(1.0),
                        pane_bounds,
                        resolved_theme.text_primary,
                        None,
                    );
                }
                push_overlay_text(
                    &mut self.font_system,
                    &mut self.pane_overlay_buffers,
                    &mut overlay_text_entries,
                    &dp.state.left_label,
                    dl.left_header_origin_px[0],
                    dl.left_header_origin_px[1],
                    (dl.left_header_bounds_px[2] - dl.left_header_bounds_px[0]).max(1) as f32
                        / scale,
                    TextBounds {
                        left: dl.left_header_bounds_px[0],
                        top: dl.left_header_bounds_px[1],
                        right: dl.left_header_bounds_px[2],
                        bottom: dl.left_header_bounds_px[3],
                    },
                    resolved_theme.text_secondary,
                    None,
                );
                push_overlay_text(
                    &mut self.font_system,
                    &mut self.pane_overlay_buffers,
                    &mut overlay_text_entries,
                    &dp.state.right_label,
                    dl.right_header_origin_px[0],
                    dl.right_header_origin_px[1],
                    (dl.right_header_bounds_px[2] - dl.right_header_bounds_px[0]).max(1) as f32
                        / scale,
                    TextBounds {
                        left: dl.right_header_bounds_px[0],
                        top: dl.right_header_bounds_px[1],
                        right: dl.right_header_bounds_px[2],
                        bottom: dl.right_header_bounds_px[3],
                    },
                    resolved_theme.text_secondary,
                    None,
                );

                let left_bounds = TextBounds {
                    left: dl.left_bounds_px[0],
                    top: dl.left_bounds_px[1],
                    right: dl.left_bounds_px[2],
                    bottom: dl.left_bounds_px[3],
                };
                let right_bounds = TextBounds {
                    left: dl.right_bounds_px[0],
                    top: dl.right_bounds_px[1],
                    right: dl.right_bounds_px[2],
                    bottom: dl.right_bounds_px[3],
                };
                let left_code_bounds = TextBounds {
                    left: (dl.left_bounds_px[0]
                        + dl.rows
                            .first()
                            .map_or(0, |r| r.left_gutter_rect_px[2].round() as i32))
                    .min(dl.left_bounds_px[2]),
                    ..left_bounds
                };
                let right_code_bounds = TextBounds {
                    left: (dl.right_bounds_px[0]
                        + dl.rows
                            .first()
                            .map_or(0, |r| r.right_gutter_rect_px[2].round() as i32))
                    .min(dl.right_bounds_px[2]),
                    ..right_bounds
                };
                for row in &dl.rows {
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        &row.left_line_text,
                        row.left_line_origin_px[0],
                        row.left_line_origin_px[1],
                        60.0,
                        left_bounds,
                        resolved_theme.text_muted,
                        None,
                    );
                    let lcolor = match row.left_kind {
                        SideBySideCellKind::Removed => resolved_theme.diff_deleted,
                        SideBySideCellKind::Modified => resolved_theme.diff_modified,
                        _ => resolved_theme.text_primary,
                    };
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        &row.left_text,
                        row.left_text_origin_px[0],
                        row.left_text_origin_px[1],
                        ((dl.left_bounds_px[2] - dl.left_bounds_px[0]).max(1) as f32 / scale)
                            .max(200.0),
                        left_code_bounds,
                        lcolor,
                        None,
                    );
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        &row.right_line_text,
                        row.right_line_origin_px[0],
                        row.right_line_origin_px[1],
                        60.0,
                        right_bounds,
                        resolved_theme.text_muted,
                        None,
                    );
                    let rcolor = match row.right_kind {
                        SideBySideCellKind::Added => resolved_theme.diff_added,
                        SideBySideCellKind::Modified => resolved_theme.diff_modified,
                        _ => resolved_theme.text_primary,
                    };
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        &row.right_text,
                        row.right_text_origin_px[0],
                        row.right_text_origin_px[1],
                        ((dl.right_bounds_px[2] - dl.right_bounds_px[0]).max(1) as f32 / scale)
                            .max(200.0),
                        right_code_bounds,
                        rcolor,
                        None,
                    );
                }
            }

            for (sp, sl) in &settings_layouts {
                let pane_bounds = TextBounds {
                    left: sl.pane_rect_px[0].round() as i32,
                    top: sl.pane_rect_px[1].round() as i32,
                    right: (sl.pane_rect_px[0] + sl.pane_rect_px[2]).round() as i32,
                    bottom: (sl.pane_rect_px[1] + sl.pane_rect_px[3]).round() as i32,
                };
                push_overlay_text(
                    &mut self.font_system,
                    &mut self.pane_overlay_buffers,
                    &mut overlay_text_entries,
                    "Settings",
                    sl.title_origin_px[0],
                    sl.title_origin_px[1],
                    160.0,
                    pane_bounds,
                    resolved_theme.accent_soft,
                    None,
                );
                let global_selected =
                    sp.state.scope() == lumen_ui::settings_panel::SettingsScope::Global;
                let ws_selected =
                    sp.state.scope() == lumen_ui::settings_panel::SettingsScope::Workspace;
                let btn_v_pad =
                    ((sl.save_button_rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
                for (rect, label, color) in [
                    (
                        sl.scope_global_rect_px,
                        "Global",
                        if global_selected {
                            resolved_theme.canvas_bg
                        } else {
                            resolved_theme.text_primary
                        },
                    ),
                    (
                        sl.scope_workspace_rect_px,
                        "Workspace",
                        if ws_selected {
                            resolved_theme.canvas_bg
                        } else {
                            resolved_theme.text_primary
                        },
                    ),
                    (
                        sl.reset_visible_rect_px,
                        "Reset",
                        resolved_theme.text_primary,
                    ),
                    (
                        sl.save_button_rect_px,
                        "Save",
                        if sp.state.is_dirty() {
                            resolved_theme.canvas_bg
                        } else {
                            resolved_theme.text_primary
                        },
                    ),
                ] {
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        label,
                        rect[0],
                        rect[1] + btn_v_pad,
                        (rect[2] / scale).max(1.0),
                        pane_bounds,
                        color,
                        Some(Align::Center),
                    );
                }

                let (search_str, search_color) = if sp.state.search_query().is_empty() {
                    ("Search settings...", resolved_theme.text_muted)
                } else {
                    (sp.state.search_query(), resolved_theme.text_primary)
                };
                push_overlay_text(
                    &mut self.font_system,
                    &mut self.pane_overlay_buffers,
                    &mut overlay_text_entries,
                    search_str,
                    sl.search_text_origin_px[0],
                    sl.search_text_origin_px[1],
                    (sl.search_rect_px[2] / scale).max(1.0),
                    pane_bounds,
                    search_color,
                    None,
                );

                for cat in &sl.category_items {
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        cat.label,
                        cat.text_origin_px[0],
                        cat.text_origin_px[1],
                        (cat.rect_px[2] / scale).max(1.0),
                        pane_bounds,
                        if cat.is_selected {
                            resolved_theme.accent_soft
                        } else {
                            resolved_theme.text_secondary
                        },
                        None,
                    );
                }

                let list_bounds = TextBounds {
                    left: sl.list_bounds_px[0],
                    top: sl.list_bounds_px[1],
                    right: sl.list_bounds_px[2],
                    bottom: sl.list_bounds_px[3],
                };
                for row in &sl.rows {
                    let row_bounds = TextBounds {
                        left: row.bounds_px[0].max(list_bounds.left),
                        top: row.bounds_px[1].max(list_bounds.top),
                        right: row.bounds_px[2].min(list_bounds.right),
                        bottom: row.bounds_px[3].min(list_bounds.bottom),
                    };
                    let label_w =
                        ((row.control_rect_px[0] - row.label_origin_px[0] - 8.0) / scale).max(20.0);
                    let label_text = if row.is_locked {
                        format!("{} [locked]", row.label)
                    } else if row.is_modified {
                        format!("{} *", row.label)
                    } else {
                        row.label.to_string()
                    };
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        &label_text,
                        row.label_origin_px[0],
                        row.label_origin_px[1],
                        label_w,
                        row_bounds,
                        if row.is_selected {
                            resolved_theme.accent_soft
                        } else {
                            resolved_theme.text_primary
                        },
                        None,
                    );
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        row.description,
                        row.description_origin_px[0],
                        row.description_origin_px[1],
                        label_w,
                        row_bounds,
                        resolved_theme.text_muted,
                        None,
                    );
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        &row.value_display,
                        row.control_text_origin_px[0],
                        row.control_text_origin_px[1],
                        (row.control_rect_px[2] / scale).max(20.0),
                        row_bounds,
                        if row.is_editing {
                            resolved_theme.canvas_bg
                        } else {
                            resolved_theme.text_primary
                        },
                        None,
                    );
                    if let Some(dec) = row.decrement_rect_px {
                        push_overlay_text(
                            &mut self.font_system,
                            &mut self.pane_overlay_buffers,
                            &mut overlay_text_entries,
                            "-",
                            dec[0],
                            dec[1] + ((dec[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                            (dec[2] / scale).max(1.0),
                            row_bounds,
                            resolved_theme.text_primary,
                            Some(Align::Center),
                        );
                    }
                    if let Some(inc) = row.increment_rect_px {
                        push_overlay_text(
                            &mut self.font_system,
                            &mut self.pane_overlay_buffers,
                            &mut overlay_text_entries,
                            "+",
                            inc[0],
                            inc[1] + ((inc[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                            (inc[2] / scale).max(1.0),
                            row_bounds,
                            resolved_theme.text_primary,
                            Some(Align::Center),
                        );
                    }
                    push_overlay_text(
                        &mut self.font_system,
                        &mut self.pane_overlay_buffers,
                        &mut overlay_text_entries,
                        "Reset",
                        row.reset_rect_px[0],
                        row.reset_rect_px[1]
                            + ((row.reset_rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                        (row.reset_rect_px[2] / scale).max(1.0),
                        row_bounds,
                        resolved_theme.text_muted,
                        Some(Align::Center),
                    );
                }

                let status_str = sp
                    .state
                    .error_message()
                    .or_else(|| sp.state.status_message())
                    .unwrap_or("Ctrl+S / Save writes settings");
                let status_color = if sp.state.error_message().is_some() {
                    resolved_theme.diag_error
                } else {
                    resolved_theme.text_muted
                };
                push_overlay_text(
                    &mut self.font_system,
                    &mut self.pane_overlay_buffers,
                    &mut overlay_text_entries,
                    status_str,
                    sl.status_origin_px[0],
                    sl.status_origin_px[1],
                    (sl.pane_rect_px[2] / scale).max(40.0),
                    pane_bounds,
                    status_color,
                    None,
                );
            }
            self.pane_overlay_buffers
                .truncate(overlay_text_entries.len().max(32));
        }

        while self.conflict_lens_buffers.len() < conflict_lens_pills.len() {
            let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
            buf.set_wrap(Wrap::None);
            self.conflict_lens_buffers.push(buf);
        }
        self.conflict_lens_buffers
            .truncate(conflict_lens_pills.len().max(12));
        for (idx, pill) in conflict_lens_pills.iter().enumerate() {
            let buf = &mut self.conflict_lens_buffers[idx];
            buf.set_size(
                Some((pill.rect_px[2] / scale).max(1.0)),
                Some(LINE_HEIGHT_LOGICAL),
            );
            buf.set_text(
                pill.label,
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(pill.color.to_glyphon()),
                Shaping::Advanced,
                Some(Align::Center),
            );
            buf.shape_until_scroll(&mut self.font_system, false);
        }

        let total_tab_items: usize = tab_layouts.iter().map(|t| t.items.len()).sum();
        let sidebar_row_count = sidebar_layout
            .as_ref()
            .map_or(0, |sb| sb.rows.len() * 3 + 2)
            .max(scm_layout.as_ref().map_or(0, |s| s.rows.len() * 4 + 8))
            .max(
                project_search_layout
                    .as_ref()
                    .map_or(0, |ps| ps.rows.len().max(ps.preview_rows.len()) + 8),
            )
            .max(outline_layout.as_ref().map_or(0, |ol| ol.rows.len() + 2))
            .max(
                projects_layout
                    .as_ref()
                    .map_or(0, |pl| pl.rows.len() * 2 + 2),
            );
        let mut text_areas = Vec::with_capacity(
            16 + pane_count * 6
                + total_tab_items * 3
                + sidebar_row_count
                + active_terminal_panes.iter().map(|(_, r)| *r).sum::<usize>()
                + 1,
        );

        if let Some(ref sw) = switcher_layout {
            for idx in 0..5 {
                let color = if sidebar_mode == sw.tab_modes[idx] {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_muted
                };
                text_areas.push(TextArea {
                    buffer: &self.sidebar_switcher_buffers[idx],
                    left: sw.tab_text_origins_px[idx][0],
                    top: sw.tab_text_origins_px[idx][1],
                    scale,
                    bounds: TextBounds {
                        left: sw.tab_bounds_px[idx][0],
                        top: sw.tab_bounds_px[idx][1],
                        right: sw.tab_bounds_px[idx][2],
                        bottom: sw.tab_bounds_px[idx][3],
                    },
                    default_color: color.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        }

        if let Some(ref sb) = sidebar_layout {
            if let Some(ref filter) = sb.filter_bar {
                text_areas.push(TextArea {
                    buffer: &self.sidebar_filter_buffer,
                    left: filter.text_origin_px[0],
                    top: filter.text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: filter.bounds_px[0],
                        top: filter.bounds_px[1],
                        right: filter.bounds_px[2],
                        bottom: filter.bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
            let sb_bounds = TextBounds {
                left: sb.bounds_px[0],
                top: sb.bounds_px[1],
                right: sb.bounds_px[2],
                bottom: sb.bounds_px[3],
            };
            for (idx, row) in sb.rows.iter().enumerate() {
                if let (Some(origin), Some(irect)) = (row.icon_text_origin_px, row.icon_rect_px) {
                    let icon_color = if row.is_dimmed {
                        resolved_theme.text_muted
                    } else {
                        icon_role_color(row.icon.color_role, resolved_theme)
                    };
                    text_areas.push(TextArea {
                        buffer: &self.sidebar_icon_buffers[idx],
                        left: origin[0],
                        top: origin[1],
                        scale,
                        bounds: TextBounds {
                            left: irect[0].round() as i32,
                            top: irect[1].round() as i32,
                            right: (irect[0] + irect[2]).round() as i32,
                            bottom: (irect[1] + irect[3]).round() as i32,
                        },
                        default_color: icon_color.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
                let mut default_color = match row.base.role {
                    SidebarRowRole::Directory => resolved_theme.text_secondary,
                    SidebarRowRole::ActiveFile => resolved_theme.accent_soft,
                    SidebarRowRole::File => resolved_theme.text_primary,
                };
                if row.is_dimmed && row.base.role != SidebarRowRole::ActiveFile {
                    default_color = resolved_theme.text_muted;
                } else if let Some(badge) = row.git_badge
                    && row.base.role != SidebarRowRole::ActiveFile
                {
                    default_color = git_status_color(badge.kind, resolved_theme);
                }
                text_areas.push(TextArea {
                    buffer: &self.sidebar_row_buffers[idx],
                    left: row.base.text_origin_px[0],
                    top: row.base.text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: row.text_bounds_px[0].max(sb_bounds.left),
                        top: row.text_bounds_px[1].max(sb_bounds.top),
                        right: row.text_bounds_px[2].min(sb_bounds.right),
                        bottom: row.text_bounds_px[3].min(sb_bounds.bottom),
                    },
                    default_color: default_color.to_glyphon(),
                    custom_glyphs: &[],
                });
                if let (Some(badge), Some(borigin)) = (row.git_badge, row.git_badge_origin_px) {
                    text_areas.push(TextArea {
                        buffer: &self.sidebar_badge_buffers[idx],
                        left: borigin[0],
                        top: borigin[1],
                        scale,
                        bounds: sb_bounds,
                        default_color: git_status_color(badge.kind, resolved_theme).to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
        } else if let Some(ref scm) = scm_layout {
            let panel_bounds = TextBounds {
                left: scm.panel_rect_px[0].round() as i32,
                top: scm.panel_rect_px[1].round() as i32,
                right: (scm.panel_rect_px[0] + scm.panel_rect_px[2]).round() as i32,
                bottom: (scm.panel_rect_px[1] + scm.panel_rect_px[3]).round() as i32,
            };
            text_areas.push(TextArea {
                buffer: &self.scm_branch_buffer,
                left: scm.branch_text_origin_px[0],
                top: scm.branch_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: scm.branch_bounds_px[0],
                    top: scm.branch_bounds_px[1],
                    right: scm.branch_bounds_px[2],
                    bottom: scm.branch_bounds_px[3],
                },
                default_color: resolved_theme.accent_soft.to_glyphon(),
                custom_glyphs: &[],
            });
            for (buf, origin) in [
                (&self.scm_pull_buffer, scm.pull_text_origin_px),
                (&self.scm_push_buffer, scm.push_text_origin_px),
                (&self.scm_refresh_buffer, scm.refresh_text_origin_px),
            ] {
                text_areas.push(TextArea {
                    buffer: buf,
                    left: origin[0],
                    top: origin[1],
                    scale,
                    bounds: panel_bounds,
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
            text_areas.push(TextArea {
                buffer: &self.scm_commit_input_buffer,
                left: scm.commit_input_text_origin_px[0],
                top: scm.commit_input_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: scm.commit_input_bounds_px[0],
                    top: scm.commit_input_bounds_px[1],
                    right: scm.commit_input_bounds_px[2],
                    bottom: scm.commit_input_bounds_px[3],
                },
                default_color: if scm.commit_input_is_placeholder {
                    resolved_theme.text_muted
                } else {
                    resolved_theme.text_primary
                }
                .to_glyphon(),
                custom_glyphs: &[],
            });
            text_areas.push(TextArea {
                buffer: &self.scm_commit_btn_buffer,
                left: scm.commit_button_text_origin_px[0],
                top: scm.commit_button_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: scm.commit_button_bounds_px[0],
                    top: scm.commit_button_bounds_px[1],
                    right: scm.commit_button_bounds_px[2],
                    bottom: scm.commit_button_bounds_px[3],
                },
                default_color: if scm.commit_button_enabled {
                    resolved_theme.canvas_bg
                } else {
                    resolved_theme.text_muted
                }
                .to_glyphon(),
                custom_glyphs: &[],
            });
            let list_bounds = TextBounds {
                left: scm.list_bounds_px[0],
                top: scm.list_bounds_px[1],
                right: scm.list_bounds_px[2],
                bottom: scm.list_bounds_px[3],
            };
            if scm.empty_message.is_some() {
                text_areas.push(TextArea {
                    buffer: &self.scm_empty_buffer,
                    left: scm.empty_message_origin_px[0],
                    top: scm.empty_message_origin_px[1],
                    scale,
                    bounds: list_bounds,
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
            for (idx, row) in scm.rows.iter().enumerate() {
                text_areas.push(TextArea {
                    buffer: &self.sidebar_row_buffers[idx],
                    left: row.label_origin_px[0],
                    top: row.label_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: row.label_bounds_px[0],
                        top: row.label_bounds_px[1],
                        right: row.label_bounds_px[2],
                        bottom: row.label_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                if !row.badge_text.is_empty() {
                    text_areas.push(TextArea {
                        buffer: &self.scm_badge_buffers[idx],
                        left: row.badge_origin_px[0],
                        top: row.badge_origin_px[1],
                        scale,
                        bounds: list_bounds,
                        default_color: row
                            .badge_kind
                            .map_or(resolved_theme.text_muted, |k| {
                                git_status_color(k, resolved_theme)
                            })
                            .to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
                if row.primary_action_rect_px.is_some() {
                    text_areas.push(TextArea {
                        buffer: &self.scm_action_buffers[idx * 2],
                        left: row.primary_action_origin_px[0],
                        top: row.primary_action_origin_px[1],
                        scale,
                        bounds: list_bounds,
                        default_color: resolved_theme.accent_soft.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
                if row.discard_action_rect_px.is_some() {
                    text_areas.push(TextArea {
                        buffer: &self.scm_action_buffers[idx * 2 + 1],
                        left: row.discard_action_origin_px[0],
                        top: row.discard_action_origin_px[1],
                        scale,
                        bounds: list_bounds,
                        default_color: resolved_theme.diff_deleted.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
        } else if let Some(ref pl) = projects_layout {
            text_areas.push(TextArea {
                buffer: &self.projects_save_btn_buffer,
                left: pl.save_button_text_origin_px[0],
                top: pl.save_button_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: pl.save_button_bounds_px[0],
                    top: pl.save_button_bounds_px[1],
                    right: pl.save_button_bounds_px[2],
                    bottom: pl.save_button_bounds_px[3],
                },
                default_color: resolved_theme.accent_soft.to_glyphon(),
                custom_glyphs: &[],
            });
            text_areas.push(TextArea {
                buffer: &self.projects_status_buffer,
                left: pl.status_origin_px[0],
                top: pl.status_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: pl.status_bounds_px[0],
                    top: pl.status_bounds_px[1],
                    right: pl.status_bounds_px[2],
                    bottom: pl.status_bounds_px[3],
                },
                default_color: resolved_theme.text_muted.to_glyphon(),
                custom_glyphs: &[],
            });
            let list_bounds = TextBounds {
                left: pl.list_bounds_px[0],
                top: pl.list_bounds_px[1],
                right: pl.list_bounds_px[2],
                bottom: pl.list_bounds_px[3],
            };
            for (idx, row) in pl.rows.iter().enumerate() {
                let default_color = if !row.exists {
                    resolved_theme.text_muted
                } else if row.is_active {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_primary
                };
                let row_text_bounds = TextBounds {
                    left: row.text_bounds_px[0],
                    top: row.text_bounds_px[1],
                    right: row.text_bounds_px[2],
                    bottom: row.text_bounds_px[3],
                };
                text_areas.push(TextArea {
                    buffer: &self.sidebar_row_buffers[idx],
                    left: row.text_origin_px[0],
                    top: row.text_origin_px[1],
                    scale,
                    bounds: row_text_bounds,
                    default_color: default_color.to_glyphon(),
                    custom_glyphs: &[],
                });
                text_areas.push(TextArea {
                    buffer: &self.projects_delete_buffer,
                    left: row.delete_text_origin_px[0],
                    top: row.delete_text_origin_px[1],
                    scale,
                    bounds: list_bounds,
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        } else if let Some(ref ps) = project_search_layout {
            if sidebar_mode == SidebarMode::Search {
                text_areas.push(TextArea {
                    buffer: &self.project_search_input_buffer,
                    left: ps.input_text_origin_px[0],
                    top: ps.input_text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: ps.input_bounds_px[0],
                        top: ps.input_bounds_px[1],
                        right: ps.input_bounds_px[2],
                        bottom: ps.input_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                text_areas.push(TextArea {
                    buffer: &self.project_search_case_buffer,
                    left: ps.case_toggle_text_origin_px[0],
                    top: ps.case_toggle_text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: ps.case_toggle_bounds_px[0],
                        top: ps.case_toggle_bounds_px[1],
                        right: ps.case_toggle_bounds_px[2],
                        bottom: ps.case_toggle_bounds_px[3],
                    },
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
                text_areas.push(TextArea {
                    buffer: &self.project_search_regex_buffer,
                    left: ps.regex_toggle_text_origin_px[0],
                    top: ps.regex_toggle_text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: ps.regex_toggle_bounds_px[0],
                        top: ps.regex_toggle_bounds_px[1],
                        right: ps.regex_toggle_bounds_px[2],
                        bottom: ps.regex_toggle_bounds_px[3],
                    },
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
                text_areas.push(TextArea {
                    buffer: &self.project_search_word_buffer,
                    left: ps.whole_word_toggle_text_origin_px[0],
                    top: ps.whole_word_toggle_text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: ps.whole_word_toggle_bounds_px[0],
                        top: ps.whole_word_toggle_bounds_px[1],
                        right: ps.whole_word_toggle_bounds_px[2],
                        bottom: ps.whole_word_toggle_bounds_px[3],
                    },
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
                text_areas.push(TextArea {
                    buffer: &self.project_search_rep_mode_buffer,
                    left: ps.replace_mode_toggle_rect_px[0] + (3.0 * scale).round(),
                    top: ps.regex_toggle_text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: ps.replace_mode_toggle_bounds_px[0],
                        top: ps.replace_mode_toggle_bounds_px[1],
                        right: ps.replace_mode_toggle_bounds_px[2],
                        bottom: ps.replace_mode_toggle_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                if ps.replace_mode {
                    if let (Some(origin), Some(bounds)) =
                        (ps.replace_input_text_origin_px, ps.replace_input_bounds_px)
                    {
                        text_areas.push(TextArea {
                            buffer: &self.project_search_replace_input_buffer,
                            left: origin[0],
                            top: origin[1],
                            scale,
                            bounds: TextBounds {
                                left: bounds[0],
                                top: bounds[1],
                                right: bounds[2],
                                bottom: bounds[3],
                            },
                            default_color: resolved_theme.text_primary.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                    if let (Some(origin), Some(bounds)) = (
                        ps.replace_all_btn_text_origin_px,
                        ps.replace_all_btn_bounds_px,
                    ) {
                        text_areas.push(TextArea {
                            buffer: &self.project_search_replace_all_buffer,
                            left: origin[0],
                            top: origin[1],
                            scale,
                            bounds: TextBounds {
                                left: bounds[0],
                                top: bounds[1],
                                right: bounds[2],
                                bottom: bounds[3],
                            },
                            default_color: resolved_theme.accent_soft.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                }
            }
            text_areas.push(TextArea {
                buffer: &self.project_search_status_buffer,
                left: ps.status_text_origin_px[0],
                top: ps.status_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: ps.status_bounds_px[0],
                    top: ps.status_bounds_px[1],
                    right: ps.status_bounds_px[2],
                    bottom: ps.status_bounds_px[3],
                },
                default_color: resolved_theme.text_muted.to_glyphon(),
                custom_glyphs: &[],
            });
            if ps.replace_mode && !ps.preview_rows.is_empty() {
                for (vis_idx, prow) in ps.preview_rows.iter().enumerate() {
                    text_areas.push(TextArea {
                        buffer: &self.sidebar_row_buffers[vis_idx],
                        left: prow.text_origin_px[0],
                        top: prow.text_origin_px[1],
                        scale,
                        bounds: TextBounds {
                            left: prow.bounds_px[0],
                            top: prow.bounds_px[1],
                            right: prow.bounds_px[2],
                            bottom: prow.bounds_px[3],
                        },
                        default_color: resolved_theme.text_primary.to_glyphon(),
                        custom_glyphs: &[],
                    });
                    if let Some(btn) = prow.replace_btn_rect_px {
                        text_areas.push(TextArea {
                            buffer: &self.project_search_file_replace_buffer,
                            left: btn[0] + (3.0 * scale).round(),
                            top: prow.text_origin_px[1],
                            scale,
                            bounds: TextBounds {
                                left: btn[0].round() as i32,
                                top: btn[1].round() as i32,
                                right: (btn[0] + btn[2]).round() as i32,
                                bottom: (btn[1] + btn[3]).round() as i32,
                            },
                            default_color: resolved_theme.accent_soft.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                }
            } else {
                for (vis_idx, row_view) in ps.rows.iter().enumerate() {
                    text_areas.push(TextArea {
                        buffer: &self.sidebar_row_buffers[vis_idx],
                        left: row_view.text_origin_px[0],
                        top: row_view.text_origin_px[1],
                        scale,
                        bounds: TextBounds {
                            left: row_view.bounds_px[0],
                            top: row_view.bounds_px[1],
                            right: row_view.bounds_px[2],
                            bottom: row_view.bounds_px[3],
                        },
                        default_color: resolved_theme.text_primary.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
        } else if let Some(ref ol) = outline_layout {
            text_areas.push(TextArea {
                buffer: &self.outline_filter_buffer,
                left: ol.filter_text_origin_px[0],
                top: ol.filter_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: ol.filter_bounds_px[0],
                    top: ol.filter_bounds_px[1],
                    right: ol.filter_bounds_px[2],
                    bottom: ol.filter_bounds_px[3],
                },
                default_color: resolved_theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });
            for (idx, row) in ol.rows.iter().enumerate() {
                text_areas.push(TextArea {
                    buffer: &self.sidebar_row_buffers[idx],
                    left: row.text_origin_px[0],
                    top: row.text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: row.bounds_px[0],
                        top: row.bounds_px[1],
                        right: row.bounds_px[2],
                        bottom: row.bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        }

        for pane_idx in 0..pane_count {
            let Some(ref synced) = synced_panes[pane_idx] else {
                continue;
            };
            let raw_pane_rect = &pane_rects[pane_idx];
            let pane_rect = &synced.effective_pane_rect;
            let pb = &self.pane_buffers[pane_idx];
            let is_focused_pane =
                panes[pane_idx].is_active_pane && focus_target == FocusTarget::Editor;

            let has_hscrollbar = EditorHScrollbarLayout::compute(
                pane_rect.editor,
                panes[pane_idx].scroll_x,
                panes[pane_idx].max_scroll_x_logical,
                scale,
            )
            .is_some();
            let [
                canvas_left_b,
                pane_bounds_top,
                canvas_right_b,
                pane_bounds_bottom,
            ] = editor_view::editor_text_clip_bounds_px(pane_rect.editor, has_hscrollbar, scale);

            if metrics.show_line_numbers && pane_rect.gutter_w_px > 0.0 {
                let gutter_left_px = pane_rect.gutter[0] + GUTTER_PAD_X_LOGICAL * scale;
                let gutter_b_left = pane_rect.gutter[0].round() as i32;
                let gutter_b_right =
                    ((pane_rect.gutter[0] + pane_rect.gutter[2]).round() as i32).max(gutter_b_left);
                text_areas.push(TextArea {
                    buffer: &pb.gutter_buffer,
                    left: gutter_left_px,
                    top: synced.text_top_px,
                    scale,
                    bounds: TextBounds {
                        left: gutter_b_left,
                        top: pane_bounds_top,
                        right: gutter_b_right,
                        bottom: pane_bounds_bottom,
                    },
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
                for (i, ind) in synced.fold_indicators.iter().enumerate() {
                    if let Some(buf) = pb.fold_gutter_buffers.get(i) {
                        text_areas.push(TextArea {
                            buffer: buf,
                            left: ind.text_origin_px[0],
                            top: ind.text_origin_px[1],
                            scale,
                            bounds: TextBounds {
                                left: gutter_b_left,
                                top: pane_bounds_top,
                                right: gutter_b_right,
                                bottom: pane_bounds_bottom,
                            },
                            default_color: resolved_theme.text_muted.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                }
            }

            let editor_bounds = TextBounds {
                left: canvas_left_b,
                top: pane_bounds_top,
                right: canvas_right_b,
                bottom: pane_bounds_bottom,
            };

            let scroll_x_px = panes[pane_idx].scroll_x.max(0.0) * scale;
            text_areas.push(TextArea {
                buffer: &pb.editor_buffer,
                left: pane_rect.text_origin_x_px - scroll_x_px,
                top: synced.text_top_px,
                scale,
                bounds: editor_bounds,
                default_color: resolved_theme.text_primary.to_glyphon(),
                custom_glyphs: &[],
            });

            for ws in &synced.whitespace_glyphs {
                let ws_buf = match ws.kind {
                    lumen_ui::editing_overlay::WhitespaceGlyphKind::Space => &self.ws_space_buffer,
                    lumen_ui::editing_overlay::WhitespaceGlyphKind::Tab => &self.ws_tab_buffer,
                };
                text_areas.push(TextArea {
                    buffer: ws_buf,
                    left: ws.origin_px[0],
                    top: ws.origin_px[1],
                    scale,
                    bounds: editor_bounds,
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            for (i, pill) in synced.fold_pills.iter().enumerate() {
                if let Some(buf) = pb.fold_pill_buffers.get(i) {
                    text_areas.push(TextArea {
                        buffer: buf,
                        left: pill.text_origin_px[0],
                        top: pill.text_origin_px[1],
                        scale,
                        bounds: editor_bounds,
                        default_color: resolved_theme.inlay_hint_fg.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }

            if synced.show_virtual_text {
                text_areas.push(TextArea {
                    buffer: &pb.virtual_text_buffer,
                    left: synced.virtual_text_left_px - scroll_x_px,
                    top: synced.virtual_text_top_px,
                    scale,
                    bounds: editor_bounds,
                    default_color: synced.virtual_text_color.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            if let Some(ref bc) = synced.breadcrumbs_layout {
                let bc_pad = (8.0 * scale).round();
                let bc_top = bc.bar_rect_px[1]
                    + ((bc.bar_rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
                text_areas.push(TextArea {
                    buffer: &pb.breadcrumbs_buffer,
                    left: bc.bar_rect_px[0] + bc_pad,
                    top: bc_top,
                    scale,
                    bounds: TextBounds {
                        left: bc.bar_rect_px[0].round() as i32,
                        top: bc.bar_rect_px[1].round() as i32,
                        right: (bc.bar_rect_px[0] + bc.bar_rect_px[2]).round() as i32,
                        bottom: (bc.bar_rect_px[1] + bc.bar_rect_px[3]).round() as i32,
                    },
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            if let Some(ref st) = synced.sticky_layout {
                text_areas.push(TextArea {
                    buffer: &pb.sticky_scroll_buffer,
                    left: raw_pane_rect.text_origin_x_px,
                    top: st.panel_rect_px[1],
                    scale,
                    bounds: TextBounds {
                        left: st.panel_rect_px[0].round() as i32,
                        top: st.panel_rect_px[1].round() as i32,
                        right: (st.panel_rect_px[0] + st.panel_rect_px[2]).round() as i32,
                        bottom: (st.panel_rect_px[1] + st.panel_rect_px[3]).round() as i32,
                    },
                    default_color: resolved_theme.text_secondary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            if let Some(ref badge) = split_badges[pane_idx] {
                let badge_color = if is_focused_pane {
                    resolved_theme.accent
                } else {
                    resolved_theme.text_muted
                };
                text_areas.push(TextArea {
                    buffer: &pb.split_badge_buffer,
                    left: badge.text_origin_px[0],
                    top: badge.text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: badge.bounds_px[0],
                        top: badge.bounds_px[1],
                        right: badge.bounds_px[2],
                        bottom: badge.bounds_px[3],
                    },
                    default_color: badge_color.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            let tab_layout = &tab_layouts[pane_idx];
            for (idx, item) in tab_layout.items.iter().enumerate() {
                let label_color = if item.is_active && is_focused_pane {
                    resolved_theme.accent_soft
                } else {
                    resolved_theme.text_muted
                };
                if let Some(pr) = item.pin_rect_px {
                    text_areas.push(TextArea {
                        buffer: &self.tab_pin_buffer,
                        left: pr[0] + (2.0 * scale).round(),
                        top: item.text_origin_px[1],
                        scale,
                        bounds: TextBounds {
                            left: pr[0].round() as i32,
                            top: pr[1].round() as i32,
                            right: (pr[0] + pr[2]).round() as i32,
                            bottom: (pr[1] + pr[3]).round() as i32,
                        },
                        default_color: resolved_theme.accent.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
                if let (Some(icon), Some(ir)) = (item.icon, item.icon_rect_px) {
                    let icon_color = icon_role_color(icon.color_role, resolved_theme);
                    text_areas.push(TextArea {
                        buffer: &pb.tab_icon_buffers[idx],
                        left: ir[0],
                        top: item.text_origin_px[1],
                        scale,
                        bounds: TextBounds {
                            left: ir[0].round() as i32,
                            top: ir[1].round() as i32,
                            right: (ir[0] + ir[2]).round() as i32,
                            bottom: (ir[1] + ir[3]).round() as i32,
                        },
                        default_color: icon_color.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
                text_areas.push(TextArea {
                    buffer: &pb.tab_buffers[idx],
                    left: item.text_origin_px[0],
                    top: item.text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: item.bounds_px[0],
                        top: item.bounds_px[1],
                        right: item.bounds_px[2],
                        bottom: item.bounds_px[3],
                    },
                    default_color: label_color.to_glyphon(),
                    custom_glyphs: &[],
                });
                if let Some(cr) = item.close_rect_px {
                    text_areas.push(TextArea {
                        buffer: &self.tab_close_buffer,
                        left: cr[0] + (3.0 * scale).round(),
                        top: item.text_origin_px[1],
                        scale,
                        bounds: TextBounds {
                            left: cr[0].round() as i32,
                            top: cr[1].round() as i32,
                            right: (cr[0] + cr[2]).round() as i32,
                            bottom: (cr[1] + cr[3]).round() as i32,
                        },
                        default_color: resolved_theme.text_muted.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
        }

        for (idx, cl) in active_choosers.iter().enumerate() {
            let cb = &self.chooser_buffers[idx];
            let bounds = TextBounds {
                left: cl.card_rect_px[0].round() as i32,
                top: cl.card_rect_px[1].round() as i32,
                right: (cl.card_rect_px[0] + cl.card_rect_px[2]).round() as i32,
                bottom: (cl.card_rect_px[1] + cl.card_rect_px[3]).round() as i32,
            };
            if cl.title_rect_px[2] > 0.0 && cl.title_rect_px[3] > 0.0 {
                text_areas.push(TextArea {
                    buffer: &cb.title_buffer,
                    left: cl.title_rect_px[0],
                    top: cl.title_rect_px[1],
                    scale,
                    bounds,
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
            for (opt_idx, opt_buf) in [&cb.opt0_buffer, &cb.opt1_buffer].iter().enumerate() {
                let r = cl.options[opt_idx];
                if r[2] > 0.0 && r[3] > 0.0 {
                    let top = r[1] + ((r[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
                    text_areas.push(TextArea {
                        buffer: opt_buf,
                        left: r[0] + 10.0 * scale,
                        top,
                        scale,
                        bounds,
                        default_color: resolved_theme.text_primary.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
            if cl.hint_rect_px[2] > 0.0 && cl.hint_rect_px[3] > 0.0 {
                text_areas.push(TextArea {
                    buffer: &cb.hint_buffer,
                    left: cl.hint_rect_px[0],
                    top: cl.hint_rect_px[1],
                    scale,
                    bounds,
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
        }

        for (pane_idx, &(has_header, pane_rows)) in active_terminal_panes.iter().enumerate() {
            let term = &terminals[pane_idx];
            if has_header {
                let hdr = term.header_rect_px;
                let hdr_left_px = hdr[0] + 10.0 * scale;
                let hdr_top_px = hdr[1] + ((hdr[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
                let hdr_b_left = hdr[0].round() as i32;
                let hdr_b_top = hdr[1].round() as i32;
                let hdr_b_right = ((hdr[0] + hdr[2]).round() as i32).max(hdr_b_left);
                let hdr_b_bottom = ((hdr[1] + hdr[3]).round() as i32).max(hdr_b_top);
                text_areas.push(TextArea {
                    buffer: &self.terminal_pane_buffers[pane_idx].header_buffer,
                    left: hdr_left_px,
                    top: hdr_top_px,
                    scale,
                    bounds: TextBounds {
                        left: hdr_b_left,
                        top: hdr_b_top,
                        right: hdr_b_right,
                        bottom: hdr_b_bottom,
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            if pane_rows > 0 {
                let grid = term.grid;
                let [b_left, b_top, b_right, b_bottom] = grid.body_bounds_px;
                let body_bounds = TextBounds {
                    left: b_left,
                    top: b_top,
                    right: b_right,
                    bottom: b_bottom,
                };
                for (row_idx, row_snap) in term.snapshot.lines.iter().enumerate() {
                    if row_snap.text_runs.is_empty() {
                        continue;
                    }
                    text_areas.push(TextArea {
                        buffer: &self.terminal_pane_buffers[pane_idx].row_buffers[row_idx],
                        left: grid.origin_x_px,
                        top: grid.origin_y_px + row_idx as f32 * grid.cell_h_px,
                        scale,
                        bounds: body_bounds,
                        default_color: resolved_theme.terminal_fg.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
        }

        if let Some(ref pl) = problems_layout {
            let hdr_y = pl.header_rect_px[1]
                + ((pl.header_rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
            let pad_x = (8.0 * scale).round();
            for (i, tab_rect) in [pl.terminal_tab_rect_px, pl.problems_tab_rect_px]
                .into_iter()
                .enumerate()
            {
                text_areas.push(TextArea {
                    buffer: &self.problems_tab_buffers[i],
                    left: tab_rect[0] + pad_x,
                    top: hdr_y,
                    scale,
                    bounds: TextBounds {
                        left: tab_rect[0].round() as i32,
                        top: tab_rect[1].round() as i32,
                        right: (tab_rect[0] + tab_rect[2]).round() as i32,
                        bottom: (tab_rect[1] + tab_rect[3]).round() as i32,
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }
            for (i, &(_filter, rect)) in pl.filter_rects_px.iter().enumerate() {
                if rect[2] > 0.0 && rect[3] > 0.0 {
                    text_areas.push(TextArea {
                        buffer: &self.problems_filter_buffers[i],
                        left: rect[0] + (5.0 * scale).round(),
                        top: hdr_y,
                        scale,
                        bounds: TextBounds {
                            left: rect[0].round() as i32,
                            top: rect[1].round() as i32,
                            right: (rect[0] + rect[2]).round() as i32,
                            bottom: (rect[1] + rect[3]).round() as i32,
                        },
                        default_color: resolved_theme.text_muted.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
            let list_bounds = TextBounds {
                left: pl.list_bounds_px[0],
                top: pl.list_bounds_px[1],
                right: pl.list_bounds_px[2],
                bottom: pl.list_bounds_px[3],
            };
            let visible_count = aux
                .problems_panel
                .visible_entries(pl.visible_rows)
                .len()
                .max(1);
            for row_idx in 0..visible_count {
                if let Some(buf) = self.problems_row_buffers.get(row_idx) {
                    text_areas.push(TextArea {
                        buffer: buf,
                        left: pl.list_rect_px[0] + pad_x,
                        top: pl.list_first_row_y_px + row_idx as f32 * pl.row_height_px,
                        scale,
                        bounds: list_bounds,
                        default_color: resolved_theme.text_primary.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }
        }

        for (idx, pill) in conflict_lens_pills.iter().enumerate() {
            let top =
                pill.rect_px[1] + ((pill.rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
            text_areas.push(TextArea {
                buffer: &self.conflict_lens_buffers[idx],
                left: pill.rect_px[0],
                top,
                scale,
                bounds: TextBounds {
                    left: pill.bounds[0],
                    top: pill.bounds[1],
                    right: pill.bounds[2],
                    bottom: pill.bounds[3],
                },
                default_color: pill.color.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        for entry in &overlay_text_entries {
            text_areas.push(TextArea {
                buffer: &self.pane_overlay_buffers[entry.buf_idx],
                left: entry.left,
                top: entry.top,
                scale,
                bounds: entry.bounds,
                default_color: entry.color,
                custom_glyphs: &[],
            });
        }

        if metrics.show_status_bar && metrics.status_h_px > 0.0 {
            let status_top_px = metrics.editor_bottom_y_px
                + ((metrics.status_h_px - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
            let status_left_px = STATUS_TEXT_PAD_X_LOGICAL * scale;
            let status_b_top = metrics.editor_bottom_y_px.round() as i32;
            let status_b_bottom = (metrics.screen_h_px.round() as i32).max(status_b_top);
            text_areas.push(TextArea {
                buffer: &self.status_buffer,
                left: status_left_px,
                top: status_top_px,
                scale,
                bounds: TextBounds {
                    left: 0,
                    top: status_b_top,
                    right: metrics.screen_w_px.round() as i32,
                    bottom: status_b_bottom,
                },
                default_color: resolved_theme.accent.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        if let Err(err) = self.text_renderer.prepare(
            &self.device,
            &self.queue,
            &mut self.font_system,
            &mut self.atlas,
            &self.viewport,
            text_areas,
            &mut self.swash_cache,
        ) {
            return RenderOutcome::Fatal(format!("glyphon prepare error: {err:?}"));
        }

        let search_layout = if search_overlay.is_open() && !palette.is_open() {
            search_overlay.layout(metrics)
        } else {
            None
        };
        let modal_layout = palette.layout(metrics.screen_w_px, metrics.screen_h_px, scale);
        let has_modals = search_layout.is_some()
            || modal_layout.is_some()
            || completion_popup.visible
            || hover_tooltip.visible
            || rename_popup.visible
            || code_action_popup.visible
            || (aux.signature_help.visible && pane_count > 0)
            || (aux.peek_widget.is_visible() && pane_count > 0)
            || aux.hierarchy_popup.is_visible()
            || drag_overlay.is_active()
            || confirm_modal.is_some()
            || path_input.is_some()
            || aux.inline_hunk_diff.is_some_and(|(s, _)| s.visible)
            || aux.branch_picker.is_some()
            || aux.action_input.is_some()
            || aux.action_confirm.is_some();

        if has_modals {
            let mut modal_quads: Vec<QuadInstance> = Vec::with_capacity(64);
            let mut modal_areas: Vec<TextArea<'_>> = Vec::with_capacity(32);
            struct ModalTextEntry {
                buf_idx: usize,
                left: f32,
                top: f32,
                bounds: TextBounds,
                color: glyphon::Color,
            }
            let mut modal_text_entries: Vec<ModalTextEntry> = Vec::new();

            let default_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_primary.to_glyphon());
            let accent_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.accent.to_glyphon());
            let muted_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.text_muted.to_glyphon());
            let selected_attrs = Attrs::new()
                .family(Family::Monospace)
                .color(resolved_theme.canvas_bg.to_glyphon());

            if let Some(search_panel) = search_layout {
                modal_quads.push(QuadInstance::new(search_panel.border_rect_px, border_color));
                modal_quads.push(QuadInstance::new(search_panel.panel_rect_px, surface_color));

                modal_quads.push(QuadInstance::new(
                    search_panel.input_rect_px,
                    canvas_bg_color,
                ));
                let active_toggle_bg = ThemeColor::rgba(
                    resolved_theme.accent.r,
                    resolved_theme.accent.g,
                    resolved_theme.accent.b,
                    56,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(
                    search_panel.case_toggle_rect_px,
                    if search_panel.case_sensitive_active {
                        active_toggle_bg
                    } else {
                        canvas_bg_color
                    },
                ));
                modal_quads.push(QuadInstance::new(
                    search_panel.regex_toggle_rect_px,
                    if search_panel.regex_active {
                        active_toggle_bg
                    } else {
                        canvas_bg_color
                    },
                ));
                modal_quads.push(QuadInstance::new(
                    search_panel.word_toggle_rect_px,
                    if search_panel.whole_word_active {
                        active_toggle_bg
                    } else {
                        canvas_bg_color
                    },
                ));

                let search_input_w = ((search_panel.input_bounds_px[2]
                    - search_panel.input_bounds_px[0])
                    .max(1) as f32
                    / scale)
                    .max(1.0);
                self.search_input_buffer
                    .set_size(Some(search_input_w), Some(LINE_HEIGHT_LOGICAL));
                if search_overlay.query().is_empty() {
                    self.search_input_buffer.set_text(
                        "Find...",
                        &muted_attrs,
                        Shaping::Advanced,
                        None,
                    );
                } else {
                    self.search_input_buffer.set_text(
                        search_overlay.query(),
                        &default_attrs,
                        Shaping::Advanced,
                        None,
                    );
                }
                self.search_input_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let caret_w = (2.0 * scale).round().max(1.0);
                let caret_h = (LINE_HEIGHT_LOGICAL * scale).round().max(1.0);
                if search_panel.find_focused {
                    let advance_logical = if search_overlay.query().is_empty() {
                        0.0
                    } else {
                        measure_cursor_advance(
                            &self.search_input_buffer,
                            0,
                            search_overlay.cursor_byte_offset(),
                            search_overlay.cursor_char(),
                            cell_w_logical,
                        )
                    };
                    let max_caret_x = (search_panel.input_bounds_px[2] as f32 - caret_w)
                        .max(search_panel.input_origin_px[0]);
                    let caret_x = (search_panel.input_origin_px[0] + advance_logical * scale)
                        .clamp(search_panel.input_origin_px[0], max_caret_x);
                    modal_quads.push(QuadInstance::new(
                        [caret_x, search_panel.input_origin_px[1], caret_w, caret_h],
                        accent_color,
                    ));
                }

                let toggle_shape = [
                    (
                        &mut self.search_case_buffer,
                        "Aa",
                        search_panel.case_sensitive_active,
                        search_panel.case_toggle_bounds_px,
                    ),
                    (
                        &mut self.search_regex_buffer,
                        ".*",
                        search_panel.regex_active,
                        search_panel.regex_toggle_bounds_px,
                    ),
                    (
                        &mut self.search_word_buffer,
                        "\\b",
                        search_panel.whole_word_active,
                        search_panel.word_toggle_bounds_px,
                    ),
                ];
                for (buf, label, active, bounds) in toggle_shape {
                    let w = ((bounds[2] - bounds[0]).max(1) as f32 / scale).max(1.0);
                    buf.set_size(Some(w), Some(LINE_HEIGHT_LOGICAL));
                    buf.set_text(
                        label,
                        if active { &accent_attrs } else { &muted_attrs },
                        Shaping::Advanced,
                        None,
                    );
                    buf.shape_until_scroll(&mut self.font_system, false);
                }

                let counter_text = search_overlay.counter_label();
                let counter_w = ((search_panel.counter_bounds_px[2]
                    - search_panel.counter_bounds_px[0])
                    .max(1) as f32
                    / scale)
                    .max(1.0);
                let counter_color =
                    if search_overlay.matches().is_empty() && !search_overlay.query().is_empty() {
                        resolved_theme.diag_error
                    } else {
                        resolved_theme.text_muted
                    };
                let counter_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(counter_color.to_glyphon());
                self.search_counter_buffer
                    .set_size(Some(counter_w), Some(LINE_HEIGHT_LOGICAL));
                self.search_counter_buffer.set_text(
                    &counter_text,
                    &counter_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.search_counter_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                modal_areas.push(TextArea {
                    buffer: &self.search_input_buffer,
                    left: search_panel.input_origin_px[0],
                    top: search_panel.input_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: search_panel.input_bounds_px[0],
                        top: search_panel.input_bounds_px[1],
                        right: search_panel.input_bounds_px[2],
                        bottom: search_panel.input_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                for (buf, origin, bounds, active) in [
                    (
                        &self.search_case_buffer,
                        search_panel.case_toggle_origin_px,
                        search_panel.case_toggle_bounds_px,
                        search_panel.case_sensitive_active,
                    ),
                    (
                        &self.search_regex_buffer,
                        search_panel.regex_toggle_origin_px,
                        search_panel.regex_toggle_bounds_px,
                        search_panel.regex_active,
                    ),
                    (
                        &self.search_word_buffer,
                        search_panel.word_toggle_origin_px,
                        search_panel.word_toggle_bounds_px,
                        search_panel.whole_word_active,
                    ),
                ] {
                    modal_areas.push(TextArea {
                        buffer: buf,
                        left: origin[0],
                        top: origin[1],
                        scale,
                        bounds: TextBounds {
                            left: bounds[0],
                            top: bounds[1],
                            right: bounds[2],
                            bottom: bounds[3],
                        },
                        default_color: if active {
                            resolved_theme.accent.to_glyphon()
                        } else {
                            resolved_theme.text_muted.to_glyphon()
                        },
                        custom_glyphs: &[],
                    });
                }
                modal_areas.push(TextArea {
                    buffer: &self.search_counter_buffer,
                    left: search_panel.counter_origin_px[0],
                    top: search_panel.counter_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: search_panel.counter_bounds_px[0],
                        top: search_panel.counter_bounds_px[1],
                        right: search_panel.counter_bounds_px[2],
                        bottom: search_panel.counter_bounds_px[3],
                    },
                    default_color: counter_color.to_glyphon(),
                    custom_glyphs: &[],
                });

                if search_panel.replace_mode {
                    if let (Some(rrect), Some(rorigin), Some(rbounds)) = (
                        search_panel.replace_input_rect_px,
                        search_panel.replace_input_origin_px,
                        search_panel.replace_input_bounds_px,
                    ) {
                        modal_quads.push(QuadInstance::new(rrect, canvas_bg_color));
                        let rw = ((rbounds[2] - rbounds[0]).max(1) as f32 / scale).max(1.0);
                        self.search_replace_input_buffer
                            .set_size(Some(rw), Some(LINE_HEIGHT_LOGICAL));
                        if search_overlay.replace_query().is_empty() {
                            self.search_replace_input_buffer.set_text(
                                "Replace...",
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        } else {
                            self.search_replace_input_buffer.set_text(
                                search_overlay.replace_query(),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        }
                        self.search_replace_input_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        if search_panel.replace_focused {
                            let adv = if search_overlay.replace_query().is_empty() {
                                0.0
                            } else {
                                measure_cursor_advance(
                                    &self.search_replace_input_buffer,
                                    0,
                                    search_overlay.replace_cursor_byte_offset(),
                                    search_overlay.replace_cursor_char(),
                                    cell_w_logical,
                                )
                            };
                            let max_cx = (rbounds[2] as f32 - caret_w).max(rorigin[0]);
                            let cx = (rorigin[0] + adv * scale).clamp(rorigin[0], max_cx);
                            modal_quads.push(QuadInstance::new(
                                [cx, rorigin[1], caret_w, caret_h],
                                accent_color,
                            ));
                        }
                        modal_areas.push(TextArea {
                            buffer: &self.search_replace_input_buffer,
                            left: rorigin[0],
                            top: rorigin[1],
                            scale,
                            bounds: TextBounds {
                                left: rbounds[0],
                                top: rbounds[1],
                                right: rbounds[2],
                                bottom: rbounds[3],
                            },
                            default_color: resolved_theme.text_primary.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                    if let (Some(brect), Some(borigin), Some(bbounds)) = (
                        search_panel.replace_btn_rect_px,
                        search_panel.replace_btn_origin_px,
                        search_panel.replace_btn_bounds_px,
                    ) {
                        modal_quads.push(QuadInstance::new(brect, border_color));
                        let bw = ((bbounds[2] - bbounds[0]).max(1) as f32 / scale).max(1.0);
                        self.search_replace_btn_buffer
                            .set_size(Some(bw), Some(LINE_HEIGHT_LOGICAL));
                        self.search_replace_btn_buffer.set_text(
                            "Replace",
                            &default_attrs,
                            Shaping::Advanced,
                            None,
                        );
                        self.search_replace_btn_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        modal_areas.push(TextArea {
                            buffer: &self.search_replace_btn_buffer,
                            left: borigin[0],
                            top: borigin[1],
                            scale,
                            bounds: TextBounds {
                                left: bbounds[0],
                                top: bbounds[1],
                                right: bbounds[2],
                                bottom: bbounds[3],
                            },
                            default_color: resolved_theme.text_primary.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                    if let (Some(arect), Some(aorigin), Some(abounds)) = (
                        search_panel.replace_all_btn_rect_px,
                        search_panel.replace_all_btn_origin_px,
                        search_panel.replace_all_btn_bounds_px,
                    ) {
                        modal_quads.push(QuadInstance::new(arect, border_color));
                        let aw = ((abounds[2] - abounds[0]).max(1) as f32 / scale).max(1.0);
                        self.search_replace_all_btn_buffer
                            .set_size(Some(aw), Some(LINE_HEIGHT_LOGICAL));
                        self.search_replace_all_btn_buffer.set_text(
                            "All",
                            &default_attrs,
                            Shaping::Advanced,
                            None,
                        );
                        self.search_replace_all_btn_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        modal_areas.push(TextArea {
                            buffer: &self.search_replace_all_btn_buffer,
                            left: aorigin[0],
                            top: aorigin[1],
                            scale,
                            bounds: TextBounds {
                                left: abounds[0],
                                top: abounds[1],
                                right: abounds[2],
                                bottom: abounds[3],
                            },
                            default_color: resolved_theme.text_primary.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                }

                if let (Some(err), Some(erect), Some(eorigin), Some(ebounds)) = (
                    search_overlay.regex_error(),
                    search_panel.error_badge_rect_px,
                    search_panel.error_badge_origin_px,
                    search_panel.error_badge_bounds_px,
                ) {
                    let err_bg = ThemeColor::rgba(
                        resolved_theme.diag_error.r,
                        resolved_theme.diag_error.g,
                        resolved_theme.diag_error.b,
                        40,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    modal_quads.push(QuadInstance::new(erect, err_bg));
                    let ew = ((ebounds[2] - ebounds[0]).max(1) as f32 / scale).max(1.0);
                    self.search_error_buffer
                        .set_size(Some(ew), Some(LINE_HEIGHT_LOGICAL));
                    self.search_error_buffer.set_text(
                        err,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(resolved_theme.diag_error.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                    self.search_error_buffer
                        .shape_until_scroll(&mut self.font_system, false);
                    modal_areas.push(TextArea {
                        buffer: &self.search_error_buffer,
                        left: eorigin[0],
                        top: eorigin[1],
                        scale,
                        bounds: TextBounds {
                            left: ebounds[0],
                            top: ebounds[1],
                            right: ebounds[2],
                            bottom: ebounds[3],
                        },
                        default_color: resolved_theme.diag_error.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }

            if let Some(palette_layout) = modal_layout {
                modal_quads.push(QuadInstance::new(
                    palette_layout.border_rect_px,
                    border_color,
                ));
                modal_quads.push(QuadInstance::new(
                    palette_layout.panel_rect_px,
                    surface_color,
                ));
                modal_quads.push(QuadInstance::new(
                    palette_layout.divider_rect_px,
                    border_color,
                ));
                if let Some(bar_rect) = palette_layout.selected_bar_rect_px {
                    modal_quads.push(QuadInstance::new(bar_rect, accent_color));
                }

                let input_logical_w = (palette_layout.input_text_max_w_px / scale).max(1.0);
                self.palette_input_buffer
                    .set_size(Some(input_logical_w), Some(LINE_HEIGHT_LOGICAL));
                let (input_prefix, placeholder) = match palette.mode() {
                    PaletteMode::Files => (
                        "",
                        "Search files... (> cmd, : line, @ symbols, # workspace)",
                    ),
                    PaletteMode::Commands => ("> ", "Type a command..."),
                    PaletteMode::GoToLine => (": ", "Go to line..."),
                    PaletteMode::Symbols => ("@ ", "Search symbols..."),
                    PaletteMode::WorkspaceSymbols => ("# ", "Search workspace symbols..."),
                    PaletteMode::Themes => ("Theme: ", "Select color theme..."),
                    PaletteMode::RecentWorkspaces => ("Recent: ", "Filter recent workspaces..."),
                };
                if palette.query().is_empty() {
                    self.palette_input_buffer.set_rich_text(
                        [
                            (input_prefix, accent_attrs.clone()),
                            (placeholder, muted_attrs.clone()),
                        ],
                        &default_attrs,
                        Shaping::Advanced,
                        None,
                    );
                } else {
                    self.palette_input_buffer.set_rich_text(
                        [
                            (input_prefix, accent_attrs.clone()),
                            (palette.query(), default_attrs.clone()),
                        ],
                        &default_attrs,
                        Shaping::Advanced,
                        None,
                    );
                }
                self.palette_input_buffer
                    .shape_until_scroll(&mut self.font_system, false);

                let modal_bounds = TextBounds {
                    left: palette_layout.panel_bounds_px[0],
                    top: palette_layout.panel_bounds_px[1],
                    right: palette_layout.panel_bounds_px[2],
                    bottom: palette_layout.panel_bounds_px[3],
                };
                modal_areas.push(TextArea {
                    buffer: &self.palette_input_buffer,
                    left: palette_layout.input_text_origin_px[0],
                    top: palette_layout.input_text_origin_px[1],
                    scale,
                    bounds: modal_bounds,
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });

                let max_rows = PaletteState::max_visible_rows(metrics.screen_h_px, scale);
                let mut label_bounds_right = modal_bounds.right;
                let mut show_command_hints = false;
                let mut goto_hint_invalid = false;

                match palette.mode() {
                    PaletteMode::Files => {
                        let (window_start, visible_matches) = palette.visible_window(max_rows);
                        let list_rows = visible_matches.len().max(1);
                        let list_logical_h =
                            list_rows as f32 * LINE_HEIGHT_LOGICAL + LINE_HEIGHT_LOGICAL;
                        self.palette_list_buffer
                            .set_size(Some(input_logical_w), Some(list_logical_h));

                        if visible_matches.is_empty() {
                            self.palette_list_buffer.set_text(
                                "No matching files",
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        } else {
                            let mut list_text = String::new();
                            let mut list_spans: Vec<(Range<usize>, bool)> =
                                Vec::with_capacity(visible_matches.len() * 2);
                            for (row_idx, item) in visible_matches.iter().enumerate() {
                                if row_idx > 0 {
                                    let nl_start = list_text.len();
                                    list_text.push('\n');
                                    list_spans.push((nl_start..nl_start + 1, false));
                                }
                                let start = list_text.len();
                                list_text.push_str(&item.relative_path);
                                let end = list_text.len();
                                if start < end {
                                    let is_selected = window_start + row_idx == palette.selected();
                                    list_spans.push((start..end, is_selected));
                                }
                            }
                            self.palette_list_buffer.set_rich_text(
                                list_spans.iter().map(|(range, is_selected)| {
                                    (
                                        &list_text[range.clone()],
                                        if *is_selected {
                                            selected_attrs.clone()
                                        } else {
                                            default_attrs.clone()
                                        },
                                    )
                                }),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                        }
                        self.palette_list_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                    }
                    PaletteMode::Commands => {
                        let (window_start, visible_cmds) = palette.visible_command_window(max_rows);
                        let list_rows = visible_cmds.len().max(1);
                        let list_logical_h =
                            list_rows as f32 * LINE_HEIGHT_LOGICAL + LINE_HEIGHT_LOGICAL;

                        if visible_cmds.is_empty() {
                            self.palette_list_buffer
                                .set_size(Some(input_logical_w), Some(list_logical_h));
                            self.palette_list_buffer.set_text(
                                "No matching commands",
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        } else {
                            let mut hints_text = String::new();
                            let mut any_hint = false;
                            for (row_idx, item) in visible_cmds.iter().enumerate() {
                                if row_idx > 0 {
                                    hints_text.push('\n');
                                }
                                if let Some(hint) = keymap.shortcut_hint_for(item.entry.id) {
                                    hints_text.push_str(&hint);
                                    any_hint = true;
                                }
                            }

                            let max_hint_w_logical = if any_hint {
                                self.palette_hint_buffer
                                    .set_size(Some(input_logical_w), Some(list_logical_h));
                                self.palette_hint_buffer.set_text(
                                    &hints_text,
                                    &muted_attrs,
                                    Shaping::Advanced,
                                    Some(Align::Right),
                                );
                                self.palette_hint_buffer
                                    .shape_until_scroll(&mut self.font_system, false);
                                show_command_hints = true;
                                measure_buffer_max_width(&self.palette_hint_buffer)
                            } else {
                                0.0
                            };

                            let label_logical_w = if max_hint_w_logical > 0.0 {
                                (input_logical_w - max_hint_w_logical - 12.0).max(1.0)
                            } else {
                                input_logical_w
                            };
                            label_bounds_right = ((palette_layout.list_origin_px[0]
                                + label_logical_w * scale)
                                .round() as i32)
                                .clamp(modal_bounds.left, modal_bounds.right);

                            self.palette_list_buffer
                                .set_size(Some(label_logical_w), Some(list_logical_h));

                            let mut list_text = String::new();
                            let mut list_spans: Vec<(Range<usize>, bool)> =
                                Vec::with_capacity(visible_cmds.len() * 2);
                            for (row_idx, item) in visible_cmds.iter().enumerate() {
                                if row_idx > 0 {
                                    let nl_start = list_text.len();
                                    list_text.push('\n');
                                    list_spans.push((nl_start..nl_start + 1, false));
                                }
                                let start = list_text.len();
                                list_text.push_str(item.entry.label);
                                let end = list_text.len();
                                if start < end {
                                    let is_selected = window_start + row_idx == palette.selected();
                                    list_spans.push((start..end, is_selected));
                                }
                            }
                            self.palette_list_buffer.set_rich_text(
                                list_spans.iter().map(|(range, is_selected)| {
                                    (
                                        &list_text[range.clone()],
                                        if *is_selected {
                                            selected_attrs.clone()
                                        } else {
                                            default_attrs.clone()
                                        },
                                    )
                                }),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        }
                    }
                    PaletteMode::GoToLine => {
                        let total_lines = panes
                            .get(metrics.active_pane_index.min(pane_count.saturating_sub(1)))
                            .map_or(1, |p| p.doc.len_lines());
                        let (hint, invalid) = palette.goto_line_hint(total_lines);
                        goto_hint_invalid = invalid;
                        self.palette_hint_buffer
                            .set_size(Some(input_logical_w), Some(LINE_HEIGHT_LOGICAL));
                        self.palette_hint_buffer.set_text(
                            &hint,
                            &if invalid {
                                Attrs::new()
                                    .family(Family::Monospace)
                                    .color(resolved_theme.diag_error.to_glyphon())
                            } else {
                                muted_attrs.clone()
                            },
                            Shaping::Advanced,
                            Some(Align::Right),
                        );
                        self.palette_hint_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        self.palette_list_buffer
                            .set_size(Some(input_logical_w), Some(LINE_HEIGHT_LOGICAL));
                        self.palette_list_buffer.set_text(
                            "",
                            &muted_attrs,
                            Shaping::Advanced,
                            None,
                        );
                        self.palette_list_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                    }
                    PaletteMode::Symbols => {
                        let (window_start, visible_symbols) =
                            palette.visible_symbol_window(max_rows);
                        let list_rows = visible_symbols.len().max(1);
                        let list_logical_h =
                            list_rows as f32 * LINE_HEIGHT_LOGICAL + LINE_HEIGHT_LOGICAL;
                        self.palette_list_buffer
                            .set_size(Some(input_logical_w), Some(list_logical_h));
                        if visible_symbols.is_empty() {
                            let message = if palette.symbols_loading() {
                                "Loading symbols..."
                            } else if let Some(hint) = palette.symbols_hint() {
                                hint
                            } else if palette.symbol_matches().is_empty() {
                                "No matching symbols"
                            } else {
                                "No symbols"
                            };
                            self.palette_list_buffer.set_text(
                                message,
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        } else {
                            let mut hints_text = String::new();
                            let mut any_hint = false;
                            for (row_idx, &sym_idx) in visible_symbols.iter().enumerate() {
                                if row_idx > 0 {
                                    hints_text.push('\n');
                                }
                                if palette.raw_symbols().get(sym_idx).is_some() {
                                    // placeholder handled below via palette.selected_symbol? use raw lookup
                                }
                            }
                            // Build list/hints from raw symbols via helper accessor.
                            hints_text.clear();
                            let mut list_text = String::new();
                            let mut list_spans: Vec<(Range<usize>, Attrs)> = Vec::new();
                            for (row_idx, &sym_idx) in visible_symbols.iter().enumerate() {
                                let Some(sym) = palette.symbol_at(sym_idx) else {
                                    continue;
                                };
                                if row_idx > 0 {
                                    list_text.push('\n');
                                    hints_text.push('\n');
                                }
                                let is_selected = window_start + row_idx == palette.selected();
                                let tag = sym.kind_tag.chars().take(2).collect::<String>();
                                let tag_color = match sym.kind_tag.as_str() {
                                    "fn" | "mt" => resolved_theme.syntax_function,
                                    "st" | "en" | "tr" | "if" | "cl" => resolved_theme.syntax_type,
                                    "md" | "ns" => resolved_theme.syntax_string,
                                    "cn" => resolved_theme.syntax_number,
                                    _ => resolved_theme.text_primary,
                                };
                                let tag_start = list_text.len();
                                list_text.push_str(&format!("{tag:<2}"));
                                let tag_end = list_text.len();
                                list_spans.push((
                                    tag_start..tag_end,
                                    Attrs::new()
                                        .family(Family::Monospace)
                                        .color(tag_color.to_glyphon()),
                                ));
                                list_text.push(' ');
                                let name_start = list_text.len();
                                list_text.push_str(&sym.name);
                                let name_end = list_text.len();
                                list_spans.push((
                                    name_start..name_end,
                                    if is_selected {
                                        selected_attrs.clone()
                                    } else {
                                        default_attrs.clone()
                                    },
                                ));
                                if !sym.container_name.is_empty() {
                                    list_text.push_str("  ");
                                    let ctx_start = list_text.len();
                                    list_text.push_str(&sym.container_name);
                                    let ctx_end = list_text.len();
                                    list_spans.push((ctx_start..ctx_end, muted_attrs.clone()));
                                }
                                hints_text.push_str(&format!(":{}", sym.line + 1));
                                any_hint = true;
                            }
                            let max_hint_w_logical = if any_hint {
                                self.palette_hint_buffer
                                    .set_size(Some(input_logical_w), Some(list_logical_h));
                                self.palette_hint_buffer.set_text(
                                    &hints_text,
                                    &muted_attrs,
                                    Shaping::Advanced,
                                    Some(Align::Right),
                                );
                                self.palette_hint_buffer
                                    .shape_until_scroll(&mut self.font_system, false);
                                show_command_hints = true;
                                measure_buffer_max_width(&self.palette_hint_buffer)
                            } else {
                                0.0
                            };
                            let label_logical_w = if max_hint_w_logical > 0.0 {
                                (input_logical_w - max_hint_w_logical - 12.0).max(1.0)
                            } else {
                                input_logical_w
                            };
                            label_bounds_right = ((palette_layout.list_origin_px[0]
                                + label_logical_w * scale)
                                .round() as i32)
                                .clamp(modal_bounds.left, modal_bounds.right);
                            self.palette_list_buffer
                                .set_size(Some(label_logical_w), Some(list_logical_h));
                            self.palette_list_buffer.set_rich_text(
                                list_spans.iter().map(|(range, attrs)| {
                                    (&list_text[range.clone()], attrs.clone())
                                }),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        }
                    }
                    PaletteMode::Themes => {
                        let (window_start, visible_themes) = palette.visible_theme_window(max_rows);
                        let list_rows = visible_themes.len().max(1);
                        let list_logical_h =
                            list_rows as f32 * LINE_HEIGHT_LOGICAL + LINE_HEIGHT_LOGICAL;
                        self.palette_list_buffer
                            .set_size(Some(input_logical_w), Some(list_logical_h));
                        if visible_themes.is_empty() {
                            self.palette_list_buffer.set_text(
                                "No matching themes",
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        } else {
                            let swatch_size_px = (12.0 * scale).round().max(6.0);
                            let swatch_x_px =
                                palette_layout.list_origin_px[0] + (4.0 * scale).round();
                            let mut hints_text = String::new();
                            let mut list_text = String::new();
                            let mut list_spans: Vec<(Range<usize>, bool)> =
                                Vec::with_capacity(visible_themes.len() * 2);

                            for (row_idx, preset) in visible_themes.iter().enumerate() {
                                if row_idx > 0 {
                                    let nl_start = list_text.len();
                                    list_text.push('\n');
                                    list_spans.push((nl_start..nl_start + 1, false));
                                    hints_text.push('\n');
                                }
                                let row_y_px = palette_layout.list_origin_px[1]
                                    + row_idx as f32 * palette_layout.list_row_height_px;
                                let swatch_y_px = row_y_px
                                    + ((palette_layout.list_row_height_px - swatch_size_px) * 0.5)
                                        .max(0.0);
                                let swatch_color = ThemeColor::from_core_rgb(preset.accent)
                                    .to_gpu_rgba(self.surface_is_srgb);
                                modal_quads.push(QuadInstance::new(
                                    [swatch_x_px, swatch_y_px, swatch_size_px, swatch_size_px],
                                    swatch_color,
                                ));

                                let start = list_text.len();
                                list_text.push_str("   ");
                                list_text.push_str(preset.display_name);
                                let end = list_text.len();
                                let is_selected = window_start + row_idx == palette.selected();
                                list_spans.push((start..end, is_selected));

                                hints_text.push_str(if preset.is_light {
                                    "[light]"
                                } else {
                                    "[dark]"
                                });
                            }

                            self.palette_hint_buffer
                                .set_size(Some(input_logical_w), Some(list_logical_h));
                            self.palette_hint_buffer.set_text(
                                &hints_text,
                                &muted_attrs,
                                Shaping::Advanced,
                                Some(Align::Right),
                            );
                            self.palette_hint_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                            show_command_hints = true;

                            self.palette_list_buffer.set_rich_text(
                                list_spans.iter().map(|(range, is_selected)| {
                                    (
                                        &list_text[range.clone()],
                                        if *is_selected {
                                            selected_attrs.clone()
                                        } else {
                                            default_attrs.clone()
                                        },
                                    )
                                }),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        }
                    }
                    PaletteMode::WorkspaceSymbols => {
                        let (window_start, visible_syms) =
                            palette.visible_workspace_symbol_window(max_rows);
                        let list_rows = visible_syms.len().max(1);
                        let list_logical_h =
                            list_rows as f32 * LINE_HEIGHT_LOGICAL + LINE_HEIGHT_LOGICAL;
                        self.palette_list_buffer
                            .set_size(Some(input_logical_w), Some(list_logical_h));
                        if visible_syms.is_empty() {
                            let message = if palette.workspace_symbols_loading() {
                                "Searching workspace symbols..."
                            } else {
                                palette
                                    .workspace_symbols_hint()
                                    .unwrap_or("No matching workspace symbols")
                            };
                            self.palette_list_buffer.set_text(
                                message,
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        } else {
                            let mut hints_text = String::new();
                            let mut list_text = String::new();
                            let mut list_spans: Vec<(Range<usize>, Attrs)> = Vec::new();
                            let mut any_hint = false;
                            for (row_idx, &sym_idx) in visible_syms.iter().enumerate() {
                                let Some(sym) = palette.workspace_symbol_at(sym_idx) else {
                                    continue;
                                };
                                if row_idx > 0 {
                                    list_text.push('\n');
                                    hints_text.push('\n');
                                }
                                let is_selected = window_start + row_idx == palette.selected();
                                let tag = sym.kind_tag.chars().take(2).collect::<String>();
                                let tag_start = list_text.len();
                                list_text.push_str(&format!("{tag:<2}"));
                                let tag_end = list_text.len();
                                list_spans.push((tag_start..tag_end, accent_attrs.clone()));
                                list_text.push(' ');
                                let name_start = list_text.len();
                                list_text.push_str(&sym.name);
                                let name_end = list_text.len();
                                list_spans.push((
                                    name_start..name_end,
                                    if is_selected {
                                        selected_attrs.clone()
                                    } else {
                                        default_attrs.clone()
                                    },
                                ));
                                let file_name = sym
                                    .target
                                    .path
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("");
                                hints_text
                                    .push_str(&format!("{file_name}:{}", sym.target.line + 1));
                                any_hint = true;
                            }
                            let max_hint_w_logical = if any_hint {
                                self.palette_hint_buffer
                                    .set_size(Some(input_logical_w), Some(list_logical_h));
                                self.palette_hint_buffer.set_text(
                                    &hints_text,
                                    &muted_attrs,
                                    Shaping::Advanced,
                                    Some(Align::Right),
                                );
                                self.palette_hint_buffer
                                    .shape_until_scroll(&mut self.font_system, false);
                                show_command_hints = true;
                                measure_buffer_max_width(&self.palette_hint_buffer)
                            } else {
                                0.0
                            };
                            let label_logical_w = if max_hint_w_logical > 0.0 {
                                (input_logical_w - max_hint_w_logical - 12.0).max(1.0)
                            } else {
                                input_logical_w
                            };
                            label_bounds_right = ((palette_layout.list_origin_px[0]
                                + label_logical_w * scale)
                                .round() as i32)
                                .clamp(modal_bounds.left, modal_bounds.right);
                            self.palette_list_buffer
                                .set_size(Some(label_logical_w), Some(list_logical_h));
                            self.palette_list_buffer.set_rich_text(
                                list_spans.iter().map(|(range, attrs)| {
                                    (&list_text[range.clone()], attrs.clone())
                                }),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        }
                    }
                    PaletteMode::RecentWorkspaces => {
                        let (window_start, visible_recent) =
                            palette.visible_recent_workspaces(max_rows);
                        let list_rows = visible_recent.len().max(1);
                        let list_logical_h =
                            list_rows as f32 * LINE_HEIGHT_LOGICAL + LINE_HEIGHT_LOGICAL;
                        if visible_recent.is_empty() {
                            self.palette_list_buffer
                                .set_size(Some(input_logical_w), Some(list_logical_h));
                            self.palette_list_buffer.set_text(
                                "No recent workspaces",
                                &muted_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        } else {
                            let mut list_text = String::new();
                            let mut hints_text = String::new();
                            let mut list_spans: Vec<(Range<usize>, Attrs)> = Vec::new();
                            for (row_idx, entry) in visible_recent.iter().enumerate() {
                                if row_idx > 0 {
                                    list_text.push('\n');
                                    hints_text.push('\n');
                                }
                                let is_selected = window_start + row_idx == palette.selected();
                                if entry.pinned {
                                    let ps = list_text.len();
                                    list_text.push_str("[pin] ");
                                    let pe = list_text.len();
                                    list_spans.push((ps..pe, accent_attrs.clone()));
                                }
                                let ns = list_text.len();
                                list_text.push_str(&entry.name);
                                let ne = list_text.len();
                                let nattrs = if is_selected {
                                    selected_attrs.clone()
                                } else if !entry.exists() {
                                    muted_attrs.clone()
                                } else {
                                    default_attrs.clone()
                                };
                                list_spans.push((ns..ne, nattrs));
                                let pstr = entry.path.to_string_lossy();
                                if entry.exists() {
                                    hints_text.push_str(&pstr);
                                } else {
                                    hints_text.push_str(&format!("{pstr} (missing)"));
                                }
                            }
                            self.palette_hint_buffer
                                .set_size(Some(input_logical_w), Some(list_logical_h));
                            self.palette_hint_buffer.set_text(
                                &hints_text,
                                &muted_attrs,
                                Shaping::Advanced,
                                Some(Align::Right),
                            );
                            self.palette_hint_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                            show_command_hints = true;
                            let max_hint_w_logical =
                                measure_buffer_max_width(&self.palette_hint_buffer);
                            let label_logical_w = if max_hint_w_logical > 0.0 {
                                (input_logical_w - max_hint_w_logical - 12.0).max(1.0)
                            } else {
                                input_logical_w
                            };
                            label_bounds_right = ((palette_layout.list_origin_px[0]
                                + label_logical_w * scale)
                                .round() as i32)
                                .clamp(modal_bounds.left, modal_bounds.right);
                            self.palette_list_buffer
                                .set_size(Some(label_logical_w), Some(list_logical_h));
                            self.palette_list_buffer.set_rich_text(
                                list_spans.iter().map(|(range, attrs)| {
                                    (&list_text[range.clone()], attrs.clone())
                                }),
                                &default_attrs,
                                Shaping::Advanced,
                                None,
                            );
                            self.palette_list_buffer
                                .shape_until_scroll(&mut self.font_system, false);
                        }
                    }
                }

                modal_areas.push(TextArea {
                    buffer: &self.palette_list_buffer,
                    left: palette_layout.list_origin_px[0],
                    top: palette_layout.list_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: modal_bounds.left,
                        top: modal_bounds.top,
                        right: label_bounds_right,
                        bottom: modal_bounds.bottom,
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });

                if show_command_hints {
                    modal_areas.push(TextArea {
                        buffer: &self.palette_hint_buffer,
                        left: palette_layout.list_origin_px[0],
                        top: palette_layout.list_origin_px[1],
                        scale,
                        bounds: modal_bounds,
                        default_color: resolved_theme.text_muted.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
                if palette.mode() == PaletteMode::GoToLine {
                    modal_areas.push(TextArea {
                        buffer: &self.palette_hint_buffer,
                        left: palette_layout.input_text_origin_px[0],
                        top: palette_layout.input_text_origin_px[1],
                        scale,
                        bounds: modal_bounds,
                        default_color: if goto_hint_invalid {
                            resolved_theme.diag_error.to_glyphon()
                        } else {
                            resolved_theme.text_muted.to_glyphon()
                        },
                        custom_glyphs: &[],
                    });
                }
            }

            // Inline rename popup.
            if rename_popup.visible && pane_count > 0 {
                let active_idx = metrics.active_pane_index.min(pane_count.saturating_sub(1));
                let active_doc = panes[active_idx].doc;
                let line = rename_popup
                    .target_line
                    .min(active_doc.len_lines().saturating_sub(1));
                let line_str = active_doc.line_str(line).unwrap_or_default();
                let col_chars = utf16_to_char_col(&line_str, rename_popup.target_utf16_col);
                let pane = &metrics.panes[active_idx];
                let cell_w_logical = view.mono_cell_width_logical();
                let anchor = view
                    .caret_rect_px_in_pane(
                        panes[active_idx].scroll_y,
                        pane,
                        line,
                        col_chars as f32 * cell_w_logical,
                        cell_w_logical,
                    )
                    .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 12.0, 18.0]);
                let layout = rename_popup.layout(anchor, pane.editor, scale);
                let accent_gpu = resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb);
                let surface_gpu = resolved_theme.surface.to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, accent_gpu));
                let inner = [
                    layout.border_rect_px[0] + scale,
                    layout.border_rect_px[1] + scale,
                    (layout.border_rect_px[2] - 2.0 * scale).max(1.0),
                    (layout.border_rect_px[3] - 2.0 * scale).max(1.0),
                ];
                modal_quads.push(QuadInstance::new(inner, surface_gpu));
                if let Some(sel) = layout.selection_rect_px {
                    modal_quads.push(QuadInstance::new(
                        sel,
                        resolved_theme
                            .selection_active_bg
                            .to_gpu_rgba(self.surface_is_srgb),
                    ));
                }
                if let Some(caret) = layout.caret_rect_px {
                    modal_quads.push(QuadInstance::new(caret, accent_gpu));
                }
                let text_logical_w =
                    ((layout.text_bounds_px[2] - layout.text_bounds_px[0]).max(1) as f32 / scale)
                        .max(1.0);
                let input_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_primary.to_glyphon());
                self.rename_input_buffer
                    .set_size(Some(text_logical_w), Some(LINE_HEIGHT_LOGICAL));
                self.rename_input_buffer.set_text(
                    &rename_popup.input,
                    &input_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.rename_input_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.rename_input_buffer,
                    left: layout.text_origin_px[0],
                    top: layout.text_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.text_bounds_px[0],
                        top: layout.text_bounds_px[1],
                        right: layout.text_bounds_px[2],
                        bottom: layout.text_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                if let Some(err) = &rename_popup.error {
                    let err_w = ((layout.error_bounds_px[2] - layout.error_bounds_px[0]).max(1)
                        as f32
                        / scale)
                        .max(1.0);
                    let err_attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.diag_error.to_glyphon());
                    self.rename_error_buffer
                        .set_size(Some(err_w), Some(LINE_HEIGHT_LOGICAL));
                    self.rename_error_buffer
                        .set_text(err, &err_attrs, Shaping::Advanced, None);
                    self.rename_error_buffer
                        .shape_until_scroll(&mut self.font_system, false);
                    modal_areas.push(TextArea {
                        buffer: &self.rename_error_buffer,
                        left: layout.error_origin_px[0],
                        top: layout.error_origin_px[1],
                        scale,
                        bounds: TextBounds {
                            left: layout.error_bounds_px[0],
                            top: layout.error_bounds_px[1],
                            right: layout.error_bounds_px[2],
                            bottom: layout.error_bounds_px[3],
                        },
                        default_color: resolved_theme.diag_error.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }
            }

            // LSP Code Actions popup (reuses completion popup layout/rendering).
            if code_action_popup.visible && pane_count > 0 {
                let active_idx = metrics.active_pane_index.min(pane_count.saturating_sub(1));
                let active_doc = panes[active_idx].doc;
                let (cur_line, cur_col) = active_doc.line_col();
                let pane = &metrics.panes[active_idx];
                let cell_w_logical = view.mono_cell_width_logical();
                let anchor = view
                    .caret_rect_px_in_pane(
                        panes[active_idx].scroll_y,
                        pane,
                        cur_line,
                        cur_col as f32 * cell_w_logical,
                        cell_w_logical,
                    )
                    .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 2.0, 18.0]);
                let layout = code_action_popup.layout(anchor, pane.editor, scale);
                let border_color = resolved_theme.border.to_gpu_rgba(self.surface_is_srgb);
                let surface_color = resolved_theme.surface.to_gpu_rgba(self.surface_is_srgb);
                let active_bg = resolved_theme
                    .selection_active_bg
                    .to_gpu_rgba(self.surface_is_srgb);
                let accent_color = resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, border_color));
                let inner = [
                    layout.border_rect_px[0] + scale,
                    layout.border_rect_px[1] + scale,
                    (layout.border_rect_px[2] - 2.0 * scale).max(1.0),
                    (layout.border_rect_px[3] - 2.0 * scale).max(1.0),
                ];
                modal_quads.push(QuadInstance::new(inner, surface_color));
                if let Some(row_rect) = layout.active_row_rect_px {
                    modal_quads.push(QuadInstance::new(row_rect, active_bg));
                }
                if let Some(bar_rect) = layout.active_bar_rect_px {
                    modal_quads.push(QuadInstance::new(bar_rect, accent_color));
                }
                let tag_color = |tag: &str| -> ThemeColor {
                    match tag {
                        "fix" => resolved_theme.diag_error,
                        "ref" => resolved_theme.syntax_function,
                        "src" => resolved_theme.syntax_string,
                        _ => resolved_theme.syntax_type,
                    }
                };
                let default_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_primary.to_glyphon());
                let muted_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_muted.to_glyphon());
                let list_logical_w = (layout.row_width_px / scale).max(1.0);
                let list_logical_h = (layout.visible_rows as f32 * layout.row_height_px / scale)
                    + LINE_HEIGHT_LOGICAL;
                self.code_action_buffer
                    .set_size(Some(list_logical_w), Some(list_logical_h));
                self.code_action_detail_buffer
                    .set_size(Some(list_logical_w), Some(list_logical_h));
                let mut list_text = String::new();
                let mut list_spans: Vec<(Range<usize>, Attrs)> = Vec::new();
                let mut detail_text = String::new();
                for (row_idx, idx) in code_action_popup.visible_indices().enumerate() {
                    if row_idx > 0 {
                        list_text.push('\n');
                        detail_text.push('\n');
                    }
                    let Some(action) = code_action_popup.actions.get(idx) else {
                        continue;
                    };
                    if action.is_preferred {
                        let s = list_text.len();
                        list_text.push('•');
                        let e = list_text.len();
                        list_spans.push((
                            s..e,
                            Attrs::new()
                                .family(Family::Monospace)
                                .color(resolved_theme.accent.to_glyphon()),
                        ));
                    } else {
                        list_text.push(' ');
                    }
                    list_text.push(' ');
                    let tag = action.kind_tag.chars().take(3).collect::<String>();
                    let tag_start = list_text.len();
                    list_text.push_str(&format!("{tag:<3}"));
                    let tag_end = list_text.len();
                    list_spans.push((
                        tag_start..tag_end,
                        Attrs::new()
                            .family(Family::Monospace)
                            .color(tag_color(&action.kind_tag).to_glyphon()),
                    ));
                    list_text.push(' ');
                    let title_start = list_text.len();
                    list_text.push_str(&action.title);
                    let title_end = list_text.len();
                    list_spans.push((
                        title_start..title_end,
                        if action.disabled_reason.is_some() {
                            muted_attrs.clone()
                        } else if code_action_popup.selected_index == Some(idx) {
                            selected_attrs.clone()
                        } else {
                            default_attrs.clone()
                        },
                    ));
                    let source = action
                        .disabled_reason
                        .clone()
                        .unwrap_or_else(|| action.kind_group.clone());
                    let chars: Vec<char> = source.chars().collect();
                    if chars.len() > 40 {
                        detail_text.extend(chars.iter().take(39));
                        detail_text.push('…');
                    } else {
                        detail_text.extend(chars);
                    }
                }
                self.code_action_buffer.set_rich_text(
                    list_spans
                        .iter()
                        .map(|(range, attrs)| (&list_text[range.clone()], attrs.clone())),
                    &default_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.code_action_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.code_action_detail_buffer.set_text(
                    &detail_text,
                    &muted_attrs,
                    Shaping::Advanced,
                    Some(Align::Right),
                );
                self.code_action_detail_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                let row_bounds = TextBounds {
                    left: layout.panel_bounds_px[0],
                    top: layout.panel_bounds_px[1],
                    right: layout.panel_bounds_px[2],
                    bottom: layout.panel_bounds_px[3],
                };
                modal_areas.push(TextArea {
                    buffer: &self.code_action_buffer,
                    left: layout.row_origin_x_px,
                    top: layout.first_row_y_px,
                    scale,
                    bounds: row_bounds,
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                modal_areas.push(TextArea {
                    buffer: &self.code_action_detail_buffer,
                    left: layout.row_origin_x_px,
                    top: layout.first_row_y_px,
                    scale,
                    bounds: row_bounds,
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            // LSP autocomplete popup and hover tooltip layered above modals/editor.
            if completion_popup.visible && pane_count > 0 {
                let active_idx = metrics.active_pane_index.min(pane_count.saturating_sub(1));
                let active_doc = panes[active_idx].doc;
                let (cur_line, cur_col) = active_doc.line_col();
                let pane = &metrics.panes[active_idx];
                let cell_w_logical = view.mono_cell_width_logical();
                let anchor = view
                    .caret_rect_px_in_pane(
                        panes[active_idx].scroll_y,
                        pane,
                        cur_line,
                        cur_col as f32 * cell_w_logical,
                        cell_w_logical,
                    )
                    .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 2.0, 18.0]);
                let layout = completion_popup.layout(anchor, pane.editor, scale);

                let border_color = resolved_theme.border.to_gpu_rgba(self.surface_is_srgb);
                let surface_color = resolved_theme.surface.to_gpu_rgba(self.surface_is_srgb);
                let active_bg = resolved_theme
                    .selection_active_bg
                    .to_gpu_rgba(self.surface_is_srgb);
                let accent_color = resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, border_color));
                let inner = [
                    layout.border_rect_px[0] + scale,
                    layout.border_rect_px[1] + scale,
                    (layout.border_rect_px[2] - 2.0 * scale).max(1.0),
                    (layout.border_rect_px[3] - 2.0 * scale).max(1.0),
                ];
                modal_quads.push(QuadInstance::new(inner, surface_color));
                if let Some(row_rect) = layout.active_row_rect_px {
                    modal_quads.push(QuadInstance::new(row_rect, active_bg));
                }
                if let Some(bar_rect) = layout.active_bar_rect_px {
                    modal_quads.push(QuadInstance::new(bar_rect, accent_color));
                }

                let tag_color = |tag: &str| -> ThemeColor {
                    match tag {
                        "fn" | "mt" => resolved_theme.syntax_function,
                        "st" | "en" | "typ" | "if" => resolved_theme.syntax_type,
                        "kw" => resolved_theme.syntax_keyword,
                        "var" | "fld" | "pr" => resolved_theme.syntax_variable,
                        "mod" | "val" => resolved_theme.syntax_string,
                        "sn" | "cn" => resolved_theme.syntax_number,
                        _ => resolved_theme.text_primary,
                    }
                };
                let default_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_primary.to_glyphon());
                let muted_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_muted.to_glyphon());
                let detail_max_chars =
                    ((layout.detail_max_w_px / (cell_w_logical * scale)).floor() as usize).max(4);
                let label_area_chars = ((layout.row_width_px / (cell_w_logical * scale)).floor()
                    as usize)
                    .saturating_sub(detail_max_chars + 2)
                    .max(8);
                let label_logical_w = (layout.row_width_px / scale).max(1.0);
                let visible_rows = layout.visible_rows;
                let list_logical_h =
                    (visible_rows as f32 * layout.row_height_px / scale) + LINE_HEIGHT_LOGICAL;
                self.completion_buffer
                    .set_size(Some(label_logical_w), Some(list_logical_h));
                self.completion_detail_buffer
                    .set_size(Some(label_logical_w), Some(list_logical_h));

                let mut list_text = String::new();
                let mut list_spans: Vec<(Range<usize>, Attrs)> = Vec::new();
                let mut detail_text = String::new();
                let window_start = layout.window_start;
                let indices: Vec<usize> = completion_popup.visible_indices().to_vec();
                for (row_idx, raw_idx) in indices.iter().enumerate() {
                    if row_idx > 0 {
                        list_text.push('\n');
                        detail_text.push('\n');
                    }
                    if let Some(item) = completion_popup.raw_items.get(*raw_idx) {
                        let start = list_text.len();
                        let tag = item.kind_tag.chars().take(2).collect::<String>();
                        list_text.push_str(&tag);
                        let tag_end = list_text.len();
                        list_spans.push((
                            start..tag_end,
                            Attrs::new()
                                .family(Family::Monospace)
                                .color(tag_color(&item.kind_tag).to_glyphon()),
                        ));
                        list_text.push(' ');
                        let label_start = list_text.len();
                        let max_label = label_area_chars.saturating_sub(3);
                        let label_chars: Vec<char> = item.label.chars().collect();
                        if label_chars.len() > max_label && max_label > 1 {
                            list_text.extend(label_chars.iter().take(max_label - 1));
                            list_text.push('…');
                        } else {
                            list_text.extend(label_chars);
                        }
                        let label_end = list_text.len();
                        if label_end > label_start {
                            list_spans.push((label_start..label_end, default_attrs.clone()));
                        }
                        let detail_chars: Vec<char> = item.detail.chars().collect();
                        if detail_chars.len() > detail_max_chars && detail_max_chars > 1 {
                            detail_text.extend(detail_chars.iter().take(detail_max_chars - 1));
                            detail_text.push('…');
                        } else {
                            detail_text.extend(detail_chars);
                        }
                    }
                }
                let _ = window_start;
                self.completion_buffer.set_rich_text(
                    list_spans
                        .iter()
                        .map(|(range, attrs)| (&list_text[range.clone()], attrs.clone())),
                    &default_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.completion_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                self.completion_detail_buffer.set_text(
                    &detail_text,
                    &muted_attrs,
                    Shaping::Advanced,
                    Some(Align::Right),
                );
                self.completion_detail_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                let row_bounds = TextBounds {
                    left: layout.panel_bounds_px[0],
                    top: layout.panel_bounds_px[1],
                    right: layout.panel_bounds_px[2],
                    bottom: layout.panel_bounds_px[3],
                };
                let row_top = layout.first_row_y_px;
                modal_areas.push(TextArea {
                    buffer: &self.completion_buffer,
                    left: layout.row_origin_x_px,
                    top: row_top,
                    scale,
                    bounds: row_bounds,
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
                modal_areas.push(TextArea {
                    buffer: &self.completion_detail_buffer,
                    left: layout.row_origin_x_px,
                    top: row_top,
                    scale,
                    bounds: row_bounds,
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            if hover_tooltip.visible && pane_count > 0 {
                let pane_idx = hover_tooltip
                    .pane_id
                    .min(1)
                    .min(pane_count.saturating_sub(1));
                let pane = &metrics.panes[pane_idx];
                let (line, col) = hover_tooltip.anchor;
                let cell_w_logical = view.mono_cell_width_logical();
                let anchor = view
                    .caret_rect_px_in_pane(
                        panes[pane_idx].scroll_y,
                        pane,
                        line,
                        col as f32 * cell_w_logical,
                        cell_w_logical,
                    )
                    .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 8.0, 32.0, 18.0]);
                let layout = hover_tooltip.layout(anchor, pane.editor, scale);
                // UX-010: Cache display_lines and per-code-block Tree-sitter highlight spans
                // keyed by (generation, chars_per_line) so scroll/redraw frames do 0 parses.
                let needs_rebuild = self.hover_cache.as_ref().is_none_or(|c| {
                    c.generation != hover_tooltip.generation
                        || c.chars_per_line != layout.chars_per_line
                });
                if needs_rebuild {
                    let lines = hover_tooltip.display_lines(layout.chars_per_line);
                    let mut code_spans = vec![None; lines.len()];
                    let mut i = 0;
                    while i < lines.len() {
                        if lines[i].is_code_block
                            && let Some(lang) = lines[i].code_language
                        {
                            let run_start = i;
                            let mut combined = String::new();
                            while i < lines.len()
                                && lines[i].is_code_block
                                && lines[i].code_language == Some(lang)
                            {
                                if i > run_start {
                                    combined.push('\n');
                                }
                                combined.push_str(&lines[i].plain_text());
                                i += 1;
                            }
                            if !combined.is_empty() {
                                let doc = Document::from_text_with_language(&combined, lang);
                                let highlighted =
                                    highlighter.highlight_line_spans(&doc, 0..(i - run_start));
                                for (offset, line_spans) in highlighted.into_iter().enumerate() {
                                    if !line_spans.is_empty() {
                                        code_spans[run_start + offset] = Some(line_spans);
                                    }
                                }
                            }
                        } else {
                            i += 1;
                        }
                    }
                    self.hover_cache = Some(HoverRenderCache {
                        generation: hover_tooltip.generation,
                        chars_per_line: layout.chars_per_line,
                        lines,
                        code_spans,
                    });
                }
                let cache = self.hover_cache.as_ref().unwrap();
                let lines = &cache.lines;
                let start = layout.start_line.min(lines.len());
                let end = (start + layout.visible_lines).min(lines.len());
                let visible = &lines[start..end];

                let border_color = resolved_theme.border.to_gpu_rgba(self.surface_is_srgb);
                let surface_color = resolved_theme.surface.to_gpu_rgba(self.surface_is_srgb);
                let canvas_color = resolved_theme.canvas_bg.to_gpu_rgba(self.surface_is_srgb);
                let accent_color = if layout.is_error_diagnostic {
                    resolved_theme.diag_error.to_gpu_rgba(self.surface_is_srgb)
                } else {
                    resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb)
                };
                modal_quads.push(QuadInstance::new(layout.border_rect_px, border_color));
                let inner = [
                    layout.border_rect_px[0] + scale,
                    layout.border_rect_px[1] + scale,
                    (layout.border_rect_px[2] - 2.0 * scale).max(1.0),
                    (layout.border_rect_px[3] - 2.0 * scale).max(1.0),
                ];
                modal_quads.push(QuadInstance::new(inner, surface_color));
                modal_quads.push(QuadInstance::new(layout.accent_rect_px, accent_color));

                let line_h_logical = layout.line_height_px / scale;
                let content_chars_capacity = layout.chars_per_line.max(8);
                let mut text = String::new();
                let mut spans: Vec<(Range<usize>, Attrs)> = Vec::new();
                let default_color = resolved_theme.text_primary;

                for (row_idx, display_line) in visible.iter().enumerate() {
                    if row_idx > 0 {
                        text.push('\n');
                    }
                    let row_y = layout.content_rect_px[1] + row_idx as f32 * layout.line_height_px;
                    if display_line.is_divider {
                        modal_quads.push(QuadInstance::new(
                            [
                                layout.content_rect_px[0],
                                row_y + layout.line_height_px * 0.5,
                                layout.content_rect_px[2],
                                scale,
                            ],
                            border_color,
                        ));
                        continue;
                    }
                    if display_line.is_code_block {
                        modal_quads.push(QuadInstance::new(
                            [
                                layout.content_rect_px[0] - 2.0 * scale,
                                row_y,
                                layout.content_rect_px[2] + 4.0 * scale,
                                layout.line_height_px,
                            ],
                            canvas_color,
                        ));
                    }
                    // Inline code subtle backgrounds.
                    let mut char_pos = 0usize;
                    for span in &display_line.spans {
                        let span_len = span.text.chars().count();
                        if span.style == HoverInlineStyle::InlineCode && span_len > 0 {
                            modal_quads.push(QuadInstance::new(
                                [
                                    layout.content_rect_px[0]
                                        + char_pos as f32 * cell_w_logical * scale,
                                    row_y,
                                    span_len as f32 * cell_w_logical * scale,
                                    layout.line_height_px,
                                ],
                                canvas_color,
                            ));
                        }
                        char_pos += span_len;
                    }
                    let text_start = text.len();
                    if display_line.is_code_block {
                        let code_text = display_line.plain_text();
                        text.push_str(&code_text);
                        let text_end = text.len();
                        let line_idx = start + row_idx;
                        if let Some(Some(line_spans)) = cache.code_spans.get(line_idx)
                            && !code_text.is_empty()
                        {
                            for (range, kind) in line_spans {
                                if let (Some(s), Some(e)) = (
                                    text_start.checked_add(range.start),
                                    text_start.checked_add(range.end),
                                ) && e <= text_end
                                {
                                    spans.push((
                                        s..e,
                                        Attrs::new().family(Family::Monospace).color(
                                            resolved_theme.highlight_color(*kind).to_glyphon(),
                                        ),
                                    ));
                                }
                            }
                        } else if text_end > text_start {
                            spans.push((
                                text_start..text_end,
                                Attrs::new()
                                    .family(Family::Monospace)
                                    .color(default_color.to_glyphon()),
                            ));
                        }
                    } else {
                        for span in &display_line.spans {
                            let s = text.len();
                            text.push_str(&span.text);
                            let e = text.len();
                            if e <= s {
                                continue;
                            }
                            let color = if let Some(sev) = display_line.diagnostic {
                                if sev == DiagnosticSeverity::Error {
                                    resolved_theme.diag_error
                                } else {
                                    resolved_theme.accent
                                }
                            } else {
                                match span.style {
                                    HoverInlineStyle::Plain => default_color,
                                    HoverInlineStyle::Bold => default_color,
                                    HoverInlineStyle::InlineCode => resolved_theme.accent_soft,
                                }
                            };
                            let mut attrs = Attrs::new()
                                .family(Family::Monospace)
                                .color(color.to_glyphon());
                            if span.style == HoverInlineStyle::Bold {
                                attrs = attrs.weight(Weight::BOLD);
                            }
                            spans.push((s..e, attrs));
                        }
                    }
                }
                let content_logical_w = (layout.content_rect_px[2] / scale).max(1.0);
                let content_logical_h =
                    (layout.visible_lines as f32 * line_h_logical).max(line_h_logical);
                self.hover_buffer
                    .set_size(Some(content_logical_w), Some(content_logical_h));
                if spans.is_empty() {
                    let attrs = Attrs::new()
                        .family(Family::Monospace)
                        .color(default_color.to_glyphon());
                    self.hover_buffer
                        .set_size(Some(content_chars_capacity as f32), Some(line_h_logical));
                    self.hover_buffer
                        .set_text(&text, &attrs, Shaping::Advanced, None);
                } else {
                    self.hover_buffer.set_rich_text(
                        spans
                            .iter()
                            .map(|(range, attrs)| (&text[range.clone()], attrs.clone())),
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(default_color.to_glyphon()),
                        Shaping::Advanced,
                        None,
                    );
                }
                self.hover_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.hover_buffer,
                    left: layout.content_rect_px[0],
                    top: layout.content_rect_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.content_bounds_px[0],
                        top: layout.content_bounds_px[1],
                        right: layout.content_bounds_px[2],
                        bottom: layout.content_bounds_px[3],
                    },
                    default_color: default_color.to_glyphon(),
                    custom_glyphs: &[],
                });
            } else {
                self.hover_cache = None;
            }

            // Unsaved-changes confirm modal (flat surface card, 1px border, 2px top accent bar).
            if let Some(modal) = confirm_modal {
                let lines = modal.display_lines();
                let layout = ConfirmModalLayout::compute(
                    metrics.screen_w_px,
                    metrics.screen_h_px,
                    scale,
                    lines.len(),
                );
                let backdrop_color = ThemeColor::rgba(
                    resolved_theme.canvas_bg.r,
                    resolved_theme.canvas_bg.g,
                    resolved_theme.canvas_bg.b,
                    153,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                let modal_accent_color = resolved_theme
                    .diag_warning
                    .to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(layout.backdrop_rect_px, backdrop_color));
                modal_quads.push(QuadInstance::new(layout.border_rect_px, border_color));
                modal_quads.push(QuadInstance::new(layout.panel_rect_px, surface_color));
                modal_quads.push(QuadInstance::new(
                    layout.top_accent_rect_px,
                    modal_accent_color,
                ));

                let max_logical_w = (layout.max_text_w_px / scale).max(60.0);
                self.confirm_title_buffer
                    .set_size(Some(max_logical_w), Some(28.0));
                self.confirm_title_buffer.set_text(
                    &modal.title,
                    &default_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.confirm_title_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.confirm_title_buffer,
                    left: layout.title_origin_px[0],
                    top: layout.title_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });

                let list_text = lines.join("\n");
                let list_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_secondary.to_glyphon());
                let list_logical_h = (lines.len().max(1) as f32) * 22.0 + 4.0;
                self.confirm_list_buffer
                    .set_size(Some(max_logical_w), Some(list_logical_h));
                self.confirm_list_buffer
                    .set_text(&list_text, &list_attrs, Shaping::Advanced, None);
                self.confirm_list_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.confirm_list_buffer,
                    left: layout.list_origin_px[0],
                    top: layout.list_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    },
                    default_color: resolved_theme.text_secondary.to_glyphon(),
                    custom_glyphs: &[],
                });

                let hints_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.accent_soft.to_glyphon());
                self.confirm_hints_buffer
                    .set_size(Some(max_logical_w), Some(22.0));
                self.confirm_hints_buffer.set_text(
                    modal.hints_text(),
                    &hints_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.confirm_hints_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.confirm_hints_buffer,
                    left: layout.hints_origin_px[0],
                    top: layout.hints_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    },
                    default_color: resolved_theme.accent_soft.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            // Inline path input (Save As / Open Folder) matching PaletteState flat styling.
            if let Some(input) = path_input {
                let layout =
                    PathInputLayout::compute(metrics.screen_w_px, metrics.screen_h_px, scale);
                let accent_gpu = resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, accent_gpu));
                modal_quads.push(QuadInstance::new(layout.panel_rect_px, surface_color));
                modal_quads.push(QuadInstance::new(layout.divider_rect_px, border_color));

                let max_logical_w = (layout.max_text_w_px / scale).max(60.0);
                let label_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(resolved_theme.text_muted.to_glyphon());
                self.path_label_buffer
                    .set_size(Some(max_logical_w), Some(18.0));
                self.path_label_buffer.set_text(
                    input.prompt_label(),
                    &label_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.path_label_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.path_label_buffer,
                    left: layout.label_origin_px[0],
                    top: layout.label_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    },
                    default_color: resolved_theme.text_muted.to_glyphon(),
                    custom_glyphs: &[],
                });

                let display_val = format!("{}|", input.value);
                self.path_input_buffer
                    .set_size(Some(max_logical_w), Some(LINE_HEIGHT_LOGICAL));
                self.path_input_buffer.set_text(
                    &display_val,
                    &default_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.path_input_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.path_input_buffer,
                    left: layout.input_origin_px[0],
                    top: layout.input_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });

                let (footer_text, footer_color) = if let Some(ref err) = input.error {
                    (err.as_str(), resolved_theme.diag_error)
                } else {
                    (input.hints_text(), resolved_theme.text_muted)
                };
                let footer_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(footer_color.to_glyphon());
                self.path_footer_buffer
                    .set_size(Some(max_logical_w), Some(18.0));
                self.path_footer_buffer.set_text(
                    footer_text,
                    &footer_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.path_footer_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.path_footer_buffer,
                    left: layout.footer_origin_px[0],
                    top: layout.footer_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    },
                    default_color: footer_color.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            // Signature Help floating card.
            if aux.signature_help.visible && pane_count > 0 {
                let pane_idx = aux.signature_help.pane_id.min(pane_count.saturating_sub(1));
                let pane = synced_panes[pane_idx]
                    .as_ref()
                    .map_or(&pane_rects[pane_idx], |s| &s.effective_pane_rect);
                let (line, col) = aux.signature_help.anchor_pos;
                let line_str = panes[pane_idx].doc.line_str(line);
                let anchor = view
                    .caret_rect_px_in_pane_scrolled_for_line(
                        panes[pane_idx].scroll_y,
                        panes[pane_idx].scroll_x,
                        pane,
                        line,
                        col,
                        col as f32 * cell_w_logical,
                        cell_w_logical,
                        panes[pane_idx].fold_map,
                        panes[pane_idx].inlay_hints,
                        line_str.as_deref(),
                    )
                    .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 24.0, 4.0, 18.0]);
                let layout = aux.signature_help.layout(anchor, pane.editor, scale);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, border_color));
                modal_quads.push(QuadInstance::new(layout.panel_rect_px, surface_color));
                if let Some(hl_rect) = layout.active_param_highlight_rect_px {
                    let hl_color = ThemeColor::rgba(
                        resolved_theme.accent.r,
                        resolved_theme.accent.g,
                        resolved_theme.accent.b,
                        56,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    modal_quads.push(QuadInstance::new(hl_rect, hl_color));
                }
                if let Some(sig) = aux.signature_help.active_signature_info() {
                    let sig_w = (layout.signature_max_w_px / scale).max(1.0);
                    let mut text = sig.label.clone();
                    if let Some(cnt) = aux.signature_help.signature_counter_label() {
                        text.push_str(&format!(" ({cnt})"));
                    }
                    self.signature_help_buffer
                        .set_size(Some(sig_w), Some(LINE_HEIGHT_LOGICAL));
                    self.signature_help_buffer.set_text(
                        &text,
                        &default_attrs,
                        Shaping::Advanced,
                        None,
                    );
                    self.signature_help_buffer
                        .shape_until_scroll(&mut self.font_system, false);
                    let bounds = TextBounds {
                        left: layout.panel_bounds_px[0],
                        top: layout.panel_bounds_px[1],
                        right: layout.panel_bounds_px[2],
                        bottom: layout.panel_bounds_px[3],
                    };
                    modal_areas.push(TextArea {
                        buffer: &self.signature_help_buffer,
                        left: layout.signature_origin_px[0],
                        top: layout.signature_origin_px[1],
                        scale,
                        bounds,
                        default_color: resolved_theme.text_primary.to_glyphon(),
                        custom_glyphs: &[],
                    });
                    if let Some(doc_origin) = layout.doc_origin_px {
                        let max_chars = (layout.doc_max_w_px / (cell_w_logical * scale))
                            .floor()
                            .max(12.0) as usize;
                        let doc_text = aux.signature_help.doc_lines(max_chars).join("\n");
                        let doc_w = (layout.doc_max_w_px / scale).max(1.0);
                        let doc_h = (layout.visible_doc_lines.max(1) as f32) * LINE_HEIGHT_LOGICAL;
                        self.signature_doc_buffer.set_size(Some(doc_w), Some(doc_h));
                        self.signature_doc_buffer.set_text(
                            &doc_text,
                            &muted_attrs,
                            Shaping::Advanced,
                            None,
                        );
                        self.signature_doc_buffer
                            .shape_until_scroll(&mut self.font_system, false);
                        modal_areas.push(TextArea {
                            buffer: &self.signature_doc_buffer,
                            left: doc_origin[0],
                            top: doc_origin[1],
                            scale,
                            bounds,
                            default_color: resolved_theme.text_muted.to_glyphon(),
                            custom_glyphs: &[],
                        });
                    }
                }
            }

            // Peek Definition / References floating card.
            if aux.peek_widget.is_visible() && pane_count > 0 {
                let pane = synced_panes[active_pane_idx]
                    .as_ref()
                    .map_or(&pane_rects[active_pane_idx], |s| &s.effective_pane_rect);
                let line_str = panes[active_pane_idx]
                    .doc
                    .line_str(aux.peek_widget.anchor_line);
                let anchor = view
                    .caret_rect_px_in_pane_scrolled_for_line(
                        panes[active_pane_idx].scroll_y,
                        panes[active_pane_idx].scroll_x,
                        pane,
                        aux.peek_widget.anchor_line,
                        aux.peek_widget.anchor_col,
                        aux.peek_widget.anchor_col as f32 * cell_w_logical,
                        cell_w_logical,
                        panes[active_pane_idx].fold_map,
                        panes[active_pane_idx].inlay_hints,
                        line_str.as_deref(),
                    )
                    .unwrap_or([pane.editor[0] + 8.0, pane.editor[1] + 24.0, 4.0, 18.0]);
                let layout = aux.peek_widget.layout(anchor, pane.editor, scale);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, accent_color));
                modal_quads.push(QuadInstance::new(layout.card_rect_px, surface_color));
                modal_quads.push(QuadInstance::new(layout.header_rect_px, canvas_bg_color));
                modal_quads.push(QuadInstance::new(
                    layout.header_border_rect_px,
                    border_color,
                ));
                modal_quads.push(QuadInstance::new(layout.divider_rect_px, border_color));
                if let Some(hl) = layout.target_line_highlight_rect_px {
                    let hl_color = ThemeColor::rgba(
                        resolved_theme.accent.r,
                        resolved_theme.accent.g,
                        resolved_theme.accent.b,
                        42,
                    )
                    .to_gpu_rgba(self.surface_is_srgb);
                    modal_quads.push(QuadInstance::new(hl, hl_color));
                }
                if let Some(sel_row) = layout.selected_row_rect_px {
                    modal_quads.push(QuadInstance::new(sel_row, border_color));
                }

                let header_w = (layout.header_rect_px[2] / scale).max(1.0);
                self.peek_header_buffer
                    .set_size(Some(header_w), Some(LINE_HEIGHT_LOGICAL));
                self.peek_header_buffer.set_text(
                    &aux.peek_widget.title_label(),
                    &accent_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.peek_header_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.peek_header_buffer,
                    left: layout.header_rect_px[0] + (8.0 * scale).round(),
                    top: layout.header_rect_px[1]
                        + ((layout.header_rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                    scale,
                    bounds: TextBounds {
                        left: layout.header_rect_px[0].round() as i32,
                        top: layout.header_rect_px[1].round() as i32,
                        right: (layout.header_rect_px[0] + layout.header_rect_px[2]).round() as i32,
                        bottom: (layout.header_rect_px[1] + layout.header_rect_px[3]).round()
                            as i32,
                    },
                    default_color: resolved_theme.accent.to_glyphon(),
                    custom_glyphs: &[],
                });

                let preview_lines = aux
                    .peek_widget
                    .visible_preview_lines(layout.visible_preview_lines);
                let mut prev_text = String::new();
                for (i, (doc_line, text, _)) in preview_lines.iter().enumerate() {
                    if i > 0 {
                        prev_text.push('\n');
                    }
                    prev_text.push_str(&format!("{:>4} {text}", doc_line + 1));
                }
                let prev_w = (layout.preview_rect_px[2] / scale).max(1.0);
                let prev_h = (layout.preview_rect_px[3] / scale).max(LINE_HEIGHT_LOGICAL);
                self.peek_preview_buffer
                    .set_size(Some(prev_w), Some(prev_h));
                self.peek_preview_buffer.set_text(
                    &prev_text,
                    &default_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.peek_preview_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.peek_preview_buffer,
                    left: layout.preview_origin_px[0],
                    top: layout.preview_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.preview_bounds_px[0],
                        top: layout.preview_bounds_px[1],
                        right: layout.preview_bounds_px[2],
                        bottom: layout.preview_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });

                let visible_targets = aux.peek_widget.visible_targets(layout.visible_target_rows);
                let mut list_text = String::new();
                for (i, (_idx, item)) in visible_targets.iter().enumerate() {
                    if i > 0 {
                        list_text.push('\n');
                    }
                    list_text.push_str(&item.label);
                }
                let list_w = (layout.list_rect_px[2] / scale).max(1.0);
                let list_h = (layout.list_rect_px[3] / scale).max(LINE_HEIGHT_LOGICAL);
                self.peek_list_buffer.set_size(Some(list_w), Some(list_h));
                self.peek_list_buffer
                    .set_text(&list_text, &default_attrs, Shaping::Advanced, None);
                self.peek_list_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.peek_list_buffer,
                    left: layout.list_rect_px[0] + (8.0 * scale).round(),
                    top: layout.list_first_row_y_px,
                    scale,
                    bounds: TextBounds {
                        left: layout.list_bounds_px[0],
                        top: layout.list_bounds_px[1],
                        right: layout.list_bounds_px[2],
                        bottom: layout.list_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            // Call / Type Hierarchy popup.
            if aux.hierarchy_popup.is_visible() {
                let layout = aux
                    .hierarchy_popup
                    .layout([0.0, 0.0, metrics.screen_w_px, metrics.screen_h_px], scale);
                modal_quads.push(QuadInstance::new(layout.border_rect_px, accent_color));
                modal_quads.push(QuadInstance::new(layout.panel_rect_px, surface_color));
                modal_quads.push(QuadInstance::new(layout.header_rect_px, canvas_bg_color));
                modal_quads.push(QuadInstance::new(
                    layout.header_border_rect_px,
                    border_color,
                ));
                modal_quads.push(QuadInstance::new(
                    layout.active_tab_underline_rect_px,
                    accent_color,
                ));
                if let Some(sel_rect) = layout.selected_row_rect_px {
                    modal_quads.push(QuadInstance::new(sel_rect, border_color));
                }

                let panel_bounds = TextBounds {
                    left: layout.panel_bounds_px[0],
                    top: layout.panel_bounds_px[1],
                    right: layout.panel_bounds_px[2],
                    bottom: layout.panel_bounds_px[3],
                };
                let hdr_w = (layout.header_rect_px[2] / scale).max(1.0);
                let hdr_y = layout.header_rect_px[1]
                    + ((layout.header_rect_px[3] - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
                self.hierarchy_header_buffer
                    .set_size(Some(hdr_w), Some(LINE_HEIGHT_LOGICAL));
                self.hierarchy_header_buffer.set_text(
                    &aux.hierarchy_popup.title(),
                    &accent_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.hierarchy_header_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.hierarchy_header_buffer,
                    left: layout.header_rect_px[0] + (10.0 * scale).round(),
                    top: hdr_y,
                    scale,
                    bounds: panel_bounds,
                    default_color: resolved_theme.accent.to_glyphon(),
                    custom_glyphs: &[],
                });

                let dirs = [
                    HierarchyDirection::IncomingOrSupertypes,
                    HierarchyDirection::OutgoingOrSubtypes,
                ];
                for (i, dir) in dirs.into_iter().enumerate() {
                    let rect = layout.direction_tabs_px[i];
                    let tw = (rect[2] / scale).max(1.0);
                    let active = aux.hierarchy_popup.direction == dir;
                    self.hierarchy_tabs_buffers[i].set_size(Some(tw), Some(LINE_HEIGHT_LOGICAL));
                    self.hierarchy_tabs_buffers[i].set_text(
                        dir.label(aux.hierarchy_popup.kind),
                        if active { &accent_attrs } else { &muted_attrs },
                        Shaping::Advanced,
                        None,
                    );
                    self.hierarchy_tabs_buffers[i].shape_until_scroll(&mut self.font_system, false);
                }
                for (i, buf) in self.hierarchy_tabs_buffers.iter().enumerate() {
                    let rect = layout.direction_tabs_px[i];
                    modal_areas.push(TextArea {
                        buffer: buf,
                        left: rect[0] + (8.0 * scale).round(),
                        top: hdr_y,
                        scale,
                        bounds: panel_bounds,
                        default_color: resolved_theme.text_muted.to_glyphon(),
                        custom_glyphs: &[],
                    });
                }

                let mut rows_text = String::new();
                if aux.hierarchy_popup.loading {
                    rows_text.push_str("Loading hierarchy...");
                } else if let Some(ref err) = aux.hierarchy_popup.error {
                    rows_text.push_str(err);
                } else {
                    let vis_rows = aux.hierarchy_popup.visible_rows(layout.visible_rows);
                    if vis_rows.is_empty() {
                        rows_text.push_str("No hierarchy entries");
                    } else {
                        for (i, (_idx, row)) in vis_rows.iter().enumerate() {
                            if i > 0 {
                                rows_text.push('\n');
                            }
                            let indent = "  ".repeat(row.depth);
                            let marker = if row.expanded { "▾ " } else { "▸ " };
                            rows_text.push_str(&format!(
                                "{indent}{marker}{} ({}) :{}",
                                row.item.name,
                                row.item.kind_tag,
                                row.item.target.line + 1
                            ));
                        }
                    }
                }
                let list_w = (layout.list_rect_px[2] / scale).max(1.0);
                let list_h = (layout.list_rect_px[3] / scale).max(LINE_HEIGHT_LOGICAL);
                self.hierarchy_list_buffer
                    .set_size(Some(list_w), Some(list_h));
                self.hierarchy_list_buffer.set_text(
                    &rows_text,
                    &default_attrs,
                    Shaping::Advanced,
                    None,
                );
                self.hierarchy_list_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.hierarchy_list_buffer,
                    left: layout.list_rect_px[0] + (10.0 * scale).round(),
                    top: layout.list_first_row_y_px,
                    scale,
                    bounds: TextBounds {
                        left: layout.list_bounds_px[0],
                        top: layout.list_bounds_px[1],
                        right: layout.list_bounds_px[2],
                        bottom: layout.list_bounds_px[3],
                    },
                    default_color: resolved_theme.text_primary.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            // Native Drag-and-Drop overlay (canvas_bg at ~72% alpha + 2px accent inset border).
            if drag_overlay.is_active() {
                let layout =
                    DragOverlayLayout::compute(metrics.screen_w_px, metrics.screen_h_px, scale);
                let veil_color = ThemeColor::rgba(
                    resolved_theme.canvas_bg.r,
                    resolved_theme.canvas_bg.g,
                    resolved_theme.canvas_bg.b,
                    184,
                )
                .to_gpu_rgba(self.surface_is_srgb);
                let accent_gpu = resolved_theme.accent.to_gpu_rgba(self.surface_is_srgb);
                modal_quads.push(QuadInstance::new(layout.veil_rect_px, veil_color));
                modal_quads.push(QuadInstance::new(layout.border_top_px, accent_gpu));
                modal_quads.push(QuadInstance::new(layout.border_bottom_px, accent_gpu));
                modal_quads.push(QuadInstance::new(layout.border_left_px, accent_gpu));
                modal_quads.push(QuadInstance::new(layout.border_right_px, accent_gpu));
                modal_quads.push(QuadInstance::new(layout.pill_border_px, accent_gpu));
                modal_quads.push(QuadInstance::new(layout.pill_rect_px, surface_color));

                let label = drag_overlay.label();
                let label_color = if resolved_theme.is_light {
                    resolved_theme.text_primary
                } else {
                    resolved_theme.accent_soft
                };
                let label_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(label_color.to_glyphon());
                let max_logical_w = (layout.label_max_w_px / scale).max(60.0);
                self.drag_label_buffer
                    .set_size(Some(max_logical_w), Some(LINE_HEIGHT_LOGICAL));
                self.drag_label_buffer.set_text(
                    &label,
                    &label_attrs,
                    Shaping::Advanced,
                    Some(Align::Center),
                );
                self.drag_label_buffer
                    .shape_until_scroll(&mut self.font_system, false);
                modal_areas.push(TextArea {
                    buffer: &self.drag_label_buffer,
                    left: layout.label_origin_px[0],
                    top: layout.label_origin_px[1],
                    scale,
                    bounds: TextBounds {
                        left: layout.pill_rect_px[0].floor() as i32,
                        top: layout.pill_rect_px[1].floor() as i32,
                        right: (layout.pill_rect_px[0] + layout.pill_rect_px[2]).ceil() as i32,
                        bottom: (layout.pill_rect_px[1] + layout.pill_rect_px[3]).ceil() as i32,
                    },
                    default_color: label_color.to_glyphon(),
                    custom_glyphs: &[],
                });
            }

            // Inline Hunk Diff card, Branch Picker, Action Input, and Action Confirm modals.
            {
                let push_modal_text = |font_system: &mut FontSystem,
                                       buffers: &mut Vec<Buffer>,
                                       entries: &mut Vec<ModalTextEntry>,
                                       text: &str,
                                       left: f32,
                                       top: f32,
                                       logical_w: f32,
                                       bounds: TextBounds,
                                       color: ThemeColor,
                                       align: Option<Align>| {
                    if text.is_empty() {
                        return;
                    }
                    let idx = entries.len();
                    if buffers.len() <= idx {
                        let mut buf = Buffer::new(font_system, chrome_metrics);
                        buf.set_wrap(Wrap::None);
                        buffers.push(buf);
                    }
                    let buf = &mut buffers[idx];
                    buf.set_size(Some(logical_w.max(1.0)), Some(LINE_HEIGHT_LOGICAL));
                    buf.set_text(
                        text,
                        &Attrs::new()
                            .family(Family::Monospace)
                            .color(color.to_glyphon()),
                        Shaping::Advanced,
                        align,
                    );
                    buf.shape_until_scroll(font_system, false);
                    entries.push(ModalTextEntry {
                        buf_idx: idx,
                        left,
                        top,
                        bounds,
                        color: color.to_glyphon(),
                    });
                };

                if let Some((inline_state, inline_pane_idx)) = aux.inline_hunk_diff
                    && inline_state.visible
                    && let Some(pane_rect) = synced_panes
                        .get(inline_pane_idx)
                        .and_then(|s| s.as_ref().map(|p| &p.effective_pane_rect))
                        .or_else(|| pane_rects.get(inline_pane_idx))
                {
                    let pane_scroll_y = panes.get(inline_pane_idx).map_or(0.0, |p| p.scroll_y);
                    if let Some(il) =
                        InlineHunkDiffLayout::compute(inline_state, pane_rect, pane_scroll_y, scale)
                    {
                        modal_quads.push(QuadInstance::new(il.border_rect_px, accent_color));
                        modal_quads.push(QuadInstance::new(il.card_rect_px, surface_color));
                        modal_quads.push(QuadInstance::new(il.header_rect_px, canvas_bg_color));
                        for btn in &il.buttons {
                            modal_quads.push(QuadInstance::new(btn.rect_px, border_color));
                        }
                        let add_tint = ThemeColor::rgba(
                            resolved_theme.diff_added.r,
                            resolved_theme.diff_added.g,
                            resolved_theme.diff_added.b,
                            36,
                        )
                        .to_gpu_rgba(self.surface_is_srgb);
                        let del_tint = ThemeColor::rgba(
                            resolved_theme.diff_deleted.r,
                            resolved_theme.diff_deleted.g,
                            resolved_theme.diff_deleted.b,
                            36,
                        )
                        .to_gpu_rgba(self.surface_is_srgb);
                        for line in &il.lines {
                            match line.kind {
                                DiffHunkLineKind::Added => {
                                    modal_quads.push(QuadInstance::new(line.rect_px, add_tint));
                                }
                                DiffHunkLineKind::Removed => {
                                    modal_quads.push(QuadInstance::new(line.rect_px, del_tint));
                                }
                                DiffHunkLineKind::Context => {}
                            }
                        }

                        push_modal_text(
                            &mut self.font_system,
                            &mut self.modal_dynamic_buffers,
                            &mut modal_text_entries,
                            &il.header_title,
                            il.header_title_origin_px[0],
                            il.header_title_origin_px[1],
                            (il.header_title_bounds_px[2] - il.header_title_bounds_px[0]).max(1)
                                as f32
                                / scale,
                            TextBounds {
                                left: il.header_title_bounds_px[0],
                                top: il.header_title_bounds_px[1],
                                right: il.header_title_bounds_px[2],
                                bottom: il.header_title_bounds_px[3],
                            },
                            resolved_theme.accent_soft,
                            None,
                        );
                        for btn in &il.buttons {
                            push_modal_text(
                                &mut self.font_system,
                                &mut self.modal_dynamic_buffers,
                                &mut modal_text_entries,
                                btn.label,
                                btn.text_origin_px[0],
                                btn.text_origin_px[1],
                                (btn.rect_px[2] / scale).max(1.0),
                                TextBounds {
                                    left: btn.bounds_px[0],
                                    top: btn.bounds_px[1],
                                    right: btn.bounds_px[2],
                                    bottom: btn.bounds_px[3],
                                },
                                resolved_theme.text_primary,
                                None,
                            );
                        }
                        let content_bounds = TextBounds {
                            left: il.content_bounds_px[0],
                            top: il.content_bounds_px[1],
                            right: il.content_bounds_px[2],
                            bottom: il.content_bounds_px[3],
                        };
                        let content_w = ((il.content_rect_px[2] / scale) - 32.0).max(20.0);
                        for line in &il.lines {
                            push_modal_text(
                                &mut self.font_system,
                                &mut self.modal_dynamic_buffers,
                                &mut modal_text_entries,
                                &line.line_num_text,
                                line.line_num_origin_px[0],
                                line.line_num_origin_px[1],
                                40.0,
                                content_bounds,
                                resolved_theme.text_muted,
                                None,
                            );
                            let lcolor = match line.kind {
                                DiffHunkLineKind::Added => resolved_theme.diff_added,
                                DiffHunkLineKind::Removed => resolved_theme.diff_deleted,
                                DiffHunkLineKind::Context => resolved_theme.text_primary,
                            };
                            push_modal_text(
                                &mut self.font_system,
                                &mut self.modal_dynamic_buffers,
                                &mut modal_text_entries,
                                &line.text,
                                line.text_origin_px[0],
                                line.text_origin_px[1],
                                content_w,
                                content_bounds,
                                lcolor,
                                None,
                            );
                        }
                    }
                }

                if let Some(ref bp) = aux.branch_picker {
                    let modal_w = (500.0 * scale).min((metrics.screen_w_px - 32.0).max(200.0));
                    let visible_items = bp.items.len().clamp(1, 10);
                    let row_h = (24.0 * scale).round();
                    let header_h = (28.0 * scale).round();
                    let input_h = (28.0 * scale).round();
                    let footer_h = (22.0 * scale).round();
                    let pad = (12.0 * scale).round();
                    let modal_h = pad * 2.0
                        + header_h
                        + input_h
                        + (visible_items as f32 * row_h)
                        + footer_h
                        + 12.0 * scale;
                    let mx = ((metrics.screen_w_px - modal_w) * 0.5).round();
                    let my = (metrics.screen_h_px * 0.14).round();
                    let b_w = 1.0_f32.max(scale.round().min(2.0));
                    modal_quads.push(QuadInstance::new(
                        [mx - b_w, my - b_w, modal_w + b_w * 2.0, modal_h + b_w * 2.0],
                        accent_color,
                    ));
                    modal_quads.push(QuadInstance::new([mx, my, modal_w, modal_h], surface_color));
                    let input_rect = [mx + pad, my + pad + header_h, modal_w - pad * 2.0, input_h];
                    modal_quads.push(QuadInstance::new(input_rect, canvas_bg_color));
                    let bounds = TextBounds {
                        left: mx.round() as i32,
                        top: my.round() as i32,
                        right: (mx + modal_w).round() as i32,
                        bottom: (my + modal_h).round() as i32,
                    };
                    let inner_w_log = ((modal_w - pad * 2.0) / scale).max(20.0);
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        bp.title,
                        mx + pad,
                        my + pad,
                        inner_w_log,
                        bounds,
                        resolved_theme.accent_soft,
                        None,
                    );
                    let (qtext, qcol) = if bp.query.is_empty() {
                        (bp.placeholder, resolved_theme.text_muted)
                    } else {
                        (bp.query, resolved_theme.text_primary)
                    };
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        qtext,
                        input_rect[0] + 6.0 * scale,
                        input_rect[1] + ((input_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                        inner_w_log,
                        bounds,
                        qcol,
                        None,
                    );
                    let list_y = input_rect[1] + input_h + 6.0 * scale;
                    if bp.items.is_empty() {
                        push_modal_text(
                            &mut self.font_system,
                            &mut self.modal_dynamic_buffers,
                            &mut modal_text_entries,
                            "No branches found",
                            mx + pad + 4.0 * scale,
                            list_y,
                            inner_w_log,
                            bounds,
                            resolved_theme.text_muted,
                            None,
                        );
                    } else {
                        let start = bp.selected.saturating_sub(visible_items.saturating_sub(1));
                        for (vi, (name, hint, is_cur)) in
                            bp.items.iter().skip(start).take(visible_items).enumerate()
                        {
                            let idx = start + vi;
                            let ry = list_y + vi as f32 * row_h;
                            let is_sel = idx == bp.selected;
                            if is_sel {
                                modal_quads.push(QuadInstance::new(
                                    [mx + pad, ry, modal_w - pad * 2.0, row_h],
                                    border_color,
                                ));
                                modal_quads.push(QuadInstance::new(
                                    [mx + pad, ry, (2.0 * scale).max(2.0), row_h],
                                    accent_color,
                                ));
                            }
                            let label = if *is_cur {
                                format!("* {name}  {hint}")
                            } else if !hint.is_empty() {
                                format!("  {name}  {hint}")
                            } else {
                                format!("  {name}")
                            };
                            let lcol = if is_sel {
                                resolved_theme.accent_soft
                            } else {
                                resolved_theme.text_primary
                            };
                            push_modal_text(
                                &mut self.font_system,
                                &mut self.modal_dynamic_buffers,
                                &mut modal_text_entries,
                                &label,
                                mx + pad + 6.0 * scale,
                                ry + ((row_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                                inner_w_log,
                                bounds,
                                lcol,
                                None,
                            );
                        }
                    }
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        "Up/Down: select | Enter: switch | Esc: cancel",
                        mx + pad,
                        my + modal_h - pad - footer_h * 0.8,
                        inner_w_log,
                        bounds,
                        resolved_theme.text_muted,
                        None,
                    );
                }

                if let Some(ref ai) = aux.action_input {
                    let modal_w = (460.0 * scale).min((metrics.screen_w_px - 32.0).max(200.0));
                    let pad = (12.0 * scale).round();
                    let modal_h = (118.0 * scale).round();
                    let mx = ((metrics.screen_w_px - modal_w) * 0.5).round();
                    let my = (metrics.screen_h_px * 0.18).round();
                    let b_w = 1.0_f32.max(scale.round().min(2.0));
                    modal_quads.push(QuadInstance::new(
                        [mx - b_w, my - b_w, modal_w + b_w * 2.0, modal_h + b_w * 2.0],
                        accent_color,
                    ));
                    modal_quads.push(QuadInstance::new([mx, my, modal_w, modal_h], surface_color));
                    let input_y = my + pad + 26.0 * scale;
                    let input_h = 28.0 * scale;
                    let input_rect = [mx + pad, input_y, modal_w - pad * 2.0, input_h];
                    modal_quads.push(QuadInstance::new(input_rect, canvas_bg_color));
                    let bounds = TextBounds {
                        left: mx.round() as i32,
                        top: my.round() as i32,
                        right: (mx + modal_w).round() as i32,
                        bottom: (my + modal_h).round() as i32,
                    };
                    let inner_w_log = ((modal_w - pad * 2.0) / scale).max(20.0);
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        ai.title,
                        mx + pad,
                        my + pad,
                        inner_w_log,
                        bounds,
                        resolved_theme.accent_soft,
                        None,
                    );
                    let (vstr, vcol) = if ai.value.is_empty() {
                        (ai.placeholder, resolved_theme.text_muted)
                    } else {
                        (ai.value, resolved_theme.text_primary)
                    };
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        vstr,
                        input_rect[0] + 6.0 * scale,
                        input_rect[1] + ((input_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0),
                        inner_w_log,
                        bounds,
                        vcol,
                        None,
                    );
                    let (footer, fcol) = if let Some(err) = ai.error {
                        (err, resolved_theme.diag_error)
                    } else {
                        (ai.hint, resolved_theme.text_muted)
                    };
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        footer,
                        mx + pad,
                        input_rect[1] + input_h + 10.0 * scale,
                        inner_w_log,
                        bounds,
                        fcol,
                        None,
                    );
                }

                if let Some(ref ac) = aux.action_confirm {
                    let modal_w = (480.0 * scale).min((metrics.screen_w_px - 32.0).max(200.0));
                    let pad = (14.0 * scale).round();
                    let modal_h = (128.0 * scale).round();
                    let mx = ((metrics.screen_w_px - modal_w) * 0.5).round();
                    let my = (metrics.screen_h_px * 0.22).round();
                    let b_w = 1.0_f32.max(scale.round().min(2.0));
                    modal_quads.push(QuadInstance::new(
                        [mx - b_w, my - b_w, modal_w + b_w * 2.0, modal_h + b_w * 2.0],
                        accent_color,
                    ));
                    modal_quads.push(QuadInstance::new([mx, my, modal_w, modal_h], surface_color));
                    let btn_w = (120.0 * scale).round();
                    let btn_h = (26.0 * scale).round();
                    let btn_y = my + modal_h - pad - btn_h;
                    let confirm_rect = [mx + modal_w - pad - btn_w, btn_y, btn_w, btn_h];
                    let cancel_rect = [confirm_rect[0] - 8.0 * scale - btn_w, btn_y, btn_w, btn_h];
                    modal_quads.push(QuadInstance::new(cancel_rect, border_color));
                    modal_quads.push(QuadInstance::new(confirm_rect, accent_color));
                    let bounds = TextBounds {
                        left: mx.round() as i32,
                        top: my.round() as i32,
                        right: (mx + modal_w).round() as i32,
                        bottom: (my + modal_h).round() as i32,
                    };
                    let inner_w_log = ((modal_w - pad * 2.0) / scale).max(20.0);
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        ac.title,
                        mx + pad,
                        my + pad,
                        inner_w_log,
                        bounds,
                        resolved_theme.accent_soft,
                        None,
                    );
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        ac.message,
                        mx + pad,
                        my + pad + 26.0 * scale,
                        inner_w_log,
                        bounds,
                        resolved_theme.text_primary,
                        None,
                    );
                    let btn_v = ((btn_h - LINE_HEIGHT_LOGICAL * scale) * 0.5).max(0.0);
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        ac.cancel_label,
                        cancel_rect[0],
                        cancel_rect[1] + btn_v,
                        (btn_w / scale).max(1.0),
                        bounds,
                        resolved_theme.text_primary,
                        Some(Align::Center),
                    );
                    push_modal_text(
                        &mut self.font_system,
                        &mut self.modal_dynamic_buffers,
                        &mut modal_text_entries,
                        ac.confirm_label,
                        confirm_rect[0],
                        confirm_rect[1] + btn_v,
                        (btn_w / scale).max(1.0),
                        bounds,
                        resolved_theme.canvas_bg,
                        Some(Align::Center),
                    );
                }

                self.modal_dynamic_buffers
                    .truncate(modal_text_entries.len().max(24));
            }
            for entry in &modal_text_entries {
                modal_areas.push(TextArea {
                    buffer: &self.modal_dynamic_buffers[entry.buf_idx],
                    left: entry.left,
                    top: entry.top,
                    scale,
                    bounds: entry.bounds,
                    default_color: entry.color,
                    custom_glyphs: &[],
                });
            }

            self.modal_quad_pipeline.prepare(
                &self.device,
                &self.queue,
                metrics.screen_w_px,
                metrics.screen_h_px,
                &modal_quads,
            );
            if let Err(err) = self.modal_text_renderer.prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &self.viewport,
                modal_areas,
                &mut self.swash_cache,
            ) {
                return RenderOutcome::Fatal(format!("glyphon modal prepare error: {err:?}"));
            }
        }

        let texture_view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("lumen_render_encoder"),
            });

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("lumen_main_pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &texture_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(
                            resolved_theme.canvas_bg.to_wgpu_color(self.surface_is_srgb),
                        ),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            self.quad_pipeline.render(&mut pass);
            if let Err(err) = self
                .text_renderer
                .render(&self.atlas, &self.viewport, &mut pass)
            {
                return RenderOutcome::Fatal(format!("glyphon render error: {err:?}"));
            }

            if has_modals {
                self.modal_quad_pipeline.render(&mut pass);
                if let Err(err) =
                    self.modal_text_renderer
                        .render(&self.atlas, &self.viewport, &mut pass)
                {
                    return RenderOutcome::Fatal(format!("glyphon modal render error: {err:?}"));
                }
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        self.queue.present(frame);
        self.quads_scratch = quads;
        self.frame_count = self.frame_count.wrapping_add(1);
        if self.frame_count.is_multiple_of(120) {
            self.atlas.trim();
        }

        RenderOutcome::Rendered
    }
}

fn icon_role_color(role: IconColorRole, theme: &ResolvedTheme) -> ThemeColor {
    match role {
        IconColorRole::Accent => theme.accent,
        IconColorRole::Keyword => theme.syntax_keyword,
        IconColorRole::String => theme.syntax_string,
        IconColorRole::Function => theme.syntax_function,
        IconColorRole::Type => theme.syntax_type,
        IconColorRole::Number => theme.syntax_number,
        IconColorRole::Muted => theme.text_muted,
        IconColorRole::Error => theme.diag_error,
        IconColorRole::Warning => theme.diag_warning,
        IconColorRole::Info => theme.accent,
    }
}

fn git_status_color(kind: GitFileStatusKind, theme: &ResolvedTheme) -> ThemeColor {
    match kind {
        GitFileStatusKind::Added => theme.diff_added,
        GitFileStatusKind::Modified | GitFileStatusKind::Renamed => theme.diff_modified,
        GitFileStatusKind::Deleted => theme.diff_deleted,
        GitFileStatusKind::Untracked => theme.git_untracked,
        GitFileStatusKind::Conflicted => theme.git_conflicted,
    }
}

fn measure_cursor_advance(
    buffer: &Buffer,
    visible_line_idx: usize,
    byte_offset: usize,
    cursor_col: usize,
    cell_w_logical: f32,
) -> f32 {
    if byte_offset == 0 {
        return 0.0;
    }

    for run in buffer.layout_runs() {
        if run.line_i != visible_line_idx {
            continue;
        }
        if run.glyphs.is_empty() {
            return cursor_col as f32 * cell_w_logical;
        }
        let mut advance = 0.0f32;
        for glyph in run.glyphs {
            if byte_offset >= glyph.end {
                advance = advance.max(glyph.x + glyph.w);
            } else if byte_offset > glyph.start && glyph.end > glyph.start {
                let frac = (byte_offset - glyph.start) as f32 / (glyph.end - glyph.start) as f32;
                advance = advance.max(glyph.x + glyph.w * frac);
            }
        }
        return advance;
    }

    cursor_col as f32 * cell_w_logical
}

fn measure_buffer_line_width(buffer: &Buffer, text: &str, cell_w_logical: f32) -> f32 {
    for run in buffer.layout_runs() {
        if run.line_i == 0 {
            let mut max_x = 0.0f32;
            for glyph in run.glyphs {
                max_x = max_x.max(glyph.x + glyph.w);
            }
            if max_x > 0.0 {
                return max_x;
            }
            break;
        }
    }
    text.chars().count() as f32 * cell_w_logical
}

fn measure_buffer_max_width(buffer: &Buffer) -> f32 {
    let mut max_w = 0.0f32;
    for run in buffer.layout_runs() {
        let mut line_min_x = f32::INFINITY;
        let mut line_max_x = 0.0f32;
        for glyph in run.glyphs {
            line_min_x = line_min_x.min(glyph.x);
            line_max_x = line_max_x.max(glyph.x + glyph.w);
        }
        if line_min_x.is_finite() {
            max_w = max_w.max((line_max_x - line_min_x).max(0.0));
        }
    }
    max_w
}
