use crate::config::{ThemeConfig, parse_hex_color};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    pub const fn to_bytes(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    pub fn to_linear(self) -> [f32; 3] {
        [
            srgb_channel_to_linear(self.r),
            srgb_channel_to_linear(self.g),
            srgb_channel_to_linear(self.b),
        ]
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }
}

pub fn srgb_channel_to_linear(byte: u8) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb_channel(linear: f32) -> u8 {
    let clamped = linear.clamp(0.0, 1.0);
    let srgb = if clamped <= 0.003_130_8 {
        clamped * 12.92
    } else {
        1.055 * clamped.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    pub const fn from_rgb(rgb: Rgb, a: u8) -> Self {
        Self {
            r: rgb.r,
            g: rgb.g,
            b: rgb.b,
            a,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeColors {
    // UI chrome
    pub canvas_bg: Rgb,
    pub surface: Rgb,
    pub border: Rgb,
    pub text_primary: Rgb,
    pub text_muted: Rgb,
    pub text_secondary: Rgb,
    pub accent: Rgb,
    pub accent_soft: Rgb,
    pub selection_bg: Rgba,
    pub selection_inactive_bg: Rgba,
    pub search_match_bg: Rgba,
    pub search_active_bg: Rgba,
    // Syntax
    pub keyword: Rgb,
    pub string: Rgb,
    pub comment: Rgb,
    pub function: Rgb,
    pub type_name: Rgb,
    pub number: Rgb,
    pub variable: Rgb,
    pub punctuation: Rgb,
    // Diagnostics / git
    pub error: Rgb,
    pub warning: Rgb,
    pub info: Rgb,
    pub virtual_error: Rgb,
    pub virtual_warning: Rgb,
    pub diff_added: Rgb,
    pub diff_modified: Rgb,
    pub diff_deleted: Rgb,
    // Terminal
    pub terminal_bg: Rgb,
    pub terminal_fg: Rgb,
    pub ansi: [Rgb; 16],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePresetInfo {
    pub id: &'static str,
    pub display_name: &'static str,
    pub is_light: bool,
    pub accent: Rgb,
    pub canvas_bg: Rgb,
    pub colors: ThemeColors,
}

const LUMEN_AMBER_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x0E, 0x10, 0x15),
    surface: Rgb::new(0x16, 0x19, 0x22),
    border: Rgb::new(0x24, 0x29, 0x38),
    text_primary: Rgb::new(0xE2, 0xE8, 0xF0),
    text_muted: Rgb::new(0x64, 0x74, 0x8B),
    text_secondary: Rgb::new(0x94, 0xA3, 0xB8),
    accent: Rgb::new(0xF5, 0x9E, 0x0B),
    accent_soft: Rgb::new(0xFD, 0xE6, 0x8A),
    selection_bg: Rgba::new(0x38, 0xBD, 0xF8, 56),
    selection_inactive_bg: Rgba::new(0x24, 0x29, 0x38, 204),
    search_match_bg: Rgba::new(0xF5, 0x9E, 0x0B, 51),
    search_active_bg: Rgba::new(0xF5, 0x9E, 0x0B, 115),
    keyword: Rgb::new(0xF5, 0x9E, 0x0B),
    string: Rgb::new(0xA3, 0xE6, 0x35),
    comment: Rgb::new(0x64, 0x74, 0x8B),
    function: Rgb::new(0x38, 0xBD, 0xF8),
    type_name: Rgb::new(0xFD, 0xE6, 0x8A),
    number: Rgb::new(0xFB, 0x92, 0x3C),
    variable: Rgb::new(0xE2, 0xE8, 0xF0),
    punctuation: Rgb::new(0x94, 0xA3, 0xB8),
    error: Rgb::new(0xEF, 0x44, 0x44),
    warning: Rgb::new(0xF5, 0x9E, 0x0B),
    info: Rgb::new(0x94, 0xA3, 0xB8),
    virtual_error: Rgb::new(0xFC, 0xA5, 0xA5),
    virtual_warning: Rgb::new(0x94, 0xA3, 0xB8),
    diff_added: Rgb::new(0x4A, 0xDE, 0x80),
    diff_modified: Rgb::new(0xF5, 0x9E, 0x0B),
    diff_deleted: Rgb::new(0xEF, 0x44, 0x44),
    terminal_bg: Rgb::new(0x0E, 0x10, 0x15),
    terminal_fg: Rgb::new(0xE2, 0xE8, 0xF0),
    ansi: [
        Rgb::new(0x1E, 0x22, 0x2A),
        Rgb::new(0xEF, 0x44, 0x44),
        Rgb::new(0x4A, 0xDE, 0x80),
        Rgb::new(0xF5, 0x9E, 0x0B),
        Rgb::new(0x38, 0xBD, 0xF8),
        Rgb::new(0xC0, 0x84, 0xFC),
        Rgb::new(0x22, 0xD3, 0xEE),
        Rgb::new(0xCB, 0xD5, 0xE1),
        Rgb::new(0x64, 0x74, 0x8B),
        Rgb::new(0xF8, 0x71, 0x71),
        Rgb::new(0x86, 0xEF, 0xAC),
        Rgb::new(0xFD, 0xE6, 0x8A),
        Rgb::new(0x7D, 0xD3, 0xFC),
        Rgb::new(0xD8, 0xB4, 0xFE),
        Rgb::new(0x67, 0xE8, 0xF9),
        Rgb::new(0xF8, 0xFA, 0xFC),
    ],
};

const LUMEN_SLATE_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x0F, 0x11, 0x17),
    surface: Rgb::new(0x16, 0x1B, 0x26),
    border: Rgb::new(0x25, 0x2C, 0x3D),
    text_primary: Rgb::new(0xE2, 0xE8, 0xF0),
    text_muted: Rgb::new(0x64, 0x74, 0x8B),
    text_secondary: Rgb::new(0x94, 0xA3, 0xB8),
    accent: Rgb::new(0x38, 0xBD, 0xF8),
    accent_soft: Rgb::new(0xBA, 0xE6, 0xFD),
    selection_bg: Rgba::new(0x38, 0xBD, 0xF8, 60),
    selection_inactive_bg: Rgba::new(0x25, 0x2C, 0x3D, 204),
    search_match_bg: Rgba::new(0x38, 0xBD, 0xF8, 51),
    search_active_bg: Rgba::new(0x38, 0xBD, 0xF8, 115),
    keyword: Rgb::new(0x38, 0xBD, 0xF8),
    string: Rgb::new(0x86, 0xEF, 0xAC),
    comment: Rgb::new(0x64, 0x74, 0x8B),
    function: Rgb::new(0xBA, 0xE6, 0xFD),
    type_name: Rgb::new(0xC0, 0x84, 0xFC),
    number: Rgb::new(0xFB, 0xBF, 0x24),
    variable: Rgb::new(0xE2, 0xE8, 0xF0),
    punctuation: Rgb::new(0x94, 0xA3, 0xB8),
    error: Rgb::new(0xF8, 0x71, 0x71),
    warning: Rgb::new(0xFB, 0xBF, 0x24),
    info: Rgb::new(0x94, 0xA3, 0xB8),
    virtual_error: Rgb::new(0xFC, 0xA5, 0xA5),
    virtual_warning: Rgb::new(0x94, 0xA3, 0xB8),
    diff_added: Rgb::new(0x4A, 0xDE, 0x80),
    diff_modified: Rgb::new(0x38, 0xBD, 0xF8),
    diff_deleted: Rgb::new(0xF8, 0x71, 0x71),
    terminal_bg: Rgb::new(0x0F, 0x11, 0x17),
    terminal_fg: Rgb::new(0xE2, 0xE8, 0xF0),
    ansi: [
        Rgb::new(0x1E, 0x24, 0x33),
        Rgb::new(0xF8, 0x71, 0x71),
        Rgb::new(0x4A, 0xDE, 0x80),
        Rgb::new(0xFB, 0xBF, 0x24),
        Rgb::new(0x38, 0xBD, 0xF8),
        Rgb::new(0xC0, 0x84, 0xFC),
        Rgb::new(0x22, 0xD3, 0xEE),
        Rgb::new(0xCB, 0xD5, 0xE1),
        Rgb::new(0x64, 0x74, 0x8B),
        Rgb::new(0xFC, 0xA5, 0xA5),
        Rgb::new(0x86, 0xEF, 0xAC),
        Rgb::new(0xFD, 0xE6, 0x8A),
        Rgb::new(0x7D, 0xD3, 0xFC),
        Rgb::new(0xD8, 0xB4, 0xFE),
        Rgb::new(0x67, 0xE8, 0xF9),
        Rgb::new(0xF8, 0xFA, 0xFC),
    ],
};

const NORD_MINIMAL_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x2E, 0x34, 0x40),
    surface: Rgb::new(0x27, 0x2C, 0x36),
    border: Rgb::new(0x3B, 0x42, 0x52),
    text_primary: Rgb::new(0xEC, 0xEF, 0xF4),
    text_muted: Rgb::new(0x7B, 0x88, 0xA1),
    text_secondary: Rgb::new(0xD8, 0xDE, 0xE9),
    accent: Rgb::new(0x88, 0xC0, 0xD0),
    accent_soft: Rgb::new(0xEB, 0xCB, 0x8B),
    selection_bg: Rgba::new(0x88, 0xC0, 0xD0, 64),
    selection_inactive_bg: Rgba::new(0x43, 0x4C, 0x5E, 204),
    search_match_bg: Rgba::new(0xEB, 0xCB, 0x8B, 56),
    search_active_bg: Rgba::new(0xEB, 0xCB, 0x8B, 115),
    keyword: Rgb::new(0x81, 0xA1, 0xC1),
    string: Rgb::new(0xA3, 0xBE, 0x8C),
    comment: Rgb::new(0x7B, 0x88, 0xA1),
    function: Rgb::new(0x88, 0xC0, 0xD0),
    type_name: Rgb::new(0x8F, 0xBC, 0xBB),
    number: Rgb::new(0xB4, 0x8E, 0xAD),
    variable: Rgb::new(0xEC, 0xEF, 0xF4),
    punctuation: Rgb::new(0xD8, 0xDE, 0xE9),
    error: Rgb::new(0xBF, 0x61, 0x6A),
    warning: Rgb::new(0xEB, 0xCB, 0x8B),
    info: Rgb::new(0x81, 0xA1, 0xC1),
    virtual_error: Rgb::new(0xD0, 0x87, 0x70),
    virtual_warning: Rgb::new(0xD8, 0xDE, 0xE9),
    diff_added: Rgb::new(0xA3, 0xBE, 0x8C),
    diff_modified: Rgb::new(0xEB, 0xCB, 0x8B),
    diff_deleted: Rgb::new(0xBF, 0x61, 0x6A),
    terminal_bg: Rgb::new(0x2E, 0x34, 0x40),
    terminal_fg: Rgb::new(0xEC, 0xEF, 0xF4),
    ansi: [
        Rgb::new(0x3B, 0x42, 0x52),
        Rgb::new(0xBF, 0x61, 0x6A),
        Rgb::new(0xA3, 0xBE, 0x8C),
        Rgb::new(0xEB, 0xCB, 0x8B),
        Rgb::new(0x81, 0xA1, 0xC1),
        Rgb::new(0xB4, 0x8E, 0xAD),
        Rgb::new(0x88, 0xC0, 0xD0),
        Rgb::new(0xE5, 0xE9, 0xF0),
        Rgb::new(0x4C, 0x56, 0x6A),
        Rgb::new(0xD0, 0x87, 0x70),
        Rgb::new(0xB1, 0xCC, 0x99),
        Rgb::new(0xF0, 0xD3, 0x99),
        Rgb::new(0x8F, 0xBC, 0xBB),
        Rgb::new(0xC5, 0x9F, 0xBE),
        Rgb::new(0x96, 0xCE, 0xDE),
        Rgb::new(0xEC, 0xEF, 0xF4),
    ],
};

