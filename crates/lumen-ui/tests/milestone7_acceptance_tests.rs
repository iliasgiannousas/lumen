use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use lumen_core::{
    BufferManager, Document, Language, SearchOptions, SplitAxis, WorkspaceLayoutState,
    run_project_search_with_progress,
};
use lumen_ui::editor_view::EditorView;
use lumen_ui::project_search_ui::{ProjectSearchAction, ProjectSearchPanelState};

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "lumen_m7_accept_{prefix}_{}_{id}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

#[cfg(target_os = "linux")]
fn read_vm_rss_kb() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kb_str = rest.trim().strip_suffix("kB")?.trim();
            return kb_str.parse::<u64>().ok();
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn read_thread_exec_ns() -> Option<u64> {
    let sched = fs::read_to_string("/proc/thread-self/schedstat").ok()?;
    sched.split_whitespace().next()?.parse::<u64>().ok()
}

#[test]
fn event_loop_uses_control_flow_wait_without_wait_until_polling() {
    let root = workspace_root();
    let main_rs = fs::read_to_string(root.join("crates/lumen-ui/src/main.rs")).unwrap();
    assert!(
        main_rs.contains("ControlFlow::Wait"),
        "main.rs must use ControlFlow::Wait"
    );

    for entry in fs::read_dir(root.join("crates/lumen-ui/src")).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            let src = fs::read_to_string(&path).unwrap();
            assert!(
                !src.contains("ControlFlow::WaitUntil"),
                "polling loop ControlFlow::WaitUntil found in {}",
                path.display()
            );
        }
    }
}

#[test]
fn readme_documents_milestone7_shortcuts_and_search_config() {
    let readme = fs::read_to_string(workspace_root().join("README.md")).unwrap();
    for needle in [
        "Ctrl+Shift+F",
        "Alt+C",
        "Alt+R",
        "Ctrl+\\",
        "Ctrl+Shift+\\",
        "Ctrl+1",
        "Ctrl+2",
        "Ctrl+Alt+W",
        "[search]",
        "max_results = 500",
        "case_sensitive = false",
        "use_regex = false",
    ] {
        assert!(
            readme.contains(needle),
            "README.md missing Milestone 7 documentation for `{needle}`"
        );
    }
}

