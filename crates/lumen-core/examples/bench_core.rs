use std::env;
use std::fs;
use std::hint::black_box;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use lumen_core::{
    DEFAULT_MAX_PER_FILE, DEFAULT_MAX_TOTAL_MATCHES, Document, Language, SearchOptions, Selection,
    SyntaxHighlighter, WorkspaceIndex, compute_line_diff, run_project_search,
};

#[derive(Debug, Clone, Copy)]
struct BenchConfig {
    smoke: bool,
    rope_lines: usize,
    rope_edits: usize,
    ts_lines: usize,
    ts_full_iters: usize,
    ts_edit_steps: usize,
    ts_highlight_iters: usize,
    mc_lines: usize,
    mc_cursors: usize,
    mc_iters: usize,
    ws_files: usize,
    ws_scan_iters: usize,
    ws_query_rounds: usize,
    search_iters: usize,
    diff_lines: usize,
    diff_iters: usize,
}

impl BenchConfig {
    fn full() -> Self {
        Self {
            smoke: false,
            rope_lines: 100_000,
            rope_edits: 1_000,
            ts_lines: 3_200,
            ts_full_iters: 5,
            ts_edit_steps: 60,
            ts_highlight_iters: 60,
            mc_lines: 5_000,
            mc_cursors: 100,
            mc_iters: 15,
            ws_files: 2_000,
            ws_scan_iters: 5,
            ws_query_rounds: 20,
            search_iters: 5,
            diff_lines: 5_000,
            diff_iters: 15,
        }
    }

    fn smoke() -> Self {
        Self {
            smoke: true,
            rope_lines: 5_000,
            rope_edits: 100,
            ts_lines: 400,
            ts_full_iters: 2,
            ts_edit_steps: 10,
            ts_highlight_iters: 8,
            mc_lines: 600,
            mc_cursors: 25,
            mc_iters: 3,
            ws_files: 120,
            ws_scan_iters: 2,
            ws_query_rounds: 4,
            search_iters: 2,
            diff_lines: 600,
            diff_iters: 3,
        }
    }
}

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> std::io::Result<Self> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = env::temp_dir().join(format!("lumen_{prefix}_{}_{}", std::process::id(), nanos));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Deterministic 64-bit LCG so benchmark runs are 100% reproducible without external crates.
struct DeterministicRng(u64);

impl DeterministicRng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0
    }

    fn next_usize(&mut self, upper_exclusive: usize) -> usize {
        if upper_exclusive <= 1 {
            0
        } else {
            ((self.next_u64() >> 16) as usize) % upper_exclusive
        }
    }
}

fn median_ms(samples: &mut [Duration]) -> f64 {
    assert!(!samples.is_empty());
    samples.sort_unstable();
    let mid = samples.len() / 2;
    let dur = if samples.len() % 2 == 1 {
        samples[mid]
    } else {
        (samples[mid - 1] + samples[mid]) / 2
    };
    dur.as_secs_f64() * 1000.0
}

fn median_us(samples: &mut [Duration]) -> f64 {
    median_ms(samples) * 1000.0
}

fn generate_rust_source(target_lines: usize) -> String {
    let mut out = String::with_capacity(target_lines * 48);
    out.push_str("// Synthetic Rust fixture for Lumen benchmarks\n");
    out.push_str("use std::collections::HashMap;\n\n");
    let mut line_count = 3usize;
    let mut idx = 0usize;
    while line_count < target_lines {
        let block = format!(
            "#[derive(Debug, Clone)]\npub struct Record{idx} {{\n    pub id: u64,\n    pub label: String,\n}}\n\npub fn compute_record_{idx}(seed: u64, table: &HashMap<u64, u64>) -> Record{idx} {{\n    let base = table.get(&seed).copied().unwrap_or({idx}u64);\n    let total = base.wrapping_mul(31).wrapping_add(seed);\n    Record{idx} {{ id: total, label: format!(\"rec_{idx}_{{total}}\") }}\n}}\n\n"
        );
        line_count += 12;
        idx += 1;
        out.push_str(&block);
    }
    out
}

