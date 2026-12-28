use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LineEnding {
    #[default]
    Lf,
    CrLf,
}

impl LineEnding {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Lf => "LF",
            Self::CrLf => "CRLF",
        }
    }

    pub const fn toggle(self) -> Self {
        match self {
            Self::Lf => Self::CrLf,
            Self::CrLf => Self::Lf,
        }
    }

    pub fn from_config_str(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "lf" => Some(Self::Lf),
            "crlf" => Some(Self::CrLf),
            _ => None,
        }
    }

    pub fn detect(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut crlf_count = 0usize;
        let mut lf_count = 0usize;
        let mut i = 0usize;
        while i < bytes.len() {
            if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                crlf_count += 1;
                i += 2;
                continue;
            }
            if bytes[i] == b'\n' {
                lf_count += 1;
            }
            i += 1;
        }
        if crlf_count > 0 && crlf_count >= lf_count {
            Self::CrLf
        } else {
            Self::Lf
        }
    }

    pub fn apply_to_str(text: &str, eol: Self) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\r' {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(eol.as_str());
            } else if ch == '\n' {
                out.push_str(eol.as_str());
            } else {
                out.push(ch);
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FileEncoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    Windows1252,
}

impl FileEncoding {
    pub const ALL: &'static [FileEncoding] = &[
        Self::Utf8,
        Self::Utf8Bom,
        Self::Utf16Le,
        Self::Utf16Be,
        Self::Windows1252,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 with BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Windows1252 => "Windows-1252",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Utf16Le => "UTF-16 LE",
            Self::Utf16Be => "UTF-16 BE",
            Self::Windows1252 => "CP1252",
        }
    }

    pub const fn all() -> &'static [FileEncoding] {
        Self::ALL
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedText {
    pub text: String,
    pub encoding: FileEncoding,
    pub line_ending: LineEnding,
    pub lossy: bool,
}

const WIN1252_HIGH_CONTROL: [char; 32] = [
    '\u{20AC}', // 0x80 Euro Sign
    '\u{FFFD}', // 0x81 undefined
    '\u{201A}', // 0x82 Single Low-9 Quotation Mark
    '\u{0192}', // 0x83 Latin Small Letter F With Hook
    '\u{201E}', // 0x84 Double Low-9 Quotation Mark
    '\u{2026}', // 0x85 Horizontal Ellipsis
    '\u{2020}', // 0x86 Dagger
    '\u{2021}', // 0x87 Double Dagger
    '\u{02C6}', // 0x88 Modifier Letter Circumflex Accent
    '\u{2030}', // 0x89 Per Mille Sign
    '\u{0160}', // 0x8A Latin Capital Letter S With Caron
    '\u{2039}', // 0x8B Single Left-Pointing Angle Quotation Mark
    '\u{0152}', // 0x8C Latin Capital Ligature OE
    '\u{FFFD}', // 0x8D undefined
    '\u{017D}', // 0x8E Latin Capital Letter Z With Caron
    '\u{FFFD}', // 0x8F undefined
    '\u{FFFD}', // 0x90 undefined
    '\u{2018}', // 0x91 Left Single Quotation Mark
    '\u{2019}', // 0x92 Right Single Quotation Mark
    '\u{201C}', // 0x93 Left Double Quotation Mark
    '\u{201D}', // 0x94 Right Double Quotation Mark
    '\u{2022}', // 0x95 Bullet
    '\u{2013}', // 0x96 En Dash
    '\u{2014}', // 0x97 Em Dash
    '\u{02DC}', // 0x98 Small Tilde
    '\u{2122}', // 0x99 Trade Mark Sign
    '\u{0161}', // 0x9A Latin Small Letter S With Caron
    '\u{203A}', // 0x9B Single Right-Pointing Angle Quotation Mark
    '\u{0153}', // 0x9C Latin Small Ligature OE
    '\u{FFFD}', // 0x9D undefined
    '\u{017E}', // 0x9E Latin Small Letter Z With Caron
    '\u{0178}', // 0x9F Latin Capital Letter Y With Diaeresis
];

fn decode_utf16(payload: &[u8], little_endian: bool) -> (String, bool) {
    let (chunks, remainder) = payload.as_chunks::<2>();
    let mut lossy = !remainder.is_empty();
    let units = chunks.iter().map(|chunk| {
        if little_endian {
            u16::from_le_bytes(*chunk)
        } else {
            u16::from_be_bytes(*chunk)
        }
    });
    let mut out = String::with_capacity(payload.len() / 2);
    for decoded in char::decode_utf16(units) {
        match decoded {
            Ok(ch) => out.push(ch),
            Err(_) => {
                lossy = true;
                out.push('\u{FFFD}');
            }
        }
    }
    if !remainder.is_empty() {
        out.push('\u{FFFD}');
    }
    (out, lossy)
}