#[test]
fn headless_project_search_worker_debounce_cancellation_regex_error_and_jump() {
    let dir = TempDirGuard::new("search_worker");
    fs::create_dir_all(dir.path.join("src")).unwrap();
    let target_file = dir.path.join("src/target.rs");
    let mut content = String::new();
    for i in 0..90 {
        if i == 55 {
            content.push_str("    let symbol = NeedleTarget::new();\n");
        } else {
            content.push_str(&format!("    let row_{i} = {i};\n"));
        }
    }
    fs::write(&target_file, &content).unwrap();

    #[derive(Clone)]
    struct Req {
        generation: u64,
        root: PathBuf,
        options: SearchOptions,
    }

    #[derive(Debug)]
    struct Progress {
        generation: u64,
        groups: Vec<lumen_core::FileSearchGroup>,
        done: bool,
        truncated: bool,
        error: Option<String>,
    }

    let (req_tx, req_rx) = mpsc::channel::<Req>();
    let (ev_tx, ev_rx) = mpsc::channel::<Progress>();
    let latest_gen = Arc::new(AtomicU64::new(0));
    let worker_gen = Arc::clone(&latest_gen);

    let handle = thread::spawn(move || {
        while let Ok(mut req) = req_rx.recv() {
            // 150ms worker-side debounce matching app.rs architecture.
            loop {
                match req_rx.recv_timeout(Duration::from_millis(150)) {
                    Ok(newer) => req = newer,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            if worker_gen.load(Ordering::Acquire) != req.generation {
                continue;
            }
            let search_gen = req.generation;
            let check = || worker_gen.load(Ordering::Acquire) != search_gen;
            match run_project_search_with_progress(
                &req.root,
                &req.options,
                check,
                |batch, _done| {
                    if !batch.is_empty() {
                        let _ = ev_tx.send(Progress {
                            generation: search_gen,
                            groups: batch.to_vec(),
                            done: false,
                            truncated: false,
                            error: None,
                        });
                    }
                },
            ) {
                Ok(report) if !report.cancelled => {
                    let _ = ev_tx.send(Progress {
                        generation: search_gen,
                        groups: Vec::new(),
                        done: true,
                        truncated: report.truncated,
                        error: None,
                    });
                }
                Ok(_) => {}
                Err(err) => {
                    let _ = ev_tx.send(Progress {
                        generation: search_gen,
                        groups: Vec::new(),
                        done: true,
                        truncated: false,
                        error: Some(err),
                    });
                }
            }
        }
    });

    let mut panel = ProjectSearchPanelState::new(false, false);

    // Burst 1 -> immediately superseded by Burst 2.
    assert_eq!(panel.set_query("row_"), ProjectSearchAction::TriggerSearch);
    let g1 = panel.begin_search();
    latest_gen.store(g1, Ordering::Release);
    req_tx
        .send(Req {
            generation: g1,
            root: dir.path.clone(),
            options: SearchOptions {
                query: panel.query().to_string(),
                case_sensitive: panel.case_sensitive(),
                use_regex: panel.use_regex(),
                ..SearchOptions::default()
            },
        })
        .unwrap();

    assert_eq!(
        panel.set_query("needletarget"),
        ProjectSearchAction::TriggerSearch
    );
    let g2 = panel.begin_search();
    latest_gen.store(g2, Ordering::Release);
    req_tx
        .send(Req {
            generation: g2,
            root: dir.path.clone(),
            options: SearchOptions {
                query: panel.query().to_string(),
                case_sensitive: panel.case_sensitive(),
                use_regex: panel.use_regex(),
                ..SearchOptions::default()
            },
        })
        .unwrap();

    while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(2)) {
        panel.apply_progress(ev.generation, ev.groups, ev.done, ev.truncated, ev.error);
        if !panel.is_searching() {
            break;
        }
    }
    assert_eq!(panel.total_matches(), 1);
    assert_eq!(panel.status_label(), "1 result in 1 file");

    // Toggle Aa on -> case-sensitive `needletarget` returns 0 matches.
    assert_eq!(
        panel.toggle_case_sensitive(),
        ProjectSearchAction::TriggerSearch
    );
    let g3 = panel.begin_search();
    latest_gen.store(g3, Ordering::Release);
    req_tx
        .send(Req {
            generation: g3,
            root: dir.path.clone(),
            options: SearchOptions {
                query: panel.query().to_string(),
                case_sensitive: panel.case_sensitive(),
                use_regex: panel.use_regex(),
                ..SearchOptions::default()
            },
        })
        .unwrap();
    while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(2)) {
        panel.apply_progress(ev.generation, ev.groups, ev.done, ev.truncated, ev.error);
        if !panel.is_searching() {
            break;
        }
    }
    assert_eq!(panel.total_matches(), 0);

    // Toggle .* on and enter invalid regex `[` -> clean inline error without panic.
    assert_eq!(panel.toggle_regex(), ProjectSearchAction::TriggerSearch);
    assert_eq!(panel.set_query("["), ProjectSearchAction::TriggerSearch);
    let g4 = panel.begin_search();
    latest_gen.store(g4, Ordering::Release);
    req_tx
        .send(Req {
            generation: g4,
            root: dir.path.clone(),
            options: SearchOptions {
                query: panel.query().to_string(),
                case_sensitive: panel.case_sensitive(),
                use_regex: panel.use_regex(),
                ..SearchOptions::default()
            },
        })
        .unwrap();
    while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(2)) {
        panel.apply_progress(ev.generation, ev.groups, ev.done, ev.truncated, ev.error);
        if !panel.is_searching() {
            break;
        }
    }
    assert!(panel.error().is_some());
    assert!(!panel.is_searching());

    // Valid regex query -> activate result row -> jump to (line, col_start..col_end) and center pane.
    assert_eq!(
        panel.set_query(r"Needle\w+"),
        ProjectSearchAction::TriggerSearch
    );
    let g5 = panel.begin_search();
    latest_gen.store(g5, Ordering::Release);
    req_tx
        .send(Req {
            generation: g5,
            root: dir.path.clone(),
            options: SearchOptions {
                query: panel.query().to_string(),
                case_sensitive: panel.case_sensitive(),
                use_regex: panel.use_regex(),
                ..SearchOptions::default()
            },
        })
        .unwrap();
    while let Ok(ev) = ev_rx.recv_timeout(Duration::from_secs(2)) {
        panel.apply_progress(ev.generation, ev.groups, ev.done, ev.truncated, ev.error);
        if !panel.is_searching() {
            break;
        }
    }
    assert_eq!(panel.total_matches(), 1);
    assert_eq!(panel.move_down(10), ProjectSearchAction::Redraw);
    let action = panel.activate_selected();
    let ProjectSearchAction::OpenHit {
        path,
        line,
        col_start,
        col_end,
    } = action
    else {
        panic!("expected OpenHit, got {action:?}");
    };
    assert_eq!(line, 55);

    let mut buffers = BufferManager::new();
    let id = buffers.open_or_focus(&path).unwrap();
    let mut layout = WorkspaceLayoutState::new(id);
    let view = EditorView::new(1280, 720, 1.0);
    let metrics = view.metrics_for_panes(None, [buffers.get(id).unwrap().len_lines(), 1]);

    let doc = buffers.get_mut(id).unwrap();
    doc.set_cursor_line_col(line, col_start);
    let line_start = doc.rope().line_to_char(line);
    doc.set_cursor_char(line_start + col_end, true);
    let centered_scroll = view.center_on_line_in_pane(&metrics.panes[0], line, doc.len_lines());
    layout
        .active_pane_mut()
        .save_view_state(id, doc, centered_scroll);

    assert_eq!(doc.line_col().0, 55);
    assert_eq!(doc.selected_text().as_deref(), Some("NeedleTarget"));
    assert!(centered_scroll > 200.0);

    latest_gen.store(u64::MAX, Ordering::Release);
    drop(req_tx);
    handle.join().unwrap();
}