fn generate_php_source(target_lines: usize) -> String {
    let mut out = String::with_capacity(target_lines * 46);
    out.push_str("<?php\ndeclare(strict_types=1);\n\nnamespace Lumen\\Bench;\n\n");
    let mut line_count = 5usize;
    let mut idx = 0usize;
    while line_count < target_lines {
        let block = format!(
            "final class Handler{idx} {{\n    private int $offset = {idx};\n\n    public function process(array $items, string $tag): array {{\n        $result = [];\n        foreach ($items as $key => $val) {{\n            $result[$key] = sprintf('%s:%d:%s', $tag, $this->offset, (string)$val);\n        }}\n        return $result;\n    }}\n}}\n\n"
        );
        line_count += 12;
        idx += 1;
        out.push_str(&block);
    }
    out
}

fn generate_python_source(target_lines: usize) -> String {
    let mut out = String::with_capacity(target_lines * 44);
    out.push_str(
        "# Synthetic Python fixture for Lumen benchmarks\nfrom typing import Dict, List\n\n",
    );
    let mut line_count = 3usize;
    let mut idx = 0usize;
    while line_count < target_lines {
        let block = format!(
            "class Worker{idx}:\n    def __init__(self, scale: int = {idx}) -> None:\n        self.scale = scale\n\n    def transform(self, values: List[int], meta: Dict[str, int]) -> List[str]:\n        bias = meta.get(\"bias\", 1)\n        out: List[str] = []\n        for item in values:\n            computed = (item * self.scale) + bias\n            out.append(f\"worker_{idx}:{{computed}}\")\n        return out\n\n"
        );
        line_count += 12;
        idx += 1;
        out.push_str(&block);
    }
    out
}

fn generate_tsx_source(target_lines: usize) -> String {
    let mut out = String::with_capacity(target_lines * 48);
    out.push_str("// Synthetic TSX fixture for Lumen benchmarks\nexport interface RowProps { id: number; title: string; active: boolean }\n\n");
    let mut line_count = 3usize;
    let mut idx = 0usize;
    while line_count < target_lines {
        let block = format!(
            "export function PanelCard{idx}(props: RowProps) {{\n    const badge = props.active ? \"online\" : \"idle\";\n    const score = (props.id * 17) + {idx};\n    return (\n        <section className=\"panel-card\" data-index=\"{idx}\">\n            <h3>{{props.title}}</h3>\n            <span className={{badge}}>{{score}}</span>\n        </section>\n    );\n}}\n\n"
        );
        line_count += 11;
        idx += 1;
        out.push_str(&block);
    }
    out
}

fn bench_rope_load_and_edits(cfg: &BenchConfig, rows: &mut Vec<(String, String)>) {
    let src = generate_rust_source(cfg.rope_lines);
    let actual_lines = src.lines().count();
    let bytes_mib = src.len() as f64 / (1024.0 * 1024.0);

    // Warmup load
    let warm = Document::from_text(black_box(&src));
    black_box(warm.len_lines());

    let iters = if cfg.smoke { 2 } else { 5 };
    let mut load_samples = Vec::with_capacity(iters);
    let mut doc = Document::new();
    for _ in 0..iters {
        let t0 = Instant::now();
        doc = Document::from_text(black_box(&src));
        load_samples.push(t0.elapsed());
        black_box(doc.len_chars());
    }
    let load_ms = median_ms(&mut load_samples);

    let seq_edits = cfg.rope_edits / 2;
    let rand_edits = cfg.rope_edits - seq_edits;
    let mut rng = DeterministicRng::new(0x4C55_4D45_4E31_3301);

    doc.set_cursor_line_col(actual_lines / 4, 0);
    let t_edits = Instant::now();
    // Sequential edits (typing + occasional backspace at advancing cursor)
    for step in 0..seq_edits {
        if step % 5 == 4 {
            doc.backspace();
        } else {
            doc.insert_str("x");
        }
    }
    // Deterministic pseudo-random edits across the entire 100k-line buffer
    for step in 0..rand_edits {
        let line = rng.next_usize(doc.len_lines().max(1));
        let max_col = doc.line_len_chars(line);
        let col = rng.next_usize(max_col.saturating_add(1));
        doc.set_cursor_line_col(line, col);
        match step % 3 {
            0 => doc.insert_str("/*edit*/"),
            1 => doc.insert_str("let v = 1;\n"),
            _ => doc.delete(),
        }
    }
    let edits_elapsed = t_edits.elapsed();
    black_box(doc.len_chars());

    let edits_total_ms = edits_elapsed.as_secs_f64() * 1000.0;
    let per_edit_us = (edits_elapsed.as_secs_f64() * 1_000_000.0) / (cfg.rope_edits as f64);

    rows.push((
        format!("`Document` load ({actual_lines} lines, {bytes_mib:.2} MiB `ropey`)"),
        format!("{load_ms:.2} ms"),
    ));
    rows.push((
        format!(
            "`Document` {} sequential + pseudo-random edits ({actual_lines} lines)",
            cfg.rope_edits
        ),
        format!("{edits_total_ms:.2} ms total ({per_edit_us:.2} µs/edit)"),
    ));
}

