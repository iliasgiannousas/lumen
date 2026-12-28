#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl ThemeColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_core_rgb(rgb: lumen_core::Rgb) -> Self {
        Self::rgb(rgb.r, rgb.g, rgb.b)
    }

    pub const fn from_core_rgba(rgba: lumen_core::Rgba) -> Self {
        Self::rgba(rgba.r, rgba.g, rgba.b, rgba.a)
    }

    pub const fn to_srgb_bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    pub fn to_glyphon(self) -> glyphon::Color {
        glyphon::Color::rgba(self.r, self.g, self.b, self.a)
    }

    pub fn to_gpu_rgba(self, surface_is_srgb: bool) -> [f32; 4] {
        if surface_is_srgb {
            [
                srgb_channel_to_linear(self.r),
                srgb_channel_to_linear(self.g),
                srgb_channel_to_linear(self.b),
                self.a as f32 / 255.0,
            ]
        } else {
            [
                self.r as f32 / 255.0,
                self.g as f32 / 255.0,
                self.b as f32 / 255.0,
                self.a as f32 / 255.0,
            ]
        }
    }

    pub fn to_wgpu_color(self, surface_is_srgb: bool) -> wgpu::Color {
        let [r, g, b, a] = self.to_gpu_rgba(surface_is_srgb);
        wgpu::Color {
            r: r as f64,
            g: g as f64,
            b: b as f64,
            a: a as f64,
        }
    }
}