const GRUVBOX_DARK_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x1D, 0x20, 0x21),
    surface: Rgb::new(0x28, 0x28, 0x28),
    border: Rgb::new(0x3C, 0x38, 0x36),
    text_primary: Rgb::new(0xEB, 0xDB, 0xB2),
    text_muted: Rgb::new(0x92, 0x83, 0x74),
    text_secondary: Rgb::new(0xBD, 0xAE, 0x93),
    accent: Rgb::new(0xFA, 0xBD, 0x2F),
    accent_soft: Rgb::new(0xFE, 0x80, 0x19),
    selection_bg: Rgba::new(0xFE, 0x80, 0x19, 60),
    selection_inactive_bg: Rgba::new(0x50, 0x49, 0x45, 204),
    search_match_bg: Rgba::new(0xFA, 0xBD, 0x2F, 56),
    search_active_bg: Rgba::new(0xFA, 0xBD, 0x2F, 115),
    keyword: Rgb::new(0xFB, 0x49, 0x34),
    string: Rgb::new(0xB8, 0xBB, 0x26),
    comment: Rgb::new(0x92, 0x83, 0x74),
    function: Rgb::new(0xFA, 0xBD, 0x2F),
    type_name: Rgb::new(0x8E, 0xC0, 0x7C),
    number: Rgb::new(0xD3, 0x86, 0x9B),
    variable: Rgb::new(0xEB, 0xDB, 0xB2),
    punctuation: Rgb::new(0xBD, 0xAE, 0x93),
    error: Rgb::new(0xFB, 0x49, 0x34),
    warning: Rgb::new(0xFA, 0xBD, 0x2F),
    info: Rgb::new(0x83, 0xA5, 0x98),
    virtual_error: Rgb::new(0xFB, 0x81, 0x6A),
    virtual_warning: Rgb::new(0xBD, 0xAE, 0x93),
    diff_added: Rgb::new(0xB8, 0xBB, 0x26),
    diff_modified: Rgb::new(0xFA, 0xBD, 0x2F),
    diff_deleted: Rgb::new(0xFB, 0x49, 0x34),
    terminal_bg: Rgb::new(0x1D, 0x20, 0x21),
    terminal_fg: Rgb::new(0xEB, 0xDB, 0xB2),
    ansi: [
        Rgb::new(0x28, 0x28, 0x28),
        Rgb::new(0xCC, 0x24, 0x1D),
        Rgb::new(0x98, 0x97, 0x1A),
        Rgb::new(0xD7, 0x99, 0x21),
        Rgb::new(0x45, 0x85, 0x88),
        Rgb::new(0xB1, 0x62, 0x86),
        Rgb::new(0x68, 0x9D, 0x6A),
        Rgb::new(0xA8, 0x99, 0x84),
        Rgb::new(0x92, 0x83, 0x74),
        Rgb::new(0xFB, 0x49, 0x34),
        Rgb::new(0xB8, 0xBB, 0x26),
        Rgb::new(0xFA, 0xBD, 0x2F),
        Rgb::new(0x83, 0xA5, 0x98),
        Rgb::new(0xD3, 0x86, 0x9B),
        Rgb::new(0x8E, 0xC0, 0x7C),
        Rgb::new(0xEB, 0xDB, 0xB2),
    ],
};

const LUMEN_LIGHT_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0xF8, 0xFA, 0xFC),
    surface: Rgb::new(0xF1, 0xF5, 0xF9),
    border: Rgb::new(0xCB, 0xD5, 0xE1),
    text_primary: Rgb::new(0x0F, 0x17, 0x2A),
    text_muted: Rgb::new(0x64, 0x74, 0x8B),
    text_secondary: Rgb::new(0x47, 0x55, 0x69),
    accent: Rgb::new(0xB4, 0x53, 0x09),
    accent_soft: Rgb::new(0xD9, 0x77, 0x06),
    selection_bg: Rgba::new(0x02, 0x84, 0xC7, 51),
    selection_inactive_bg: Rgba::new(0xCB, 0xD5, 0xE1, 160),
    search_match_bg: Rgba::new(0xD9, 0x77, 0x06, 51),
    search_active_bg: Rgba::new(0xD9, 0x77, 0x06, 102),
    keyword: Rgb::new(0xB4, 0x53, 0x09),
    string: Rgb::new(0x15, 0x80, 0x3D),
    comment: Rgb::new(0x64, 0x74, 0x8B),
    function: Rgb::new(0x03, 0x69, 0xA1),
    type_name: Rgb::new(0x7E, 0x22, 0xCE),
    number: Rgb::new(0xC2, 0x41, 0x0C),
    variable: Rgb::new(0x0F, 0x17, 0x2A),
    punctuation: Rgb::new(0x47, 0x55, 0x69),
    error: Rgb::new(0xDC, 0x26, 0x26),
    warning: Rgb::new(0xB4, 0x53, 0x09),
    info: Rgb::new(0x03, 0x69, 0xA1),
    virtual_error: Rgb::new(0xB9, 0x1C, 0x1C),
    virtual_warning: Rgb::new(0x64, 0x74, 0x8B),
    diff_added: Rgb::new(0x15, 0x80, 0x3D),
    diff_modified: Rgb::new(0xB4, 0x53, 0x09),
    diff_deleted: Rgb::new(0xDC, 0x26, 0x26),
    terminal_bg: Rgb::new(0xF8, 0xFA, 0xFC),
    terminal_fg: Rgb::new(0x0F, 0x17, 0x2A),
    ansi: [
        Rgb::new(0x0F, 0x17, 0x2A),
        Rgb::new(0xB9, 0x1C, 0x1C),
        Rgb::new(0x15, 0x80, 0x3D),
        Rgb::new(0xA1, 0x62, 0x07),
        Rgb::new(0x1D, 0x4E, 0xD8),
        Rgb::new(0x7E, 0x22, 0xCE),
        Rgb::new(0x0E, 0x74, 0x90),
        Rgb::new(0x47, 0x55, 0x69),
        Rgb::new(0x64, 0x74, 0x8B),
        Rgb::new(0xDC, 0x26, 0x26),
        Rgb::new(0x16, 0xA3, 0x4A),
        Rgb::new(0xCA, 0x8A, 0x04),
        Rgb::new(0x25, 0x63, 0xEB),
        Rgb::new(0x93, 0x33, 0xEA),
        Rgb::new(0x08, 0x91, 0xB2),
        Rgb::new(0x33, 0x41, 0x55),
    ],
};