fn bench_treesitter_and_highlighting(cfg: &BenchConfig, rows: &mut Vec<(String, String)>) {
    let fixtures: [(Language, String, &str); 4] = [
        (
            Language::Rust,
            generate_rust_source(cfg.ts_lines),
            "// bench_edit\n",
        ),
        (
            Language::Php,
            generate_php_source(cfg.ts_lines),
            "// bench_edit\n",
        ),
        (
            Language::Python,
            generate_python_source(cfg.ts_lines),
            "# bench_edit\n",
        ),
        (
            Language::Tsx,
            generate_tsx_source(cfg.ts_lines),
            "// bench_edit\n",
        ),
    ];

    let mut hl = SyntaxHighlighter::new();

    for (lang, src, snippet) in &fixtures {
        let line_count = src.lines().count();

        // Warmup full parse + highlight query init
        let mut doc = Document::from_text_with_language(black_box(src), *lang);
        assert!(
            doc.tree().is_some(),
            "{} tree must parse",
            lang.display_name()
        );
        let vp_start = (line_count / 2).saturating_sub(30);
        let vp_end = (vp_start + 60).min(doc.len_lines());
        black_box(hl.highlight_line_spans(&doc, vp_start..vp_end));

        let mut full_samples = Vec::with_capacity(cfg.ts_full_iters);
        for _ in 0..cfg.ts_full_iters {
            let t0 = Instant::now();
            doc = Document::from_text_with_language(black_box(src), *lang);
            full_samples.push(t0.elapsed());
            black_box(doc.tree());
        }
        let full_ms = median_ms(&mut full_samples);

        // Incremental edits across deterministic lines in the buffer
        let mut rng = DeterministicRng::new(0x5453_2026 ^ (*lang as u64));
        let before_full = doc.parse_stats().full_parses;
        let before_inc = doc.parse_stats().incremental_parses;
        let mut inc_samples = Vec::with_capacity(cfg.ts_edit_steps);
        for step in 0..cfg.ts_edit_steps {
            let target_line = 4 + rng.next_usize(doc.len_lines().saturating_sub(8).max(1));
            doc.set_cursor_line_col(target_line, 0);
            let t0 = Instant::now();
            if step % 2 == 0 {
                doc.insert_str(snippet);
            } else {
                assert!(doc.undo());
            }
            inc_samples.push(t0.elapsed());
        }
        assert_eq!(doc.parse_stats().full_parses, before_full);
        assert!(doc.parse_stats().incremental_parses > before_inc);
        let inc_us = median_us(&mut inc_samples);
        let speedup = (full_ms * 1000.0) / inc_us.max(0.01);

        // 60-line viewport syntax highlighting
        let mut hl_samples = Vec::with_capacity(cfg.ts_highlight_iters);
        for offset in 0..cfg.ts_highlight_iters {
            let max_start = doc.len_lines().saturating_sub(60).max(1);
            let start = (offset * 13) % max_start;
            let end = (start + 60).min(doc.len_lines());
            let t0 = Instant::now();
            let spans = hl.highlight_line_spans(black_box(&doc), start..end);
            hl_samples.push(t0.elapsed());
            black_box(spans.len());
        }
        let hl_us = median_us(&mut hl_samples);

        rows.push((
            format!(
                "Tree-sitter `{}` ({line_count} lines): full vs incremental re-parse",
                lang.display_name()
            ),
            format!("full {full_ms:.2} ms | incr {inc_us:.1} µs ({speedup:.1}x faster)"),
        ));
        rows.push((
            format!(
                "`SyntaxHighlighter::highlight_line_spans` `{}` (60-line viewport)",
                lang.display_name()
            ),
            format!("{hl_us:.1} µs / viewport"),
        ));
    }
}

