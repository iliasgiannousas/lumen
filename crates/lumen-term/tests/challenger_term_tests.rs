use std::fs;
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(unix)]
use std::sync::{Arc, Mutex, mpsc};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::{Duration, Instant};

use lumen_term::{ANSI_16_PALETTE, TermSnapshot, TerminalScreen, TerminalSession};
#[cfg(unix)]
use lumen_term::{TermInputMode, TermKey, TermModifiers, encode_key};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "lumen_term_ch_{prefix}_{}_{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn snapshot_text(snap: &TermSnapshot) -> String {
    let mut out = String::new();
    for row in &snap.lines {
        let mut col = 0u16;
        for run in &row.text_runs {
            while col < run.col_start {
                out.push(' ');
                col += 1;
            }
            out.push_str(&run.text);
            col = run.col_start.saturating_add(run.col_len);
        }
        out.push('\n');
    }
    out
}

#[cfg(unix)]
fn wait_for_snapshot_contains(
    session: &TerminalSession,
    needle: &str,
    timeout: Duration,
) -> TermSnapshot {
    let deadline = Instant::now() + timeout;
    loop {
        let snap = session.snapshot_visible_rows();
        let text = snapshot_text(&snap);
        if text.contains(needle) {
            return snap;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {needle:?} in terminal snapshot:\n{text}"
        );
        thread::sleep(Duration::from_millis(15));
    }
}

fn assert_snapshot_invariants(snap: &TermSnapshot) {
    assert_eq!(snap.lines.len(), snap.rows as usize);
    for (idx, row) in snap.lines.iter().enumerate() {
        assert_eq!(row.row as usize, idx);
        let mut prev_end = 0u16;
        for run in &row.text_runs {
            assert!(
                run.col_start >= prev_end,
                "overlapping text runs in row {idx}: prev_end={prev_end}, col_start={}",
                run.col_start
            );
            let end = run.col_start + run.col_len;
            assert!(
                end <= snap.cols,
                "text run overflows cols in row {idx}: end={end}, cols={}",
                snap.cols
            );
            prev_end = end;
        }
        let mut prev_bg_end = 0u16;
        for bg in &row.bg_runs {
            assert_eq!(bg.row as usize, idx);
            assert!(bg.col_start < bg.col_end);
            assert!(bg.col_start >= prev_bg_end);
            assert!(bg.col_end <= snap.cols);
            prev_bg_end = bg.col_end;
        }
    }
}

#[test]
fn screen_boundary_wide_chars_zero_resize_and_high_throughput() {
    // 1. Wide character at right column boundary (cols = 5: cols 0..4 filled, wide char at col 4)
    let mut screen = TerminalScreen::new(3, 5, 10);
    screen.process_bytes("abcd\x1b[42m中\x1b[0mx".as_bytes());
    let snap = screen.snapshot_visible_rows();
    assert_snapshot_invariants(&snap);
    let combined = snapshot_text(&snap);
    assert!(combined.contains("abcd"));
    assert!(combined.contains("中"));
    assert!(combined.contains("x"));
    // Verify the green bg run on "中" did not overflow cols
    for row in &snap.lines {
        for bg in &row.bg_runs {
            assert_eq!(bg.bg, ANSI_16_PALETTE[2]);
            assert!(bg.col_end <= 5);
        }
    }

    // 2. Degenerate 1-column screen receiving a double-width character
    let mut narrow = TerminalScreen::new(2, 1, 5);
    narrow.process_bytes("中a".as_bytes());
    let narrow_snap = narrow.snapshot_visible_rows();
    assert_snapshot_invariants(&narrow_snap);

    // 3. Zero-sized constructors and resizes clamp safely to >= 1 and detect no-ops
    let mut zero = TerminalScreen::new(0, 0, 0);
    assert_eq!(zero.snapshot_visible_rows().rows, 1);
    assert_eq!(zero.snapshot_visible_rows().cols, 1);
    assert!(!zero.resize(0, 0));
    assert!(!zero.resize(0, 1));
    assert!(!zero.resize(1, 0));
    assert!(zero.resize(0, 6)); // becomes (1, 6)
    assert!(!zero.resize(1, 6));
    assert!(zero.resize(4, 0)); // becomes (4, 1)
    assert!(!zero.resize(4, 1));

    // 4. Rapid high-throughput output with ANSI SGR + extreme scrollback clamping
    let mut flood = TerminalScreen::new(24, 80, 120);
    let mut payload = Vec::with_capacity(200_000);
    for i in 0..3000 {
        payload.extend_from_slice(
            format!("\x1b[33mline-{i:04}\x1b[0m \x1b[44mbg\x1b[0m payload\r\n").as_bytes(),
        );
    }
    flood.process_bytes(&payload);
    flood.scroll_by(isize::MAX);
    let top_snap = flood.snapshot_visible_rows();
    assert_snapshot_invariants(&top_snap);
    assert!(top_snap.scrollback_offset <= 120);
    assert!(!top_snap.cursor.visible);

    flood.scroll_by(isize::MIN);
    let bottom_snap = flood.snapshot_visible_rows();
    assert_snapshot_invariants(&bottom_snap);
    assert_eq!(bottom_snap.scrollback_offset, 0);
    assert!(bottom_snap.cursor.visible);
    assert!(snapshot_text(&bottom_snap).contains("line-2999"));
}

