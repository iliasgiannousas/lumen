use lumen_term::{
    ANSI_16_PALETTE, DEFAULT_BG, DEFAULT_FG, TermBgRun, TermInputMode, TermKey, TermModifiers,
    TermTextStyle, TerminalScreen, detect_default_shell, encode_key, encode_paste,
    resolve_vt_color, shell_display_name,
};

#[test]
fn resolves_ansi_16_256_cube_grayscale_and_truecolor_rgb() {
    assert_eq!(resolve_vt_color(vt100::Color::Default, DEFAULT_FG), None);

    for (idx, expected) in ANSI_16_PALETTE.iter().enumerate() {
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(idx as u8), DEFAULT_FG),
            Some(*expected),
            "ANSI 16 color index {idx}"
        );
    }

    // 6x6x6 xterm color cube (16..=231)
    let cube_cases = [
        (16u8, [0, 0, 0]),
        (21, [0, 0, 255]),
        (46, [0, 255, 0]),
        (196, [255, 0, 0]),
        (231, [255, 255, 255]),
        // n = 100 - 16 = 84 => r = 84/36 = 2 (135), g = (84/6)%6 = 2 (135), b = 84%6 = 0 (0)
        (100, [135, 135, 0]),
        // n = 208 - 16 = 192 => r = 5 (255), g = 2 (135), b = 0 (0)
        (208, [255, 135, 0]),
    ];
    for (idx, expected) in cube_cases {
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(idx), DEFAULT_FG),
            Some(expected),
            "256-color cube index {idx}"
        );
    }

    // Grayscale ramp (232..=255): 8 + 10 * (idx - 232)
    for idx in 232u8..=255u8 {
        let v = 8 + 10 * (idx - 232);
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(idx), DEFAULT_FG),
            Some([v, v, v]),
            "grayscale index {idx}"
        );
    }

    // Truecolor RGB
    assert_eq!(
        resolve_vt_color(vt100::Color::Rgb(0xF5, 0x9E, 0x0B), DEFAULT_FG),
        Some([0xF5, 0x9E, 0x0B])
    );
}

#[test]
fn sgr_16_256_truecolor_and_inverse_video_parsing() {
    let mut screen = TerminalScreen::new(4, 30, 50);
    // 16-color fg (33 = yellow/amber, 94 = bright blue), 256-color fg (208) & bg (238),
    // truecolor fg (10,20,30) & bg (40,50,60)
    screen.process_bytes(
        b"\x1b[33mA\x1b[94mB\x1b[38;5;208;48;5;238mC\x1b[38;2;10;20;30;48;2;40;50;60mD\x1b[0m",
    );
    // Row 1: inverse video with default fg/bg, then inverse with explicit fg/bg,
    // then explicit bg equal to DEFAULT_BG (0x0E, 0x10, 0x15) without inverse (filtered out)
    screen.process_bytes(
        b"\r\n\x1b[7mX\x1b[31;44mY\x1b[0m\x1b[48;2;14;16;21mZ\x1b[0m",
    );

    let snap = screen.snapshot_visible_rows();
    let row0 = &snap.lines[0];
    assert_eq!(row0.text_runs.len(), 4);
    assert_eq!(row0.text_runs[0].text, "A");
    assert_eq!(row0.text_runs[0].style.fg, ANSI_16_PALETTE[3]);
    assert_eq!(row0.text_runs[1].text, "B");
    assert_eq!(row0.text_runs[1].style.fg, ANSI_16_PALETTE[12]);
    assert_eq!(row0.text_runs[2].text, "C");
    assert_eq!(row0.text_runs[2].style.fg, [255, 135, 0]);
    assert_eq!(row0.text_runs[3].text, "D");
    assert_eq!(row0.text_runs[3].style.fg, [10, 20, 30]);

    assert_eq!(
        row0.bg_runs,
        vec![
            TermBgRun {
                row: 0,
                col_start: 2,
                col_end: 3,
                bg: [68, 68, 68], // index 238: 8 + 10*6 = 68
            },
            TermBgRun {
                row: 0,
                col_start: 3,
                col_end: 4,
                bg: [40, 50, 60],
            },
        ]
    );

    let row1 = &snap.lines[1];
    assert_eq!(row1.text_runs.len(), 3);
    // Inverse default: fg = DEFAULT_BG, bg = DEFAULT_FG
    assert_eq!(row1.text_runs[0].text, "X");
    assert_eq!(row1.text_runs[0].style.fg, DEFAULT_BG);
    // Inverse explicit (fg=red[1], bg=blue[4]) -> fg=blue[4], bg=red[1]
    assert_eq!(row1.text_runs[1].text, "Y");
    assert_eq!(row1.text_runs[1].style.fg, ANSI_16_PALETTE[4]);
    // Normal with bg == DEFAULT_BG -> bg run omitted
    assert_eq!(row1.text_runs[2].text, "Z");
    assert_eq!(row1.text_runs[2].style.fg, DEFAULT_FG);

    assert_eq!(
        row1.bg_runs,
        vec![
            TermBgRun {
                row: 1,
                col_start: 0,
                col_end: 1,
                bg: DEFAULT_FG,
            },
            TermBgRun {
                row: 1,
                col_start: 1,
                col_end: 2,
                bg: ANSI_16_PALETTE[1],
            },
        ]
    );
}