fn bench_multicursor_batch_undo_redo(cfg: &BenchConfig, rows: &mut Vec<(String, String)>) {
    let src = generate_rust_source(cfg.mc_lines);
    let base_doc = Document::from_text(&src);
    let total_lines = base_doc.len_lines();
    let stride = (total_lines / (cfg.mc_cursors + 1)).max(1);

    let paste_payload: String = (0..cfg.mc_cursors)
        .map(|i| format!("pasted_item_{i}"))
        .collect::<Vec<_>>()
        .join("\n");

    let mut type_samples = Vec::with_capacity(cfg.mc_iters);
    let mut paste_del_samples = Vec::with_capacity(cfg.mc_iters);
    let mut undo_samples = Vec::with_capacity(cfg.mc_iters);
    let mut redo_samples = Vec::with_capacity(cfg.mc_iters);

    for _ in 0..cfg.mc_iters {
        let mut doc = base_doc.clone();
        let selections: Vec<Selection> = (0..cfg.mc_cursors)
            .map(|i| {
                let line = ((i + 1) * stride).min(total_lines - 1);
                let pos = doc.rope().line_to_char(line);
                Selection::caret(pos)
            })
            .collect();
        doc.set_selections_clamped(&selections, 0);
        assert_eq!(doc.selections().len(), cfg.mc_cursors);

        let t_type = Instant::now();
        doc.insert_str("batch_token_");
        type_samples.push(t_type.elapsed());

        let t_paste = Instant::now();
        doc.paste_str(&paste_payload);
        doc.backspace();
        paste_del_samples.push(t_paste.elapsed());

        let t_undo = Instant::now();
        assert!(doc.undo());
        undo_samples.push(t_undo.elapsed());

        let t_redo = Instant::now();
        assert!(doc.redo());
        redo_samples.push(t_redo.elapsed());

        black_box(doc.len_chars());
    }

    let type_us = median_us(&mut type_samples);
    let paste_us = median_us(&mut paste_del_samples);
    let undo_us = median_us(&mut undo_samples);
    let redo_us = median_us(&mut redo_samples);

    rows.push((
        format!(
            "Multi-cursor ({} cursors on {} lines): type / smart-paste+del / undo / redo",
            cfg.mc_cursors, total_lines
        ),
        format!(
            "type {type_us:.1} µs | paste+del {paste_us:.1} µs | undo {undo_us:.1} µs | redo {redo_us:.1} µs"
        ),
    ));
}

fn populate_synthetic_workspace(root: &Path, file_count: usize) -> std::io::Result<()> {
    let extensions = ["rs", "php", "py", "tsx", "toml", "json"];
    let domains = [
        "editor",
        "syntax",
        "lsp",
        "search",
        "terminal",
        "workspace",
        "theme",
        "git",
    ];

    for i in 0..file_count {
        let domain = domains[i % domains.len()];
        let pkg = format!("crate_{:02}", (i * 7) % 16);
        let subdir = format!("mod_{:02}", (i * 3) % 12);
        let ext = extensions[(i * 5) % extensions.len()];
        let dir = root.join(pkg).join("src").join(domain).join(subdir);
        fs::create_dir_all(&dir)?;

        let file_path = dir.join(format!("{domain}_service_{i:04}.{ext}"));
        let mut f = fs::File::create(&file_path)?;

        // Sprinkle a deterministic needle every 25 files (~80 matches across 2,000 files)
        // so project_search scans the entire 2,000-file tree without hitting the 500-match cap.
        let marker_line = if i % 25 == 0 {
            format!(
                "// LUMEN_BENCH_NEEDLE_LITERAL benchmark_marker_{:02}_target\n",
                i % 97
            )
        } else {
            String::new()
        };

        write!(
            f,
            "// Synthetic workspace file {i}\n{marker_line}pub fn handle_{domain}_{i}(input: usize) -> usize {{\n    let step_a = input.wrapping_add({i});\n    let step_b = step_a.wrapping_mul(17);\n    step_b ^ 0x5A5A\n}}\n"
        )?;
    }
    Ok(())
}

