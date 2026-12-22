use std::io::{ErrorKind, Read, Write};
use std::num::NonZeroU16;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::key::TermInputMode;

pub const DEFAULT_FG: [u8; 3] = [0xE2, 0xE8, 0xF0];
pub const DEFAULT_BG: [u8; 3] = [0x0E, 0x10, 0x15];

pub const ANSI_16_PALETTE: [[u8; 3]; 16] = [
    [0x1E, 0x22, 0x2D], // 0: Black
    [0xEF, 0x44, 0x44], // 1: Red
    [0x4A, 0xDE, 0x80], // 2: Green
    [0xF5, 0x9E, 0x0B], // 3: Yellow / Amber
    [0x38, 0xBD, 0xF8], // 4: Blue / Sky
    [0xC0, 0x84, 0xFC], // 5: Magenta
    [0x2D, 0xD4, 0xBF], // 6: Cyan
    [0xCB, 0xD5, 0xE1], // 7: White
    [0x64, 0x74, 0x8B], // 8: Bright Black
    [0xF8, 0x71, 0x71], // 9: Bright Red
    [0x86, 0xEF, 0xAC], // 10: Bright Green
    [0xFD, 0xE6, 0x8A], // 11: Bright Yellow
    [0x7D, 0xD3, 0xFC], // 12: Bright Blue
    [0xD8, 0xB4, 0xFE], // 13: Bright Magenta
    [0x5E, 0xEA, 0xD4], // 14: Bright Cyan
    [0xF8, 0xFA, 0xFC], // 15: Bright White
];

const XTERM_CUBE_STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalPalette {
    pub default_fg: [u8; 3],
    pub default_bg: [u8; 3],
    pub ansi_16: [[u8; 3]; 16],
}

impl Default for TerminalPalette {
    fn default() -> Self {
        Self {
            default_fg: DEFAULT_FG,
            default_bg: DEFAULT_BG,
            ansi_16: ANSI_16_PALETTE,
        }
    }
}

pub fn resolve_vt_color_with_palette(
    color: vt100::Color,
    ansi_16: &[[u8; 3]; 16],
) -> Option<[u8; 3]> {
    match color {
        vt100::Color::Default => None,
        vt100::Color::Idx(idx @ 0..=15) => Some(ansi_16[idx as usize]),
        vt100::Color::Idx(idx @ 16..=231) => {
            let n = idx - 16;
            let r = XTERM_CUBE_STEPS[(n / 36) as usize];
            let g = XTERM_CUBE_STEPS[((n / 6) % 6) as usize];
            let b = XTERM_CUBE_STEPS[(n % 6) as usize];
            Some([r, g, b])
        }
        vt100::Color::Idx(idx @ 232..=255) => {
            let v = 8u8 + 10 * (idx - 232);
            Some([v, v, v])
        }
        vt100::Color::Rgb(r, g, b) => Some([r, g, b]),
    }
}

