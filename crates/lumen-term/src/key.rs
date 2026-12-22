#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TermModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TermInputMode {
    pub application_cursor: bool,
    pub bracketed_paste: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKey {
    Char(char),
    Enter,
    Backspace,
    Tab,
    BackTab,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Delete,
    Insert,
    F(u8),
}

fn xterm_modifier_code(mods: TermModifiers) -> Option<u8> {
    let code = 1
        + if mods.shift { 1 } else { 0 }
        + if mods.alt { 2 } else { 0 }
        + if mods.ctrl { 4 } else { 0 };
    if code > 1 { Some(code) } else { None }
}

fn encode_csi_cursor(final_byte: char, mods: TermModifiers, application_cursor: bool) -> Vec<u8> {
    if let Some(m) = xterm_modifier_code(mods) {
        format!("\x1b[1;{m}{final_byte}").into_bytes()
    } else if application_cursor {
        vec![0x1b, b'O', final_byte as u8]
    } else {
        vec![0x1b, b'[', final_byte as u8]
    }
}

fn encode_tilde(code: u8, mods: TermModifiers) -> Vec<u8> {
    if let Some(m) = xterm_modifier_code(mods) {
        format!("\x1b[{code};{m}~").into_bytes()
    } else {
        format!("\x1b[{code}~").into_bytes()
    }
}

pub fn encode_key(key: TermKey, mods: TermModifiers, mode: TermInputMode) -> Option<Vec<u8>> {
    match key {
        TermKey::Enter => {
            if mods.alt {
                Some(b"\x1b\r".to_vec())
            } else {
                Some(b"\r".to_vec())
            }
        }
        TermKey::Backspace => {
            if mods.ctrl && mods.alt {
                Some(b"\x1b\x17".to_vec())
            } else if mods.ctrl {
                Some(b"\x17".to_vec())
            } else if mods.alt {
                Some(b"\x1b\x7f".to_vec())
            } else {
                Some(b"\x7f".to_vec())
            }
        }
        TermKey::Tab => {
            if mods.shift {
                Some(b"\x1b[Z".to_vec())
            } else {
                Some(b"\t".to_vec())
            }
        }
        TermKey::BackTab => Some(b"\x1b[Z".to_vec()),
        TermKey::Escape => Some(b"\x1b".to_vec()),
        TermKey::Up => Some(encode_csi_cursor('A', mods, mode.application_cursor)),
        TermKey::Down => Some(encode_csi_cursor('B', mods, mode.application_cursor)),
        TermKey::Right => Some(encode_csi_cursor('C', mods, mode.application_cursor)),
        TermKey::Left => Some(encode_csi_cursor('D', mods, mode.application_cursor)),
        TermKey::Home => Some(encode_csi_cursor('H', mods, mode.application_cursor)),
        TermKey::End => Some(encode_csi_cursor('F', mods, mode.application_cursor)),
        TermKey::Insert => Some(encode_tilde(2, mods)),
        TermKey::Delete => Some(encode_tilde(3, mods)),
        TermKey::PageUp => Some(encode_tilde(5, mods)),
        TermKey::PageDown => Some(encode_tilde(6, mods)),
        TermKey::F(n @ 1..=4) => {
            let letter = match n {
                1 => 'P',
                2 => 'Q',
                3 => 'R',
                4 => 'S',
                _ => unreachable!(),
            };
            if let Some(m) = xterm_modifier_code(mods) {
                Some(format!("\x1b[1;{m}{letter}").into_bytes())
            } else {
                Some(vec![0x1b, b'O', letter as u8])
            }
        }
        TermKey::F(n @ 5..=12) => {
            let code = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => unreachable!(),
            };
            Some(encode_tilde(code, mods))
        }
        TermKey::F(_) => None,
        TermKey::Char(ch) => {
            if mods.ctrl {
                let ctrl_byte = match ch {
                    'a'..='z' | 'A'..='Z' => Some((ch.to_ascii_lowercase() as u8) - b'a' + 1),
                    ' ' | '@' => Some(0x00),
                    '[' => Some(0x1B),
                    '\\' => Some(0x1C),
                    ']' => Some(0x1D),
                    '^' => Some(0x1E),
                    '_' => Some(0x1F),
                    _ => None,
                }?;
                let mut out = Vec::with_capacity(2);
                if mods.alt {
                    out.push(0x1B);
                }
                out.push(ctrl_byte);
                Some(out)
            } else {
                let mut out = Vec::with_capacity(5);
                if mods.alt {
                    out.push(0x1B);
                }
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                Some(out)
            }
        }
    }
}