const CATPPUCCIN_MOCHA_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x1E, 0x1E, 0x2E),
    surface: Rgb::new(0x18, 0x18, 0x25),
    border: Rgb::new(0x31, 0x32, 0x44),
    text_primary: Rgb::new(0xCD, 0xD6, 0xF4),
    text_muted: Rgb::new(0x6C, 0x70, 0x86),
    text_secondary: Rgb::new(0xBA, 0xC2, 0xDE),
    accent: Rgb::new(0xCB, 0xA6, 0xF7),
    accent_soft: Rgb::new(0xF5, 0xC2, 0xE7),
    selection_bg: Rgba::new(0x58, 0x5B, 0x70, 128),
    selection_inactive_bg: Rgba::new(0x31, 0x32, 0x44, 204),
    search_match_bg: Rgba::new(0xF9, 0xE2, 0xAF, 56),
    search_active_bg: Rgba::new(0xF9, 0xE2, 0xAF, 115),
    keyword: Rgb::new(0xCB, 0xA6, 0xF7),
    string: Rgb::new(0xA6, 0xE3, 0xA1),
    comment: Rgb::new(0x6C, 0x70, 0x86),
    function: Rgb::new(0x89, 0xB4, 0xFA),
    type_name: Rgb::new(0xF9, 0xE2, 0xAF),
    number: Rgb::new(0xFA, 0xB3, 0x87),
    variable: Rgb::new(0xCD, 0xD6, 0xF4),
    punctuation: Rgb::new(0x93, 0x99, 0xB2),
    error: Rgb::new(0xF3, 0x8B, 0xA8),
    warning: Rgb::new(0xF9, 0xE2, 0xAF),
    info: Rgb::new(0x89, 0xDC, 0xEB),
    virtual_error: Rgb::new(0xEB, 0xA0, 0xAC),
    virtual_warning: Rgb::new(0xA6, 0xAD, 0xC8),
    diff_added: Rgb::new(0xA6, 0xE3, 0xA1),
    diff_modified: Rgb::new(0xF9, 0xE2, 0xAF),
    diff_deleted: Rgb::new(0xF3, 0x8B, 0xA8),
    terminal_bg: Rgb::new(0x1E, 0x1E, 0x2E),
    terminal_fg: Rgb::new(0xCD, 0xD6, 0xF4),
    ansi: [
        Rgb::new(0x45, 0x47, 0x5A),
        Rgb::new(0xF3, 0x8B, 0xA8),
        Rgb::new(0xA6, 0xE3, 0xA1),
        Rgb::new(0xF9, 0xE2, 0xAF),
        Rgb::new(0x89, 0xB4, 0xFA),
        Rgb::new(0xF5, 0xC2, 0xE7),
        Rgb::new(0x94, 0xE2, 0xD5),
        Rgb::new(0xBA, 0xC2, 0xDE),
        Rgb::new(0x58, 0x5B, 0x70),
        Rgb::new(0xF3, 0x8B, 0xA8),
        Rgb::new(0xA6, 0xE3, 0xA1),
        Rgb::new(0xF9, 0xE2, 0xAF),
        Rgb::new(0x89, 0xB4, 0xFA),
        Rgb::new(0xF5, 0xC2, 0xE7),
        Rgb::new(0x94, 0xE2, 0xD5),
        Rgb::new(0xA6, 0xAD, 0xC8),
    ],
};

const TOKYO_NIGHT_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x1A, 0x1B, 0x26),
    surface: Rgb::new(0x16, 0x16, 0x1E),
    border: Rgb::new(0x29, 0x2E, 0x42),
    text_primary: Rgb::new(0xC0, 0xCA, 0xF5),
    text_muted: Rgb::new(0x56, 0x5F, 0x89),
    text_secondary: Rgb::new(0xA9, 0xB1, 0xD6),
    accent: Rgb::new(0x7A, 0xA2, 0xF7),
    accent_soft: Rgb::new(0x7D, 0xCF, 0xFF),
    selection_bg: Rgba::new(0x36, 0x4A, 0x82, 160),
    selection_inactive_bg: Rgba::new(0x29, 0x2E, 0x42, 204),
    search_match_bg: Rgba::new(0xE0, 0xAF, 0x68, 56),
    search_active_bg: Rgba::new(0xE0, 0xAF, 0x68, 115),
    keyword: Rgb::new(0xBB, 0x9A, 0xF7),
    string: Rgb::new(0x9E, 0xCE, 0x6A),
    comment: Rgb::new(0x56, 0x5F, 0x89),
    function: Rgb::new(0x7A, 0xA2, 0xF7),
    type_name: Rgb::new(0x2A, 0xC3, 0xDE),
    number: Rgb::new(0xFF, 0x9E, 0x64),
    variable: Rgb::new(0xC0, 0xCA, 0xF5),
    punctuation: Rgb::new(0x89, 0xDD, 0xFF),
    error: Rgb::new(0xF7, 0x76, 0x8E),
    warning: Rgb::new(0xE0, 0xAF, 0x68),
    info: Rgb::new(0x0D, 0xB9, 0xD7),
    virtual_error: Rgb::new(0xDB, 0x4B, 0x4B),
    virtual_warning: Rgb::new(0xA9, 0xB1, 0xD6),
    diff_added: Rgb::new(0x9E, 0xCE, 0x6A),
    diff_modified: Rgb::new(0xE0, 0xAF, 0x68),
    diff_deleted: Rgb::new(0xF7, 0x76, 0x8E),
    terminal_bg: Rgb::new(0x1A, 0x1B, 0x26),
    terminal_fg: Rgb::new(0xC0, 0xCA, 0xF5),
    ansi: [
        Rgb::new(0x15, 0x16, 0x1E),
        Rgb::new(0xF7, 0x76, 0x8E),
        Rgb::new(0x9E, 0xCE, 0x6A),
        Rgb::new(0xE0, 0xAF, 0x68),
        Rgb::new(0x7A, 0xA2, 0xF7),
        Rgb::new(0xBB, 0x9A, 0xF7),
        Rgb::new(0x7D, 0xCF, 0xFF),
        Rgb::new(0xA9, 0xB1, 0xD6),
        Rgb::new(0x41, 0x48, 0x68),
        Rgb::new(0xF7, 0x76, 0x8E),
        Rgb::new(0x9E, 0xCE, 0x6A),
        Rgb::new(0xE0, 0xAF, 0x68),
        Rgb::new(0x7A, 0xA2, 0xF7),
        Rgb::new(0xBB, 0x9A, 0xF7),
        Rgb::new(0x7D, 0xCF, 0xFF),
        Rgb::new(0xC0, 0xCA, 0xF5),
    ],
};

const DRACULA_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x28, 0x2A, 0x36),
    surface: Rgb::new(0x21, 0x22, 0x2C),
    border: Rgb::new(0x44, 0x47, 0x5A),
    text_primary: Rgb::new(0xF8, 0xF8, 0xF2),
    text_muted: Rgb::new(0x62, 0x72, 0xA4),
    text_secondary: Rgb::new(0xBD, 0xC4, 0xDC),
    accent: Rgb::new(0xBD, 0x93, 0xF9),
    accent_soft: Rgb::new(0xFF, 0x79, 0xC6),
    selection_bg: Rgba::new(0x44, 0x47, 0x5A, 180),
    selection_inactive_bg: Rgba::new(0x38, 0x3A, 0x4A, 180),
    search_match_bg: Rgba::new(0xF1, 0xFA, 0x8C, 56),
    search_active_bg: Rgba::new(0xFF, 0xB8, 0x6C, 115),
    keyword: Rgb::new(0xFF, 0x79, 0xC6),
    string: Rgb::new(0xF1, 0xFA, 0x8C),
    comment: Rgb::new(0x62, 0x72, 0xA4),
    function: Rgb::new(0x50, 0xFA, 0x7B),
    type_name: Rgb::new(0x8B, 0xE9, 0xFD),
    number: Rgb::new(0xBD, 0x93, 0xF9),
    variable: Rgb::new(0xF8, 0xF8, 0xF2),
    punctuation: Rgb::new(0xFF, 0x79, 0xC6),
    error: Rgb::new(0xFF, 0x55, 0x55),
    warning: Rgb::new(0xFF, 0xB8, 0x6C),
    info: Rgb::new(0x8B, 0xE9, 0xFD),
    virtual_error: Rgb::new(0xFF, 0x6E, 0x6E),
    virtual_warning: Rgb::new(0xBD, 0xC4, 0xDC),
    diff_added: Rgb::new(0x50, 0xFA, 0x7B),
    diff_modified: Rgb::new(0xFF, 0xB8, 0x6C),
    diff_deleted: Rgb::new(0xFF, 0x55, 0x55),
    terminal_bg: Rgb::new(0x28, 0x2A, 0x36),
    terminal_fg: Rgb::new(0xF8, 0xF8, 0xF2),
    ansi: [
        Rgb::new(0x21, 0x22, 0x2C),
        Rgb::new(0xFF, 0x55, 0x55),
        Rgb::new(0x50, 0xFA, 0x7B),
        Rgb::new(0xF1, 0xFA, 0x8C),
        Rgb::new(0xBD, 0x93, 0xF9),
        Rgb::new(0xFF, 0x79, 0xC6),
        Rgb::new(0x8B, 0xE9, 0xFD),
        Rgb::new(0xF8, 0xF8, 0xF2),
        Rgb::new(0x62, 0x72, 0xA4),
        Rgb::new(0xFF, 0x6E, 0x6E),
        Rgb::new(0x69, 0xFF, 0x94),
        Rgb::new(0xFF, 0xFF, 0xA5),
        Rgb::new(0xD6, 0xAC, 0xFF),
        Rgb::new(0xFF, 0x92, 0xDF),
        Rgb::new(0xA4, 0xFF, 0xFF),
        Rgb::new(0xFF, 0xFF, 0xFF),
    ],
};