pub fn resolve_vt_color(color: vt100::Color, _default_rgb: [u8; 3]) -> Option<[u8; 3]> {
    resolve_vt_color_with_palette(color, &ANSI_16_PALETTE)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermTextStyle {
    pub fg: [u8; 3],
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TermCellSpan {
    col_start: u16,
    col_width: u8,
    byte_start: usize,
    byte_end: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermTextRun {
    pub col_start: u16,
    pub col_len: u16,
    pub text: String,
    pub style: TermTextStyle,
    cell_spans: Vec<TermCellSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermBgRun {
    pub row: u16,
    pub col_start: u16,
    pub col_end: u16,
    pub bg: [u8; 3],
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TermRowSnapshot {
    pub row: u16,
    pub text_runs: Vec<TermTextRun>,
    pub bg_runs: Vec<TermBgRun>,
}

impl TermRowSnapshot {
    pub fn slice_columns(&self, col_start: u16, col_end: u16) -> String {
        if col_end <= col_start {
            return String::new();
        }
        let mut out = String::new();
        let mut cur_col = col_start;

        for run in &self.text_runs {
            let run_end = run.col_start.saturating_add(run.col_len);
            if run_end <= col_start {
                continue;
            }
            if run.col_start >= col_end {
                break;
            }

            for span in &run.cell_spans {
                let cell_col_end = span.col_start.saturating_add(u16::from(span.col_width));
                if cell_col_end <= col_start {
                    continue;
                }
                if span.col_start >= col_end {
                    break;
                }
                if span.col_start > cur_col {
                    let gap = span.col_start - cur_col;
                    for _ in 0..gap {
                        out.push(' ');
                    }
                }
                if let Some(slice) = run.text.get(span.byte_start..span.byte_end) {
                    out.push_str(slice);
                }
                cur_col = cell_col_end.min(col_end);
            }
        }

        out.trim_end_matches(' ').to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TermCursor {
    pub row: u16,
    pub col: u16,
    pub visible: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermSnapshot {
    pub rows: u16,
    pub cols: u16,
    pub lines: Vec<TermRowSnapshot>,
    pub cursor: TermCursor,
    pub scrollback_offset: usize,
    pub scrollback_len: usize,
    pub alternate_screen: bool,
    pub bracketed_paste_mode: bool,
    pub application_cursor_mode: bool,
    pub title: String,
}

#[derive(Default)]
struct TermCallbacks {
    title: String,
}

impl vt100::Callbacks for TermCallbacks {
    fn set_window_title(&mut self, _: &mut vt100::Screen, title: &[u8]) {
        self.title = String::from_utf8_lossy(title).into_owned();
    }
}

pub struct TerminalScreen {
    parser: vt100::Parser<TermCallbacks>,
    rows: u16,
    cols: u16,
    palette: TerminalPalette,
}

impl TerminalScreen {
    pub fn new(rows: u16, cols: u16, scrollback_lines: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let nz_rows = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
        let nz_cols = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
        Self {
            parser: vt100::Parser::new_with_callbacks(
                nz_rows,
                nz_cols,
                scrollback_lines,
                TermCallbacks::default(),
            ),
            rows,
            cols,
            palette: TerminalPalette::default(),
        }
    }

    pub fn set_palette(&mut self, palette: TerminalPalette) {
        self.palette = palette;
    }

    pub fn palette(&self) -> TerminalPalette {
        self.palette
    }

    pub fn process_bytes(&mut self, bytes: &[u8]) {
        self.parser.process(bytes);
    }

    pub fn resize(&mut self, rows: u16, cols: u16) -> bool {
        let rows = rows.max(1);
        let cols = cols.max(1);
        if self.rows == rows && self.cols == cols {
            return false;
        }
        self.rows = rows;
        self.cols = cols;
        let nz_rows = NonZeroU16::new(rows).unwrap_or(NonZeroU16::MIN);
        let nz_cols = NonZeroU16::new(cols).unwrap_or(NonZeroU16::MIN);
        self.parser.screen_mut().set_size(nz_rows, nz_cols);
        true
    }

    pub fn scroll_by(&mut self, delta_lines: isize) {
        let screen = self.parser.screen_mut();
        if screen.alternate_screen() {
            screen.set_scrollback(0);
            return;
        }
        let current = screen.scrollback();
        let next = if delta_lines >= 0 {
            current.saturating_add(delta_lines as usize)
        } else {
            current.saturating_sub(delta_lines.unsigned_abs())
        };
        screen.set_scrollback(next);
    }

    pub fn set_scrollback(&mut self, offset: usize) {
        let screen = self.parser.screen_mut();
        if screen.alternate_screen() {
            screen.set_scrollback(0);
            return;
        }
        screen.set_scrollback(offset);
    }

    pub fn reset_scrollback(&mut self) {
        self.parser.screen_mut().set_scrollback(0);
    }

    pub fn clear(&mut self) {
        self.parser.process(b"\x1b[3J\x1b[2J\x1b[H");
        self.parser.screen_mut().set_scrollback(0);
    }

    pub fn input_modes(&self) -> TermInputMode {
        let screen = self.parser.screen();
        TermInputMode {
            application_cursor: screen.application_cursor(),
            bracketed_paste: screen.bracketed_paste(),
        }
    }

    pub fn snapshot_visible_rows(&self) -> TermSnapshot {
        let screen = self.parser.screen();
        let (nz_rows, nz_cols) = screen.size();
        let rows = nz_rows.get();
        let cols = nz_cols.get();
        let mut lines = Vec::with_capacity(rows as usize);

        for r in 0..rows {
            let mut bg_runs: Vec<TermBgRun> = Vec::new();
            let mut active_bg: Option<(u16, [u8; 3])> = None;
            let mut prev_cell_bg: Option<[u8; 3]> = None;
            let mut text_runs: Vec<TermTextRun> = Vec::new();

            for c in 0..cols {
                let Some(cell) = screen.cell(r, c) else {
                    if let Some((col_start, bg)) = active_bg.take() {
                        bg_runs.push(TermBgRun {
                            row: r,
                            col_start,
                            col_end: c,
                            bg,
                        });
                    }
                    prev_cell_bg = None;
                    continue;
                };

                let default_fg = self.palette.default_fg;
                let default_bg = self.palette.default_bg;
                let (fg, cell_bg) = if cell.is_wide_continuation() {
                    (default_fg, prev_cell_bg)
                } else {
                    let raw_fg =
                        resolve_vt_color_with_palette(cell.fgcolor(), &self.palette.ansi_16)
                            .unwrap_or(default_fg);
                    let raw_bg =
                        resolve_vt_color_with_palette(cell.bgcolor(), &self.palette.ansi_16);
                    if cell.inverse() {
                        (raw_bg.unwrap_or(default_bg), Some(raw_fg))
                    } else {
                        (raw_fg, raw_bg.filter(|&color| color != default_bg))
                    }
                };
                prev_cell_bg = cell_bg;

                match (active_bg, cell_bg) {
                    (Some((col_start, active_color)), Some(new_color))
                        if active_color == new_color =>
                    {
                        let _ = col_start;
                    }
                    (Some((col_start, active_color)), Some(new_color)) => {
                        bg_runs.push(TermBgRun {
                            row: r,
                            col_start,
                            col_end: c,
                            bg: active_color,
                        });
                        active_bg = Some((c, new_color));
                    }
                    (Some((col_start, active_color)), None) => {
                        bg_runs.push(TermBgRun {
                            row: r,
                            col_start,
                            col_end: c,
                            bg: active_color,
                        });
                        active_bg = None;
                    }
                    (None, Some(new_color)) => {
                        active_bg = Some((c, new_color));
                    }
                    (None, None) => {}
                }

                if cell.is_wide_continuation() {
                    continue;
                }

                let style = TermTextStyle {
                    fg,
                    bold: cell.bold(),
                    italic: cell.italic(),
                    underline: cell.underline(),
                };
                let contents = cell.contents();
                let glyph = if contents.is_empty() { " " } else { contents };
                let cell_cols: u16 = if cell.is_wide() { 2 } else { 1 };

                if let Some(last_run) = text_runs.last_mut()
                    && last_run.style == style
                    && last_run.col_start + last_run.col_len == c
                {
                    let byte_start = last_run.text.len();
                    last_run.text.push_str(glyph);
                    let byte_end = last_run.text.len();
                    last_run.col_len = last_run.col_len.saturating_add(cell_cols);
                    last_run.cell_spans.push(TermCellSpan {
                        col_start: c,
                        col_width: cell_cols as u8,
                        byte_start,
                        byte_end,
                    });
                } else {
                    let glyph_len = glyph.len();
                    text_runs.push(TermTextRun {
                        col_start: c,
                        col_len: cell_cols,
                        text: glyph.to_string(),
                        style,
                        cell_spans: vec![TermCellSpan {
                            col_start: c,
                            col_width: cell_cols as u8,
                            byte_start: 0,
                            byte_end: glyph_len,
                        }],
                    });
                }
            }

            if let Some((col_start, active_color)) = active_bg.take() {
                bg_runs.push(TermBgRun {
                    row: r,
                    col_start,
                    col_end: cols,
                    bg: active_color,
                });
            }

            while let Some(last_run) = text_runs.last_mut() {
                if last_run.style.fg != self.palette.default_fg || last_run.style.underline {
                    break;
                }
                let trimmed_len = last_run.text.trim_end_matches(' ').len();
                let removed = last_run.text.len() - trimmed_len;
                if removed == 0 {
                    break;
                }
                last_run.text.truncate(trimmed_len);
                last_run.col_len = last_run.col_len.saturating_sub(removed as u16);
                while let Some(span) = last_run.cell_spans.last() {
                    if span.byte_start >= trimmed_len {
                        last_run.cell_spans.pop();
                    } else {
                        break;
                    }
                }
                if let Some(span) = last_run.cell_spans.last_mut()
                    && span.byte_end > trimmed_len
                {
                    span.byte_end = trimmed_len;
                }
                if last_run.text.is_empty() {
                    text_runs.pop();
                } else {
                    break;
                }
            }

            lines.push(TermRowSnapshot {
                row: r,
                text_runs,
                bg_runs,
            });
        }

        let (cursor_row, cursor_col) = screen.cursor_position();
        let scrollback_offset = screen.scrollback();
        let alternate_screen = screen.alternate_screen();
        let scrollback_len = if alternate_screen {
            0
        } else {
            screen.scrollback_len()
        };
        let cursor = TermCursor {
            row: cursor_row,
            col: cursor_col,
            visible: !screen.hide_cursor() && scrollback_offset == 0,
        };

        TermSnapshot {
            rows,
            cols,
            lines,
            cursor,
            scrollback_offset,
            scrollback_len,
            alternate_screen,
            bracketed_paste_mode: screen.bracketed_paste(),
            application_cursor_mode: screen.application_cursor(),
            title: self.parser.callbacks().title.clone(),
        }
    }
}

pub fn detect_default_shell(configured_shell: &str) -> String {
    let trimmed = configured_shell.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }

    #[cfg(unix)]
    {
        std::env::var("SHELL")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "/bin/sh".to_string())
    }

    #[cfg(windows)]
    {
        if find_in_path("pwsh.exe") {
            return "pwsh.exe".to_string();
        }
        if find_in_path("powershell.exe") {
            return "powershell.exe".to_string();
        }
        std::env::var("COMSPEC")
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "cmd.exe".to_string())
    }

    #[cfg(not(any(unix, windows)))]
    {
        "/bin/sh".to_string()
    }
}

#[cfg(windows)]
fn find_in_path(exe: &str) -> bool {
    let Some(path_os) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_os).any(|dir| dir.join(exe).is_file())
}

pub fn shell_display_name(shell: &str) -> String {
    shell
        .trim()
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(shell)
        .to_string()
}

pub fn is_gui_terminal_emulator(shell: &str) -> bool {
    let trimmed = shell.trim();
    if trimmed.is_empty() {
        return false;
    }

    fn matches_gui_terminal_name(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        let normalized = lower.strip_suffix(".exe").unwrap_or(&lower);
        matches!(
            normalized,
            "alacritty"
                | "aterm"
                | "blackbox"
                | "blackbox-terminal"
                | "contour"
                | "cool-retro-term"
                | "deepin-terminal"
                | "eterm"
                | "evilvte"
                | "foot"
                | "ghostty"
                | "gnome-terminal"
                | "gnome-terminal-wrapper"
                | "gnome-terminal.real"
                | "gnome-terminal.wrapper"
                | "guake"
                | "hyper"
                | "iterm"
                | "iterm2"
                | "kgx"
                | "kitty"
                | "konsole"
                | "lilyterm"
                | "lxterminal"
                | "mate-terminal"
                | "mintty"
                | "mlterm"
                | "mrxvt"
                | "pangoterm"
                | "ptyxis"
                | "qterminal"
                | "rio"
                | "roxterm"
                | "rxvt"
                | "sakura"
                | "st"
                | "tabby"
                | "terminator"
                | "terminology"
                | "tilda"
                | "tilix"
                | "urxvt"
                | "uxterm"
                | "warp-terminal"
                | "wezterm"
                | "wezterm-gui"
                | "windows-terminal"
                | "wt"
                | "x-terminal-emulator"
                | "xfce4-terminal"
                | "xterm"
                | "yakuake"
        )
    }

    if matches_gui_terminal_name(&shell_display_name(trimmed)) {
        return true;
    }

    if let Ok(resolved) = std::fs::canonicalize(trimmed)
        && let Some(file_name) = resolved.file_name().and_then(|n| n.to_str())
        && matches_gui_terminal_name(file_name)
    {
        return true;
    }

    false
}

type SharedChild = Arc<Mutex<Option<Box<dyn Child + Send + Sync>>>>;

pub struct TerminalSession {
    screen: Arc<Mutex<TerminalScreen>>,
    child: SharedChild,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    size: Mutex<(u16, u16)>,
    closing: Arc<AtomicBool>,
    killed: bool,
    exit_status: Arc<Mutex<Option<Option<u32>>>>,
    done_rx: Mutex<Option<mpsc::Receiver<()>>>,
    reader_thread: Option<JoinHandle<()>>,
    shell_label: String,
    cwd: PathBuf,
}

impl TerminalSession {
    pub fn spawn<F, E>(
        shell: &str,
        cwd: &Path,
        rows: u16,
        cols: u16,
        scrollback_lines: usize,
        on_dirty: F,
        on_exit: E,
    ) -> Result<Self, String>
    where
        F: Fn() + Send + Sync + 'static,
        E: FnOnce(Option<u32>) + Send + 'static,
    {
        let rows = rows.max(1);
        let cols = cols.max(1);
        let resolved_shell = detect_default_shell(shell);
        if is_gui_terminal_emulator(&resolved_shell) {
            let name = shell_display_name(&resolved_shell);
            return Err(format!(
                "'{name}' is a GUI terminal emulator, not a CLI shell. Choose a shell such as /bin/bash, /bin/zsh, or /usr/bin/fish."
            ));
        }
        let shell_label = shell_display_name(&resolved_shell);

        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| format!("failed to open PTY: {e}"))?;

        let mut cmd = CommandBuilder::new(&resolved_shell);
        cmd.cwd(cwd);
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|e| format!("failed to spawn shell '{resolved_shell}': {e}"))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|e| format!("failed to clone PTY reader: {e}"))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|e| format!("failed to take PTY writer: {e}"))?;

        let screen = Arc::new(Mutex::new(TerminalScreen::new(
            rows,
            cols,
            scrollback_lines,
        )));
        let child_arc: SharedChild = Arc::new(Mutex::new(Some(child)));
        let closing = Arc::new(AtomicBool::new(false));
        let exit_status: Arc<Mutex<Option<Option<u32>>>> = Arc::new(Mutex::new(None));
        let (done_tx, done_rx) = mpsc::channel::<()>();

        let screen_thread = Arc::clone(&screen);
        let child_thread = Arc::clone(&child_arc);
        let closing_thread = Arc::clone(&closing);
        let exit_status_thread = Arc::clone(&exit_status);

        let reader_thread = thread::Builder::new()
            .name("lumen-term-reader".to_string())
            .spawn(move || {
                let mut buf = [0u8; 16 * 1024];
                loop {
                    if closing_thread.load(Ordering::Acquire) {
                        break;
                    }
                    match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            if let Ok(mut guard) = screen_thread.lock() {
                                guard.process_bytes(&buf[..n]);
                            }
                            on_dirty();
                        }
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    }
                }

                if !closing_thread.load(Ordering::Acquire) {
                    let taken_child = child_thread.lock().ok().and_then(|mut g| g.take());
                    let code = taken_child
                        .and_then(|mut c| c.wait().ok())
                        .and_then(|status| {
                            if status.signal().is_some() {
                                None
                            } else {
                                Some(status.exit_code())
                            }
                        });
                    if let Ok(mut exit_guard) = exit_status_thread.lock() {
                        *exit_guard = Some(code);
                    }
                    on_exit(code);
                }

                let _ = done_tx.send(());
            })
            .map_err(|e| format!("failed to spawn PTY reader thread: {e}"))?;

        Ok(Self {
            screen,
            child: child_arc,
            writer: Mutex::new(Some(writer)),
            master: Mutex::new(Some(pair.master)),
            size: Mutex::new((rows, cols)),
            closing,
            killed: false,
            exit_status,
            done_rx: Mutex::new(Some(done_rx)),
            reader_thread: Some(reader_thread),
            shell_label,
            cwd: cwd.to_path_buf(),
        })
    }

    pub fn write_bytes(&self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut guard = self
            .writer
            .lock()
            .map_err(|_| "terminal writer lock poisoned".to_string())?;
        let Some(writer) = guard.as_mut() else {
            return Err("terminal session closed".to_string());
        };
        writer
            .write_all(bytes)
            .map_err(|e| format!("terminal write failed: {e}"))?;
        writer
            .flush()
            .map_err(|e| format!("terminal flush failed: {e}"))?;
        Ok(())
    }

    pub fn resize(&self, rows: u16, cols: u16) -> Result<bool, String> {
        let rows = rows.max(1);
        let cols = cols.max(1);

        let mut size_guard = self
            .size
            .lock()
            .map_err(|_| "terminal size lock poisoned".to_string())?;
        if *size_guard == (rows, cols) {
            return Ok(false);
        }

        if let Ok(mut screen_guard) = self.screen.lock() {
            screen_guard.resize(rows, cols);
        }

        if let Ok(master_guard) = self.master.lock()
            && let Some(master) = master_guard.as_ref()
        {
            master
                .resize(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| format!("terminal PTY resize failed: {e}"))?;
        }

        *size_guard = (rows, cols);
        Ok(true)
    }

    pub fn scroll_by(&self, delta_lines: isize) {
        if let Ok(mut guard) = self.screen.lock() {
            guard.scroll_by(delta_lines);
        }
    }

    pub fn set_scrollback(&self, offset: usize) {
        if let Ok(mut guard) = self.screen.lock() {
            guard.set_scrollback(offset);
        }
    }

    pub fn reset_scrollback(&self) {
        if let Ok(mut guard) = self.screen.lock() {
            guard.reset_scrollback();
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.screen.lock() {
            guard.clear();
        }
    }

    pub fn set_palette(&self, palette: TerminalPalette) {
        if let Ok(mut guard) = self.screen.lock() {
            guard.set_palette(palette);
        }
    }

    pub fn snapshot_visible_rows(&self) -> TermSnapshot {
        self.screen
            .lock()
            .expect("terminal screen lock poisoned")
            .snapshot_visible_rows()
    }

    pub fn input_modes(&self) -> TermInputMode {
        self.screen
            .lock()
            .expect("terminal screen lock poisoned")
            .input_modes()
    }

    pub fn shell_label(&self) -> &str {
        &self.shell_label
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn exit_code(&self) -> Option<Option<u32>> {
        self.exit_status.lock().ok().and_then(|g| *g)
    }

    pub fn kill(&mut self) {
        if self.killed {
            return;
        }
        self.killed = true;
        self.closing.store(true, Ordering::Release);

        if let Ok(mut writer_guard) = self.writer.lock() {
            *writer_guard = None;
        }

        if let Ok(mut child_guard) = self.child.lock()
            && let Some(mut child) = child_guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }

        if let Ok(mut master_guard) = self.master.lock() {
            *master_guard = None;
        }

        let rx = self.done_rx.lock().ok().and_then(|mut g| g.take());
        if let Some(rx) = rx {
            if rx.recv_timeout(Duration::from_millis(250)).is_ok() {
                if let Some(handle) = self.reader_thread.take() {
                    let _ = handle.join();
                }
            } else {
                self.reader_thread.take();
            }
        } else if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_ansi_256_and_rgb_colors() {
        assert_eq!(resolve_vt_color(vt100::Color::Default, DEFAULT_FG), None);
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(3), DEFAULT_FG),
            Some([0xF5, 0x9E, 0x0B])
        );
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(16), DEFAULT_FG),
            Some([0, 0, 0])
        );
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(231), DEFAULT_FG),
            Some([255, 255, 255])
        );
        assert_eq!(
            resolve_vt_color(vt100::Color::Idx(232), DEFAULT_FG),
            Some([8, 8, 8])
        );
        assert_eq!(
            resolve_vt_color(vt100::Color::Rgb(12, 34, 56), DEFAULT_FG),
            Some([12, 34, 56])
        );
    }

    #[test]
    fn run_merging_and_trailing_space_trimming() {
        let mut screen = TerminalScreen::new(4, 20, 100);
        screen.process_bytes(b"hi   there\x1b[31m!\x1b[0m");
        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.lines[0].text_runs.len(), 2);
        assert_eq!(snap.lines[0].text_runs[0].text, "hi   there");
        assert_eq!(snap.lines[0].text_runs[0].col_start, 0);
        assert_eq!(snap.lines[0].text_runs[0].col_len, 10);
        assert_eq!(snap.lines[0].text_runs[1].text, "!");
        assert_eq!(snap.lines[0].text_runs[1].col_start, 10);
        assert_eq!(snap.lines[0].text_runs[1].col_len, 1);
        assert_eq!(snap.lines[0].text_runs[1].style.fg, ANSI_16_PALETTE[1]);
        assert!(snap.lines[1].text_runs.is_empty());
    }

    #[test]
    fn inverse_and_bg_runs() {
        let mut screen = TerminalScreen::new(2, 10, 100);
        screen.process_bytes(b"\x1b[7mAB\x1b[0m\x1b[42mCD\x1b[0m");
        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.lines[0].bg_runs.len(), 2);
        assert_eq!(
            snap.lines[0].bg_runs[0],
            TermBgRun {
                row: 0,
                col_start: 0,
                col_end: 2,
                bg: DEFAULT_FG,
            }
        );
        assert_eq!(
            snap.lines[0].bg_runs[1],
            TermBgRun {
                row: 0,
                col_start: 2,
                col_end: 4,
                bg: ANSI_16_PALETTE[2],
            }
        );
        assert_eq!(snap.lines[0].text_runs[0].style.fg, DEFAULT_BG);
    }

    #[test]
    fn wide_characters_advance_columns_without_placeholder() {
        let mut screen = TerminalScreen::new(2, 12, 100);
        screen.process_bytes("\x1b[42ma中b\x1b[0m".as_bytes());
        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.lines[0].text_runs.len(), 1);
        assert_eq!(snap.lines[0].text_runs[0].text, "a中b");
        assert_eq!(snap.lines[0].text_runs[0].col_start, 0);
        assert_eq!(snap.lines[0].text_runs[0].col_len, 4);
        assert_eq!(
            snap.lines[0].bg_runs,
            vec![TermBgRun {
                row: 0,
                col_start: 0,
                col_end: 4,
                bg: ANSI_16_PALETTE[2],
            }]
        );
    }

    #[test]
    fn scrollback_and_alternate_screen() {
        let mut screen = TerminalScreen::new(3, 20, 5);
        for i in 0..8 {
            screen.process_bytes(format!("line {i}\r\n").as_bytes());
        }
        screen.scroll_by(100);
        let snap = screen.snapshot_visible_rows();
        assert!(snap.scrollback_offset > 0 && snap.scrollback_offset <= 5);
        assert_eq!(snap.scrollback_len, 5);
        assert!(!snap.cursor.visible);

        screen.set_scrollback(2);
        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.scrollback_offset, 2);
        assert_eq!(snap.scrollback_len, 5);
        assert!(!snap.cursor.visible);

        screen.set_scrollback(999);
        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.scrollback_offset, 5);

        screen.reset_scrollback();
        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.scrollback_offset, 0);
        assert_eq!(snap.scrollback_len, 5);
        assert!(snap.cursor.visible);

        screen.process_bytes(b"\x1b[?1049h\x1b[?25l");
        screen.scroll_by(2);
        let alt_snap = screen.snapshot_visible_rows();
        assert!(alt_snap.alternate_screen);
        assert_eq!(alt_snap.scrollback_offset, 0);
        assert_eq!(alt_snap.scrollback_len, 0);
        assert!(!alt_snap.cursor.visible);
    }

    #[test]
    fn slice_columns_handles_non_cjk_wide_and_combining_marks() {
        let mut screen = TerminalScreen::new(3, 20, 100);
        screen.process_bytes("⌚xy\r\ne\u{0301}ab\r\na中文b   end".as_bytes());
        let snap = screen.snapshot_visible_rows();

        assert_eq!(snap.lines[0].slice_columns(2, 4), "xy");
        assert_eq!(snap.lines[0].slice_columns(0, 2), "⌚");
        assert_eq!(snap.lines[1].slice_columns(1, 3), "ab");
        assert_eq!(snap.lines[1].slice_columns(0, 2), "e\u{0301}a");
        assert_eq!(snap.lines[2].slice_columns(1, 6), "中文b");
        assert_eq!(snap.lines[2].slice_columns(5, 12), "b   end");
    }

    #[test]
    fn shell_detection_and_display_name() {
        assert_eq!(detect_default_shell("  /usr/bin/zsh  "), "/usr/bin/zsh");
        assert!(!detect_default_shell("").is_empty());
        assert_eq!(shell_display_name("/bin/bash"), "bash");
        assert_eq!(
            shell_display_name("C:\\Windows\\System32\\cmd.exe"),
            "cmd.exe"
        );
    }

    #[test]
    fn gui_terminal_emulator_detection_and_spawn_rejection() {
        assert!(is_gui_terminal_emulator("/usr/bin/terminator"));
        assert!(is_gui_terminal_emulator("gnome-terminal"));
        assert!(is_gui_terminal_emulator("/usr/bin/x-terminal-emulator"));
        assert!(is_gui_terminal_emulator("wezterm-gui"));
        assert!(is_gui_terminal_emulator("C:\\Windows\\wt.exe"));
        assert!(!is_gui_terminal_emulator(""));
        assert!(!is_gui_terminal_emulator("/bin/bash"));
        assert!(!is_gui_terminal_emulator("/usr/bin/zsh"));
        assert!(!is_gui_terminal_emulator("/usr/bin/fish"));
        assert!(!is_gui_terminal_emulator("/bin/sh"));

        let err = TerminalSession::spawn(
            "/usr/bin/terminator",
            Path::new("."),
            24,
            80,
            100,
            || {},
            |_| {},
        )
        .err()
        .expect("GUI terminal emulator should be rejected");
        assert!(
            err.contains("GUI terminal emulator"),
            "unexpected err: {err}"
        );
    }

    #[test]
    fn set_palette_updates_snapshot_colors() {
        let mut screen = TerminalScreen::new(2, 20, 100);
        screen.process_bytes(b"hi\x1b[31mR\x1b[0m\x1b[7mI\x1b[0m");

        let mut custom_ansi = ANSI_16_PALETTE;
        custom_ansi[1] = [0xAA, 0x11, 0x22];
        let palette = TerminalPalette {
            default_fg: [0x0F, 0x17, 0x2A],
            default_bg: [0xF8, 0xFA, 0xFC],
            ansi_16: custom_ansi,
        };
        screen.set_palette(palette);

        let snap = screen.snapshot_visible_rows();
        assert_eq!(snap.lines[0].text_runs[0].style.fg, [0x0F, 0x17, 0x2A]);
        assert_eq!(snap.lines[0].text_runs[1].style.fg, [0xAA, 0x11, 0x22]);
        assert_eq!(snap.lines[0].text_runs[2].style.fg, [0xF8, 0xFA, 0xFC]);
        assert_eq!(snap.lines[0].bg_runs[0].bg, [0x0F, 0x17, 0x2A]);
    }
}