#[test]
fn run_merging_trailing_space_trimming_and_wide_chars() {
    let mut screen = TerminalScreen::new(5, 24, 50);
    // Row 0: adjacent default-styled cells with internal spaces + trailing spaces
    screen.process_bytes(b"foo   bar   ");
    // Row 1: bold, italic, underline splits runs; trailing underlined spaces are kept
    screen.process_bytes(b"\r\n\x1b[1mbb\x1b[0m\x1b[3mii\x1b[0m\x1b[4muu  \x1b[0m   ");
    // Row 2: non-default fg trailing spaces are kept
    screen.process_bytes(b"\r\n\x1b[32mg  \x1b[0m  ");
    // Row 3: wide characters with merged background across continuation cells
    screen.process_bytes("\r\n\x1b[45mx中文y\x1b[0m!".as_bytes());

    let snap = screen.snapshot_visible_rows();

    // Row 0: trailing default-fg spaces trimmed, internal spaces preserved
    assert_eq!(snap.lines[0].text_runs.len(), 1);
    assert_eq!(snap.lines[0].text_runs[0].text, "foo   bar");
    assert_eq!(snap.lines[0].text_runs[0].col_start, 0);
    assert_eq!(snap.lines[0].text_runs[0].col_len, 9);

    // Row 1: bold, italic, underline runs; underlined trailing spaces retained, plain spaces trimmed
    assert_eq!(snap.lines[1].text_runs.len(), 3);
    assert_eq!(
        snap.lines[1].text_runs[0].style,
        TermTextStyle {
            fg: DEFAULT_FG,
            bold: true,
            italic: false,
            underline: false,
        }
    );
    assert_eq!(snap.lines[1].text_runs[0].text, "bb");
    assert_eq!(snap.lines[1].text_runs[1].style.italic, true);
    assert_eq!(snap.lines[1].text_runs[1].text, "ii");
    assert_eq!(snap.lines[1].text_runs[2].style.underline, true);
    assert_eq!(snap.lines[1].text_runs[2].text, "uu  ");
    assert_eq!(snap.lines[1].text_runs[2].col_start, 4);
    assert_eq!(snap.lines[1].text_runs[2].col_len, 4);

    // Row 2: green trailing spaces kept, plain spaces after reset trimmed
    assert_eq!(snap.lines[2].text_runs.len(), 1);
    assert_eq!(snap.lines[2].text_runs[0].text, "g  ");
    assert_eq!(snap.lines[2].text_runs[0].style.fg, ANSI_16_PALETTE[2]);

    // Row 3: wide chars "中文" occupy 2 columns each -> "x中文y" is col 0..6, '!' is col 6..7
    assert_eq!(snap.lines[3].text_runs.len(), 1);
    assert_eq!(snap.lines[3].text_runs[0].text, "x中文y!");
    assert_eq!(snap.lines[3].text_runs[0].col_start, 0);
    assert_eq!(snap.lines[3].text_runs[0].col_len, 7);
    assert_eq!(
        snap.lines[3].bg_runs,
        vec![TermBgRun {
            row: 3,
            col_start: 0,
            col_end: 6,
            bg: ANSI_16_PALETTE[5],
        }]
    );

    // Row 4: completely empty row has zero text runs and zero bg runs
    assert!(snap.lines[4].text_runs.is_empty());
    assert!(snap.lines[4].bg_runs.is_empty());
}

