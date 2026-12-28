use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use glyphon::{
    Attrs, Buffer, Cache, ColorMode, Family, FontSystem, Metrics, Resolution, Shaping, Style,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport, Weight, Wrap,
    cosmic_text::Align,
};
use lumen_core::{
    DiagnosticItem, DiagnosticSeverity, DiffMarkers, Document, FileTree, HighlightKind,
    LineDiffKind, Selection, SyntaxHighlighter, TabInfo, utf16_to_char_col,
};
use lumen_term::TermSnapshot;
use lumen_ui::code_action_popup::CodeActionPopupState;
use lumen_ui::rename_popup::RenamePopupState;
use winit::event_loop::OwnedDisplayHandle;
use winit::window::Window;

use crate::quad_pipeline::{QuadInstance, QuadPipeline};
use lumen_ui::completion_popup::CompletionPopupState;
use lumen_ui::confirm_modal::{ConfirmModalLayout, ConfirmModalState};
use lumen_ui::drag_overlay::{DragOverlayLayout, DragOverlayState};
use lumen_ui::editor_view::{
    self, ChooserLayout, EditorHScrollbarLayout, EditorScrollbarLayout, EditorView,
    FONT_SIZE_LOGICAL, FocusTarget, GUTTER_DIFF_BAR_W_LOGICAL, GUTTER_DIFF_DELETE_TICK_H_LOGICAL,
    GUTTER_DIFF_DELETE_TICK_W_LOGICAL, GUTTER_PAD_X_LOGICAL, LINE_HEIGHT_LOGICAL, LayoutMetrics,
    LspStatus, PaneRect, SCROLL_BUFFER_LINES, STATUS_TEXT_PAD_X_LOGICAL, TOP_PAD_LOGICAL,
};
use lumen_ui::hover_tooltip::{HoverDisplayLine, HoverInlineStyle, HoverTooltipState};
use lumen_ui::palette::{PaletteMode, PaletteState};
use lumen_ui::path_input::{PathInputLayout, PathInputState};
use lumen_ui::project_search_ui::{
    ProjectSearchLayout, ProjectSearchPanelState, SearchResultRow, SidebarMode,
    SidebarModeSwitcherLayout,
};
use lumen_ui::projects_panel::{ProjectsPanelLayout, ProjectsPanelState};
use lumen_ui::search_overlay::SearchOverlayState;
use lumen_ui::sidebar::{SidebarLayout, SidebarRowRole};
use lumen_ui::tabs::{SplitBadgeLayout, TabBarLayout, split_badge_partition};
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
    text_top_px: f32,
    visible_range_start: usize,
    visible_range_end: usize,
    shaped_range_start: usize,
    shaped_range_end: usize,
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
    tab_buffers: Vec<Buffer>,
}

impl PaneRenderBuffers {
    fn new(font_system: &mut FontSystem, text_metrics: Metrics) -> Self {
        let mut gutter_buffer = Buffer::new(font_system, text_metrics);
        let mut editor_buffer = Buffer::new(font_system, text_metrics);
        let mut virtual_text_buffer = Buffer::new(font_system, text_metrics);
        let mut split_badge_buffer = Buffer::new(
            font_system,
            Metrics::new(FONT_SIZE_LOGICAL, LINE_HEIGHT_LOGICAL),
        );
        gutter_buffer.set_wrap(Wrap::None);
        editor_buffer.set_wrap(Wrap::None);
        virtual_text_buffer.set_wrap(Wrap::None);
        split_badge_buffer.set_wrap(Wrap::None);
        Self {
            gutter_buffer,
            editor_buffer,
            virtual_text_buffer,
            split_badge_buffer,
            tab_buffers: Vec::new(),
        }
    }