#[cfg(unix)]
#[test]
fn live_pty_output_sigint_interrupts_sleep_resize_and_natural_exit() {
    let dir = TempDirGuard::new("pty_sigint");
    let dirty_count = Arc::new(AtomicUsize::new(0));
    let dirty_cb = Arc::clone(&dirty_count);
    let (exit_tx, exit_rx) = mpsc::channel::<Option<u32>>();
    let exit_tx_arc = Arc::new(Mutex::new(Some(exit_tx)));

    let mut session = TerminalSession::spawn(
        "/bin/sh",
        &dir.0,
        24,
        80,
        200,
        move || {
            dirty_cb.fetch_add(1, Ordering::Relaxed);
        },
        move |code| {
            if let Some(tx) = exit_tx_arc.lock().unwrap().take() {
                let _ = tx.send(code);
            }
        },
    )
    .expect("spawn /bin/sh PTY");

    // Verify basic output & on_dirty notification
    session
        .write_bytes(b"echo __LUMEN_BOOT_OK__\n")
        .expect("write boot echo");
    let boot_snap =
        wait_for_snapshot_contains(&session, "__LUMEN_BOOT_OK__", Duration::from_secs(5));
    assert_snapshot_invariants(&boot_snap);
    assert!(dirty_count.load(Ordering::Relaxed) > 0);
    assert_eq!(session.exit_code(), None);

    // Verify resize propagates to PTY (stty size) and deduplicates identical sizes
    assert!(!session.resize(24, 80).expect("resize same"));
    assert!(session.resize(14, 52).expect("resize changed"));
    assert!(!session.resize(14, 52).expect("resize changed repeat"));
    session
        .write_bytes(b"stty size\n")
        .expect("write stty size");
    let resized_snap = wait_for_snapshot_contains(&session, "14 52", Duration::from_secs(5));
    assert_eq!(resized_snap.rows, 14);
    assert_eq!(resized_snap.cols, 52);

    // Start sleep 30 and interrupt it with Ctrl+C (0x03)
    session.write_bytes(b"sleep 30\n").expect("write sleep 30");
    thread::sleep(Duration::from_millis(150));

    let ctrl_c = encode_key(
        TermKey::Char('c'),
        TermModifiers {
            ctrl: true,
            ..Default::default()
        },
        TermInputMode::default(),
    )
    .expect("encode Ctrl+C");
    assert_eq!(ctrl_c, vec![0x03]);
    session.write_bytes(&ctrl_c).expect("write Ctrl+C");

    // Verify shell is immediately responsive after SIGINT (far faster than 30s)
    let t0 = Instant::now();
    session
        .write_bytes(b"echo __INTERRUPTED_OK__\n")
        .expect("write post-sigint marker");
    wait_for_snapshot_contains(&session, "__INTERRUPTED_OK__", Duration::from_secs(5));
    assert!(
        t0.elapsed() < Duration::from_secs(5),
        "sleep 30 was not interrupted promptly by Ctrl+C"
    );

    // Natural exit propagates exit code 42 cleanly
    session.write_bytes(b"exit 42\n").expect("write exit 42");
    let exited = exit_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("on_exit callback should fire");
    assert_eq!(exited, Some(42));
    assert_eq!(session.exit_code(), Some(Some(42)));

    session.kill();
    assert!(session.write_bytes(b"echo dead\n").is_err());
}