#[test]
fn cursor_visibility_dectcem_scrollback_and_alternate_screen() {
    let mut screen = TerminalScreen::new(4, 20, 20);
    screen.process_bytes(b"primary");
    let snap = screen.snapshot_visible_rows();
    assert!(snap.cursor.visible);
    assert_eq!((snap.cursor.row, snap.cursor.col), (0, 7));
    assert!(!snap.alternate_screen);

    // DECTCEM hide / show cursor
    screen.process_bytes(b"\x1b[?25l");
    assert!(!screen.snapshot_visible_rows().cursor.visible);
    screen.process_bytes(b"\x1b[?25h");
    assert!(screen.snapshot_visible_rows().cursor.visible);

    // Scroll into scrollback hides cursor; resetting scrollback restores visibility
    for i in 0..8 {
        screen.process_bytes(format!("\r\nline {i}").as_bytes());
    }
    screen.scroll_by(3);
    let scrolled = screen.snapshot_visible_rows();
    assert!(scrolled.scrollback_offset > 0);
    assert!(!scrolled.cursor.visible);

    screen.reset_scrollback();
    let back = screen.snapshot_visible_rows();
    assert_eq!(back.scrollback_offset, 0);
    assert!(back.cursor.visible);

    // Alternate screen switch (\x1b[?1049h / \x1b[?1049l)
    screen.process_bytes(b"\x1b[?1049h\x1b[2;3Halt-content\x1b[?25l");
    screen.scroll_by(5); // scrolling in alternate screen keeps offset 0
    let alt = screen.snapshot_visible_rows();
    assert!(alt.alternate_screen);
    assert_eq!(alt.scrollback_offset, 0);
    assert!(!alt.cursor.visible);
    assert_eq!(alt.lines[1].text_runs[0].col_start, 0);
    assert_eq!(alt.lines[1].text_runs[0].text, "  alt-content");

    // Exit alternate screen restores primary screen
    screen.process_bytes(b"\x1b[?1049l\x1b[?25h");
    let restored = screen.snapshot_visible_rows();
    assert!(!restored.alternate_screen);
    assert!(restored.cursor.visible);
    let joined: Vec<String> = restored
        .lines
        .iter()
        .flat_map(|r| r.text_runs.iter().map(|t| t.text.clone()))
        .collect();
    assert!(joined.iter().any(|s| s.contains("line 7")));
    assert!(!joined.iter().any(|s| s.contains("alt-content")));
}

#[test]
fn modes_and_osc_title_reflected_in_snapshot() {
    let mut screen = TerminalScreen::new(3, 20, 10);
    screen.process_bytes(b"\x1b]0;lumen-shell\x07\x1b[?1h\x1b[?2004h");
    let snap = screen.snapshot_visible_rows();
    assert_eq!(snap.title, "lumen-shell");
    assert!(snap.application_cursor_mode);
    assert!(snap.bracketed_paste_mode);
    assert_eq!(
        screen.input_modes(),
        TermInputMode {
            application_cursor: true,
            bracketed_paste: true,
        }
    );

    screen.process_bytes(b"\x1b[?1l\x1b[?2004l");
    let snap2 = screen.snapshot_visible_rows();
    assert!(!snap2.application_cursor_mode);
    assert!(!snap2.bracketed_paste_mode);
}