const ONE_DARK_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x28, 0x2C, 0x34),
    surface: Rgb::new(0x21, 0x25, 0x2B),
    border: Rgb::new(0x3E, 0x44, 0x51),
    text_primary: Rgb::new(0xAB, 0xB2, 0xBF),
    text_muted: Rgb::new(0x5C, 0x63, 0x70),
    text_secondary: Rgb::new(0x82, 0x89, 0x97),
    accent: Rgb::new(0x61, 0xAF, 0xEF),
    accent_soft: Rgb::new(0xC6, 0x78, 0xDD),
    selection_bg: Rgba::new(0x3E, 0x44, 0x51, 200),
    selection_inactive_bg: Rgba::new(0x32, 0x38, 0x42, 200),
    search_match_bg: Rgba::new(0xE5, 0xC0, 0x7B, 56),
    search_active_bg: Rgba::new(0xE5, 0xC0, 0x7B, 115),
    keyword: Rgb::new(0xC6, 0x78, 0xDD),
    string: Rgb::new(0x98, 0xC3, 0x79),
    comment: Rgb::new(0x5C, 0x63, 0x70),
    function: Rgb::new(0x61, 0xAF, 0xEF),
    type_name: Rgb::new(0xE5, 0xC0, 0x7B),
    number: Rgb::new(0xD1, 0x9A, 0x66),
    variable: Rgb::new(0xE0, 0x6C, 0x75),
    punctuation: Rgb::new(0xAB, 0xB2, 0xBF),
    error: Rgb::new(0xE0, 0x6C, 0x75),
    warning: Rgb::new(0xE5, 0xC0, 0x7B),
    info: Rgb::new(0x61, 0xAF, 0xEF),
    virtual_error: Rgb::new(0xBE, 0x50, 0x46),
    virtual_warning: Rgb::new(0x82, 0x89, 0x97),
    diff_added: Rgb::new(0x98, 0xC3, 0x79),
    diff_modified: Rgb::new(0xE5, 0xC0, 0x7B),
    diff_deleted: Rgb::new(0xE0, 0x6C, 0x75),
    terminal_bg: Rgb::new(0x28, 0x2C, 0x34),
    terminal_fg: Rgb::new(0xAB, 0xB2, 0xBF),
    ansi: [
        Rgb::new(0x28, 0x2C, 0x34),
        Rgb::new(0xE0, 0x6C, 0x75),
        Rgb::new(0x98, 0xC3, 0x79),
        Rgb::new(0xE5, 0xC0, 0x7B),
        Rgb::new(0x61, 0xAF, 0xEF),
        Rgb::new(0xC6, 0x78, 0xDD),
        Rgb::new(0x56, 0xB6, 0xC2),
        Rgb::new(0xAB, 0xB2, 0xBF),
        Rgb::new(0x5C, 0x63, 0x70),
        Rgb::new(0xE8, 0x83, 0x8B),
        Rgb::new(0xA9, 0xCF, 0x8E),
        Rgb::new(0xED, 0xCF, 0x94),
        Rgb::new(0x7B, 0xBE, 0xF3),
        Rgb::new(0xD2, 0x91, 0xE4),
        Rgb::new(0x6C, 0xC7, 0xD2),
        Rgb::new(0xD7, 0xDA, 0xE0),
    ],
};

const ROSE_PINE_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x19, 0x17, 0x24),
    surface: Rgb::new(0x1F, 0x1D, 0x2E),
    border: Rgb::new(0x26, 0x23, 0x3A),
    text_primary: Rgb::new(0xE0, 0xDE, 0xF4),
    text_muted: Rgb::new(0x6E, 0x6A, 0x86),
    text_secondary: Rgb::new(0x90, 0x8C, 0xAA),
    accent: Rgb::new(0xEB, 0xBC, 0xBA),
    accent_soft: Rgb::new(0xC4, 0xA7, 0xE7),
    selection_bg: Rgba::new(0x40, 0x3D, 0x52, 180),
    selection_inactive_bg: Rgba::new(0x26, 0x23, 0x3A, 204),
    search_match_bg: Rgba::new(0xF6, 0xC1, 0x77, 56),
    search_active_bg: Rgba::new(0xF6, 0xC1, 0x77, 115),
    keyword: Rgb::new(0x31, 0x74, 0x8F),
    string: Rgb::new(0xF6, 0xC1, 0x77),
    comment: Rgb::new(0x6E, 0x6A, 0x86),
    function: Rgb::new(0xEB, 0xBC, 0xBA),
    type_name: Rgb::new(0x9C, 0xCF, 0xD8),
    number: Rgb::new(0xC4, 0xA7, 0xE7),
    variable: Rgb::new(0xE0, 0xDE, 0xF4),
    punctuation: Rgb::new(0x90, 0x8C, 0xAA),
    error: Rgb::new(0xEB, 0x6F, 0x92),
    warning: Rgb::new(0xF6, 0xC1, 0x77),
    info: Rgb::new(0x9C, 0xCF, 0xD8),
    virtual_error: Rgb::new(0xEB, 0x6F, 0x92),
    virtual_warning: Rgb::new(0x90, 0x8C, 0xAA),
    diff_added: Rgb::new(0x9C, 0xCF, 0xD8),
    diff_modified: Rgb::new(0xF6, 0xC1, 0x77),
    diff_deleted: Rgb::new(0xEB, 0x6F, 0x92),
    terminal_bg: Rgb::new(0x19, 0x17, 0x24),
    terminal_fg: Rgb::new(0xE0, 0xDE, 0xF4),
    ansi: [
        Rgb::new(0x26, 0x23, 0x3A),
        Rgb::new(0xEB, 0x6F, 0x92),
        Rgb::new(0x31, 0x74, 0x8F),
        Rgb::new(0xF6, 0xC1, 0x77),
        Rgb::new(0x9C, 0xCF, 0xD8),
        Rgb::new(0xC4, 0xA7, 0xE7),
        Rgb::new(0xEB, 0xBC, 0xBA),
        Rgb::new(0xE0, 0xDE, 0xF4),
        Rgb::new(0x6E, 0x6A, 0x86),
        Rgb::new(0xEB, 0x6F, 0x92),
        Rgb::new(0x31, 0x74, 0x8F),
        Rgb::new(0xF6, 0xC1, 0x77),
        Rgb::new(0x9C, 0xCF, 0xD8),
        Rgb::new(0xC4, 0xA7, 0xE7),
        Rgb::new(0xEB, 0xBC, 0xBA),
        Rgb::new(0xE0, 0xDE, 0xF4),
    ],
};

const SOLARIZED_DARK_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x00, 0x2B, 0x36),
    surface: Rgb::new(0x07, 0x36, 0x42),
    border: Rgb::new(0x1E, 0x4C, 0x57),
    text_primary: Rgb::new(0x93, 0xA1, 0xA1),
    text_muted: Rgb::new(0x58, 0x6E, 0x75),
    text_secondary: Rgb::new(0x83, 0x94, 0x96),
    accent: Rgb::new(0x26, 0x8B, 0xD2),
    accent_soft: Rgb::new(0x2A, 0xA1, 0x98),
    selection_bg: Rgba::new(0x26, 0x8B, 0xD2, 64),
    selection_inactive_bg: Rgba::new(0x07, 0x36, 0x42, 204),
    search_match_bg: Rgba::new(0xB5, 0x89, 0x00, 64),
    search_active_bg: Rgba::new(0xCB, 0x4B, 0x16, 115),
    keyword: Rgb::new(0x85, 0x99, 0x00),
    string: Rgb::new(0x2A, 0xA1, 0x98),
    comment: Rgb::new(0x58, 0x6E, 0x75),
    function: Rgb::new(0x26, 0x8B, 0xD2),
    type_name: Rgb::new(0xB5, 0x89, 0x00),
    number: Rgb::new(0xD3, 0x36, 0x82),
    variable: Rgb::new(0x93, 0xA1, 0xA1),
    punctuation: Rgb::new(0x83, 0x94, 0x96),
    error: Rgb::new(0xDC, 0x32, 0x2F),
    warning: Rgb::new(0xB5, 0x89, 0x00),
    info: Rgb::new(0x26, 0x8B, 0xD2),
    virtual_error: Rgb::new(0xCB, 0x4B, 0x16),
    virtual_warning: Rgb::new(0x83, 0x94, 0x96),
    diff_added: Rgb::new(0x85, 0x99, 0x00),
    diff_modified: Rgb::new(0xB5, 0x89, 0x00),
    diff_deleted: Rgb::new(0xDC, 0x32, 0x2F),
    terminal_bg: Rgb::new(0x00, 0x2B, 0x36),
    terminal_fg: Rgb::new(0x93, 0xA1, 0xA1),
    ansi: [
        Rgb::new(0x07, 0x36, 0x42),
        Rgb::new(0xDC, 0x32, 0x2F),
        Rgb::new(0x85, 0x99, 0x00),
        Rgb::new(0xB5, 0x89, 0x00),
        Rgb::new(0x26, 0x8B, 0xD2),
        Rgb::new(0xD3, 0x36, 0x82),
        Rgb::new(0x2A, 0xA1, 0x98),
        Rgb::new(0xEE, 0xE8, 0xD5),
        Rgb::new(0x00, 0x2B, 0x36),
        Rgb::new(0xCB, 0x4B, 0x16),
        Rgb::new(0x58, 0x6E, 0x75),
        Rgb::new(0x65, 0x7B, 0x83),
        Rgb::new(0x83, 0x94, 0x96),
        Rgb::new(0x6C, 0x71, 0xC4),
        Rgb::new(0x93, 0xA1, 0xA1),
        Rgb::new(0xFD, 0xF6, 0xE3),
    ],
};

