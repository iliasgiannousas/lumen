# Lumen Benchmarks & Performance Audit (Milestone 13)

All numbers below were measured directly on this machine before and after Milestone 13 optimizations using `scripts/bench-runtime.sh` and `cargo run --release -p lumen-core --example bench_core`. No synthetic targets or hardcoded estimates are reported.

Raw outputs are preserved in [docs/bench-raw/](bench-raw/).

## Environment

- **OS / Kernel:** Linux `7.3.9-300.fc45.x86_64` (`DISPLAY=:0`, `WAYLAND_DISPLAY=wayland-1`)
- **CPU:** AMD Ryzen 9 5900X 12-Core Processor (24 threads)
- **RAM:** 31 GiB
- **GPU:** AMD Radeon RX 7900 XT / XTX / GRE / M (`Navi 31`)
- **Rust toolchain:** `rustc 1.98.1` / `cargo 1.98.1`

## Before vs After Summary

### Runtime & Footprint (`scripts/bench-runtime.sh --runs 5 --idle-secs 10`)

| Metric | Baseline (`lto = "thin"`) | After (`lto = true`, `panic = "abort"`) | Delta |
| --- | ---: | ---: | ---: |
| Release binary size (`target/release/lumen-ui`) | 21.77 MiB (22,828,192 bytes) | **19.33 MiB** (20,274,208 bytes) | **-2.44 MiB (-11.19%)** |
| Frame-1 `startup_ms` (min / **median** / max, 5 runs) | 124.41 / **174.83** / 228.80 ms | 122.95 / **125.91** / 132.46 ms | **-48.92 ms median (-28.0%)** |
| Empty buffer `VmRSS` / `VmHWM` (10s idle) | 79.56 / 83.99 MiB | **77.82 / 81.57 MiB** | **-1.74 / -2.42 MiB** |
| Empty buffer 10s idle CPU delta | 0.00 ms (0.000%) | 10.00 ms (0.100%) | +1 timer tick (noise floor) |
| 50k-line `.rs` `VmRSS` / `VmHWM` (10s idle) | 246.45 / 247.70 MiB | **240.90 / 243.58 MiB** | **-5.55 / -4.12 MiB** |
| 50k-line `.rs` 10s idle CPU delta | 0.00 ms (0.000%) | **0.00 ms (0.000%)** | 0.00 ms |

### Core Micro-Benchmarks (`cargo run --release -p lumen-core --example bench_core`)

| Benchmark | Baseline | After | Delta |
| --- | ---: | ---: | ---: |
| Total `bench_core` suite time | 1.05 s | **1.00 s** | -0.05 s |
| `Document` load (100,011 lines, 2.85 MiB `ropey`) | 2.60 ms | **2.53 ms** | -2.7% |
| `Document` 1,000 sequential + pseudo-random edits | 1.76 ms (1.76 µs/edit) | **1.71 ms** (1.71 µs/edit) | -2.8% |
| Tree-sitter `Rust` (3,207 lines): full / incremental | 11.05 ms / 713.2 µs (15.5×) | 10.73 ms / 708.9 µs (15.1×) | -2.9% / -0.6% |
| `SyntaxHighlighter::highlight_line_spans` `Rust` (60 lines) | 357.6 µs | 356.5 µs | -0.3% |
| Tree-sitter `PHP` (3,209 lines): full / incremental | 12.23 ms / 175.3 µs (69.7×) | 12.29 ms / 172.7 µs (71.2×) | +0.5% / -1.5% |
| `SyntaxHighlighter::highlight_line_spans` `PHP` (60 lines) | 283.5 µs | 283.9 µs | +0.1% |
| Tree-sitter `Python` (3,207 lines): full / incremental | 14.13 ms / 374.2 µs (37.8×) | 13.85 ms / 366.7 µs (37.8×) | -2.0% / -2.0% |
| `SyntaxHighlighter::highlight_line_spans` `Python` (60 lines) | 375.1 µs | 377.3 µs | +0.6% |
| Tree-sitter `TSX` (3,204 lines): full / incremental | 9.81 ms / 215.6 µs (45.5×) | 9.61 ms / 215.9 µs (44.5×) | -2.0% / +0.1% |
| `SyntaxHighlighter::highlight_line_spans` `TSX` (60 lines) | 432.5 µs | 437.0 µs | +1.0% |
| Multi-cursor (100 cursors, 5,008 lines): type / paste+del / undo / redo | 92.0 / 96.5 / 28.6 / 28.3 µs | **88.7 / 94.6 / 29.0 / 29.0 µs** | -3.6% / -2.0% / +1.4% / +2.5% |
| `WorkspaceIndex::scan` / fuzzy `search` (2,000 files) | 2.67 ms / 156.0 µs | **2.59 ms / 144.5 µs** | -3.0% / -7.4% |
| `project_search` literal / regex (2,000 files, 80 matches) | 13.34 ms / 14.34 ms | **13.20 ms / 13.41 ms** | -1.0% / -6.5% |
| `compute_line_diff` (5,000 lines: +166 / ~83 / -168) | 1.40 ms | 1.43 ms | +2.1% |

## Release Profile Evaluation

A workspace-wide scan confirmed **0** occurrences of `catch_unwind`, `panic::set_hook`, `panic::take_hook`, or `#[should_panic]`, making `panic = "abort"` safe for `[profile.release]` (unit tests continue using `[profile.test]` with unwinding).