    fn set_editor_metrics(&mut self, editor_metrics: Metrics) {
        self.editor_buffer.set_metrics(editor_metrics);
        self.gutter_buffer.set_metrics(editor_metrics);
        self.virtual_text_buffer.set_metrics(editor_metrics);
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
    sidebar_switcher_buffers: [Buffer; 3],
    sidebar_row_buffers: Vec<Buffer>,
    projects_save_btn_buffer: Buffer,
    projects_status_buffer: Buffer,
    projects_delete_buffer: Buffer,
    project_search_input_buffer: Buffer,
    project_search_case_buffer: Buffer,
    project_search_regex_buffer: Buffer,
    project_search_status_buffer: Buffer,
    search_input_buffer: Buffer,
    search_counter_buffer: Buffer,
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
        let mut sw_projects_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut projects_save_btn_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut projects_status_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut projects_delete_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_case_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_regex_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut project_search_status_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_input_buffer = Buffer::new(&mut font_system, text_metrics);
        let mut search_counter_buffer = Buffer::new(&mut font_system, text_metrics);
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
        let mut terminal_measure_buffer = Buffer::new(&mut font_system, text_metrics);

        status_buffer.set_wrap(Wrap::None);
        sw_files_buffer.set_wrap(Wrap::None);
        sw_search_buffer.set_wrap(Wrap::None);
        sw_projects_buffer.set_wrap(Wrap::None);
        projects_save_btn_buffer.set_wrap(Wrap::None);
        projects_status_buffer.set_wrap(Wrap::None);
        projects_delete_buffer.set_wrap(Wrap::None);
        project_search_input_buffer.set_wrap(Wrap::None);
        project_search_case_buffer.set_wrap(Wrap::None);
        project_search_regex_buffer.set_wrap(Wrap::None);
        project_search_status_buffer.set_wrap(Wrap::None);
        search_input_buffer.set_wrap(Wrap::None);
        search_counter_buffer.set_wrap(Wrap::None);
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
            sidebar_switcher_buffers: [sw_files_buffer, sw_search_buffer, sw_projects_buffer],
            sidebar_row_buffers: Vec::new(),
            projects_save_btn_buffer,
            projects_status_buffer,
            projects_delete_buffer,
            project_search_input_buffer,
            project_search_case_buffer,
            project_search_regex_buffer,
            project_search_status_buffer,
            search_input_buffer,
            search_counter_buffer,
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
        pane_rect: &PaneRect,
        view: &EditorView,
        highlighter: &mut SyntaxHighlighter,
        resolved_theme: &ResolvedTheme,
    ) -> (SyncedPaneLayout, Option<String>) {
        let scale = view.scale_factor_f32();
        let line_height_logical = view.line_height_logical();
        let cell_w_logical = view.mono_cell_width_logical();

        let total_lines = input.doc.len_lines();
        let visible_range =
            view.visible_line_range_for_pane(input.scroll_y, pane_rect, total_lines);
        let shaped_range = editor_view::buffered_line_range(
            visible_range.clone(),
            total_lines,
            SCROLL_BUFFER_LINES,
        );
        let gutter_logical_w = (pane_rect.gutter_w_px / scale).max(1.0);
        let pane_right_x = pane_rect.editor[0] + pane_rect.editor[2];
        let editor_logical_w = ((pane_right_x - pane_rect.text_origin_x_px).max(1.0)) / scale;
        let (gutter_text, body_text, spans, wrap_layout) = if view.word_wrap() {
            let wrap_cols = editor_view::wrap_cols_for_pane(pane_rect, scale, cell_w_logical);
            let (g, b, s, wl) = editor_view::build_visible_rich_spans_wrapped(
                input.doc,
                shaped_range.clone(),
                highlighter,
                wrap_cols,
            );
            (g, b, s, Some(wl))
        } else {
            let (g, b, s) =
                editor_view::build_visible_rich_spans(input.doc, shaped_range.clone(), highlighter);
            (g, b, s, None)
        };
        let visual_row_count = wrap_layout
            .as_ref()
            .map_or_else(|| shaped_range.len(), |wl| wl.total_visual_rows);
        let editor_logical_h =
            (visual_row_count.max(1) as f32) * line_height_logical + line_height_logical;

        let gutter_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.text_muted.to_glyphon());
        let default_attrs = Attrs::new()
            .family(Family::Monospace)
            .color(resolved_theme.text_primary.to_glyphon());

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
            spans.iter().map(|(range, kind)| {
                (
                    &body_text[range.clone()],
                    Attrs::new()
                        .family(Family::Monospace)
                        .color(resolved_theme.highlight_color(*kind).to_glyphon()),
                )
            }),
            &default_attrs,
            Shaping::Advanced,
            None,
        );
        pb.editor_buffer
            .shape_until_scroll(&mut self.font_system, false);

        let clamped_cursor = input.cursor_char.min(input.doc.len_chars());
        let cursor_line = input.doc.rope().char_to_line(clamped_cursor);
        let mut show_virtual_text = false;
        let mut virtual_text_left_px = 0.0f32;
        let mut virtual_text_top_px = 0.0f32;
        let mut virtual_text_color = resolved_theme.diag_virtual_warning;
        let mut fallback_diag: Option<String> = None;

        if input.is_active_pane
            && !view.word_wrap()
            && let Some(diag) = input.diagnostics.iter().find(|d| d.line == cursor_line)
        {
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

                let vt_width_logical =
                    measure_buffer_line_width(&pb.virtual_text_buffer, &vt_text, cell_w_logical);

                if visible_range.contains(&cursor_line) && shaped_range.contains(&cursor_line) {
                    let visible_line_idx = cursor_line - shaped_range.start;
                    let line_str = input.doc.line_str(cursor_line).unwrap_or_default();
                    let line_char_len = line_str.chars().count();
                    let line_end_logical = measure_cursor_advance(
                        &pb.editor_buffer,
                        visible_line_idx,
                        line_str.len(),
                        line_char_len,
                        cell_w_logical,
                    );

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
                            + (TOP_PAD_LOGICAL + cursor_line as f32 * line_height_logical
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

        let text_top_px =
            view.text_area_top_px_for_pane(input.scroll_y, pane_rect, shaped_range.start);

        (
            SyncedPaneLayout {
                text_top_px,
                visible_range_start: visible_range.start,
                visible_range_end: visible_range.end,
                shaped_range_start: shaped_range.start,
                shaped_range_end: shaped_range.end,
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
                let mut text = editor_view::format_status_bar_with_git_diff(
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
            tab_layouts.push(TabBarLayout::compute_in_rect(
                panes[idx].tabs,
                tabs_rect,
                scale,
            ));
        }

        let switcher_layout = SidebarModeSwitcherLayout::compute(metrics, sidebar_mode);
        let content_top_y_px = switcher_layout
            .as_ref()
            .map_or(metrics.editor_top_y_px, |sw| sw.content_top_y_px());

        let sidebar_layout = if sidebar_mode == SidebarMode::Files {
            SidebarLayout::compute_below_y(file_tree, metrics, active_file, content_top_y_px)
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
            SidebarMode::Files | SidebarMode::Projects => None,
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
            SidebarMode::Files | SidebarMode::Projects => None,
        };
        let sidebar_group_status: String = match sidebar_mode {
            SidebarMode::Search => project_search.status_label(),
            SidebarMode::Files | SidebarMode::Projects => String::new(),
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
                if let Some(bg_rect) = sb.selected_bg_rect_px {
                    quads.push(QuadInstance::new(bg_rect, border_color));
                }
                if let Some(bar_rect) = sb.selected_accent_rect_px {
                    quads.push(QuadInstance::new(bar_rect, accent_color));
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
                }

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
            let files_color = if sidebar_mode == SidebarMode::Files {
                resolved_theme.accent_soft
            } else {
                resolved_theme.text_muted
            };
            let search_color = if sidebar_mode == SidebarMode::Search {
                resolved_theme.accent_soft
            } else {
                resolved_theme.text_muted
            };
            let projects_color = if sidebar_mode == SidebarMode::Projects {
                resolved_theme.accent_soft
            } else {
                resolved_theme.text_muted
            };
            let files_w = ((sw.files_tab_rect_px[2] / scale) - 4.0).max(1.0);
            let search_w = ((sw.search_tab_rect_px[2] / scale) - 4.0).max(1.0);
            let projects_w = ((sw.projects_tab_rect_px[2] / scale) - 4.0).max(1.0);

            self.sidebar_switcher_buffers[0].set_size(Some(files_w), Some(LINE_HEIGHT_LOGICAL));
            self.sidebar_switcher_buffers[0].set_text(
                "Files",
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(files_color.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.sidebar_switcher_buffers[0].shape_until_scroll(&mut self.font_system, false);

            self.sidebar_switcher_buffers[1].set_size(Some(search_w), Some(LINE_HEIGHT_LOGICAL));
            self.sidebar_switcher_buffers[1].set_text(
                "Search",
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(search_color.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.sidebar_switcher_buffers[1].shape_until_scroll(&mut self.font_system, false);

            self.sidebar_switcher_buffers[2].set_size(Some(projects_w), Some(LINE_HEIGHT_LOGICAL));
            self.sidebar_switcher_buffers[2].set_text(
                "Projects",
                &Attrs::new()
                    .family(Family::Monospace)
                    .color(projects_color.to_glyphon()),
                Shaping::Advanced,
                None,
            );
            self.sidebar_switcher_buffers[2].shape_until_scroll(&mut self.font_system, false);
        }

        if let Some(ref sb) = sidebar_layout {
            while self.sidebar_row_buffers.len() < sb.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(sb.rows.len().max(16));
            for (idx, row) in sb.rows.iter().enumerate() {
                let color = match row.role {
                    SidebarRowRole::Directory => resolved_theme.text_secondary,
                    SidebarRowRole::ActiveFile => resolved_theme.accent_soft,
                    SidebarRowRole::File => resolved_theme.text_primary,
                };
                let row_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(color.to_glyphon());
                let row_pad_x = (crate::sidebar::SIDEBAR_PAD_X_LOGICAL * scale).round();
                let row_logical_w =
                    (((metrics.sidebar_w_px - row_pad_x) - row.text_origin_px[0]).max(1.0) / scale)
                        .max(1.0);
                let buf = &mut self.sidebar_row_buffers[idx];
                buf.set_size(Some(row_logical_w), Some(LINE_HEIGHT_LOGICAL));
                buf.set_text(&row.display_text, &row_attrs, Shaping::Advanced, None);
                buf.shape_until_scroll(&mut self.font_system, false);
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

            while self.sidebar_row_buffers.len() < ps.rows.len() {
                let mut buf = Buffer::new(&mut self.font_system, chrome_metrics);
                buf.set_wrap(Wrap::None);
                self.sidebar_row_buffers.push(buf);
            }
            self.sidebar_row_buffers.truncate(ps.rows.len().max(16));

            let all_ps_rows: &[SearchResultRow] =
                sidebar_group_state.map(|state| state.rows()).unwrap_or(&[]);
            for (vis_idx, row_view) in ps.rows.iter().enumerate() {
                let row_logical_w = ((row_view.bounds_px[2] - row_view.bounds_px[0]).max(1) as f32
                    / scale)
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
                            let prefix_chars = line_prefix.chars().count() + before.chars().count();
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

        // 1..6. Per-pane gutters, selections, search highlights, underlines, carets, and tab bars.
        for pane_idx in 0..pane_count {
            let Some(ref synced) = synced_panes[pane_idx] else {
                continue;
            };
            let pane_rect = &pane_rects[pane_idx];
            let input = &panes[pane_idx];
            let pb = &self.pane_buffers[pane_idx];
            let pane_editor_h_px =
                (pane_rect.editor_bottom_y_px - pane_rect.editor_top_y_px).max(0.0);
            let visible_range = synced.visible_range_start..synced.visible_range_end;
            let shaped_range = synced.shaped_range_start..synced.shaped_range_end;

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

                for line in visible_range.clone() {
                    let y_unclipped = pane_rect.editor_top_y_px
                        + (TOP_PAD_LOGICAL + line as f32 * view.line_height_logical()
                            - input.scroll_y)
                            * scale;
                    let y_start = y_unclipped.max(pane_rect.editor_top_y_px);
                    let y_end = (y_unclipped + line_h_px).min(pane_rect.editor_bottom_y_px);
                    if y_end > y_start {
                        match markers.lines.get(&line) {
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
                }

                let del_range_start = visible_range.start.saturating_sub(1);
                for line in del_range_start..visible_range.end {
                    if markers.deleted_after.contains(&line) {
                        let y_unclipped = pane_rect.editor_top_y_px
                            + (TOP_PAD_LOGICAL + line as f32 * view.line_height_logical()
                                - input.scroll_y)
                                * scale;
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
                        visible_range.clone(),
                    )
                })
            {
                if !shaped_range.contains(&seg.line) {
                    continue;
                }
                let line_str = input.doc.line_str(seg.line).unwrap_or_default();
                let line_offset = seg.line - shaped_range.start;
                if let Some(ref wl) = synced.wrap_layout {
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
                let visible_line_idx = line_offset;
                let start_byte = editor_view::line_local_byte_offset(&line_str, seg.col_start);
                let end_byte = editor_view::line_local_byte_offset(&line_str, seg.col_end);
                let start_adv = measure_cursor_advance(
                    &pb.editor_buffer,
                    visible_line_idx,
                    start_byte,
                    seg.col_start,
                    cell_w_logical,
                );
                let mut end_adv = measure_cursor_advance(
                    &pb.editor_buffer,
                    visible_line_idx,
                    end_byte,
                    seg.col_end,
                    cell_w_logical,
                );
                if seg.extends_past_eol {
                    end_adv += cell_w_logical * 0.5;
                }
                if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                    view,
                    pane_rect,
                    input.scroll_y,
                    input.scroll_x,
                    seg.line,
                    start_adv,
                    end_adv,
                ) {
                    quads.push(QuadInstance::new(rect, selection_color));
                }
            }

            if input.is_active_pane
                && focus_target == FocusTarget::Editor
                && !visible_range.is_empty()
            {
                let occurrences = editor_view::compute_selection_occurrence_highlights(
                    input.doc,
                    selections,
                    primary_index,
                    visible_range.clone(),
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
                        if !shaped_range.contains(&occ.line) {
                            continue;
                        }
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
                        let line_offset = occ.line - shaped_range.start;
                        if let Some(ref wl) = synced.wrap_layout {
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
                        let visible_line_idx = line_offset;
                        let start_byte =
                            editor_view::line_local_byte_offset(&cached_line_str, clamped_start);
                        let end_byte =
                            editor_view::line_local_byte_offset(&cached_line_str, clamped_end);
                        let start_adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            visible_line_idx,
                            start_byte,
                            clamped_start,
                            cell_w_logical,
                        );
                        let end_adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            visible_line_idx,
                            end_byte,
                            clamped_end,
                            cell_w_logical,
                        );
                        if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                            view,
                            pane_rect,
                            input.scroll_y,
                            input.scroll_x,
                            occ.line,
                            start_adv,
                            end_adv,
                        ) {
                            push_occ_rect(&mut quads, rect);
                        }
                    }
                }
            }

            if input.show_search_highlights && search_overlay.is_open() && !visible_range.is_empty()
            {
                let matches = search_overlay.matches();
                let start_idx = matches.partition_point(|m| m.line < visible_range.start);
                let active_match_idx = search_overlay.active_index();
                let mut cached_line_idx: Option<usize> = None;
                let mut cached_line_str = String::new();

                for (offset, m) in matches[start_idx..].iter().enumerate() {
                    if m.line >= visible_range.end {
                        break;
                    }
                    if !shaped_range.contains(&m.line) {
                        continue;
                    }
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
                    let line_offset = m.line - shaped_range.start;
                    let match_idx = start_idx + offset;
                    let color = if active_match_idx == Some(match_idx) {
                        search_active_color
                    } else {
                        search_match_color
                    };
                    if let Some(ref wl) = synced.wrap_layout {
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
                    let visible_line_idx = line_offset;
                    let start_byte =
                        editor_view::line_local_byte_offset(&cached_line_str, clamped_start);
                    let end_byte =
                        editor_view::line_local_byte_offset(&cached_line_str, clamped_end);
                    let start_adv = measure_cursor_advance(
                        &pb.editor_buffer,
                        visible_line_idx,
                        start_byte,
                        clamped_start,
                        cell_w_logical,
                    );
                    let end_adv = measure_cursor_advance(
                        &pb.editor_buffer,
                        visible_line_idx,
                        end_byte,
                        clamped_end,
                        cell_w_logical,
                    );
                    if let Some(rect) = editor_view::compute_highlight_rect_px_in_pane_scrolled(
                        view,
                        pane_rect,
                        input.scroll_y,
                        input.scroll_x,
                        m.line,
                        start_adv,
                        end_adv,
                    ) {
                        quads.push(QuadInstance::new(rect, color));
                    }
                }
            }

            for diag in input.diagnostics {
                if !visible_range.contains(&diag.line) || !shaped_range.contains(&diag.line) {
                    continue;
                }
                let line_str = input.doc.line_str(diag.line).unwrap_or_default();
                let line_char_len = line_str.chars().count();
                let clamped_start = diag.col_start.min(line_char_len);
                let clamped_end = diag.col_end.min(line_char_len).max(clamped_start);
                let line_offset = diag.line - shaped_range.start;
                let color = match diag.severity {
                    DiagnosticSeverity::Error => resolved_theme.diag_error,
                    DiagnosticSeverity::Warning => resolved_theme.diag_warning,
                    DiagnosticSeverity::Info | DiagnosticSeverity::Hint => resolved_theme.diag_info,
                };
                if let Some(ref wl) = synced.wrap_layout {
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
                let visible_line_idx = line_offset;
                let start_byte = editor_view::line_local_byte_offset(&line_str, clamped_start);
                let end_byte = editor_view::line_local_byte_offset(&line_str, clamped_end);
                let start_adv = measure_cursor_advance(
                    &pb.editor_buffer,
                    visible_line_idx,
                    start_byte,
                    clamped_start,
                    cell_w_logical,
                );
                let end_adv = measure_cursor_advance(
                    &pb.editor_buffer,
                    visible_line_idx,
                    end_byte,
                    clamped_end,
                    cell_w_logical,
                );
                if let Some(rect) = editor_view::compute_underline_rect_px_in_pane_scrolled(
                    view,
                    pane_rect,
                    input.scroll_y,
                    input.scroll_x,
                    diag.line,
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
                let (caret_line, advance_logical) = if shaped_range.contains(&line) {
                    let line_offset = line - shaped_range.start;
                    let line_str = input.doc.line_str(line).unwrap_or_default();
                    if let Some(ref wl) = synced.wrap_layout {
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
                        let byte_offset = editor_view::line_local_byte_offset(&line_str, col);
                        let adv = measure_cursor_advance(
                            &pb.editor_buffer,
                            line_offset,
                            byte_offset,
                            col,
                            cell_w_logical,
                        );
                        (line, adv)
                    }
                } else {
                    (line, col as f32 * cell_w_logical)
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
                    caret_line,
                    advance_logical,
                    2.0,
                ) {
                    quads.push(QuadInstance::new(caret_rect, caret_color));
                }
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
            if pane_rect.tab_bar[2] > 0.0 && pane_rect.tab_bar[3] > 0.0 {
                quads.push(QuadInstance::new(pane_rect.tab_bar, surface_color));
                if let Some(ref badge) = split_badges[pane_idx] {
                    quads.push(QuadInstance::new(badge.separator_rect_px, border_color));
                }
                let border_h = if pane_rect.tab_bar[3] >= 1.0 {
                    1.0
                } else {
                    pane_rect.tab_bar[3].max(0.0)
                };
                quads.push(QuadInstance::new(
                    [
                        pane_rect.tab_bar[0],
                        pane_rect.tab_bar[1] + (pane_rect.tab_bar[3] - border_h).max(0.0),
                        pane_rect.tab_bar[2],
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

        // Embedded / Workspace Terminal Pane(s) quads & text buffer shaping.
        let mut active_terminal_panes: Vec<(bool, usize)> = Vec::new();
        if !terminals.is_empty()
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

                    let header_buf = &mut self.terminal_pane_buffers[pane_idx].header_buffer;
                    header_buf.set_size(Some(header_logical_w), Some(LINE_HEIGHT_LOGICAL));
                    if let Some(ref badge) = exit_badge {
                        header_buf.set_rich_text(
                            [
                                (pane_tag.as_str(), pane_tag_attrs),
                                ("TERMINAL | ", primary_attrs.clone()),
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
                                ("TERMINAL | ", primary_attrs.clone()),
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
            pb.tab_buffers.truncate(tab_layout.items.len().max(8));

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
                let label_attrs = Attrs::new()
                    .family(Family::Monospace)
                    .color(label_color.to_glyphon());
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
            }
        }

        let total_tab_items: usize = tab_layouts.iter().map(|t| t.items.len()).sum();
        let sidebar_row_count = sidebar_layout
            .as_ref()
            .map_or(0, |sb| sb.rows.len())
            .max(project_search_layout.as_ref().map_or(0, |ps| ps.rows.len()))
            .max(
                projects_layout
                    .as_ref()
                    .map_or(0, |pl| pl.rows.len() * 2 + 2),
            );
        let mut text_areas = Vec::with_capacity(
            12 + pane_count * 3
                + total_tab_items
                + sidebar_row_count
                + active_terminal_panes.iter().map(|(_, r)| *r).sum::<usize>()
                + 1,
        );

        if let Some(ref sw) = switcher_layout {
            let files_color = if sidebar_mode == SidebarMode::Files {
                resolved_theme.accent_soft
            } else {
                resolved_theme.text_muted
            };
            let search_color = if sidebar_mode == SidebarMode::Search {
                resolved_theme.accent_soft
            } else {
                resolved_theme.text_muted
            };
            let projects_color = if sidebar_mode == SidebarMode::Projects {
                resolved_theme.accent_soft
            } else {
                resolved_theme.text_muted
            };
            text_areas.push(TextArea {
                buffer: &self.sidebar_switcher_buffers[0],
                left: sw.files_text_origin_px[0],
                top: sw.files_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: sw.files_bounds_px[0],
                    top: sw.files_bounds_px[1],
                    right: sw.files_bounds_px[2],
                    bottom: sw.files_bounds_px[3],
                },
                default_color: files_color.to_glyphon(),
                custom_glyphs: &[],
            });
            text_areas.push(TextArea {
                buffer: &self.sidebar_switcher_buffers[1],
                left: sw.search_text_origin_px[0],
                top: sw.search_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: sw.search_bounds_px[0],
                    top: sw.search_bounds_px[1],
                    right: sw.search_bounds_px[2],
                    bottom: sw.search_bounds_px[3],
                },
                default_color: search_color.to_glyphon(),
                custom_glyphs: &[],
            });
            text_areas.push(TextArea {
                buffer: &self.sidebar_switcher_buffers[2],
                left: sw.projects_text_origin_px[0],
                top: sw.projects_text_origin_px[1],
                scale,
                bounds: TextBounds {
                    left: sw.projects_bounds_px[0],
                    top: sw.projects_bounds_px[1],
                    right: sw.projects_bounds_px[2],
                    bottom: sw.projects_bounds_px[3],
                },
                default_color: projects_color.to_glyphon(),
                custom_glyphs: &[],
            });
        }

        if let Some(ref sb) = sidebar_layout {
            let sb_bounds = TextBounds {
                left: sb.bounds_px[0],
                top: sb.bounds_px[1],
                right: sb.bounds_px[2],
                bottom: sb.bounds_px[3],
            };
            for (idx, row) in sb.rows.iter().enumerate() {
                let default_color = match row.role {
                    SidebarRowRole::Directory => resolved_theme.text_secondary,
                    SidebarRowRole::ActiveFile => resolved_theme.accent_soft,
                    SidebarRowRole::File => resolved_theme.text_primary,
                };
                text_areas.push(TextArea {
                    buffer: &self.sidebar_row_buffers[idx],
                    left: row.text_origin_px[0],
                    top: row.text_origin_px[1],
                    scale,
                    bounds: sb_bounds,
                    default_color: default_color.to_glyphon(),
                    custom_glyphs: &[],
                });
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

        for pane_idx in 0..pane_count {
            let Some(ref synced) = synced_panes[pane_idx] else {
                continue;
            };
            let pane_rect = &pane_rects[pane_idx];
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
            || drag_overlay.is_active()
            || confirm_modal.is_some()
            || path_input.is_some();

        if has_modals {
            let mut modal_quads: Vec<QuadInstance> = Vec::with_capacity(32);
            let mut modal_areas: Vec<TextArea<'_>> = Vec::with_capacity(16);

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
                    PaletteMode::Files => ("", "Search files... (> commands, : line, @ symbols)"),
                    PaletteMode::Commands => ("> ", "Type a command..."),
                    PaletteMode::GoToLine => (": ", "Go to line..."),
                    PaletteMode::Symbols => ("@ ", "Search symbols..."),
                    PaletteMode::Themes => ("Theme: ", "Select color theme..."),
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
