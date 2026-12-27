# PROJECT KNOWLEDGE BASE

**Generated:** 2026-04-12

## OVERVIEW
Project: **Lumen** — minimal, GPU-accelerated code editor for Linux and Windows
Stack: Rust (edition 2024), Cargo workspace with 4 crates; `wgpu` + `winit` + `glyphon` rendering, `ropey` + `tree-sitter` editing, `portable-pty` + `vt100` terminal, `lsp-types` JSON-RPC LSP client

## STRUCTURE
- `crates/lumen-core/` — platform-agnostic editor state: `Document` (rope buffer, undo, selection, multi-cursor), syntax highlighting (tree-sitter, 19 languages), buffers, panes, file tree, project search, git diff, LSP UI helpers, config/theme/keybindings/session persistence, workspace trust. `examples/bench_core.rs` micro-benchmarks.
- `crates/lumen-lsp/` — JSON-RPC LSP client: transport, protocol, capability handling, manager (spawn/lifecycle), features (completion/hover/definition/symbols/rename/code actions/formatting).
- `crates/lumen-term/` — PTY-backed terminal: `portable-pty` + `vt100` screen model, key encoding, shell detection.
- `crates/lumen-ui/` — binary crate + library of pure layout/state helpers: `main.rs` (CLI, window bootstrap), `app.rs` (monolithic event loop/state, ~15k lines), `renderer.rs` (wgpu/glyphon pipeline), `quad_pipeline.rs`, plus per-widget modules (`editor_view`, `sidebar`, `tabs`, `palette`, `quick_open`, `search_overlay`, popups, modals, `terminal_view`, `projects_panel`).
- `assets/` — SVG/PNG/ICO app icons (`lumen-mark.svg`, `lumen-icon.svg`, generated raster assets).
- `scripts/` — `build-linux.sh` (release build + `dist/linux` staging + optional `--install`/`--tar`), `build-windows.ps1`, `package-*.sh/.ps1`, `bench-runtime.sh/.ps1`, `installer/lumen.iss`.
- `docs/` — `benchmarks.md` plus raw outputs in `bench-raw/`.
- `.github/workflows/` — `ci.yml` (fmt/scripts/SVG checks + clippy/tests/release-build matrix on ubuntu-22.04 & windows-latest), `release.yml` (tag `v*` packaging).

## COMMANDS
| Action | Command |
|--------|---------|
| Run (debug) | `cargo run -p lumen-ui -- [path...]` |
| Run (release) | `cargo build --release -p lumen-ui` |
| Test | `cargo test --workspace` |
| Format check | `cargo fmt --all -- --check` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Core benchmarks | `cargo run --release -p lumen-core --example bench_core [-- --smoke]` |
| Runtime benchmarks | `./scripts/bench-runtime.sh --runs 5 --idle-secs 10` |
| Release build + install | `./scripts/build-linux.sh --install` |

## CODING STANDARDS
- **Language**: Rust 2024 edition, workspace-inherited `version`/`edition`/`license` (`Cargo.toml`).
- **Style**: Default `rustfmt` (no `rustfmt.toml`); no custom clippy config — CI enforces `-D warnings`. Keep pure logic in library modules (`lumen-core`/`lumen-ui` lib + `lumen-lsp`/`lumen-term`) so it is testable without a window/GPU; `app.rs`/`renderer.rs` glue stays thin.
- **Errors**: Library APIs return `io::Result`/`Option` or small enums (e.g. `CliError`); invalid config falls back to defaults with a status warning. Avoid new dependencies unless unavoidable.
- **Tests**: Plain `#[test]` integration tests under each crate's `tests/` (~394 tests). No test framework deps; temp dirs use `TempDir`/`TempDirGuard` structs with atomic counters and `Drop` cleanup (`std::env::temp_dir()`). UI tests exercise pure layout/formatting helpers, not a live window.
- **Comments**: Minimal; comment non-obvious intent only. No `//!` crate docs currently.
- **Trust boundary**: Workspace `.lumen/config.toml` safe keys apply always; executable/auto-start keys (`terminal.shell`, `terminal.auto_start`, LSP server command/args/auto_start) require trust via `trusted_workspaces.json`.