#[cfg(unix)]
#[test]
fn live_pty_kill_and_drop_reap_active_sleep_without_hanging_or_orphans() {
    let dir = TempDirGuard::new("pty_reap");

    let mut session = TerminalSession::spawn("/bin/sh", &dir.0, 24, 80, 100, || {}, |_| {})
        .expect("spawn /bin/sh");

    session
        .write_bytes(b"echo SHELL_PID=$$; exec sleep 30\n")
        .expect("write pid and exec sleep");
    let snap = wait_for_snapshot_contains(&session, "SHELL_PID=", Duration::from_secs(5));
    let text = snapshot_text(&snap);
    let pid: u32 = text
        .lines()
        .find_map(|line| {
            let (_, rest) = line.split_once("SHELL_PID=")?;
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if digits.is_empty() {
                None
            } else {
                digits.parse::<u32>().ok()
            }
        })
        .expect("parse shell PID from snapshot");

    // Allow shell to exec sleep 30
    thread::sleep(Duration::from_millis(120));

    let t0 = Instant::now();
    session.kill();
    let kill_elapsed = t0.elapsed();
    assert!(
        kill_elapsed < Duration::from_secs(2),
        "kill() hung on running sleep process: {kill_elapsed:?}"
    );

    // Give kernel a brief moment to clean up /proc/<pid> after wait()
    let reaped_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let proc_exists = PathBuf::from(format!("/proc/{pid}")).exists();
        if !proc_exists {
            break;
        }
        assert!(
            Instant::now() < reaped_deadline,
            "child PID {pid} remained alive/zombie after TerminalSession::kill()"
        );
        thread::sleep(Duration::from_millis(15));
    }

    // Also test Drop directly without explicit kill()
    let session2 = TerminalSession::spawn("/bin/sh", &dir.0, 24, 80, 100, || {}, |_| {})
        .expect("spawn second /bin/sh");
    session2
        .write_bytes(b"echo DROP_PID=$$; sleep 30\n")
        .expect("write drop pid");
    let snap2 = wait_for_snapshot_contains(&session2, "DROP_PID=", Duration::from_secs(5));
    let pid2: u32 = snapshot_text(&snap2)
        .lines()
        .find_map(|line| {
            let (_, rest) = line.split_once("DROP_PID=")?;
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u32>().ok()
        })
        .expect("parse second PID");

    thread::sleep(Duration::from_millis(120));
    let drop_t0 = Instant::now();
    drop(session2);
    assert!(drop_t0.elapsed() < Duration::from_secs(2));

    let reaped2_deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if !PathBuf::from(format!("/proc/{pid2}")).exists() {
            break;
        }
        assert!(
            Instant::now() < reaped2_deadline,
            "child PID {pid2} remained after Drop"
        );
        thread::sleep(Duration::from_millis(15));
    }
}

#[test]
fn live_pty_high_throughput_and_missing_shell_error() {
    let dir = TempDirGuard::new("pty_flood");

    // Non-existent shell fails cleanly without hanging
    let err = TerminalSession::spawn(
        "/nonexistent_lumen_shell_binary_12345",
        &dir.0,
        24,
        80,
        100,
        || {},
        |_| {},
    );
    assert!(err.is_err());

    #[cfg(unix)]
    {
        // Coalescing wakeup flag simulation under high-throughput PTY output
        let wakeup_pending = Arc::new(AtomicBool::new(false));
        let wakeup_flag = Arc::clone(&wakeup_pending);
        let wakeups = Arc::new(AtomicUsize::new(0));
        let wakeups_cb = Arc::clone(&wakeups);

        let session = TerminalSession::spawn(
            "/bin/sh",
            &dir.0,
            24,
            80,
            500,
            move || {
                if wakeup_flag
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    wakeups_cb.fetch_add(1, Ordering::Relaxed);
                }
            },
            |_| {},
        )
        .expect("spawn /bin/sh");

        session
            .write_bytes(
                b"i=1; while [ $i -le 1500 ]; do echo \"ROW_$i\"; i=$((i+1)); done; echo FLOOD_DONE\n",
            )
            .expect("write flood loop");

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if wakeup_pending.swap(false, Ordering::AcqRel) {
                let snap = session.snapshot_visible_rows();
                assert_snapshot_invariants(&snap);
                if snapshot_text(&snap).contains("FLOOD_DONE") {
                    break;
                }
            }
            assert!(
                Instant::now() < deadline,
                "high-throughput PTY flood timed out"
            );
            thread::sleep(Duration::from_millis(10));
        }

        assert!(wakeups.load(Ordering::Relaxed) >= 1);
    }
}