const EVERFOREST_DARK_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x2D, 0x35, 0x3B),
    surface: Rgb::new(0x23, 0x2A, 0x2E),
    border: Rgb::new(0x47, 0x52, 0x58),
    text_primary: Rgb::new(0xD3, 0xC6, 0xAA),
    text_muted: Rgb::new(0x85, 0x92, 0x89),
    text_secondary: Rgb::new(0x9D, 0xA9, 0xA0),
    accent: Rgb::new(0xA7, 0xC0, 0x80),
    accent_soft: Rgb::new(0xDB, 0xBC, 0x7F),
    selection_bg: Rgba::new(0x54, 0x3A, 0x48, 180),
    selection_inactive_bg: Rgba::new(0x3D, 0x48, 0x4D, 204),
    search_match_bg: Rgba::new(0xDB, 0xBC, 0x7F, 56),
    search_active_bg: Rgba::new(0xE6, 0x98, 0x75, 115),
    keyword: Rgb::new(0xE6, 0x7E, 0x80),
    string: Rgb::new(0xA7, 0xC0, 0x80),
    comment: Rgb::new(0x85, 0x92, 0x89),
    function: Rgb::new(0x7F, 0xBB, 0xB3),
    type_name: Rgb::new(0xDB, 0xBC, 0x7F),
    number: Rgb::new(0xD6, 0x99, 0xB6),
    variable: Rgb::new(0xD3, 0xC6, 0xAA),
    punctuation: Rgb::new(0x9D, 0xA9, 0xA0),
    error: Rgb::new(0xE6, 0x7E, 0x80),
    warning: Rgb::new(0xDB, 0xBC, 0x7F),
    info: Rgb::new(0x7F, 0xBB, 0xB3),
    virtual_error: Rgb::new(0xE6, 0x98, 0x75),
    virtual_warning: Rgb::new(0x9D, 0xA9, 0xA0),
    diff_added: Rgb::new(0xA7, 0xC0, 0x80),
    diff_modified: Rgb::new(0xDB, 0xBC, 0x7F),
    diff_deleted: Rgb::new(0xE6, 0x7E, 0x80),
    terminal_bg: Rgb::new(0x2D, 0x35, 0x3B),
    terminal_fg: Rgb::new(0xD3, 0xC6, 0xAA),
    ansi: [
        Rgb::new(0x34, 0x3F, 0x44),
        Rgb::new(0xE6, 0x7E, 0x80),
        Rgb::new(0xA7, 0xC0, 0x80),
        Rgb::new(0xDB, 0xBC, 0x7F),
        Rgb::new(0x7F, 0xBB, 0xB3),
        Rgb::new(0xD6, 0x99, 0xB6),
        Rgb::new(0x83, 0xC0, 0x92),
        Rgb::new(0xD3, 0xC6, 0xAA),
        Rgb::new(0x47, 0x52, 0x58),
        Rgb::new(0xE6, 0x7E, 0x80),
        Rgb::new(0xA7, 0xC0, 0x80),
        Rgb::new(0xDB, 0xBC, 0x7F),
        Rgb::new(0x7F, 0xBB, 0xB3),
        Rgb::new(0xD6, 0x99, 0xB6),
        Rgb::new(0x83, 0xC0, 0x92),
        Rgb::new(0xD3, 0xC6, 0xAA),
    ],
};

const CATPPUCCIN_LATTE_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0xEF, 0xF1, 0xF5),
    surface: Rgb::new(0xE6, 0xE9, 0xEF),
    border: Rgb::new(0xCC, 0xD0, 0xDA),
    text_primary: Rgb::new(0x4C, 0x4F, 0x69),
    text_muted: Rgb::new(0x8C, 0x8F, 0xA1),
    text_secondary: Rgb::new(0x6C, 0x6F, 0x85),
    accent: Rgb::new(0x88, 0x39, 0xEF),
    accent_soft: Rgb::new(0xEA, 0x76, 0xCB),
    selection_bg: Rgba::new(0x1E, 0x66, 0xF5, 44),
    selection_inactive_bg: Rgba::new(0xCC, 0xD0, 0xDA, 160),
    search_match_bg: Rgba::new(0xDF, 0x8E, 0x1D, 56),
    search_active_bg: Rgba::new(0xDF, 0x8E, 0x1D, 108),
    keyword: Rgb::new(0x88, 0x39, 0xEF),
    string: Rgb::new(0x40, 0xA0, 0x2B),
    comment: Rgb::new(0x8C, 0x8F, 0xA1),
    function: Rgb::new(0x1E, 0x66, 0xF5),
    type_name: Rgb::new(0xDF, 0x8E, 0x1D),
    number: Rgb::new(0xFE, 0x64, 0x0B),
    variable: Rgb::new(0x4C, 0x4F, 0x69),
    punctuation: Rgb::new(0x6C, 0x6F, 0x85),
    error: Rgb::new(0xD2, 0x0F, 0x39),
    warning: Rgb::new(0xDF, 0x8E, 0x1D),
    info: Rgb::new(0x04, 0xA5, 0xE5),
    virtual_error: Rgb::new(0xE6, 0x45, 0x53),
    virtual_warning: Rgb::new(0x6C, 0x6F, 0x85),
    diff_added: Rgb::new(0x40, 0xA0, 0x2B),
    diff_modified: Rgb::new(0xDF, 0x8E, 0x1D),
    diff_deleted: Rgb::new(0xD2, 0x0F, 0x39),
    terminal_bg: Rgb::new(0xEF, 0xF1, 0xF5),
    terminal_fg: Rgb::new(0x4C, 0x4F, 0x69),
    ansi: [
        Rgb::new(0x5C, 0x5F, 0x77),
        Rgb::new(0xD2, 0x0F, 0x39),
        Rgb::new(0x40, 0xA0, 0x2B),
        Rgb::new(0xDF, 0x8E, 0x1D),
        Rgb::new(0x1E, 0x66, 0xF5),
        Rgb::new(0xEA, 0x76, 0xCB),
        Rgb::new(0x17, 0x92, 0x99),
        Rgb::new(0xAC, 0xB0, 0xBE),
        Rgb::new(0x6C, 0x6F, 0x85),
        Rgb::new(0xD2, 0x0F, 0x39),
        Rgb::new(0x40, 0xA0, 0x2B),
        Rgb::new(0xDF, 0x8E, 0x1D),
        Rgb::new(0x1E, 0x66, 0xF5),
        Rgb::new(0xEA, 0x76, 0xCB),
        Rgb::new(0x17, 0x92, 0x99),
        Rgb::new(0x4C, 0x4F, 0x69),
    ],
};