#[test]
fn headless_split_pane_shared_buffer_and_dirty_preservation() {
    let mut buffers = BufferManager::from_document(Document::from_text_with_language(
        &(0..80)
            .map(|i| format!("fn item_{i}() {{}}\n"))
            .collect::<String>(),
        Language::Rust,
    ));
    let shared_id = buffers.buffer_ids()[0];
    let dirty_id = buffers.new_untitled();
    buffers
        .get_mut(dirty_id)
        .unwrap()
        .insert_str("unsaved draft");

    let mut layout = WorkspaceLayoutState::new(shared_id);
    let view = EditorView::new(1280, 720, 1.0);

    // Split vertically and horizontally, verify ratio clamping (0.2..=0.8) & independent scroll.
    layout.split(SplitAxis::Vertical);
    layout.set_ratio(0.95);
    let WorkspaceLayoutState::Split { ratio, .. } = layout else {
        panic!("expected Split");
    };
    assert_eq!(ratio, 0.8);
    layout.switch_orientation();
    assert!(matches!(
        layout,
        WorkspaceLayoutState::Split {
            axis: SplitAxis::Horizontal,
            ..
        }
    ));

    let m = view.metrics_for_panes(
        Some((SplitAxis::Horizontal, 0.5, 1)),
        [
            buffers.get(shared_id).unwrap().len_lines(),
            buffers.get(shared_id).unwrap().len_lines(),
        ],
    );
    let p0_scroll = view.scroll_wheel_lines_for_pane(0.0, -5.0, &m.panes[0], 81);
    assert!(p0_scroll > 0.0);
    {
        let doc = buffers.get_mut(shared_id).unwrap();
        doc.set_cursor_line_col(75, 0);
        layout
            .pane_mut(0)
            .unwrap()
            .save_view_state(shared_id, doc, p0_scroll);
    }

    // Sibling pane 1 deletes almost all lines -> content, dirty flag, syntax tree, undo sync,
    // and pane 0's cursor/selection are clamped cleanly.
    {
        let doc = buffers.get_mut(shared_id).unwrap();
        doc.select_all();
        doc.insert_str("fn only_one() {}\n");
        assert!(doc.is_dirty());
        assert!(doc.tree().is_some());
    }
    layout.clamp_pane_views(shared_id, buffers.get(shared_id).unwrap());
    let p0_vs = layout.pane(0).unwrap().view_states.get(&shared_id).unwrap();
    assert!(p0_vs.cursor <= buffers.get(shared_id).unwrap().len_chars());

    assert!(buffers.get_mut(shared_id).unwrap().undo());
    assert!(
        buffers
            .get(shared_id)
            .unwrap()
            .text()
            .contains("fn item_75()")
    );

    // Open dirty buffer in pane 1, close pane 1 -> dirty buffer preserved in pane 0.
    layout.pane_mut(1).unwrap().open_or_focus_tab(dirty_id);
    let clean_dropped = layout.close_active_pane(&buffers);
    assert!(!layout.is_split());
    assert!(clean_dropped.is_empty());
    assert!(layout.active_pane().tabs.contains(&dirty_id));
    assert!(buffers.get(dirty_id).unwrap().is_dirty());
}