## WHERE TO LOOK
- **Core editing model**: `crates/lumen-core/src/lib.rs` (`Document`), `selection.rs`, `undo.rs`, `buffers.rs`, `pane.rs`
- **Syntax/tree-sitter**: `crates/lumen-core/src/syntax.rs`
- **Config / keybindings / theme / session**: `crates/lumen-core/src/{config,keybindings,theme,session,projects,trust}.rs`
- **LSP client**: `crates/lumen-lsp/src/{manager,protocol,features,transport}.rs`
- **Terminal**: `crates/lumen-term/src/{session,key}.rs`
- **Event loop and app state**: `crates/lumen-ui/src/app.rs`; **GPU drawing**: `renderer.rs`, `quad_pipeline.rs`
- **User-facing docs**: `README.md` (keybindings, CLI flags, config schema, supported languages), `docs/benchmarks.md`

## NOTES
- **Release profile is heavy**: `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true` → release builds are slow; prefer `cargo check`/`cargo test` for iteration and reserve `--release` for final verification/benchmarks.
- **Windows subsystem**: release builds set `windows_subsystem = "windows"`, so CLI output (e.g. `--version`, `--bench-log`) needs redirection or `--bench-log <PATH>`.
- **CI Linux baseline**: intentionally `ubuntu-22.04` (glibc 2.35) for binary compatibility; local Fedora dev box differs.
- **Config locations**: Linux `$XDG_CONFIG_HOME/lumen/` (default `~/.config/lumen/`), Windows `%APPDATA%\lumen\`; sessions under Linux `$XDG_STATE_HOME/lumen/sessions/` (fallback `~/.local/state/lumen/sessions/`), Windows `%LOCALAPPDATA%\lumen\sessions\` (fallback `%APPDATA%\lumen\sessions\`).
- **Asset validation**: CI checks `assets/lumen-mark.svg` and `assets/lumen-icon.svg` parse as `<svg>`; `build-linux.sh` regenerates `assets/lumen.png` via ImageMagick when the SVG is newer.
- **No dev-dependencies**: tests rely on `std` plus workspace crates; keep it that way.
- **Milestone-named tests**: existing tests are organized by milestone/challenger (`milestone4_core_tests`, `challenger_regressions`, ...); add new tests to a matching file or a focused new `tests/*.rs`.

# Lumen Build Rule

After making any code changes to Lumen (`crates/` or `assets/`), always rebuild and install the release binary before finishing so the installed `lumen` binary and staged `dist/linux/lumen` stay up to date:

```sh
./scripts/build-linux.sh --install
```

If a build or test fails, fix the issue and re-run `./scripts/build-linux.sh --install` before reporting completion.

# Git Commit & Push Rule

Before committing and pushing code changes, verify formatting and Clippy lints match CI:

```sh
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings
```

After completing each change (and verifying formatting, Clippy, tests, and build pass for code changes), always stage the changes, commit them with a clear and accurate commit message describing the change, and push to the remote repository.

After pushing, verify the triggered GitHub Actions CI run finishes successfully (`gh run watch <run-id> --exit-status`). If any CI job fails, inspect the logs, fix the issue, re-run local checks and `./scripts/build-linux.sh --install`, commit, and push again before reporting completion.

# Disk Housekeeping Rule

Keep Cargo build artifacts small to prevent `target/debug` from ballooning:

- Before finishing a session or after heavy test/build work, check `du -sh target/debug` if debug builds were run.
- If `target/debug` exceeds `10G` (or when cleaning up after finishing a task), remove stale debug artifacts while preserving `target/release` for fast rebuilds:
  ```sh
  cargo clean --profile dev
  ```
- Avoid running unnecessary full debug builds when only verifying with `--release`, and never leave stale temporary scratch files or duplicate build outputs in the repo.