fn decode_windows1252(bytes: &[u8]) -> (String, bool) {
    let mut out = String::with_capacity(bytes.len());
    let mut lossy = false;
    for &b in bytes {
        if (0x80..=0x9F).contains(&b) {
            let ch = WIN1252_HIGH_CONTROL[(b - 0x80) as usize];
            if ch == '\u{FFFD}' {
                lossy = true;
            }
            out.push(ch);
        } else {
            out.push(char::from(b));
        }
    }
    (out, lossy)
}

fn encode_windows1252_char(ch: char) -> u8 {
    let code = ch as u32;
    if code <= 0x7F || (0xA0..=0xFF).contains(&code) {
        return code as u8;
    }
    for (idx, &mapped) in WIN1252_HIGH_CONTROL.iter().enumerate() {
        if mapped != '\u{FFFD}' && mapped == ch {
            return (0x80 + idx) as u8;
        }
    }
    b'?'
}

pub fn decode_bytes(bytes: &[u8]) -> DecodedText {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let (text, lossy) = match std::str::from_utf8(rest) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), true),
        };
        let line_ending = LineEnding::detect(&text);
        return DecodedText {
            text,
            encoding: FileEncoding::Utf8Bom,
            line_ending,
            lossy,
        };
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (text, lossy) = decode_utf16(rest, true);
        let line_ending = LineEnding::detect(&text);
        return DecodedText {
            text,
            encoding: FileEncoding::Utf16Le,
            line_ending,
            lossy,
        };
    }

    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (text, lossy) = decode_utf16(rest, false);
        let line_ending = LineEnding::detect(&text);
        return DecodedText {
            text,
            encoding: FileEncoding::Utf16Be,
            line_ending,
            lossy,
        };
    }

    if let Ok(s) = std::str::from_utf8(bytes) {
        let text = s.to_string();
        let line_ending = LineEnding::detect(&text);
        return DecodedText {
            text,
            encoding: FileEncoding::Utf8,
            line_ending,
            lossy: false,
        };
    }

    let (text, lossy) = decode_windows1252(bytes);
    let line_ending = LineEnding::detect(&text);
    DecodedText {
        text,
        encoding: FileEncoding::Windows1252,
        line_ending,
        lossy,
    }
}

pub fn decode_bytes_as(bytes: &[u8], encoding: FileEncoding) -> DecodedText {
    let (text, lossy) = match encoding {
        FileEncoding::Utf8 => match std::str::from_utf8(bytes) {
            Ok(s) => (s.to_string(), false),
            Err(_) => (String::from_utf8_lossy(bytes).into_owned(), true),
        },
        FileEncoding::Utf8Bom => {
            let payload = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
            match std::str::from_utf8(payload) {
                Ok(s) => (s.to_string(), false),
                Err(_) => (String::from_utf8_lossy(payload).into_owned(), true),
            }
        }
        FileEncoding::Utf16Le => {
            let payload = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
            decode_utf16(payload, true)
        }
        FileEncoding::Utf16Be => {
            let payload = bytes.strip_prefix(&[0xFE, 0xFF]).unwrap_or(bytes);
            decode_utf16(payload, false)
        }
        FileEncoding::Windows1252 => decode_windows1252(bytes),
    };
    let line_ending = LineEnding::detect(&text);
    DecodedText {
        text,
        encoding,
        line_ending,
        lossy,
    }
}

pub fn encode_string(text: &str, encoding: FileEncoding, eol: LineEnding) -> Vec<u8> {
    let normalized = LineEnding::apply_to_str(text, eol);
    encode_raw_str(&normalized, encoding)
}

pub fn encode_raw_str(text: &str, encoding: FileEncoding) -> Vec<u8> {
    match encoding {
        FileEncoding::Utf8 => text.as_bytes().to_vec(),
        FileEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        FileEncoding::Utf16Le => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        FileEncoding::Utf16Be => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFE, 0xFF]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_be_bytes());
            }
            out
        }
        FileEncoding::Windows1252 => text.chars().map(encode_windows1252_char).collect(),
    }
}

pub fn trim_trailing_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut start = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            let line = &text[start..i];
            out.push_str(line.trim_end_matches([' ', '\t']));
            out.push_str("\r\n");
            i += 2;
            start = i;
        } else if bytes[i] == b'\n' || bytes[i] == b'\r' {
            let line = &text[start..i];
            out.push_str(line.trim_end_matches([' ', '\t']));
            out.push(bytes[i] as char);
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start <= text.len() {
        let tail = &text[start..];
        out.push_str(tail.trim_end_matches([' ', '\t']));
    }
    out
}

pub fn ensure_final_newline<'a>(text: &'a str, eol: LineEnding) -> Cow<'a, str> {
    if text.is_empty() || text.ends_with('\n') || text.ends_with('\r') {
        Cow::Borrowed(text)
    } else {
        let mut out = String::with_capacity(text.len() + eol.as_str().len());
        out.push_str(text);
        out.push_str(eol.as_str());
        Cow::Owned(out)
    }
}