fn bench_workspace_and_project_search(
    cfg: &BenchConfig,
    rows: &mut Vec<(String, String)>,
) -> std::io::Result<()> {
    let temp = TempDirGuard::new("bench_ws")?;
    populate_synthetic_workspace(temp.path(), cfg.ws_files)?;

    // Warmup WorkspaceIndex::scan
    let mut index = WorkspaceIndex::scan(temp.path());
    assert_eq!(index.file_count(), cfg.ws_files);

    let mut scan_samples = Vec::with_capacity(cfg.ws_scan_iters);
    for _ in 0..cfg.ws_scan_iters {
        let t0 = Instant::now();
        index = WorkspaceIndex::scan(temp.path());
        scan_samples.push(t0.elapsed());
        black_box(index.file_count());
    }
    let scan_ms = median_ms(&mut scan_samples);

    let queries = [
        "editor_service",
        "crate_07/syntax",
        "terminal_service_00",
        "workspace/mod_03",
        "git_service.tsx",
    ];
    // Warmup fuzzy matcher
    for q in &queries {
        black_box(index.search(q, 50));
    }
    let mut query_samples = Vec::with_capacity(cfg.ws_query_rounds * queries.len());
    for _ in 0..cfg.ws_query_rounds {
        for q in &queries {
            let t0 = Instant::now();
            let hits = index.search(black_box(q), 50);
            query_samples.push(t0.elapsed());
            assert!(!hits.is_empty());
            black_box(hits.len());
        }
    }
    let fuzzy_us = median_us(&mut query_samples);

    rows.push((
        format!(
            "`WorkspaceIndex::scan` + `search` ({} files across nested dirs)",
            cfg.ws_files
        ),
        format!("scan {scan_ms:.2} ms | fuzzy query {fuzzy_us:.1} µs/query"),
    ));

    // Project search: literal & regex full-tree scans across all synthetic files
    let literal_opts = SearchOptions {
        query: "LUMEN_BENCH_NEEDLE_LITERAL".to_string(),
        case_sensitive: true,
        use_regex: false,
        max_total_matches: DEFAULT_MAX_TOTAL_MATCHES,
        max_per_file: DEFAULT_MAX_PER_FILE,
    };
    let regex_opts = SearchOptions {
        query: r"benchmark_marker_[0-9]{2}_target".to_string(),
        case_sensitive: true,
        use_regex: true,
        max_total_matches: DEFAULT_MAX_TOTAL_MATCHES,
        max_per_file: DEFAULT_MAX_PER_FILE,
    };

    let warm_lit = run_project_search(temp.path(), &literal_opts, || false)
        .expect("literal project search should succeed");
    assert!(warm_lit.total_matches > 0 && !warm_lit.truncated);

    let mut lit_samples = Vec::with_capacity(cfg.search_iters);
    for _ in 0..cfg.search_iters {
        let t0 = Instant::now();
        let rep = run_project_search(temp.path(), &literal_opts, || false)
            .expect("literal project search");
        lit_samples.push(t0.elapsed());
        black_box(rep.total_matches);
    }
    let lit_ms = median_ms(&mut lit_samples);

    let warm_re = run_project_search(temp.path(), &regex_opts, || false)
        .expect("regex project search should succeed");
    assert_eq!(warm_re.total_matches, warm_lit.total_matches);

    let mut re_samples = Vec::with_capacity(cfg.search_iters);
    for _ in 0..cfg.search_iters {
        let t0 = Instant::now();
        let rep =
            run_project_search(temp.path(), &regex_opts, || false).expect("regex project search");
        re_samples.push(t0.elapsed());
        black_box(rep.total_matches);
    }
    let re_ms = median_ms(&mut re_samples);

    rows.push((
        format!(
            "`project_search` (`run_project_search`) across {} files ({} matches)",
            cfg.ws_files, warm_lit.total_matches
        ),
        format!("literal {lit_ms:.2} ms | regex {re_ms:.2} ms"),
    ));

    Ok(())
}