const SOLARIZED_LIGHT_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0xFD, 0xF6, 0xE3),
    surface: Rgb::new(0xEE, 0xE8, 0xD5),
    border: Rgb::new(0xD6, 0xCE, 0xB8),
    text_primary: Rgb::new(0x58, 0x6E, 0x75),
    text_muted: Rgb::new(0x93, 0xA1, 0xA1),
    text_secondary: Rgb::new(0x65, 0x7B, 0x83),
    accent: Rgb::new(0x26, 0x8B, 0xD2),
    accent_soft: Rgb::new(0x2A, 0xA1, 0x98),
    selection_bg: Rgba::new(0x26, 0x8B, 0xD2, 46),
    selection_inactive_bg: Rgba::new(0xD6, 0xCE, 0xB8, 160),
    search_match_bg: Rgba::new(0xB5, 0x89, 0x00, 51),
    search_active_bg: Rgba::new(0xCB, 0x4B, 0x16, 102),
    keyword: Rgb::new(0x85, 0x99, 0x00),
    string: Rgb::new(0x2A, 0xA1, 0x98),
    comment: Rgb::new(0x93, 0xA1, 0xA1),
    function: Rgb::new(0x26, 0x8B, 0xD2),
    type_name: Rgb::new(0xB5, 0x89, 0x00),
    number: Rgb::new(0xD3, 0x36, 0x82),
    variable: Rgb::new(0x58, 0x6E, 0x75),
    punctuation: Rgb::new(0x65, 0x7B, 0x83),
    error: Rgb::new(0xDC, 0x32, 0x2F),
    warning: Rgb::new(0xB5, 0x89, 0x00),
    info: Rgb::new(0x26, 0x8B, 0xD2),
    virtual_error: Rgb::new(0xCB, 0x4B, 0x16),
    virtual_warning: Rgb::new(0x65, 0x7B, 0x83),
    diff_added: Rgb::new(0x85, 0x99, 0x00),
    diff_modified: Rgb::new(0xB5, 0x89, 0x00),
    diff_deleted: Rgb::new(0xDC, 0x32, 0x2F),
    terminal_bg: Rgb::new(0xFD, 0xF6, 0xE3),
    terminal_fg: Rgb::new(0x58, 0x6E, 0x75),
    ansi: [
        Rgb::new(0x07, 0x36, 0x42),
        Rgb::new(0xDC, 0x32, 0x2F),
        Rgb::new(0x85, 0x99, 0x00),
        Rgb::new(0xB5, 0x89, 0x00),
        Rgb::new(0x26, 0x8B, 0xD2),
        Rgb::new(0xD3, 0x36, 0x82),
        Rgb::new(0x2A, 0xA1, 0x98),
        Rgb::new(0x65, 0x7B, 0x83),
        Rgb::new(0x00, 0x2B, 0x36),
        Rgb::new(0xCB, 0x4B, 0x16),
        Rgb::new(0x58, 0x6E, 0x75),
        Rgb::new(0x83, 0x94, 0x96),
        Rgb::new(0x93, 0xA1, 0xA1),
        Rgb::new(0x6C, 0x71, 0xC4),
        Rgb::new(0x58, 0x6E, 0x75),
        Rgb::new(0x00, 0x2B, 0x36),
    ],
};

const GRUVBOX_LIGHT_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0xFB, 0xF1, 0xC7),
    surface: Rgb::new(0xF2, 0xE5, 0xBC),
    border: Rgb::new(0xD5, 0xC4, 0xA1),
    text_primary: Rgb::new(0x3C, 0x38, 0x36),
    text_muted: Rgb::new(0x92, 0x83, 0x74),
    text_secondary: Rgb::new(0x66, 0x5C, 0x54),
    accent: Rgb::new(0xB5, 0x76, 0x14),
    accent_soft: Rgb::new(0xAF, 0x3A, 0x03),
    selection_bg: Rgba::new(0xAF, 0x3A, 0x03, 46),
    selection_inactive_bg: Rgba::new(0xD5, 0xC4, 0xA1, 160),
    search_match_bg: Rgba::new(0xB5, 0x76, 0x14, 56),
    search_active_bg: Rgba::new(0xB5, 0x76, 0x14, 108),
    keyword: Rgb::new(0x9D, 0x00, 0x06),
    string: Rgb::new(0x79, 0x74, 0x0E),
    comment: Rgb::new(0x92, 0x83, 0x74),
    function: Rgb::new(0xB5, 0x76, 0x14),
    type_name: Rgb::new(0x42, 0x7B, 0x58),
    number: Rgb::new(0x8F, 0x3F, 0x71),
    variable: Rgb::new(0x3C, 0x38, 0x36),
    punctuation: Rgb::new(0x66, 0x5C, 0x54),
    error: Rgb::new(0x9D, 0x00, 0x06),
    warning: Rgb::new(0xB5, 0x76, 0x14),
    info: Rgb::new(0x07, 0x66, 0x78),
    virtual_error: Rgb::new(0xCC, 0x24, 0x1D),
    virtual_warning: Rgb::new(0x66, 0x5C, 0x54),
    diff_added: Rgb::new(0x79, 0x74, 0x0E),
    diff_modified: Rgb::new(0xB5, 0x76, 0x14),
    diff_deleted: Rgb::new(0x9D, 0x00, 0x06),
    terminal_bg: Rgb::new(0xFB, 0xF1, 0xC7),
    terminal_fg: Rgb::new(0x3C, 0x38, 0x36),
    ansi: [
        Rgb::new(0x3C, 0x38, 0x36),
        Rgb::new(0xCC, 0x24, 0x1D),
        Rgb::new(0x98, 0x97, 0x1A),
        Rgb::new(0xD7, 0x99, 0x21),
        Rgb::new(0x45, 0x85, 0x88),
        Rgb::new(0xB1, 0x62, 0x86),
        Rgb::new(0x68, 0x9D, 0x6A),
        Rgb::new(0x7C, 0x6F, 0x64),
        Rgb::new(0x92, 0x83, 0x74),
        Rgb::new(0x9D, 0x00, 0x06),
        Rgb::new(0x79, 0x74, 0x0E),
        Rgb::new(0xB5, 0x76, 0x14),
        Rgb::new(0x07, 0x66, 0x78),
        Rgb::new(0x8F, 0x3F, 0x71),
        Rgb::new(0x42, 0x7B, 0x58),
        Rgb::new(0x28, 0x28, 0x28),
    ],
};

const COZY_BLACK_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x00, 0x00, 0x00),
    surface: Rgb::new(0x0D, 0x0B, 0x0A),
    border: Rgb::new(0x26, 0x21, 0x1D),
    text_primary: Rgb::new(0xED, 0xE0, 0xD4),
    text_muted: Rgb::new(0x7F, 0x72, 0x68),
    text_secondary: Rgb::new(0xC4, 0xB3, 0xA4),
    accent: Rgb::new(0xE8, 0xA8, 0x7C),
    accent_soft: Rgb::new(0xF3, 0xC9, 0xA8),
    selection_bg: Rgba::new(0xE8, 0xA8, 0x7C, 56),
    selection_inactive_bg: Rgba::new(0x26, 0x21, 0x1D, 204),
    search_match_bg: Rgba::new(0xE8, 0xA8, 0x7C, 56),
    search_active_bg: Rgba::new(0xE8, 0xA8, 0x7C, 115),
    keyword: Rgb::new(0xE8, 0xA8, 0x7C),
    string: Rgb::new(0xB5, 0xC9, 0x9A),
    comment: Rgb::new(0x7F, 0x72, 0x68),
    function: Rgb::new(0xF0, 0xC9, 0x87),
    type_name: Rgb::new(0x9E, 0xC1, 0xCF),
    number: Rgb::new(0xDF, 0xA2, 0xA2),
    variable: Rgb::new(0xED, 0xE0, 0xD4),
    punctuation: Rgb::new(0xB5, 0xA4, 0x96),
    error: Rgb::new(0xE0, 0x7A, 0x7A),
    warning: Rgb::new(0xF0, 0xC9, 0x87),
    info: Rgb::new(0x9E, 0xC1, 0xCF),
    virtual_error: Rgb::new(0xE8, 0xA0, 0xA0),
    virtual_warning: Rgb::new(0xB5, 0xA4, 0x96),
    diff_added: Rgb::new(0xB5, 0xC9, 0x9A),
    diff_modified: Rgb::new(0xF0, 0xC9, 0x87),
    diff_deleted: Rgb::new(0xE0, 0x7A, 0x7A),
    terminal_bg: Rgb::new(0x00, 0x00, 0x00),
    terminal_fg: Rgb::new(0xED, 0xE0, 0xD4),
    ansi: [
        Rgb::new(0x1C, 0x18, 0x15),
        Rgb::new(0xE0, 0x7A, 0x7A),
        Rgb::new(0xB5, 0xC9, 0x9A),
        Rgb::new(0xF0, 0xC9, 0x87),
        Rgb::new(0x9E, 0xC1, 0xCF),
        Rgb::new(0xD4, 0xA5, 0xC4),
        Rgb::new(0x9D, 0xC4, 0xB8),
        Rgb::new(0xD6, 0xC7, 0xB8),
        Rgb::new(0x7F, 0x72, 0x68),
        Rgb::new(0xEB, 0x98, 0x98),
        Rgb::new(0xC9, 0xDA, 0xB2),
        Rgb::new(0xF5, 0xD9, 0xA5),
        Rgb::new(0xB4, 0xD1, 0xDC),
        Rgb::new(0xE2, 0xBE, 0xD5),
        Rgb::new(0xB4, 0xD4, 0xCA),
        Rgb::new(0xF7, 0xEE, 0xE5),
    ],
};