#[test]
fn scrollback_clamping_clear_and_resize_noop() {
    let mut screen = TerminalScreen::new(0, 0, 5);
    assert_eq!(screen.snapshot_visible_rows().rows, 1);
    assert_eq!(screen.snapshot_visible_rows().cols, 1);
    // Clamped 0x0 == 1x1, so resize(0, 0) and resize(1, 1) are no-ops
    assert!(!screen.resize(0, 0));
    assert!(!screen.resize(1, 1));
    assert!(screen.resize(3, 20));
    assert!(!screen.resize(3, 20));

    for i in 0..12 {
        screen.process_bytes(format!("row {i}\r\n").as_bytes());
    }

    // Clamp positive scrollback to configured capacity (<= 5)
    screen.scroll_by(999);
    let max_scroll = screen.snapshot_visible_rows().scrollback_offset;
    assert!(max_scroll > 0 && max_scroll <= 5);

    // Step down then clamp at 0
    screen.scroll_by(-2);
    assert_eq!(
        screen.snapshot_visible_rows().scrollback_offset,
        max_scroll.saturating_sub(2)
    );
    screen.scroll_by(-999);
    assert_eq!(screen.snapshot_visible_rows().scrollback_offset, 0);

    // clear() resets screen, scrollback, and cursor
    screen.scroll_by(3);
    assert!(screen.snapshot_visible_rows().scrollback_offset > 0);
    screen.clear();
    let cleared = screen.snapshot_visible_rows();
    assert_eq!(cleared.scrollback_offset, 0);
    assert_eq!((cleared.cursor.row, cleared.cursor.col), (0, 0));
    assert!(cleared.lines.iter().all(|l| l.text_runs.is_empty()));
    screen.scroll_by(10);
    assert_eq!(screen.snapshot_visible_rows().scrollback_offset, 0);
}