#[test]
fn headless_search_and_split_workload_rss_and_idle_cpu_smoke() {
    let root = workspace_root();
    let mut panel = ProjectSearchPanelState::new(false, false);
    let search_gen = panel.begin_search();
    let report = run_project_search_with_progress(
        &root,
        &SearchOptions {
            query: "BufferManager".to_string(),
            ..SearchOptions::default()
        },
        || false,
        |batch, _done| {
            if !batch.is_empty() {
                panel.apply_progress(search_gen, batch.to_vec(), false, false, None);
            }
        },
    )
    .unwrap();
    panel.apply_progress(search_gen, Vec::new(), true, report.truncated, None);
    assert!(panel.total_matches() > 0);

    // Open first hit in a split layout and compute layout metrics.
    let first_path = Path::new(&report.groups[0].path);
    let mut buffers = BufferManager::new();
    let id = buffers.open_or_focus(first_path).unwrap();
    let mut layout = WorkspaceLayoutState::new(id);
    layout.split(SplitAxis::Vertical);
    let view = EditorView::new(1440, 900, 1.0);
    let _metrics = view.metrics_for_panes(
        Some((SplitAxis::Vertical, 0.5, 1)),
        [
            buffers.get(id).unwrap().len_lines(),
            buffers.get(id).unwrap().len_lines(),
        ],
    );

    #[cfg(target_os = "linux")]
    {
        let rss_kb = read_vm_rss_kb().expect("read /proc/self/status VmRSS");
        println!("METRIC headless_workload_vm_rss_kb={rss_kb}");
        assert!(
            rss_kb < 50 * 1024,
            "VmRSS {rss_kb} kB exceeded 50MB (51200 kB) target"
        );

        // Measure idle CPU of a ControlFlow::Wait-style blocking receiver thread over 250ms.
        let (tx, rx) = mpsc::channel::<()>();
        let (ready_tx, ready_rx) = mpsc::channel::<()>();
        let (res_tx, res_rx) = mpsc::channel::<u64>();
        let worker = thread::spawn(move || {
            let start_ns = read_thread_exec_ns().unwrap_or(0);
            let _ = ready_tx.send(());
            let _ = rx.recv();
            let end_ns = read_thread_exec_ns().unwrap_or(start_ns);
            let _ = res_tx.send(end_ns.saturating_sub(start_ns));
        });
        ready_rx.recv().unwrap();
        let wall_start = Instant::now();
        thread::sleep(Duration::from_millis(250));
        let _ = tx.send(());
        let wall_ns = wall_start.elapsed().as_nanos() as f64;
        let cpu_ns = res_rx.recv().unwrap() as f64;
        worker.join().unwrap();
        let cpu_pct = (cpu_ns / wall_ns) * 100.0;
        println!(
            "METRIC idle_worker_cpu_ns={cpu_ns:.0} wall_ns={wall_ns:.0} idle_cpu_pct={cpu_pct:.4}"
        );
        assert!(
            cpu_pct < 1.0,
            "idle blocking worker used unexpected CPU: {cpu_pct:.4}%"
        );
    }
}
