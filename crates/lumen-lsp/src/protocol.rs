use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use lumen_core::{DiagnosticItem, DiagnosticSeverity, normalize_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspError(pub String);

impl LspError {
    pub fn is_not_found(&self) -> bool {
        self.0.contains("server binary not found")
    }

    pub fn not_found(program: &str) -> Self {
        Self(format!(
            "failed to spawn LSP server '{program}': server binary not found (install it or configure [lsp.servers])"
        ))
    }
}

impl fmt::Display for LspError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LspError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PositionEncoding {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}

impl PositionEncoding {
    pub fn from_lsp_kind(kind: Option<&lsp_types::PositionEncodingKind>) -> Self {
        match kind {
            Some(k) if *k == lsp_types::PositionEncodingKind::UTF8 => Self::Utf8,
            Some(k) if *k == lsp_types::PositionEncodingKind::UTF32 => Self::Utf32,
            _ => Self::Utf16,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocationTarget {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
}

pub fn path_to_uri(path: &Path) -> Result<lsp_types::Uri, LspError> {
    let normalized = normalize_path(path);
    let raw = normalized.to_str().ok_or_else(|| {
        LspError(format!(
            "path is not valid UTF-8 and cannot be converted to URI: {}",
            normalized.display()
        ))
    })?;

    let unix_like = normalize_slashes_for_uri(raw)?;
    let mut uri_str = String::with_capacity("file://".len() + unix_like.len() + 16);
    uri_str.push_str("file://");

    let bytes = unix_like.as_bytes();
    // Preserve Windows drive prefix `/C:` (colon unencoded) while encoding everything else safely.
    let mut idx = 0usize;
    if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
        uri_str.push('/');
        uri_str.push(bytes[1] as char);
        uri_str.push(':');
        idx = 3;
    }

    for &b in &bytes[idx..] {
        if is_uri_path_unreserved_or_slash(b) {
            uri_str.push(b as char);
        } else {
            push_percent_encoded_byte(&mut uri_str, b);
        }
    }

    lsp_types::Uri::from_str(&uri_str).map_err(|err| {
        LspError(format!(
            "failed to construct LSP Uri from '{uri_str}': {err}"
        ))
    })
}

pub fn uri_to_path(uri: &lsp_types::Uri) -> Option<PathBuf> {
    if !uri.scheme()?.as_str().eq_ignore_ascii_case("file") {
        return None;
    }
    if let Some(auth) = uri.authority() {
        let host = auth.host().as_str();
        if !host.is_empty() && !host.eq_ignore_ascii_case("localhost") {
            return None;
        }
    }

    let raw_path = uri.path().as_str();
    let decoded_bytes = percent_decode_bytes(raw_path.as_bytes())?;
    let decoded = String::from_utf8(decoded_bytes).ok()?;

    #[cfg(windows)]
    {
        let bytes = decoded.as_bytes();
        let trimmed = if bytes.len() >= 3
            && bytes[0] == b'/'
            && bytes[1].is_ascii_alphabetic()
            && bytes[2] == b':'
        {
            &decoded[1..]
        } else {
            &decoded
        };
        Some(normalize_path(Path::new(&trimmed.replace('/', "\\"))))
    }

    #[cfg(not(windows))]
    {
        if decoded.is_empty() {
            return None;
        }
        Some(PathBuf::from(decoded))
    }
}

fn normalize_slashes_for_uri(raw: &str) -> Result<String, LspError> {
    #[cfg(windows)]
    {
        let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
        let replaced = stripped.replace('\\', "/");
        let bytes = replaced.as_bytes();
        if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            return Ok(format!("/{replaced}"));
        }
        if replaced.starts_with('/') {
            return Ok(replaced);
        }
        Err(LspError(format!(
            "cannot convert relative Windows path to file URI: {raw}"
        )))
    }

    #[cfg(not(windows))]
    {
        if raw.starts_with('/') {
            Ok(raw.to_string())
        } else {
            Err(LspError(format!(
                "cannot convert relative path to file URI: {raw}"
            )))
        }
    }
}

fn is_uri_path_unreserved_or_slash(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/')
}

fn push_percent_encoded_byte(out: &mut String, byte: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(HEX[(byte >> 4) as usize] as char);
    out.push(HEX[(byte & 0x0F) as usize] as char);
}

fn percent_decode_bytes(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len());
    let mut i = 0usize;
    while i < input.len() {
        if input[i] == b'%' {
            if i + 2 >= input.len() {
                return None;
            }
            let hi = hex_val(input[i + 1])?;
            let lo = hex_val(input[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(input[i]);
            i += 1;
        }
    }
    Some(out)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn char_col_to_lsp_col(line_str: &str, char_col: usize, encoding: PositionEncoding) -> u32 {
    match encoding {
        PositionEncoding::Utf32 => char_col.min(line_str.chars().count()) as u32,
        PositionEncoding::Utf8 => line_str
            .char_indices()
            .nth(char_col)
            .map(|(byte_idx, _)| byte_idx)
            .unwrap_or(line_str.len()) as u32,
        PositionEncoding::Utf16 => lumen_core::char_col_to_utf16(line_str, char_col),
    }
}

pub fn lsp_col_to_char_col(line_str: &str, lsp_col: u32, encoding: PositionEncoding) -> usize {
    match encoding {
        PositionEncoding::Utf32 => (lsp_col as usize).min(line_str.chars().count()),
        PositionEncoding::Utf8 => {
            let mut target = (lsp_col as usize).min(line_str.len());
            while target > 0 && !line_str.is_char_boundary(target) {
                target -= 1;
            }
            line_str[..target].chars().count()
        }
        PositionEncoding::Utf16 => lumen_core::utf16_to_char_col(line_str, lsp_col),
    }
}

pub(crate) fn line_at(text: &str, line_idx: usize) -> Option<&str> {
    text.split('\n')
        .nth(line_idx)
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
}

fn map_severity(severity: Option<lsp_types::DiagnosticSeverity>) -> DiagnosticSeverity {
    match severity {
        Some(lsp_types::DiagnosticSeverity::ERROR) => DiagnosticSeverity::Error,
        Some(lsp_types::DiagnosticSeverity::WARNING) | None => DiagnosticSeverity::Warning,
        Some(lsp_types::DiagnosticSeverity::INFORMATION) => DiagnosticSeverity::Info,
        Some(lsp_types::DiagnosticSeverity::HINT) => DiagnosticSeverity::Hint,
        _ => DiagnosticSeverity::Warning,
    }
}

pub fn parse_publish_diagnostics(
    params: &lsp_types::PublishDiagnosticsParams,
) -> Option<(PathBuf, Vec<DiagnosticItem>)> {
    let path = uri_to_path(&params.uri)?;
    let items = params
        .diagnostics
        .iter()
        .map(|diag| {
            let line = diag.range.start.line as usize;
            let col_start = diag.range.start.character as usize;
            let col_end = if diag.range.end.line > diag.range.start.line {
                usize::MAX
            } else {
                diag.range.end.character as usize
            };
            DiagnosticItem {
                line,
                col_start,
                col_end,
                severity: map_severity(diag.severity),
                message: diag.message.clone(),
            }
        })
        .collect();
    Some((path, items))
}

pub fn parse_publish_diagnostics_with_text(
    params: &lsp_types::PublishDiagnosticsParams,
    doc_text: Option<&str>,
    encoding: PositionEncoding,
) -> Option<(PathBuf, Vec<DiagnosticItem>)> {
    let path = uri_to_path(&params.uri)?;
    let disk_fallback = if doc_text.is_none() && encoding != PositionEncoding::Utf32 {
        std::fs::read_to_string(&path).ok()
    } else {
        None
    };
    let effective_text = doc_text.or(disk_fallback.as_deref());
    let lines: Option<Vec<&str>> = effective_text.map(|t| {
        t.split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l))
            .collect()
    });

    let items = params
        .diagnostics
        .iter()
        .map(|diag| {
            let line = diag.range.start.line as usize;
            let line_slice = lines.as_ref().and_then(|ls| ls.get(line).copied());
            let col_start = match line_slice {
                Some(s) => lsp_col_to_char_col(s, diag.range.start.character, encoding),
                None => diag.range.start.character as usize,
            };
            let col_end = if diag.range.end.line > diag.range.start.line {
                usize::MAX
            } else {
                match line_slice {
                    Some(s) => lsp_col_to_char_col(s, diag.range.end.character, encoding),
                    None => diag.range.end.character as usize,
                }
            };
            DiagnosticItem {
                line,
                col_start,
                col_end,
                severity: map_severity(diag.severity),
                message: diag.message.clone(),
            }
        })
        .collect();

    Some((path, items))
}

pub fn parse_locations_response(
    resp: Option<lsp_types::GotoDefinitionResponse>,
) -> Vec<LocationTarget> {
    let Some(resp) = resp else {
        return Vec::new();
    };
    match resp {
        lsp_types::GotoDefinitionResponse::Scalar(loc) => uri_to_path(&loc.uri)
            .map(|path| {
                vec![LocationTarget {
                    path,
                    line: loc.range.start.line as usize,
                    col: loc.range.start.character as usize,
                }]
            })
            .unwrap_or_default(),
        lsp_types::GotoDefinitionResponse::Array(locs) => locs
            .into_iter()
            .filter_map(|loc| {
                Some(LocationTarget {
                    path: uri_to_path(&loc.uri)?,
                    line: loc.range.start.line as usize,
                    col: loc.range.start.character as usize,
                })
            })
            .collect(),
        lsp_types::GotoDefinitionResponse::Link(links) => links
            .into_iter()
            .filter_map(|link| {
                Some(LocationTarget {
                    path: uri_to_path(&link.target_uri)?,
                    line: link.target_selection_range.start.line as usize,
                    col: link.target_selection_range.start.character as usize,
                })
            })
            .collect(),
    }
}

pub fn parse_locations_response_value(
    value: serde_json::Value,
) -> Result<Vec<LocationTarget>, String> {
    if value.is_null() {
        return Ok(Vec::new());
    }
    let parsed: lsp_types::GotoDefinitionResponse = serde_json::from_value(value)
        .map_err(|err| format!("invalid locations response: {err}"))?;
    Ok(parse_locations_response(Some(parsed)))
}

pub fn parse_goto_definition_response(
    resp: Option<lsp_types::GotoDefinitionResponse>,
) -> Option<LocationTarget> {
    parse_locations_response(resp).into_iter().next()
}

pub(crate) fn convert_location_target_col(
    mut target: LocationTarget,
    doc_text: Option<&str>,
    encoding: PositionEncoding,
) -> LocationTarget {
    if encoding == PositionEncoding::Utf32 {
        return target;
    }
    let disk_fallback = if doc_text.is_none() {
        std::fs::read_to_string(&target.path).ok()
    } else {
        None
    };
    if let Some(text) = doc_text.or(disk_fallback.as_deref())
        && let Some(line_str) = line_at(text, target.line)
    {
        target.col = lsp_col_to_char_col(line_str, target.col as u32, encoding);
    }
    target
}

pub fn lsp_col_to_utf16_col(line_str: &str, lsp_col: u32, encoding: PositionEncoding) -> u32 {
    if encoding == PositionEncoding::Utf16 {
        let char_col = lsp_col_to_char_col(line_str, lsp_col, PositionEncoding::Utf16);
        return lumen_core::char_col_to_utf16(line_str, char_col);
    }
    let char_col = lsp_col_to_char_col(line_str, lsp_col, encoding);
    lumen_core::char_col_to_utf16(line_str, char_col)
}

pub fn lsp_col_to_byte_in_line(line_str: &str, lsp_col: u32, encoding: PositionEncoding) -> usize {
    match encoding {
        PositionEncoding::Utf8 => {
            let mut target = (lsp_col as usize).min(line_str.len());
            while target > 0 && !line_str.is_char_boundary(target) {
                target -= 1;
            }
            target
        }
        PositionEncoding::Utf32 => line_str
            .char_indices()
            .nth(lsp_col as usize)
            .map(|(b, _)| b)
            .unwrap_or(line_str.len()),
        PositionEncoding::Utf16 => {
            let char_col = lsp_col_to_char_col(line_str, lsp_col, PositionEncoding::Utf16);
            line_str
                .char_indices()
                .nth(char_col)
                .map(|(b, _)| b)
                .unwrap_or(line_str.len())
        }
    }
}

pub fn extract_semantic_tokens_legend(
    caps: &lsp_types::ServerCapabilities,
) -> Option<lumen_core::SemanticTokenLegend> {
    let provider = caps.semantic_tokens_provider.as_ref()?;
    let legend = match provider {
        lsp_types::SemanticTokensServerCapabilities::SemanticTokensOptions(opts) => &opts.legend,
        lsp_types::SemanticTokensServerCapabilities::SemanticTokensRegistrationOptions(reg) => {
            &reg.semantic_tokens_options.legend
        }
    };
    Some(lumen_core::SemanticTokenLegend {
        token_types: legend
            .token_types
            .iter()
            .map(|t| t.as_str().to_string())
            .collect(),
        token_modifiers: legend
            .token_modifiers
            .iter()
            .map(|m| m.as_str().to_string())
            .collect(),
    })
}

/// Decodes LSP delta-encoded `semanticTokens/full` integer arrays into document-absolute
/// UTF-8 byte `SemanticTokenSpan`s, respecting the negotiated `PositionEncoding`.
pub fn decode_semantic_tokens_data(
    data: &[u32],
    text: &str,
    legend: &lumen_core::SemanticTokenLegend,
    encoding: PositionEncoding,
) -> Vec<lumen_core::SemanticTokenSpan> {
    if data.len() < 5 || text.is_empty() {
        return Vec::new();
    }

    let mut line_slices: Vec<(usize, &str)> = Vec::new();
    let mut offset = 0usize;
    for raw_line in text.split('\n') {
        let stripped = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        line_slices.push((offset, stripped));
        offset += raw_line.len() + 1;
    }

    let mut out = Vec::with_capacity(data.len() / 5);
    let mut cur_line = 0usize;
    let mut cur_col_lsp = 0u32;

    for chunk in data.as_chunks::<5>().0 {
        let delta_line = chunk[0] as usize;
        let delta_start = chunk[1];
        let length = chunk[2];
        let token_type = chunk[3];
        let modifiers = chunk[4];

        cur_line = cur_line.saturating_add(delta_line);
        if delta_line > 0 {
            cur_col_lsp = delta_start;
        } else {
            cur_col_lsp = cur_col_lsp.saturating_add(delta_start);
        }

        let Some(&(line_start_byte, line_str)) = line_slices.get(cur_line) else {
            break;
        };
        if length == 0 {
            continue;
        }
        let start_in_line = lsp_col_to_byte_in_line(line_str, cur_col_lsp, encoding);
        let end_in_line =
            lsp_col_to_byte_in_line(line_str, cur_col_lsp.saturating_add(length), encoding);
        if start_in_line >= end_in_line {
            continue;
        }
        let Some(kind) = legend.map_highlight_kind(token_type, modifiers) else {
            continue;
        };
        out.push(lumen_core::SemanticTokenSpan {
            start_byte: line_start_byte + start_in_line,
            end_byte: line_start_byte + end_in_line,
            kind,
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lsp_types::{
        Diagnostic, GotoDefinitionResponse, Location, LocationLink, Position,
        PublishDiagnosticsParams, Range,
    };

    #[test]
    fn path_uri_roundtrip_special_chars_and_utf8() {
        let path = PathBuf::from("/tmp/lumen test dir/file #1?%25/café 🦀.rs");
        let uri = path_to_uri(&path).unwrap();
        let uri_str = uri.as_str();
        assert!(uri_str.starts_with("file:///"));
        assert!(!uri_str.contains(' '));
        assert!(!uri_str.contains('#'));
        assert!(!uri_str.contains('?'));
        assert!(uri_str.contains("%2525"));

        let decoded = uri_to_path(&uri).unwrap();
        assert_eq!(decoded, normalize_path(&path));
    }

    #[test]
    fn uri_to_path_rejects_non_file_schemes() {
        let uri = lsp_types::Uri::from_str("https://example.com/foo.rs").unwrap();
        assert_eq!(uri_to_path(&uri), None);
    }

    #[test]
    fn position_encoding_conversions() {
        // 'a' (1B, 1u16), 'é' (2B, 1u16), '🦀' (4B, 2u16), '中' (3B, 1u16)
        let line = "aé🦀中";

        // char_col = 3 ('中') -> Utf32: 3, Utf8: 7, Utf16: 4
        assert_eq!(char_col_to_lsp_col(line, 3, PositionEncoding::Utf32), 3);
        assert_eq!(char_col_to_lsp_col(line, 3, PositionEncoding::Utf8), 7);
        assert_eq!(char_col_to_lsp_col(line, 3, PositionEncoding::Utf16), 4);

        // Clamping beyond end
        assert_eq!(char_col_to_lsp_col(line, 99, PositionEncoding::Utf32), 4);
        assert_eq!(char_col_to_lsp_col(line, 99, PositionEncoding::Utf8), 10);
        assert_eq!(char_col_to_lsp_col(line, 99, PositionEncoding::Utf16), 5);

        // Roundtrip back to char_col
        assert_eq!(lsp_col_to_char_col(line, 3, PositionEncoding::Utf32), 3);
        assert_eq!(lsp_col_to_char_col(line, 7, PositionEncoding::Utf8), 3);
        assert_eq!(lsp_col_to_char_col(line, 4, PositionEncoding::Utf16), 3);

        // Mid-character clamping (inside '🦀': UTF-8 byte 4 -> char 2; UTF-16 unit 3 -> char 2)
        assert_eq!(lsp_col_to_char_col(line, 4, PositionEncoding::Utf8), 2);
        assert_eq!(lsp_col_to_char_col(line, 3, PositionEncoding::Utf16), 2);
    }

    #[test]
    fn parse_publish_diagnostics_severities_multiline_and_text_conversion() {
        let path = PathBuf::from("/tmp/lumen_diag_test.rs");
        let uri = path_to_uri(&path).unwrap();
        let params = PublishDiagnosticsParams {
            uri,
            diagnostics: vec![
                Diagnostic {
                    range: Range::new(Position::new(0, 2), Position::new(0, 4)),
                    severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                    message: "err".to_string(),
                    ..Default::default()
                },
                Diagnostic {
                    range: Range::new(Position::new(1, 0), Position::new(3, 5)),
                    severity: None,
                    message: "multi".to_string(),
                    ..Default::default()
                },
                Diagnostic {
                    range: Range::new(Position::new(0, 0), Position::new(0, 1)),
                    severity: Some(lsp_types::DiagnosticSeverity::INFORMATION),
                    message: "info".to_string(),
                    ..Default::default()
                },
                Diagnostic {
                    range: Range::new(Position::new(0, 0), Position::new(0, 1)),
                    severity: Some(lsp_types::DiagnosticSeverity::HINT),
                    message: "hint".to_string(),
                    ..Default::default()
                },
            ],
            version: None,
        };

        let (parsed_path, items) = parse_publish_diagnostics(&params).unwrap();
        assert_eq!(parsed_path, normalize_path(&path));
        assert_eq!(items.len(), 4);
        assert_eq!(items[0].severity, DiagnosticSeverity::Error);
        assert_eq!(items[0].col_start, 2);
        assert_eq!(items[0].col_end, 4);
        assert_eq!(items[1].severity, DiagnosticSeverity::Warning);
        assert_eq!(items[1].col_end, usize::MAX);
        assert_eq!(items[2].severity, DiagnosticSeverity::Info);
        assert_eq!(items[3].severity, DiagnosticSeverity::Hint);

        // With UTF-16 encoding on "🦀x" (line 0: '🦀' is 2 UTF-16 units, 'x' is at UTF-16 col 2..3 -> char col 1..2)
        let text = "🦀x\nsecond line\n";
        let params_utf16 = PublishDiagnosticsParams {
            uri: path_to_uri(&path).unwrap(),
            diagnostics: vec![Diagnostic {
                range: Range::new(Position::new(0, 2), Position::new(0, 3)),
                severity: Some(lsp_types::DiagnosticSeverity::ERROR),
                message: "utf16".to_string(),
                ..Default::default()
            }],
            version: None,
        };
        let (_, converted) =
            parse_publish_diagnostics_with_text(&params_utf16, Some(text), PositionEncoding::Utf16)
                .unwrap();
        assert_eq!(converted[0].col_start, 1);
        assert_eq!(converted[0].col_end, 2);
    }

    #[test]
    fn parse_goto_definition_variants() {
        let path = PathBuf::from("/tmp/lumen_def_test.rs");
        let uri = path_to_uri(&path).unwrap();
        let expected_path = normalize_path(&path);

        assert_eq!(parse_goto_definition_response(None), None);

        let scalar = GotoDefinitionResponse::Scalar(Location::new(
            uri.clone(),
            Range::new(Position::new(10, 4), Position::new(10, 9)),
        ));
        assert_eq!(
            parse_goto_definition_response(Some(scalar)),
            Some(LocationTarget {
                path: expected_path.clone(),
                line: 10,
                col: 4,
            })
        );

        let array = GotoDefinitionResponse::Array(vec![
            Location::new(
                uri.clone(),
                Range::new(Position::new(20, 2), Position::new(20, 5)),
            ),
            Location::new(
                uri.clone(),
                Range::new(Position::new(30, 0), Position::new(30, 1)),
            ),
        ]);
        assert_eq!(
            parse_goto_definition_response(Some(array)),
            Some(LocationTarget {
                path: expected_path.clone(),
                line: 20,
                col: 2,
            })
        );

        let link = GotoDefinitionResponse::Link(vec![LocationLink {
            origin_selection_range: None,
            target_uri: uri,
            target_range: Range::new(Position::new(40, 0), Position::new(50, 0)),
            target_selection_range: Range::new(Position::new(41, 7), Position::new(41, 12)),
        }]);
        assert_eq!(
            parse_goto_definition_response(Some(link)),
            Some(LocationTarget {
                path: expected_path,
                line: 41,
                col: 7,
            })
        );
    }
}