/// Converts an 8-bit sRGB channel value to linear RGB using the IEC 61966-2-1 transfer function.
pub fn srgb_channel_to_linear(byte: u8) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts a linear RGB channel value in `[0.0, 1.0]` back to an 8-bit sRGB byte.
pub fn linear_to_srgb_channel(linear: f32) -> u8 {
    let c = linear.clamp(0.0, 1.0);
    let srgb = if c <= 0.0031308 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

/// Warm Amber Theme tokens.
pub const CANVAS_BG: ThemeColor = ThemeColor::rgb(0x0E, 0x10, 0x15); // #0E1015
pub const SURFACE: ThemeColor = ThemeColor::rgb(0x16, 0x19, 0x22); // #161922
pub const BORDER: ThemeColor = ThemeColor::rgb(0x24, 0x29, 0x38); // #242938
pub const TEXT_PRIMARY: ThemeColor = ThemeColor::rgb(0xE2, 0xE8, 0xF0); // #E2E8F0
pub const TEXT_MUTED: ThemeColor = ThemeColor::rgb(0x64, 0x74, 0x8B); // #64748B
pub const ACCENT: ThemeColor = ThemeColor::rgb(0xF5, 0x9E, 0x0B); // #F59E0B
pub const ACCENT_SOFT: ThemeColor = ThemeColor::rgb(0xFD, 0xE6, 0x8A); // #FDE68A
pub const TEXT_SECONDARY: ThemeColor = ThemeColor::rgb(0x94, 0xA3, 0xB8); // #94A3B8

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedTheme {
    pub preset_id: &'static str,
    pub is_light: bool,
    // UI chrome
    pub canvas_bg: ThemeColor,
    pub surface: ThemeColor,
    pub border: ThemeColor,
    pub text_primary: ThemeColor,
    pub text_muted: ThemeColor,
    pub text_secondary: ThemeColor,
    pub accent: ThemeColor,
    pub accent_soft: ThemeColor,
    // Selection & search
    pub selection_active_bg: ThemeColor,
    pub selection_inactive_bg: ThemeColor,
    pub search_match_bg: ThemeColor,
    pub search_active_match_bg: ThemeColor,
    // Syntax
    pub syntax_keyword: ThemeColor,
    pub syntax_string: ThemeColor,
    pub syntax_comment: ThemeColor,
    pub syntax_function: ThemeColor,
    pub syntax_type: ThemeColor,
    pub syntax_number: ThemeColor,
    pub syntax_variable: ThemeColor,
    pub syntax_punctuation: ThemeColor,
    // Diagnostics & git
    pub diag_error: ThemeColor,
    pub diag_warning: ThemeColor,
    pub diag_info: ThemeColor,
    pub diag_virtual_error: ThemeColor,
    pub diag_virtual_warning: ThemeColor,
    pub diff_added: ThemeColor,
    pub diff_modified: ThemeColor,
    pub diff_deleted: ThemeColor,
    // Derived UI & feature tokens
    pub indent_guide: ThemeColor,
    pub bracket_match_bg: ThemeColor,
    pub inlay_hint_fg: ThemeColor,
    pub inlay_hint_bg: ThemeColor,
    pub conflict_current_bg: ThemeColor,
    pub conflict_incoming_bg: ThemeColor,
    pub git_untracked: ThemeColor,
    pub git_conflicted: ThemeColor,
    pub bookmark_marker: ThemeColor,
    // Terminal
    pub terminal_bg: ThemeColor,
    pub terminal_fg: ThemeColor,
    pub ansi_16: [ThemeColor; 16],
}

impl Default for ResolvedTheme {
    fn default() -> Self {
        Self::from_preset_id("lumen-amber")
    }
}

impl ResolvedTheme {
    fn from_core(preset: lumen_core::ThemePresetInfo, colors: lumen_core::ThemeColors) -> Self {
        let mut ansi_16 = [ThemeColor::rgb(0, 0, 0); 16];
        for (idx, c) in colors.ansi.iter().enumerate() {
            ansi_16[idx] = ThemeColor::from_core_rgb(*c);
        }
        Self {
            preset_id: preset.id,
            is_light: preset.is_light,
            canvas_bg: ThemeColor::from_core_rgb(colors.canvas_bg),
            surface: ThemeColor::from_core_rgb(colors.surface),
            border: ThemeColor::from_core_rgb(colors.border),
            text_primary: ThemeColor::from_core_rgb(colors.text_primary),
            text_muted: ThemeColor::from_core_rgb(colors.text_muted),
            text_secondary: ThemeColor::from_core_rgb(colors.text_secondary),
            accent: ThemeColor::from_core_rgb(colors.accent),
            accent_soft: ThemeColor::from_core_rgb(colors.accent_soft),
            selection_active_bg: ThemeColor::from_core_rgba(colors.selection_bg),
            selection_inactive_bg: ThemeColor::from_core_rgba(colors.selection_inactive_bg),
            search_match_bg: ThemeColor::from_core_rgba(colors.search_match_bg),
            search_active_match_bg: ThemeColor::from_core_rgba(colors.search_active_bg),
            syntax_keyword: ThemeColor::from_core_rgb(colors.keyword),
            syntax_string: ThemeColor::from_core_rgb(colors.string),
            syntax_comment: ThemeColor::from_core_rgb(colors.comment),
            syntax_function: ThemeColor::from_core_rgb(colors.function),
            syntax_type: ThemeColor::from_core_rgb(colors.type_name),
            syntax_number: ThemeColor::from_core_rgb(colors.number),
            syntax_variable: ThemeColor::from_core_rgb(colors.variable),
            syntax_punctuation: ThemeColor::from_core_rgb(colors.punctuation),
            diag_error: ThemeColor::from_core_rgb(colors.error),
            diag_warning: ThemeColor::from_core_rgb(colors.warning),
            diag_info: ThemeColor::from_core_rgb(colors.info),
            diag_virtual_error: ThemeColor::from_core_rgb(colors.virtual_error),
            diag_virtual_warning: ThemeColor::from_core_rgb(colors.virtual_warning),
            diff_added: ThemeColor::from_core_rgb(colors.diff_added),
            diff_modified: ThemeColor::from_core_rgb(colors.diff_modified),
            diff_deleted: ThemeColor::from_core_rgb(colors.diff_deleted),
            indent_guide: ThemeColor::rgba(colors.border.r, colors.border.g, colors.border.b, 90),
            bracket_match_bg: ThemeColor::rgba(
                colors.accent.r,
                colors.accent.g,
                colors.accent.b,
                64,
            ),
            inlay_hint_fg: ThemeColor::from_core_rgb(colors.text_muted),
            inlay_hint_bg: ThemeColor::rgba(
                colors.surface.r,
                colors.surface.g,
                colors.surface.b,
                210,
            ),
            conflict_current_bg: ThemeColor::rgba(
                colors.diff_added.r,
                colors.diff_added.g,
                colors.diff_added.b,
                42,
            ),
            conflict_incoming_bg: ThemeColor::rgba(
                colors.accent.r,
                colors.accent.g,
                colors.accent.b,
                42,
            ),
            git_untracked: ThemeColor::from_core_rgb(colors.diff_added),
            git_conflicted: ThemeColor::from_core_rgb(colors.error),
            bookmark_marker: ThemeColor::from_core_rgb(colors.accent),
            terminal_bg: ThemeColor::from_core_rgb(colors.terminal_bg),
            terminal_fg: ThemeColor::from_core_rgb(colors.terminal_fg),
            ansi_16,
        }
    }

    pub fn from_config(cfg: &lumen_core::ThemeConfig) -> Self {
        Self::from_config_with_warnings(cfg).0
    }

    pub fn from_config_with_warnings(cfg: &lumen_core::ThemeConfig) -> (Self, Vec<String>) {
        let (preset, colors, warnings) = lumen_core::resolve_theme_colors(&cfg.preset, cfg);
        (Self::from_core(preset, colors), warnings)
    }

    pub fn from_preset_id(preset_id: &str) -> Self {
        let (preset, colors, _warnings) =
            lumen_core::resolve_theme_colors(preset_id, &lumen_core::ThemeConfig::default());
        Self::from_core(preset, colors)
    }

    pub const fn highlight_color(&self, kind: lumen_core::HighlightKind) -> ThemeColor {
        match kind {
            lumen_core::HighlightKind::Keyword => self.syntax_keyword,
            lumen_core::HighlightKind::String => self.syntax_string,
            lumen_core::HighlightKind::Comment => self.syntax_comment,
            lumen_core::HighlightKind::Function => self.syntax_function,
            lumen_core::HighlightKind::Type => self.syntax_type,
            lumen_core::HighlightKind::NumberConstant => self.syntax_number,
            lumen_core::HighlightKind::Variable => self.syntax_variable,
            lumen_core::HighlightKind::Punctuation => self.syntax_punctuation,
        }
    }

    pub fn terminal_palette(&self) -> lumen_term::TerminalPalette {
        let mut ansi_16 = [[0u8; 3]; 16];
        for (idx, c) in self.ansi_16.iter().enumerate() {
            ansi_16[idx] = c.to_srgb_bytes();
        }
        lumen_term::TerminalPalette {
            default_fg: self.terminal_fg.to_srgb_bytes(),
            default_bg: self.terminal_bg.to_srgb_bytes(),
            ansi_16,
        }
    }
}

/// Warm Amber syntax highlighting tokens.
pub const SYNTAX_KEYWORD: ThemeColor = ACCENT; // #F59E0B
pub const SYNTAX_STRING: ThemeColor = ThemeColor::rgb(0xA3, 0xE6, 0x35); // #A3E635
pub const SYNTAX_COMMENT: ThemeColor = TEXT_MUTED; // #64748B
pub const SYNTAX_FUNCTION: ThemeColor = ThemeColor::rgb(0x38, 0xBD, 0xF8); // #38BDF8
pub const SYNTAX_TYPE: ThemeColor = ACCENT_SOFT; // #FDE68A
pub const SYNTAX_NUMBER: ThemeColor = ThemeColor::rgb(0xFB, 0x92, 0x3C); // #FB923C
pub const SYNTAX_VARIABLE: ThemeColor = TEXT_PRIMARY; // #E2E8F0
pub const SYNTAX_PUNCTUATION: ThemeColor = ThemeColor::rgb(0x94, 0xA3, 0xB8); // #94A3B8

/// Diagnostic underline and virtual text tokens.
pub const DIAG_ERROR: ThemeColor = ThemeColor::rgb(0xEF, 0x44, 0x44); // #EF4444
pub const DIAG_WARNING: ThemeColor = ThemeColor::rgb(0xF5, 0x9E, 0x0B); // #F59E0B
pub const DIAG_INFO: ThemeColor = ThemeColor::rgb(0x94, 0xA3, 0xB8); // #94A3B8
pub const DIAG_VIRTUAL_ERROR: ThemeColor = ThemeColor::rgb(0xFC, 0xA5, 0xA5); // #FCA5A5
pub const DIAG_VIRTUAL_WARNING: ThemeColor = ThemeColor::rgb(0x94, 0xA3, 0xB8); // #94A3B8

/// Search highlight tokens.
pub const SEARCH_MATCH_BG: ThemeColor = ThemeColor::rgba(0xF5, 0x9E, 0x0B, 51); // 20% alpha Amber
pub const SEARCH_ACTIVE_MATCH_BG: ThemeColor = ThemeColor::rgba(0xF5, 0x9E, 0x0B, 115); // 45% alpha Amber

/// Text selection highlight tokens.
pub const SELECTION_ACTIVE_BG: ThemeColor = ThemeColor::rgba(0x38, 0xBD, 0xF8, 56); // 22% alpha Sky (#38BDF8)
pub const SELECTION_INACTIVE_BG: ThemeColor = ThemeColor::rgba(0x24, 0x29, 0x38, 204); // 80% alpha Border (#242938)

/// Gutter Git diff marker tokens.
pub const DIFF_ADDED: ThemeColor = ThemeColor::rgb(0x4A, 0xDE, 0x80); // #4ADE80
pub const DIFF_MODIFIED: ThemeColor = ThemeColor::rgb(0xF5, 0x9E, 0x0B); // #F59E0B
pub const DIFF_DELETED: ThemeColor = ThemeColor::rgb(0xEF, 0x44, 0x44); // #EF4444

/// Embedded terminal surface & default text tokens.
pub const TERMINAL_BG: ThemeColor = CANVAS_BG; // #0E1015
pub const TERMINAL_DEFAULT_FG: ThemeColor = TEXT_PRIMARY; // #E2E8F0

pub const fn highlight_color(kind: lumen_core::HighlightKind) -> ThemeColor {
    match kind {
        lumen_core::HighlightKind::Keyword => SYNTAX_KEYWORD,
        lumen_core::HighlightKind::String => SYNTAX_STRING,
        lumen_core::HighlightKind::Comment => SYNTAX_COMMENT,
        lumen_core::HighlightKind::Function => SYNTAX_FUNCTION,
        lumen_core::HighlightKind::Type => SYNTAX_TYPE,
        lumen_core::HighlightKind::NumberConstant => SYNTAX_NUMBER,
        lumen_core::HighlightKind::Variable => SYNTAX_VARIABLE,
        lumen_core::HighlightKind::Punctuation => SYNTAX_PUNCTUATION,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_amber_tokens_match_hex_spec() {
        assert_eq!(CANVAS_BG.to_srgb_bytes(), [14, 16, 21]);
        assert_eq!(SURFACE.to_srgb_bytes(), [22, 25, 34]);
        assert_eq!(BORDER.to_srgb_bytes(), [36, 41, 56]);
        assert_eq!(TEXT_PRIMARY.to_srgb_bytes(), [226, 232, 240]);
        assert_eq!(TEXT_MUTED.to_srgb_bytes(), [100, 116, 139]);
        assert_eq!(ACCENT.to_srgb_bytes(), [245, 158, 11]);
        assert_eq!(ACCENT_SOFT.to_srgb_bytes(), [253, 230, 138]);
    }

    #[test]
    fn srgb_linear_roundtrip_is_exact_for_all_bytes() {
        for b in 0..=255u8 {
            let lin = srgb_channel_to_linear(b);
            assert!((0.0..=1.0).contains(&lin));
            assert_eq!(linear_to_srgb_channel(lin), b);
        }
    }

    #[test]
    fn gpu_rgba_respects_surface_srgb_flag() {
        let srgb_val = ACCENT.to_gpu_rgba(true);
        let non_srgb_val = ACCENT.to_gpu_rgba(false);
        assert!((non_srgb_val[0] - 245.0 / 255.0).abs() < 1e-6);
        assert!(srgb_val[0] < non_srgb_val[0]);
        assert!((srgb_val[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn syntax_highlight_colors_match_core_rgb() {
        use lumen_core::HighlightKind;
        let kinds = [
            HighlightKind::Keyword,
            HighlightKind::String,
            HighlightKind::Comment,
            HighlightKind::Function,
            HighlightKind::Type,
            HighlightKind::NumberConstant,
            HighlightKind::Variable,
            HighlightKind::Punctuation,
        ];
        for kind in kinds {
            assert_eq!(highlight_color(kind).to_srgb_bytes(), kind.to_rgb());
        }
    }

    #[test]
    fn diagnostic_tokens_match_hex_spec() {
        assert_eq!(DIAG_ERROR.to_srgb_bytes(), [0xEF, 0x44, 0x44]);
        assert_eq!(DIAG_WARNING.to_srgb_bytes(), [0xF5, 0x9E, 0x0B]);
        assert_eq!(DIAG_INFO.to_srgb_bytes(), [0x94, 0xA3, 0xB8]);
        assert_eq!(DIAG_VIRTUAL_ERROR.to_srgb_bytes(), [0xFC, 0xA5, 0xA5]);
        assert_eq!(DIAG_VIRTUAL_WARNING.to_srgb_bytes(), [0x94, 0xA3, 0xB8]);
    }

    #[test]
    fn search_highlight_tokens_match_alpha_spec() {
        assert_eq!(SEARCH_MATCH_BG, ThemeColor::rgba(0xF5, 0x9E, 0x0B, 51));
        assert_eq!(
            SEARCH_ACTIVE_MATCH_BG,
            ThemeColor::rgba(0xF5, 0x9E, 0x0B, 115)
        );
        assert!((SEARCH_MATCH_BG.to_gpu_rgba(true)[3] - 51.0 / 255.0).abs() < 1e-6);
        assert!((SEARCH_ACTIVE_MATCH_BG.to_gpu_rgba(true)[3] - 115.0 / 255.0).abs() < 1e-6);
    }

    #[test]
    fn resolved_theme_all_presets_and_override() {
        let presets = lumen_core::list_theme_presets();
        assert_eq!(presets.len(), 17);
        for p in presets {
            let cfg = lumen_core::ThemeConfig {
                preset: p.id.to_string(),
                ..Default::default()
            };
            let (theme, warnings) = ResolvedTheme::from_config_with_warnings(&cfg);
            assert!(
                warnings.is_empty(),
                "unexpected warnings for {}: {:?}",
                p.id,
                warnings
            );
            assert_eq!(theme.preset_id, p.id);
            assert_eq!(theme.is_light, p.is_light);
            assert_eq!(
                theme.terminal_palette().default_bg,
                theme.terminal_bg.to_srgb_bytes()
            );
            assert_eq!(
                theme.terminal_palette().default_fg,
                theme.terminal_fg.to_srgb_bytes()
            );
        }

        let cfg = lumen_core::ThemeConfig {
            preset: "lumen-light".to_string(),
            accent: Some("#123456".to_string()),
            ..Default::default()
        };
        let (theme, warnings) = ResolvedTheme::from_config_with_warnings(&cfg);
        assert!(warnings.is_empty());
        assert_eq!(theme.preset_id, "lumen-light");
        assert!(theme.is_light);
        assert_eq!(theme.accent, ThemeColor::rgb(0x12, 0x34, 0x56));
        assert_eq!(theme.syntax_keyword, ThemeColor::rgb(0x12, 0x34, 0x56));
    }
}