| `[profile.release]` Configuration | Binary Size (bytes) | Size (MiB) | Cold Build Time | Kept? |
| --- | ---: | ---: | ---: | :---: |
| `lto = "thin"`, `codegen-units = 1`, `strip = true` (baseline) | 22,828,192 | 21.77 MiB | — | No |
| `lto = "thin"`, `codegen-units = 1`, `strip = true` (post-opt) | 22,866,560 | 21.81 MiB | 52 s | No |
| `lto = "thin"`, `codegen-units = 1`, `panic = "abort"`, `strip = true` | 21,537,344 | 20.54 MiB | 59 s | No |
| **`lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`** | **20,273,152** | **19.33 MiB** | **130 s** | **Yes** |

## Optimizations Applied

1. **Persistent GPU buffers (`crates/lumen-ui/src/quad_pipeline.rs`, `renderer.rs`):**
   - Raised initial `QuadPipeline` instance buffer capacity from 16 to 256 (avoiding frame-1 buffer reallocation).
   - Skipped redundant uniform `queue.write_buffer` uploads when `screen_size` is unchanged.
   - Bound vertex buffer slices strictly to `0..active_bytes` (preserving the `instance_count == 0` early return).
   - Reused persistent `quad_scratch` and `modal_quad_scratch` `Vec<QuadInstance>` storage across frames.
2. **Dirty-flag text shaping cache (`crates/lumen-core/src/lib.rs`, `crates/lumen-ui/src/renderer.rs`):**
   - Added monotonic `Document::content_generation()` (incremented on every mutation, undo/redo, and language change — independent of coalesced `UndoHistory` revisions).
   - Added per-pane `PaneTextCacheKey` (buffer ID, content generation, language, shaped range, `max_shaped_cols`, gutter width, line-number toggle, pane dimensions, font metrics, theme) so typing in one split pane never re-shapes another pane showing a different buffer.
   - Cached status bar shaping and hover tooltip syntax highlight spans (`hover_code_span_cache`, eliminating per-frame `Document::from_text_with_language` parses while a hover tooltip is open).
   - Reused scratch span buffers across frames.
3. **Viewport culling & ultra-long line guard (`crates/lumen-core/src/syntax.rs`, `lib.rs`, `editor_view.rs`, `renderer.rs`):**
   - Added `max_shaped_cols` (`clamp(ceil(editor_w / (cell_w * 0.5)) + 64, 256, 2048)`).
   - Added `Document::append_line_prefix` and `SyntaxHighlighter::highlight_line_spans_capped` to avoid scanning/shaping multi-tens-of-kilobyte minified lines past the visible right edge.
   - Replaced linear diagnostic scans with `partition_point` binary search on sorted diagnostics and hoisted line-length calculation out of the in-file search highlight loop.
4. **Redraw, IPC & memory hygiene (`crates/lumen-ui/src/app.rs`, `palette.rs`, `crates/lumen-core/src/undo.rs`):**
   - Fixed hover-dwell jitter in `update_hover_target_for_cursor` so sub-pixel pointer movement inside the same `(buffer, pane, line, col)` cell does not reset hover generations, spam the debounce thread, or cancel in-flight LSP hover requests.
   - Added `DEFAULT_MAX_UNDO_BYTES = 32 MiB` cap to `UndoHistory` (always preserving at least 1 transaction).
   - Cleared match vectors in `PaletteState::close()`, cleared stale `palette_symbols_buffer` on tab/pane close, called `remove_git_diff_state` on `apply_session_state` fallback buffer close, and avoided redundant window `set_title` / `MouseWheel` / resize redraws.
   - Lazily initialized `arboard::Clipboard` on first copy/paste instead of connecting to X11/Wayland during cold startup.
5. **Dependency footprint (`Cargo.toml`, `crates/lumen-core/Cargo.toml`, `crates/lumen-ui/Cargo.toml`):**
   - Removed unused `tree-sitter-highlight` from `lumen-core`.
   - Switched `arboard` to `default-features = false` (drops `image`, `png`, `flate2`, `miniz_oxide` from `Cargo.lock`; duplicate crate entries dropped from 28 to 26).
   - Switched `[profile.release]` to `lto = true` + `panic = "abort"`.

## Rejected / Deferred Candidates

- **`wgpu` with `default-features = false`:** Not changed in this milestone to avoid breaking backend feature parity across Linux/Windows without testing DX12/Metal runners.
- **Disabling `arboard` default features + adding `wayland-data-control`:** Deferred because `wl-clipboard-rs` is not in the offline lockfile cache; `default-features = false` already preserves existing X11/XWayland/Windows clipboard behavior while dropping the image stack.
- **Async debouncing thread for Git gutter diffs:** Deferred per the zero-new-background-threads constraint.
- **Lowering `config.rs` terminal `scrollback_lines` max clamp below `50_000`:** Rejected because `milestone8_core_tests` explicitly verifies `50_000` as the upper bound.

## Reproducing These Benchmarks

### Linux
```bash
# Core micro-benchmarks (add -- --smoke for fast CI check)
cargo run --release -p lumen-core --example bench_core

# Runtime binary size, cold startup, idle RSS & CPU (requires DISPLAY or WAYLAND_DISPLAY)
./scripts/bench-runtime.sh --build --runs 5 --idle-secs 10

# Single frame-1 startup measurement
./target/release/lumen-ui --bench-exit-after-frame --bench-log /tmp/lumen-bench.log
```

### Windows (PowerShell)
```powershell
cargo run --release -p lumen-core --example bench_core
.\scripts\bench-runtime.ps1 -Build -Runs 5 -IdleSeconds 10
```