pub fn encode_paste(text: &str, bracketed_paste: bool) -> Vec<u8> {
    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    if !bracketed_paste {
        return normalized.into_bytes();
    }

    let mut sanitized = normalized;
    loop {
        let next = sanitized.replace("\x1b[200~", "").replace("\x1b[201~", "");
        if next.len() == sanitized.len() {
            break;
        }
        sanitized = next;
    }

    let mut out = Vec::with_capacity(sanitized.len() + 12);
    out.extend_from_slice(b"\x1b[200~");
    out.extend_from_slice(sanitized.as_bytes());
    out.extend_from_slice(b"\x1b[201~");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_chars_and_alt_prefixes() {
        let ctrl = TermModifiers {
            ctrl: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key(TermKey::Char('c'), ctrl, TermInputMode::default()),
            Some(vec![0x03])
        );
        assert_eq!(
            encode_key(TermKey::Char('C'), ctrl, TermInputMode::default()),
            Some(vec![0x03])
        );
        assert_eq!(
            encode_key(TermKey::Char('d'), ctrl, TermInputMode::default()),
            Some(vec![0x04])
        );
        assert_eq!(
            encode_key(TermKey::Char(' '), ctrl, TermInputMode::default()),
            Some(vec![0x00])
        );
        assert_eq!(
            encode_key(TermKey::Char('['), ctrl, TermInputMode::default()),
            Some(vec![0x1B])
        );

        let alt = TermModifiers {
            alt: true,
            ..Default::default()
        };
        assert_eq!(
            encode_key(TermKey::Char('f'), alt, TermInputMode::default()),
            Some(b"\x1bf".to_vec())
        );
        assert_eq!(
            encode_key(TermKey::Enter, alt, TermInputMode::default()),
            Some(b"\x1b\r".to_vec())
        );
        assert_eq!(
            encode_key(TermKey::Backspace, alt, TermInputMode::default()),
            Some(b"\x1b\x7f".to_vec())
        );
    }

    #[test]
    fn arrows_and_function_keys() {
        let normal = TermInputMode::default();
        let app = TermInputMode {
            application_cursor: true,
            bracketed_paste: false,
        };
        let none = TermModifiers::default();

        assert_eq!(
            encode_key(TermKey::Up, none, normal),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(encode_key(TermKey::Up, none, app), Some(b"\x1bOA".to_vec()));
        assert_eq!(
            encode_key(TermKey::Home, none, normal),
            Some(b"\x1b[H".to_vec())
        );
        assert_eq!(
            encode_key(TermKey::Home, none, app),
            Some(b"\x1bOH".to_vec())
        );

        let ctrl_shift = TermModifiers {
            shift: true,
            ctrl: true,
            alt: false,
        };
        assert_eq!(
            encode_key(TermKey::Right, ctrl_shift, app),
            Some(b"\x1b[1;6C".to_vec())
        );
        assert_eq!(
            encode_key(TermKey::F(1), none, normal),
            Some(b"\x1bOP".to_vec())
        );
        assert_eq!(
            encode_key(TermKey::F(12), none, normal),
            Some(b"\x1b[24~".to_vec())
        );
        assert_eq!(encode_key(TermKey::F(13), none, normal), None);
    }

    #[test]
    fn paste_normalization_and_sanitization() {
        assert_eq!(encode_paste("a\r\nb\nc", false), b"a\rb\rc".to_vec());
        assert_eq!(
            encode_paste("hi\x1b[201~evil\x1b[200~!\n", true),
            b"\x1b[200~hievil!\r\x1b[201~".to_vec()
        );
    }
}