fn bench_git_line_diff(cfg: &BenchConfig, rows: &mut Vec<(String, String)>) {
    let mut head = String::with_capacity(cfg.diff_lines * 42);
    let mut working = String::with_capacity(cfg.diff_lines * 44);

    for line in 0..cfg.diff_lines {
        let orig = format!("    let metric_line_{line:05} = compute_value({line});\n");
        match line % 60 {
            10 | 11 => {
                // Deleted in working copy
                head.push_str(&orig);
            }
            25 => {
                // Modified single line
                head.push_str(&orig);
                working.push_str(&format!(
                    "    let metric_line_{line:05} = compute_value_fast({line}) + 1;\n"
                ));
            }
            40 => {
                // Pure addition before existing line
                head.push_str(&orig);
                working.push_str(&format!("    // inserted benchmark annotation at {line}\n"));
                working.push_str(&format!("    let extra_{line:05} = true;\n"));
                working.push_str(&orig);
            }
            _ => {
                head.push_str(&orig);
                working.push_str(&orig);
            }
        }
    }

    let warm = compute_line_diff(black_box(&head), black_box(&working));
    assert!(warm.added_count > 0 && warm.modified_count > 0 && warm.deleted_count > 0);

    let mut samples = Vec::with_capacity(cfg.diff_iters);
    for _ in 0..cfg.diff_iters {
        let t0 = Instant::now();
        let markers = compute_line_diff(black_box(&head), black_box(&working));
        samples.push(t0.elapsed());
        black_box(markers.lines.len());
    }
    let diff_ms = median_ms(&mut samples);

    rows.push((
        format!(
            "`compute_line_diff` ({} lines: +{} / ~{} / -{})",
            cfg.diff_lines, warm.added_count, warm.modified_count, warm.deleted_count
        ),
        format!("{diff_ms:.2} ms"),
    ));
}

fn main() -> ExitCode {
    let mut cfg = BenchConfig::full();
    for arg in env::args().skip(1) {
        match arg.as_str() {
            "--smoke" => {
                cfg = BenchConfig::smoke();
            }
            "-h" | "--help" => {
                println!(
                    "Usage: cargo run --release -p lumen-core --example bench_core [-- --smoke]"
                );
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("bench_core: unknown argument '{other}' (supported: --smoke, --help)");
                return ExitCode::FAILURE;
            }
        }
    }

    let suite_start = Instant::now();
    let mut rows: Vec<(String, String)> = Vec::new();

    bench_rope_load_and_edits(&cfg, &mut rows);
    bench_treesitter_and_highlighting(&cfg, &mut rows);
    bench_multicursor_batch_undo_redo(&cfg, &mut rows);
    if let Err(err) = bench_workspace_and_project_search(&cfg, &mut rows) {
        eprintln!("bench_core: workspace fixture error: {err}");
        return ExitCode::FAILURE;
    }
    bench_git_line_diff(&cfg, &mut rows);

    let mode_label = if cfg.smoke { "smoke" } else { "release" };
    println!(
        "### Lumen Core Micro-Benchmarks ({mode_label}, completed in {:.2}s)\n",
        suite_start.elapsed().as_secs_f64()
    );
    println!("| Benchmark | Metric / Result |");
    println!("| --- | --- |");
    for (name, metric) in &rows {
        println!("| {name} | {metric} |");
    }

    ExitCode::SUCCESS
}
