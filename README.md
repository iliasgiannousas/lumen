# Lumen

[![CI](https://github.com/iliasgiannousas/lumen/actions/workflows/ci.yml/badge.svg)](.github/workflows/ci.yml)

A minimal, ultra-fast, GPU-accelerated code editor written in Rust for Linux and Windows.

## Build Prerequisites

### Linux
- Rust toolchain (`rustup`, `cargo`)
- Wayland / X11 / Vulkan development libraries:
  - **Fedora**: `sudo dnf install gcc pkgconf-pkg-config wayland-devel libxkbcommon-devel libX11-devel libXcursor-devel libXrandr-devel libXi-devel vulkan-loader-devel`
  - **Debian / Ubuntu**: `sudo apt install build-essential pkg-config libwayland-dev libxkbcommon-dev libx11-dev libxcursor-dev libxrandr-dev libxi-dev libvulkan-dev`
- Optional: `imagemagick` (for generating `assets/lumen.png` from `assets/lumen-icon.svg`)
- Optional: language servers in `PATH` for LSP diagnostics, completion, hover, and Go-to-Definition (e.g. `rust-analyzer`, `intelephense`/`phpactor`, `pyright-langserver`/`basedpyright-langserver`/`pylsp`, `typescript-language-server`, `gopls`, `bash-language-server`, `clangd`, `jdtls`, `csharp-ls`, `solargraph`, `vscode-html-language-server`, `vscode-css-language-server`, `yaml-language-server`; see [Supported Languages](#supported-languages))
- Optional: `git` in `PATH` for branch display and inline gutter Git diff markers (if `git` is missing or a folder is not a Git repository, Lumen silently skips diff markers without errors)

### Windows
- Rust toolchain (`rustup` with `x86_64-pc-windows-msvc`)
- Visual Studio Build Tools (C++ workload / Windows SDK)
- Optional: ImageMagick (`magick`) for generating `assets/lumen.ico`
- Optional: `git` in `PATH` for branch display and inline gutter Git diff markers (invoked non-blockingly without flashing a console window)
- Optional language servers installed via npm are often `.cmd` shims; Lumen resolves `.cmd`/`.bat`/`.exe` through `PATH` and launches `.cmd`/`.bat` via `cmd.exe /C` with `CREATE_NO_WINDOW` (`0x0800_0000`) so no console window flashes

## Development & Release Commands

```bash
# Run in debug mode (optionally pass files or a workspace directory)
cargo run -p lumen-ui -- [path...]

# Launch without restoring or saving workspace sessions
cargo run -p lumen-ui -- --no-session [path...]

# Print version / CLI help
cargo run -p lumen-ui -- --version
cargo run -p lumen-ui -- --help

# Measure real cold startup to first presented frame (forces --no-session)
cargo run --release -p lumen-ui -- --bench-exit-after-frame --bench-log /tmp/lumen-bench.log

# Run the full test suite
cargo test --workspace

# Run core micro-benchmarks (add -- --smoke for quick CI sanity check)
cargo run --release -p lumen-core --example bench_core

# Run runtime startup / RSS / idle CPU benchmarks (PowerShell: .\scripts\bench-runtime.ps1)
./scripts/bench-runtime.sh --runs 5 --idle-secs 10

# Build optimized release binary
cargo build --release -p lumen-ui
```

See [docs/benchmarks.md](docs/benchmarks.md) for measured baseline vs post-optimization benchmarks and reproduction steps.

### CLI Flags

- `-V`, `--version` — Print `lumen <version>` and exit `0`.
- `-h`, `--help` — Print usage and supported flags and exit `0`.
- `--no-session` — Skip restoring and saving workspace sessions for this run.
- `--bench-exit-after-frame` — Initialize window, GPU surface, and `glyphon` renderer, render one frame, write `startup_ms=<N>`, and exit `0` (automatically forces `--no-session`).
- `--bench-log <PATH>` (or `--bench-log=<PATH>`) — Also write benchmark output (e.g. `startup_ms`) to `<PATH>` (useful on Windows where release builds use `windows_subsystem = "windows"`).
- `--` — End-of-flags separator for file paths starting with `-`.

You can also drag and drop files or folders onto the Lumen window to open them.

## Keybindings

| Shortcut | Scope | Action |
|---|---|---|
| `Ctrl+P` | Global | Toggle Quick Open palette (prefixes: `>` Commands, `:` Go to Line, `@` Symbols) |
| `Ctrl+Shift+P` | Global | Toggle Command Palette |
| `Ctrl+B` | Global | Toggle sidebar |
| `Ctrl+Shift+E` | Global | Show and focus file tree sidebar |
| `Ctrl+Shift+F` | Global | Open and focus project-wide search sidebar |
| `Alt+C` / `Alt+R` | Search | Toggle Case-Sensitive (`Aa`) / Regex (`.*`) in project search |
| `Ctrl+\` / `Ctrl+Shift+\` | Global | Split editor vertically (right) / horizontally (down) |
| `Ctrl+1` / `Ctrl+2` | Global | Focus left/top pane or right/bottom pane |
| `Ctrl+Alt+W` / `Ctrl+Shift+W` | Global | Close active split pane (preserves dirty buffers) |
| `F11` | Global | Toggle full screen |
| `Ctrl+F` | Editor | Open in-file search overlay |
| `Enter` / `F3` / `Shift+F3` | Search | Next / previous search match |
| `Ctrl+N` / `Ctrl+W` | Global | New untitled tab / close active tab |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Global | Next / previous tab |
| `Ctrl+S` | Global | Save active file (auto-reloads `config.toml` and `keybindings.toml` on save) |
| `Ctrl+L` | Editor / Sidebar | Copy full path of active file or selected item |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Global | Zoom in / Zoom out / Reset font size |
| `Ctrl+Z` | Editor | Undo |
| `Ctrl+Shift+Z` / `Ctrl+Y` | Editor | Redo |
| `Ctrl+A` | Editor | Select all |
| `Ctrl+C` / `Ctrl+X` / `Ctrl+V` | Editor | Copy / Cut / Paste |
| `Shift+Arrows` / `Shift+Home` / `Shift+End` | Editor | Extend text selection |
| `Ctrl+Shift+L` | Global | Toggle LSP server for the active buffer's language |
| `Ctrl+.` | Editor | Show LSP Code Actions / Quick Fixes popup |
| `Shift+Alt+F` | Editor | Format Document via LSP |
| `Ctrl+D` | Editor | Select next occurrence / add cursor to next match (terminal keeps EOF) |
| `Alt+Click` | Editor | Add a secondary cursor at the clicked position |
| `Ctrl+Alt+Up` / `Ctrl+Alt+Down` | Editor | Add cursor above / below |
| `Esc` | Editor | Collapse multiple cursors back to the primary cursor |
| `Ctrl+Space` | Editor | Trigger LSP completion popup (also in Command Palette for IME-reserved desktops) |
| `Ctrl+K` | Editor | Show LSP hover info at the caret immediately |
| `F12` / `Shift+F12` | Editor | Go to Definition / Find References (when LSP is ready) |
| `F2` | Editor | Rename Symbol (inline input; validated workspace edit) |
| `Ctrl+G` | Global | Go to Line (`42` or `42:8`; live preview, `Esc` restores) |
| `Ctrl+Shift+O` | Global | Go to Symbol in File (document outline) |
| `Alt+Left` / `Alt+Right` | Global | Navigate history back / forward (passes through to shell in terminal focus) |
| Mouse Back / Forward buttons | Global | Navigate history back / forward |
| ``Ctrl+` `` | Global | Toggle embedded terminal pane (lazy-spawns shell on first open) |
| `Ctrl+Shift+R` / `Ctrl+Shift+D` | Terminal | Split terminal right / down |
| `Ctrl+Shift+W` | Terminal | Close active terminal pane |
| `Ctrl+Shift+]` / `Ctrl+Shift+[` | Terminal | Focus next / previous terminal pane |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Terminal | Copy selected terminal output / Paste into focused terminal |
| `Ctrl+Q` | Global | Quit Lumen |

### Command Palette (`Ctrl+Shift+P`) Commands

- **File & Workspace:** `File: Save`, `File: Save As...`, `File: Open Folder...`, `File: New Folder...`, `File: New Tab`, `File: Close Tab`, `File: Quick Open`, `File: Copy Full Path` (`Ctrl+L`), `Workspace: Add Folder to Workspace...`, `Workspace: Trust Current Workspace`, `Workspace: Untrust Current Workspace`
- **Edit & Search:** `Edit: Undo`, `Edit: Redo`, `Edit: Select All`, `Edit: Find in File`, `Edit: Add Cursor to Next Match` (`Ctrl+D`), `Edit: Select All Occurrences`, `Edit: Add Cursor Above` (`Ctrl+Alt+Up`), `Edit: Add Cursor Below` (`Ctrl+Alt+Down`), `Search: Find in Project` (`Ctrl+Shift+F`)
- **View & Layout:** `View: Toggle File Tree` (`Ctrl+B`), `View: Focus File Tree` (`Ctrl+Shift+E`), `View: Refresh File Tree`, `View: Toggle Line Numbers`, `View: Toggle Status Bar`, `View: Toggle Full Screen` (`F11`), `View: Zoom In`, `View: Zoom Out`, `View: Reset Font Size`, `View: Split Right (Vertical)`, `View: Split Down (Horizontal)`, `View: Focus Other Pane`, `View: Close Split Pane`, `View: Switch Split Orientation`
- **LSP:** `LSP: Toggle Server for Current Language` (`Ctrl+Shift+L`), `LSP: Restart Current Server`, `LSP: Stop All Servers`, `LSP: Go to Definition` (`F12`), `LSP: Trigger Completion` (`Ctrl+Space`), `LSP: Show Hover Info` (`Ctrl+K`), `LSP: Find References` (`Shift+F12`), `LSP: Rename Symbol` (`F2`), `LSP: Go to Symbol in File...` (`Ctrl+Shift+O`), `LSP: Code Actions / Quick Fix` (`Ctrl+.`), `LSP: Format Document` (`Shift+Alt+F`)
- **Navigate & Session:** `Navigate: Go Back` (`Alt+Left`), `Navigate: Go Forward` (`Alt+Right`), `Navigate: Go to Line...` (`Ctrl+G`), `Session: Clear Saved Session`
- **Terminal:** `Terminal: Toggle Panel` (``Ctrl+` ``), `Terminal: Restart Shell`, `Terminal: Clear Scrollback`, `Terminal: Split Right` (`Ctrl+Shift+R`), `Terminal: Split Down` (`Ctrl+Shift+D`), `Terminal: Close Pane` (`Ctrl+Shift+W`), `Terminal: Focus Next Pane` (`Ctrl+Shift+]`), `Terminal: Focus Previous Pane` (`Ctrl+Shift+[`), `Terminal: Configure Shell Path...`, `Terminal: Reset Shell to System Default`
- **Git:** `Git: Refresh Diff Markers`, `Git: Toggle Gutter Diff Markers`, `Git: Next Change`, `Git: Previous Change`
- **Config & Theme:** `Config: Open config.toml`, `Config: Reload config.toml`, `Config: Open Workspace .lumen/config.toml`, `Config: Initialize Workspace .lumen/config.toml`, `Config: Toggle Format on Save`, `Config: Open keybindings.toml`, `Config: Reload keybindings.toml`, `Config: Show Keybinding Warnings`, `Theme: Select Color Theme...`
- **App:** `App: Quit` (`Ctrl+Q`)

## Supported Languages

Lumen includes lazy-initialized `tree-sitter` syntax highlighting for 19 languages (plus shebang/opening-tag content detection for extensionless files):

| Language | Extensions | `tree-sitter` grammar | Default LSP binary & args | Config key / notes |
|---|---|---|---|---|
| Rust | `.rs` | `tree-sitter-rust` | `rust-analyzer` | `[lsp.servers.rust]` or legacy `rust_analyzer_path` |
| JSON | `.json` | `tree-sitter-json` | — | — |
| TOML | `.toml` | `tree-sitter-toml-ng` | — | — |
| PHP | `.php`, `.phtml` | `tree-sitter-php` | `intelephense --stdio` | `[lsp.servers.php]` (e.g. `phpactor` with `args = ["language-server"]`) |
| Python | `.py`, `.pyi` | `tree-sitter-python` | `pyright-langserver --stdio` | `[lsp.servers.python]` (e.g. `basedpyright-langserver` or `pylsp`) |
| JavaScript | `.js`, `.mjs`, `.cjs`, `.jsx` | `tree-sitter-javascript` (incl. JSX) | `typescript-language-server --stdio` | Shared `[lsp.servers.typescript]` process |
| TypeScript | `.ts`, `.mts`, `.cts` | `tree-sitter-typescript` | `typescript-language-server --stdio` | Shared `[lsp.servers.typescript]` process |
| TSX | `.tsx` | `tree-sitter-typescript` (TSX) | `typescript-language-server --stdio` | Shared `[lsp.servers.typescript]` process |
| Go | `.go` | `tree-sitter-go` | `gopls` | `[lsp.servers.go]` |
| Bash / Shell | `.sh`, `.bash`, `.zsh` | `tree-sitter-bash` | `bash-language-server start` | `[lsp.servers.bash]` |
| C | `.c`, `.h` | `tree-sitter-c` | `clangd` | Shared `[lsp.servers.clangd]` process |
| C++ | `.cpp`, `.cc`, `.cxx`, `.hpp`, `.hh`, `.hxx` | `tree-sitter-cpp` | `clangd` | Shared `[lsp.servers.clangd]` process |
| Java | `.java` | `tree-sitter-java` | `jdtls` | `[lsp.servers.java]` |
| C# | `.cs` | `tree-sitter-c-sharp` | `csharp-ls` | `[lsp.servers.csharp]` |
| Ruby | `.rb`, `.rake`, `.gemspec` | `tree-sitter-ruby` | `solargraph stdio` | `[lsp.servers.ruby]` |
| HTML | `.html`, `.htm` | `tree-sitter-html` | `vscode-html-language-server --stdio` | `[lsp.servers.html]` |
| CSS | `.css` | `tree-sitter-css` | `vscode-css-language-server --stdio` | `[lsp.servers.css]` |
| YAML | `.yaml`, `.yml` | `tree-sitter-yaml` | `yaml-language-server --stdio` | `[lsp.servers.yaml]` |
| Markdown | `.md`, `.markdown` | `tree-sitter-md` | — | — |

Grammars and highlight queries are initialized lazily on first open of a matching extension. Language server processes are also spawned lazily per active buffer language (on `Ctrl+Shift+L` or when `auto_start = true` for that server/language), never all at startup; all child processes receive `shutdown` + `exit` and are cleaned up on quit.

## LSP Completion, Hover & Navigation

- Completion popup triggers automatically for supported trigger characters and identifier typing when `auto_complete = true`, or manually with `Ctrl+Space` / `LSP: Trigger Completion` (use the palette if your desktop IME reserves `Ctrl+Space`). Accept with `Enter`/`Tab` or mouse click, navigate with `ArrowUp`/`ArrowDown`, dismiss with `Esc`. Accepted completions (including snippet placeholders and LSP `textEdit` ranges such as PHP `$var` prefixes) apply as a single undoable transaction.
- Hover tooltips appear after hovering a token for `hover_delay_ms` (default 400ms) or immediately with `Ctrl+K`; code fences are syntax-highlighted and diagnostics at the hovered position are shown above the docs. Mouse wheel scrolls long tooltips when the pointer is over the card.
- `Alt+Left` / `Alt+Right` and mouse Back/Forward traverse file navigation history (definitions, project search hits, quick open, Git jumps, and long-distance same-pane clicks). Deleted/unreadable targets are skipped with a brief status bar hint; terminal focus keeps `Alt+Left`/`Alt+Right` routed to the shell.
- Hover dwell and completion debounce run on a blocking event-driven worker thread (`mpsc::recv_timeout`) and return to blocking `recv()` with zero idle wakeups; `ControlFlow::Wait` is never replaced with polling timers.

## Go-to-Line, References, Rename & Symbols

- `Ctrl+P` accepts leading prefixes: `>` for Commands, `:` for Go to Line (`42` / `42:8`), and `@` for Symbols. Deleting the prefix returns to file Quick Open.
- `Shift+F12` finds references using the `Refs` sidebar tab (grouped by file with snippets and highlight ranges). Open unsaved buffers are previewed from their live rope text; unopened files are read with a bounded `BufReader`. Click or press `Enter` to jump; `Alt+Left` returns.
- `F2` performs a safe workspace rename: all target files are validated before any mutation, open buffers apply edits as one atomic undo transaction (tree-sitter and `is_dirty` stay in sync), and unopened files are written atomically preserving dominant line endings (`\r\n` vs `\n`). Unsupported file resource operations abort safely without partial edits.
- `Ctrl+Shift+O` / `@` fetches document symbols from the active language server; with LSP off the palette shows an inline hint to enable it with `Ctrl+Shift+L`.

## Multi-Cursor, Code Actions & Formatting

- Multi-cursor editing: `Ctrl+D` selects the word under the caret then adds the next matching occurrence (wrapping around); `Ctrl+Alt+Up/Down` or `Alt+Click` add cursors; `Esc` collapses back to the primary cursor. Multi-cursor edits are applied in reverse document order as one undoable transaction, and smart paste distributes matching line counts across cursors. On Linux desktops that intercept `Alt+Click` for window dragging, use `Ctrl+Alt+Up/Down` or adjust the window manager modifier.
- `Ctrl+.` opens the LSP Code Actions / Quick Fix popup for the primary selection or current line, including overlapping diagnostics. Preferred actions are marked with an amber dot; disabled actions are skipped with their reason shown if attempted. Edits reuse the validated two-phase workspace edit pipeline and commands run through `workspace/executeCommand`.
- `Shift+Alt+F` formats via LSP; `format_on_save = true` formats on `Ctrl+S`. Formatting runs on the worker thread with a `format_timeout_ms` deadline (`recv_timeout`, no UI polling); stale edits are discarded if the buffer revision changed while formatting was in flight (the live buffer is still saved when saving).

## Workspace Session Restore

Lumen saves open tabs, split-pane layout, cursor `(line, col)`, and scroll offsets on clean exit (`CloseRequested` / `Ctrl+Q`) without background timers or polling (`ControlFlow::Wait` is preserved). Unsaved untitled buffers are skipped, and missing/unreadable files are skipped safely on restore with a status bar note. Session files are stored separately from `config.toml` under the OS state directory, keyed by a deterministic 64-bit FNV-1a hash of the canonicalized workspace root:

- **Linux / Unix:** `$XDG_STATE_HOME/lumen/sessions/` (falls back to `~/.local/state/lumen/sessions/`)
- **Windows:** `%LOCALAPPDATA%\lumen\sessions\` (falls back to `%APPDATA%\lumen\sessions\`)

Pass `--no-session` on the command line to skip restoring and saving sessions for that run without overwriting the existing saved session. Launching with an explicit file path (`lumen foo.php`) opens that file cleanly instead of restoring unrelated workspace tabs.

## Configuration (`config.toml`)

Lumen reads its optional TOML configuration file on startup and reloads it live whenever you run `Config: Reload config.toml` or save `config.toml` inside Lumen (`Ctrl+S`):

- **Linux / Unix:** `$XDG_CONFIG_HOME/lumen/config.toml` (defaults to `~/.config/lumen/config.toml`)
- **Windows:** `%APPDATA%\lumen\config.toml`

Run `Config: Open config.toml` from the Command Palette (`Ctrl+Shift+P`) to create the default file if it does not exist and open it in a tab. Missing fields merge with defaults; invalid TOML falls back to defaults with a status bar warning without overwriting your file.

```toml
[editor]
font_size = 18.0
line_height = 26.0
tab_size = 4
insert_spaces = true
show_line_numbers = true
# Format document via LSP on save (Shift+Alt+F formats manually)
format_on_save = false
format_timeout_ms = 1500

[ui]
sidebar_visible = false
sidebar_width = 240.0
show_status_bar = true

[theme]
preset = "lumen-amber"
# Optional hex overrides (any omitted key inherits from the selected preset):
# canvas_bg = "#0E1015"
# surface = "#161922"
# border = "#242938"
# text_primary = "#E2E8F0"
# text_muted = "#64748B"
# accent = "#F59E0B"
# accent_soft = "#FDE68A"
# syntax_keyword = "#F59E0B"
# syntax_string = "#A3E635"
# syntax_comment = "#64748B"
# syntax_function = "#38BDF8"
# syntax_type = "#FDE68A"
# syntax_number = "#FB923C"
# syntax_variable = "#E2E8F0"
# syntax_punctuation = "#94A3B8"
# diag_error = "#EF4444"
# diag_warning = "#F59E0B"
# diag_info = "#94A3B8"
# diff_added = "#4ADE80"
# diff_modified = "#F59E0B"
# diff_deleted = "#EF4444"

[lsp]
auto_start = false
rust_analyzer_path = "rust-analyzer"
# Autocomplete and hover behavior
auto_complete = true          # set false to only trigger completion manually (Ctrl+Space)
hover_on_mouse = true         # idle mouse hover tooltips
hover_delay_ms = 400          # dwell delay before mouse hover request (0..=10000)
max_completion_items = 100    # cap forwarded completion items (1..=2000)

# Optional per-language server overrides (missing entries use built-in presets):
# [lsp.servers.php]
# command = "intelephense"        # or "phpactor"
# args = ["--stdio"]              # phpactor: ["language-server"]
# auto_start = false
#
# [lsp.servers.python]
# command = "pyright-langserver"  # or "basedpyright-langserver", "pylsp"
# args = ["--stdio"]
#
# [lsp.servers.typescript]
# command = "typescript-language-server"
# args = ["--stdio"]
#
# [lsp.servers.rust]
# command = "rust-analyzer"
# args = []

[session]
restore_on_startup = true
save_on_exit = true

[search]
max_results = 500
case_sensitive = false
use_regex = false

[terminal]
# Empty string auto-detects default shell ($SHELL on Unix, pwsh/powershell/cmd on Windows)
shell = ""
height = 220.0
scrollback_lines = 1000
font_size = 14.0
line_height = 20.0
auto_start = false

[git]
diff_markers = true
```

### Workspace Configuration & Trust (`.lumen/config.toml`)

Lumen supports per-workspace overrides stored in `<workspace>/.lumen/config.toml`. Run `Config: Initialize Workspace .lumen/config.toml` or `Config: Open Workspace .lumen/config.toml` from the Command Palette to create or edit it.

- **Always applied (safe keys):** `[editor]`, `[ui]`, `[theme]`, `[search]`, `[git].diff_markers`, and `[session]`.
- **Requires workspace trust (executable/auto-start keys):** `terminal.shell`, `terminal.auto_start`, `lsp.auto_start`, `lsp.rust_analyzer_path`, and per-server `command`, `args`, `auto_start`, and `initialization_options`.

Trusted workspaces are persisted next to your global config in `trusted_workspaces.json` and can be managed via `Workspace: Trust Current Workspace` and `Workspace: Untrust Current Workspace` in the Command Palette.

### Custom Keybindings (`keybindings.toml`)

Lumen supports overriding or unbinding keyboard shortcuts via an optional `keybindings.toml` stored next to `config.toml`:

- **Linux / Unix:** `$XDG_CONFIG_HOME/lumen/keybindings.toml` (defaults to `~/.config/lumen/keybindings.toml`)
- **Windows:** `%APPDATA%\lumen\keybindings.toml`

Saved changes reload automatically when editing `keybindings.toml` inside Lumen. Each `[[bindings]]` entry overrides or unbinds a command ID. Supported `when` contexts are `"global"`, `"editor"`, `"sidebar"`, `"terminal"`, `"palette"`, and `"search"` (omit `when` to use the command's natural default context). Set `key = ""` or `key = "None"` to unbind a command:

```toml
[[bindings]]
key = "Ctrl+Alt+B"
command = "view.toggle_sidebar"

[[bindings]]
key = "None"
command = "file.new_tab"

[[bindings]]
key = "Ctrl+D"
command = "edit.select_next_occurrence"
when = "editor"
```

Run `Config: Open keybindings.toml`, `Config: Reload keybindings.toml`, or `Config: Show Keybinding Warnings` from the Command Palette. If an entry is invalid or conflicts with another binding, Lumen logs a warning without breaking startup.

### Color Themes

Lumen ships with 15 built-in themes:

- **Dark (11):** `lumen-amber` (default), `lumen-slate`, `nord-minimal`, `gruvbox-dark`, `catppuccin-mocha`, `tokyo-night`, `dracula`, `one-dark`, `rose-pine`, `solarized-dark`, `everforest-dark`
- **Light (4):** `lumen-light`, `catppuccin-latte`, `solarized-light`, `gruvbox-light`

Run `Theme: Select Color Theme...` from the Command Palette (`Ctrl+Shift+P`) to browse and live-preview themes before confirming. You can also set the base preset and override individual hex color tokens under `[theme]` in `config.toml`:

```toml
[theme]
preset = "nord-minimal"
accent = "#88C0D0"
accent_soft = "#E5E9F0"
```

## Installation

### Portable Archives
- **Linux:** Extract `lumen-linux-x64.tar.gz` and run `./linux/lumen` (or copy it onto your `PATH`).
- **Windows:** Extract `lumen-windows-x64.zip` and run `lumen.exe`.

### Linux (`.deb`)
```bash
sudo apt install ./lumen_*.deb
```

### Linux (`AppImage`)
```bash
chmod +x Lumen-*.AppImage
./Lumen-*.AppImage
```
If your environment does not have FUSE installed (for example, inside a container), run with:
```bash
./Lumen-*.AppImage --appimage-extract-and-run
```

### Windows Installer (`.exe`)
Download and run `lumen-<version>-x64-setup.exe` (built with Inno Setup 6). The installer defaults to a per-user install with no administrator prompt required and provides optional tasks for a Desktop shortcut, adding Lumen to `PATH`, and adding an "Open with Lumen" context menu entry.

## Packaging Scripts

### Linux
```bash
# Build release binary and stage dist/linux/
./scripts/build-linux.sh

# Build, stage, and create dist/lumen-linux-x64.tar.gz
./scripts/build-linux.sh --tar

# Build, stage, and install to ~/.local/bin and ~/.local/share/applications
./scripts/build-linux.sh --install

# Build Debian package dist/lumen_<version>_<arch>.deb (add --skip-build to reuse dist/linux/lumen)
./scripts/package-deb.sh

# Build AppImage dist/Lumen-<version>-<arch>.AppImage (add --skip-build to reuse dist/linux/lumen)
./scripts/package-appimage.sh
```

### Windows (PowerShell)
```powershell
# Build release binary, stage dist/windows/, and create dist/lumen-windows-x64.zip
.\scripts\build-windows.ps1

# Build Inno Setup installer dist/lumen-<version>-x64-setup.exe (add -SkipBuild to reuse dist/windows/lumen.exe)
.\scripts\package-windows-installer.ps1
```

## Release Checklist

1. Bump `[workspace.package].version` in root `Cargo.toml` to `X.Y.Z`.
2. Confirm `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, and `cargo test --workspace` pass.
3. Commit the version bump, then tag and push:
   ```bash
   git tag vX.Y.Z
   git push origin main vX.Y.Z
   ```
4. The [Release workflow](.github/workflows/release.yml) verifies tag-to-`Cargo.toml` version parity, builds Linux (`ubuntu-22.04`, glibc 2.35) and Windows (`windows-latest`) packages, and publishes `lumen-linux-x64.tar.gz`, `lumen_X.Y.Z_amd64.deb`, `Lumen-X.Y.Z-x86_64.AppImage`, `lumen-windows-x64.zip`, `lumen-X.Y.Z-x64-setup.exe`, and `SHA256SUMS.txt`.
5. Verify downloaded release artifacts against `SHA256SUMS.txt` (`sha256sum -c SHA256SUMS.txt`).