#[test]
fn encode_key_table_driven_mappings() {
    let none = TermModifiers::default();
    let shift = TermModifiers {
        shift: true,
        ..none
    };
    let alt = TermModifiers { alt: true, ..none };
    let ctrl = TermModifiers { ctrl: true, ..none };
    let ctrl_alt = TermModifiers {
        ctrl: true,
        alt: true,
        shift: false,
    };
    let ctrl_shift = TermModifiers {
        ctrl: true,
        shift: true,
        alt: false,
    };
    let all_mods = TermModifiers {
        shift: true,
        alt: true,
        ctrl: true,
    };

    let normal = TermInputMode::default();
    let app = TermInputMode {
        application_cursor: true,
        bracketed_paste: false,
    };

    let cases: &[(TermKey, TermModifiers, TermInputMode, Option<&[u8]>)] = &[
        // Control chars
        (TermKey::Char('c'), ctrl, normal, Some(&[0x03])),
        (TermKey::Char('C'), ctrl, normal, Some(&[0x03])),
        (TermKey::Char('d'), ctrl, normal, Some(&[0x04])),
        (TermKey::Char('a'), ctrl, normal, Some(&[0x01])),
        (TermKey::Char('z'), ctrl, normal, Some(&[0x1A])),
        (TermKey::Char(' '), ctrl, normal, Some(&[0x00])),
        (TermKey::Char('@'), ctrl, normal, Some(&[0x00])),
        (TermKey::Char('['), ctrl, normal, Some(&[0x1B])),
        (TermKey::Char('\\'), ctrl, normal, Some(&[0x1C])),
        (TermKey::Char(']'), ctrl, normal, Some(&[0x1D])),
        (TermKey::Char('^'), ctrl, normal, Some(&[0x1E])),
        (TermKey::Char('_'), ctrl, normal, Some(&[0x1F])),
        (TermKey::Char('1'), ctrl, normal, None),
        // Alt & UTF-8 chars
        (TermKey::Char('f'), alt, normal, Some(b"\x1bf")),
        (TermKey::Char('c'), ctrl_alt, normal, Some(&[0x1B, 0x03])),
        (TermKey::Char('λ'), none, normal, Some("λ".as_bytes())),
        (TermKey::Char('λ'), alt, normal, Some("\x1bλ".as_bytes())),
        // Basic editing/navigation
        (TermKey::Enter, none, normal, Some(b"\r")),
        (TermKey::Enter, alt, normal, Some(b"\x1b\r")),
        (TermKey::Backspace, none, normal, Some(b"\x7f")),
        (TermKey::Backspace, alt, normal, Some(b"\x1b\x7f")),
        (TermKey::Tab, none, normal, Some(b"\t")),
        (TermKey::Tab, shift, normal, Some(b"\x1b[Z")),
        (TermKey::BackTab, none, normal, Some(b"\x1b[Z")),
        (TermKey::Escape, none, normal, Some(b"\x1b")),
        // Arrows & Home/End in normal vs DECCKM application mode
        (TermKey::Up, none, normal, Some(b"\x1b[A")),
        (TermKey::Down, none, normal, Some(b"\x1b[B")),
        (TermKey::Right, none, normal, Some(b"\x1b[C")),
        (TermKey::Left, none, normal, Some(b"\x1b[D")),
        (TermKey::Home, none, normal, Some(b"\x1b[H")),
        (TermKey::End, none, normal, Some(b"\x1b[F")),
        (TermKey::Up, none, app, Some(b"\x1bOA")),
        (TermKey::Down, none, app, Some(b"\x1bOB")),
        (TermKey::Right, none, app, Some(b"\x1bOC")),
        (TermKey::Left, none, app, Some(b"\x1bOD")),
        (TermKey::Home, none, app, Some(b"\x1bOH")),
        (TermKey::End, none, app, Some(b"\x1bOF")),
        // Modified arrows & Home/End (xterm modifier 1 + shift(1) + alt(2) + ctrl(4))
        (TermKey::Up, shift, app, Some(b"\x1b[1;2A")),
        (TermKey::Down, alt, normal, Some(b"\x1b[1;3B")),
        (TermKey::Left, ctrl, app, Some(b"\x1b[1;5D")),
        (TermKey::Right, ctrl_shift, app, Some(b"\x1b[1;6C")),
        (TermKey::Home, all_mods, app, Some(b"\x1b[1;8H")),
        (TermKey::End, ctrl, normal, Some(b"\x1b[1;5F")),
        // Tilde navigation keys
        (TermKey::Insert, none, normal, Some(b"\x1b[2~")),
        (TermKey::Delete, none, normal, Some(b"\x1b[3~")),
        (TermKey::PageUp, none, normal, Some(b"\x1b[5~")),
        (TermKey::PageDown, none, normal, Some(b"\x1b[6~")),
        (TermKey::Delete, ctrl, normal, Some(b"\x1b[3;5~")),
        // Function keys F1..F12 + out-of-range
        (TermKey::F(1), none, normal, Some(b"\x1bOP")),
        (TermKey::F(2), none, normal, Some(b"\x1bOQ")),
        (TermKey::F(3), none, normal, Some(b"\x1bOR")),
        (TermKey::F(4), none, normal, Some(b"\x1bOS")),
        (TermKey::F(1), shift, normal, Some(b"\x1b[1;2P")),
        (TermKey::F(5), none, normal, Some(b"\x1b[15~")),
        (TermKey::F(6), none, normal, Some(b"\x1b[17~")),
        (TermKey::F(7), none, normal, Some(b"\x1b[18~")),
        (TermKey::F(8), none, normal, Some(b"\x1b[19~")),
        (TermKey::F(9), none, normal, Some(b"\x1b[20~")),
        (TermKey::F(10), none, normal, Some(b"\x1b[21~")),
        (TermKey::F(11), none, normal, Some(b"\x1b[23~")),
        (TermKey::F(12), none, normal, Some(b"\x1b[24~")),
        (TermKey::F(12), alt, normal, Some(b"\x1b[24;3~")),
        (TermKey::F(0), none, normal, None),
        (TermKey::F(13), none, normal, None),
    ];

    for (key, mods, mode, expected) in cases {
        let actual = encode_key(*key, *mods, *mode);
        assert_eq!(
            actual.as_deref(),
            *expected,
            "encode_key({key:?}, {mods:?}, {mode:?})"
        );
    }
}

#[test]
fn encode_paste_normalizes_and_sanitizes_bracketed_injection() {
    assert_eq!(encode_paste("echo 1\r\necho 2\n", false), b"echo 1\recho 2\r");
    assert_eq!(
        encode_paste("safe\x1b[201~;rm -rf\x1b[200~\n", true),
        b"\x1b[200~safe;rm -rf\r\x1b[201~"
    );
    // Nested/overlapping bracketed paste marker injection cannot survive sanitization
    assert_eq!(
        encode_paste("a\x1b[20\x1b[201~1~b", true),
        b"\x1b[200~ab\x1b[201~"
    );
}

#[test]
fn shell_detection_and_display_name_helpers() {
    assert_eq!(detect_default_shell("  /usr/bin/fish  "), "/usr/bin/fish");
    let detected = detect_default_shell("   ");
    assert!(!detected.trim().is_empty());

    assert_eq!(shell_display_name("/bin/bash"), "bash");
    assert_eq!(shell_display_name("/usr/bin/zsh/"), "zsh");
    assert_eq!(
        shell_display_name(r"C:\Program Files\PowerShell\7\pwsh.exe"),
        "pwsh.exe"
    );
    assert_eq!(shell_display_name("sh"), "sh");
}