const CRIMSON_DARK_COLORS: ThemeColors = ThemeColors {
    canvas_bg: Rgb::new(0x0D, 0x0B, 0x0C),
    surface: Rgb::new(0x16, 0x12, 0x14),
    border: Rgb::new(0x2E, 0x22, 0x26),
    text_primary: Rgb::new(0xF5, 0xF5, 0xF5),
    text_muted: Rgb::new(0x8C, 0x7A, 0x80),
    text_secondary: Rgb::new(0xD1, 0xC7, 0xCA),
    accent: Rgb::new(0xEF, 0x44, 0x44),
    accent_soft: Rgb::new(0xFC, 0xA5, 0xA5),
    selection_bg: Rgba::new(0xEF, 0x44, 0x44, 60),
    selection_inactive_bg: Rgba::new(0x3A, 0x26, 0x2B, 204),
    search_match_bg: Rgba::new(0xEF, 0x44, 0x44, 56),
    search_active_bg: Rgba::new(0xEF, 0x44, 0x44, 115),
    keyword: Rgb::new(0xEF, 0x44, 0x44),
    string: Rgb::new(0xFC, 0xA5, 0xA5),
    comment: Rgb::new(0x8C, 0x7A, 0x80),
    function: Rgb::new(0xFF, 0xFF, 0xFF),
    type_name: Rgb::new(0xFB, 0x71, 0x85),
    number: Rgb::new(0xF8, 0x71, 0x71),
    variable: Rgb::new(0xF5, 0xF5, 0xF5),
    punctuation: Rgb::new(0xD1, 0xC7, 0xCA),
    error: Rgb::new(0xFF, 0x4D, 0x4F),
    warning: Rgb::new(0xFB, 0xBF, 0x24),
    info: Rgb::new(0xE5, 0xE5, 0xE5),
    virtual_error: Rgb::new(0xFC, 0xA5, 0xA5),
    virtual_warning: Rgb::new(0xD1, 0xC7, 0xCA),
    diff_added: Rgb::new(0x4A, 0xDE, 0x80),
    diff_modified: Rgb::new(0xFB, 0xBF, 0x24),
    diff_deleted: Rgb::new(0xEF, 0x44, 0x44),
    terminal_bg: Rgb::new(0x0D, 0x0B, 0x0C),
    terminal_fg: Rgb::new(0xF5, 0xF5, 0xF5),
    ansi: [
        Rgb::new(0x1C, 0x16, 0x18),
        Rgb::new(0xEF, 0x44, 0x44),
        Rgb::new(0x4A, 0xDE, 0x80),
        Rgb::new(0xFB, 0xBF, 0x24),
        Rgb::new(0x93, 0xC5, 0xFD),
        Rgb::new(0xFB, 0x71, 0x85),
        Rgb::new(0xE5, 0xE5, 0xE5),
        Rgb::new(0xF5, 0xF5, 0xF5),
        Rgb::new(0x6E, 0x5D, 0x62),
        Rgb::new(0xF8, 0x71, 0x71),
        Rgb::new(0x86, 0xEF, 0xAC),
        Rgb::new(0xFD, 0xE6, 0x8A),
        Rgb::new(0xBF, 0xDB, 0xFE),
        Rgb::new(0xFD, 0xA4, 0xAF),
        Rgb::new(0xF5, 0xF5, 0xF5),
        Rgb::new(0xFF, 0xFF, 0xFF),
    ],
};

const BUILTIN_PRESETS: [ThemePresetInfo; 17] = [
    ThemePresetInfo {
        id: "lumen-amber",
        display_name: "Lumen Amber",
        is_light: false,
        accent: LUMEN_AMBER_COLORS.accent,
        canvas_bg: LUMEN_AMBER_COLORS.canvas_bg,
        colors: LUMEN_AMBER_COLORS,
    },
    ThemePresetInfo {
        id: "lumen-slate",
        display_name: "Lumen Slate",
        is_light: false,
        accent: LUMEN_SLATE_COLORS.accent,
        canvas_bg: LUMEN_SLATE_COLORS.canvas_bg,
        colors: LUMEN_SLATE_COLORS,
    },
    ThemePresetInfo {
        id: "nord-minimal",
        display_name: "Nord Minimal",
        is_light: false,
        accent: NORD_MINIMAL_COLORS.accent,
        canvas_bg: NORD_MINIMAL_COLORS.canvas_bg,
        colors: NORD_MINIMAL_COLORS,
    },
    ThemePresetInfo {
        id: "gruvbox-dark",
        display_name: "Gruvbox Dark",
        is_light: false,
        accent: GRUVBOX_DARK_COLORS.accent,
        canvas_bg: GRUVBOX_DARK_COLORS.canvas_bg,
        colors: GRUVBOX_DARK_COLORS,
    },
    ThemePresetInfo {
        id: "lumen-light",
        display_name: "Lumen Light",
        is_light: true,
        accent: LUMEN_LIGHT_COLORS.accent,
        canvas_bg: LUMEN_LIGHT_COLORS.canvas_bg,
        colors: LUMEN_LIGHT_COLORS,
    },
    ThemePresetInfo {
        id: "catppuccin-mocha",
        display_name: "Catppuccin Mocha",
        is_light: false,
        accent: CATPPUCCIN_MOCHA_COLORS.accent,
        canvas_bg: CATPPUCCIN_MOCHA_COLORS.canvas_bg,
        colors: CATPPUCCIN_MOCHA_COLORS,
    },
    ThemePresetInfo {
        id: "tokyo-night",
        display_name: "Tokyo Night",
        is_light: false,
        accent: TOKYO_NIGHT_COLORS.accent,
        canvas_bg: TOKYO_NIGHT_COLORS.canvas_bg,
        colors: TOKYO_NIGHT_COLORS,
    },
    ThemePresetInfo {
        id: "dracula",
        display_name: "Dracula",
        is_light: false,
        accent: DRACULA_COLORS.accent,
        canvas_bg: DRACULA_COLORS.canvas_bg,
        colors: DRACULA_COLORS,
    },
    ThemePresetInfo {
        id: "one-dark",
        display_name: "One Dark",
        is_light: false,
        accent: ONE_DARK_COLORS.accent,
        canvas_bg: ONE_DARK_COLORS.canvas_bg,
        colors: ONE_DARK_COLORS,
    },
    ThemePresetInfo {
        id: "rose-pine",
        display_name: "Rosé Pine",
        is_light: false,
        accent: ROSE_PINE_COLORS.accent,
        canvas_bg: ROSE_PINE_COLORS.canvas_bg,
        colors: ROSE_PINE_COLORS,
    },
    ThemePresetInfo {
        id: "solarized-dark",
        display_name: "Solarized Dark",
        is_light: false,
        accent: SOLARIZED_DARK_COLORS.accent,
        canvas_bg: SOLARIZED_DARK_COLORS.canvas_bg,
        colors: SOLARIZED_DARK_COLORS,
    },
    ThemePresetInfo {
        id: "everforest-dark",
        display_name: "Everforest Dark",
        is_light: false,
        accent: EVERFOREST_DARK_COLORS.accent,
        canvas_bg: EVERFOREST_DARK_COLORS.canvas_bg,
        colors: EVERFOREST_DARK_COLORS,
    },
    ThemePresetInfo {
        id: "catppuccin-latte",
        display_name: "Catppuccin Latte",
        is_light: true,
        accent: CATPPUCCIN_LATTE_COLORS.accent,
        canvas_bg: CATPPUCCIN_LATTE_COLORS.canvas_bg,
        colors: CATPPUCCIN_LATTE_COLORS,
    },
    ThemePresetInfo {
        id: "solarized-light",
        display_name: "Solarized Light",
        is_light: true,
        accent: SOLARIZED_LIGHT_COLORS.accent,
        canvas_bg: SOLARIZED_LIGHT_COLORS.canvas_bg,
        colors: SOLARIZED_LIGHT_COLORS,
    },
    ThemePresetInfo {
        id: "gruvbox-light",
        display_name: "Gruvbox Light",
        is_light: true,
        accent: GRUVBOX_LIGHT_COLORS.accent,
        canvas_bg: GRUVBOX_LIGHT_COLORS.canvas_bg,
        colors: GRUVBOX_LIGHT_COLORS,
    },
    ThemePresetInfo {
        id: "cozy-black",
        display_name: "Cozy Black",
        is_light: false,
        accent: COZY_BLACK_COLORS.accent,
        canvas_bg: COZY_BLACK_COLORS.canvas_bg,
        colors: COZY_BLACK_COLORS,
    },
    ThemePresetInfo {
        id: "crimson-dark",
        display_name: "Crimson Dark",
        is_light: false,
        accent: CRIMSON_DARK_COLORS.accent,
        canvas_bg: CRIMSON_DARK_COLORS.canvas_bg,
        colors: CRIMSON_DARK_COLORS,
    },
];

pub fn list_theme_presets() -> &'static [ThemePresetInfo] {
    &BUILTIN_PRESETS
}

pub fn find_theme_preset(name: &str) -> Option<&'static ThemePresetInfo> {
    let trimmed = name.trim();
    BUILTIN_PRESETS
        .iter()
        .find(|preset| preset.id.eq_ignore_ascii_case(trimmed))
}

fn apply_override(
    field_name: &str,
    value: Option<&str>,
    target: &mut Rgb,
    warnings: &mut Vec<String>,
) -> bool {
    let Some(raw) = value else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    match parse_hex_color(trimmed) {
        Some((r, g, b)) => {
            *target = Rgb::new(r, g, b);
            true
        }
        None => {
            warnings.push(format!(
                "Invalid hex color '{trimmed}' for theme.{field_name}; using preset default."
            ));
            false
        }
    }
}

