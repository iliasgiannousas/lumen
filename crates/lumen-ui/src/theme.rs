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
    pub canvas_bg: ThemeColor,
    pub surface: ThemeColor,
    pub border: ThemeColor,
    pub text_primary: ThemeColor,
    pub text_muted: ThemeColor,
    pub text_secondary: ThemeColor,
    pub accent: ThemeColor,
    pub accent_soft: ThemeColor,
}

impl Default for ResolvedTheme {
    fn default() -> Self {
        Self {
            canvas_bg: CANVAS_BG,
            surface: SURFACE,
            border: BORDER,
            text_primary: TEXT_PRIMARY,
            text_muted: TEXT_MUTED,
            text_secondary: TEXT_SECONDARY,
            accent: ACCENT,
            accent_soft: ACCENT_SOFT,
        }
    }
}

impl ResolvedTheme {
    pub fn from_config(cfg: &lumen_core::ThemeConfig) -> Self {
        let parse = |hex: &str, fallback: ThemeColor| -> ThemeColor {
            let [r, g, b] = fallback.to_srgb_bytes();
            let (rr, gg, bb) = lumen_core::parse_hex_color_or(hex, (r, g, b));
            ThemeColor::rgb(rr, gg, bb)
        };
        Self {
            canvas_bg: parse(&cfg.canvas_bg, CANVAS_BG),
            surface: parse(&cfg.surface, SURFACE),
            border: parse(&cfg.border, BORDER),
            text_primary: parse(&cfg.text_primary, TEXT_PRIMARY),
            text_muted: parse(&cfg.text_muted, TEXT_MUTED),
            text_secondary: TEXT_SECONDARY,
            accent: parse(&cfg.accent, ACCENT),
            accent_soft: parse(&cfg.accent_soft, ACCENT_SOFT),
        }
    }

    pub const fn highlight_color(&self, kind: lumen_core::HighlightKind) -> ThemeColor {
        match kind {
            lumen_core::HighlightKind::Keyword => self.accent,
            lumen_core::HighlightKind::String => SYNTAX_STRING,
            lumen_core::HighlightKind::Comment => self.text_muted,
            lumen_core::HighlightKind::Function => SYNTAX_FUNCTION,
            lumen_core::HighlightKind::Type => self.accent_soft,
            lumen_core::HighlightKind::NumberConstant => SYNTAX_NUMBER,
            lumen_core::HighlightKind::Variable => self.text_primary,
            lumen_core::HighlightKind::Punctuation => SYNTAX_PUNCTUATION,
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
        assert_eq!(SEARCH_ACTIVE_MATCH_BG, ThemeColor::rgba(0xF5, 0x9E, 0x0B, 115));
        assert!((SEARCH_MATCH_BG.to_gpu_rgba(true)[3] - 51.0 / 255.0).abs() < 1e-6);
        assert!((SEARCH_ACTIVE_MATCH_BG.to_gpu_rgba(true)[3] - 115.0 / 255.0).abs() < 1e-6);
    }
}