pub fn resolve_theme_colors(
    preset_name: &str,
    cfg: &ThemeConfig,
) -> (ThemePresetInfo, ThemeColors, Vec<String>) {
    let mut warnings = Vec::new();
    let trimmed_preset = preset_name.trim();
    let preset = if trimmed_preset.is_empty() {
        &BUILTIN_PRESETS[0]
    } else if let Some(found) = find_theme_preset(trimmed_preset) {
        found
    } else {
        warnings.push(format!(
            "Unknown theme preset '{trimmed_preset}'; falling back to 'lumen-amber'."
        ));
        &BUILTIN_PRESETS[0]
    };

    let mut colors = preset.colors;

    if apply_override(
        "canvas_bg",
        cfg.canvas_bg.as_deref(),
        &mut colors.canvas_bg,
        &mut warnings,
    ) {
        colors.terminal_bg = colors.canvas_bg;
    }
    apply_override(
        "surface",
        cfg.surface.as_deref(),
        &mut colors.surface,
        &mut warnings,
    );
    apply_override(
        "border",
        cfg.border.as_deref(),
        &mut colors.border,
        &mut warnings,
    );
    let text_primary_overridden = apply_override(
        "text_primary",
        cfg.text_primary.as_deref(),
        &mut colors.text_primary,
        &mut warnings,
    );
    if text_primary_overridden {
        colors.terminal_fg = colors.text_primary;
        colors.variable = colors.text_primary;
    }
    let text_muted_overridden = apply_override(
        "text_muted",
        cfg.text_muted.as_deref(),
        &mut colors.text_muted,
        &mut warnings,
    );
    if text_muted_overridden {
        colors.comment = colors.text_muted;
    }
    let accent_overridden = apply_override(
        "accent",
        cfg.accent.as_deref(),
        &mut colors.accent,
        &mut warnings,
    );
    if accent_overridden {
        colors.keyword = colors.accent;
    }
    apply_override(
        "accent_soft",
        cfg.accent_soft.as_deref(),
        &mut colors.accent_soft,
        &mut warnings,
    );

    // Explicit syntax overrides always take precedence over cascaded chrome values
    apply_override(
        "syntax_keyword",
        cfg.syntax_keyword.as_deref(),
        &mut colors.keyword,
        &mut warnings,
    );
    apply_override(
        "syntax_string",
        cfg.syntax_string.as_deref(),
        &mut colors.string,
        &mut warnings,
    );
    apply_override(
        "syntax_comment",
        cfg.syntax_comment.as_deref(),
        &mut colors.comment,
        &mut warnings,
    );
    apply_override(
        "syntax_function",
        cfg.syntax_function.as_deref(),
        &mut colors.function,
        &mut warnings,
    );
    apply_override(
        "syntax_type",
        cfg.syntax_type.as_deref(),
        &mut colors.type_name,
        &mut warnings,
    );
    apply_override(
        "syntax_number",
        cfg.syntax_number.as_deref(),
        &mut colors.number,
        &mut warnings,
    );
    apply_override(
        "syntax_variable",
        cfg.syntax_variable.as_deref(),
        &mut colors.variable,
        &mut warnings,
    );
    apply_override(
        "syntax_punctuation",
        cfg.syntax_punctuation.as_deref(),
        &mut colors.punctuation,
        &mut warnings,
    );

    // Diagnostics & git diff overrides
    apply_override(
        "diag_error",
        cfg.diag_error.as_deref(),
        &mut colors.error,
        &mut warnings,
    );
    apply_override(
        "diag_warning",
        cfg.diag_warning.as_deref(),
        &mut colors.warning,
        &mut warnings,
    );
    apply_override(
        "diag_info",
        cfg.diag_info.as_deref(),
        &mut colors.info,
        &mut warnings,
    );
    apply_override(
        "diff_added",
        cfg.diff_added.as_deref(),
        &mut colors.diff_added,
        &mut warnings,
    );
    apply_override(
        "diff_modified",
        cfg.diff_modified.as_deref(),
        &mut colors.diff_modified,
        &mut warnings,
    );
    apply_override(
        "diff_deleted",
        cfg.diff_deleted.as_deref(),
        &mut colors.diff_deleted,
        &mut warnings,
    );

    (*preset, colors, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_builtin_presets_resolve_cleanly_in_order() {
        let presets = list_theme_presets();
        assert_eq!(presets.len(), 17);
        let ids: Vec<&str> = presets.iter().map(|p| p.id).collect();
        assert_eq!(
            ids,
            vec![
                "lumen-amber",
                "lumen-slate",
                "nord-minimal",
                "gruvbox-dark",
                "lumen-light",
                "catppuccin-mocha",
                "tokyo-night",
                "dracula",
                "one-dark",
                "rose-pine",
                "solarized-dark",
                "everforest-dark",
                "catppuccin-latte",
                "solarized-light",
                "gruvbox-light",
                "cozy-black",
                "crimson-dark",
            ]
        );
        assert!(!presets[0].is_light);
        assert!(presets[4].is_light);
        assert_eq!(presets.iter().filter(|p| p.is_light).count(), 4);
        assert_eq!(presets.iter().filter(|p| !p.is_light).count(), 13);

        let cfg = ThemeConfig::default();
        for preset in presets {
            let (resolved_preset, colors, warnings) = resolve_theme_colors(preset.id, &cfg);
            assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
            assert_eq!(resolved_preset.id, preset.id);
            assert_eq!(colors, preset.colors);
            assert_eq!(preset.accent, colors.accent);
            assert_eq!(preset.canvas_bg, colors.canvas_bg);
            assert_eq!(find_theme_preset(preset.id).map(|p| p.id), Some(preset.id));
        }
        assert!(find_theme_preset("LUMEN-LIGHT").is_some());
        assert!(find_theme_preset("TOKYO-NIGHT").is_some());
    }

    #[test]
    fn unknown_preset_warns_and_falls_back_to_amber() {
        let (preset, colors, warnings) =
            resolve_theme_colors("not-a-theme", &ThemeConfig::default());
        assert_eq!(preset.id, "lumen-amber");
        assert_eq!(colors, LUMEN_AMBER_COLORS);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("not-a-theme"));
    }

    #[test]
    fn invalid_hex_override_warns_and_keeps_preset_color() {
        let cfg = ThemeConfig {
            accent: Some("#ZZZZZZ".to_string()),
            canvas_bg: Some("   ".to_string()),
            syntax_string: Some("not-hex".to_string()),
            ..ThemeConfig::default()
        };
        let (preset, colors, warnings) = resolve_theme_colors("nord-minimal", &cfg);
        assert_eq!(preset.id, "nord-minimal");
        assert_eq!(colors.accent, preset.colors.accent);
        assert_eq!(colors.canvas_bg, preset.colors.canvas_bg);
        assert_eq!(colors.string, preset.colors.string);
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn legacy_theme_toml_without_preset_overrides_cleanly() {
        let legacy_toml = r##"
[theme]
canvas_bg = "#111111"
text_primary = "#EEEEEE"
accent = "#FF00AA"
"##;
        let parsed: crate::config::LumenConfig = toml::from_str(legacy_toml).unwrap();
        assert_eq!(parsed.theme.preset, "lumen-amber");
        let (preset, colors, warnings) = resolve_theme_colors(&parsed.theme.preset, &parsed.theme);
        assert_eq!(preset.id, "lumen-amber");
        assert!(warnings.is_empty());
        assert_eq!(colors.canvas_bg, Rgb::new(0x11, 0x11, 0x11));
        assert_eq!(colors.terminal_bg, Rgb::new(0x11, 0x11, 0x11));
        assert_eq!(colors.text_primary, Rgb::new(0xEE, 0xEE, 0xEE));
        assert_eq!(colors.terminal_fg, Rgb::new(0xEE, 0xEE, 0xEE));
        assert_eq!(colors.variable, Rgb::new(0xEE, 0xEE, 0xEE));
        assert_eq!(colors.accent, Rgb::new(0xFF, 0x00, 0xAA));
        assert_eq!(colors.keyword, Rgb::new(0xFF, 0x00, 0xAA));
        // Unspecified keys inherit from preset
        assert_eq!(colors.surface, preset.colors.surface);
    }

    #[test]
    fn explicit_syntax_override_wins_over_chrome_cascade() {
        let cfg = ThemeConfig {
            accent: Some("#123456".to_string()),
            syntax_keyword: Some("#654321".to_string()),
            ..ThemeConfig::default()
        };
        let (_, colors, warnings) = resolve_theme_colors("lumen-amber", &cfg);
        assert!(warnings.is_empty());
        assert_eq!(colors.accent, Rgb::new(0x12, 0x34, 0x56));
        assert_eq!(colors.keyword, Rgb::new(0x65, 0x43, 0x21));
    }

    #[test]
    fn srgb_linear_conversion_sanity_including_light_canvas() {
        assert_eq!(srgb_channel_to_linear(0), 0.0);
        assert!((srgb_channel_to_linear(255) - 1.0).abs() < 1e-6);
        assert_eq!(linear_to_srgb_channel(0.0), 0);
        assert_eq!(linear_to_srgb_channel(1.0), 255);

        let light = Rgb::new(0xF8, 0xFA, 0xFC);
        let lin = light.to_linear();
        assert!(lin[0] > 0.9 && lin[0] < 1.0);
        assert!(lin[1] > 0.9 && lin[1] < 1.0);
        assert!(lin[2] > 0.95 && lin[2] < 1.0);
        assert_eq!(light.to_hex(), "#F8FAFC");

        for byte in 0..=255u8 {
            let roundtrip = linear_to_srgb_channel(srgb_channel_to_linear(byte));
            assert_eq!(roundtrip, byte);
        }
    }
}
