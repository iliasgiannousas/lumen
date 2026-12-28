use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use crate::normalize_path;

pub const DEFAULT_WATCH_INTERVAL: Duration = Duration::from_millis(500);
const SELF_WRITE_TTL: Duration = Duration::from_secs(30);
const MAX_TREE_SCAN_ENTRIES: usize = 20_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileWatchEvent {
    ModifiedOnDisk(PathBuf),
    DeletedOnDisk(PathBuf),
    WorkspaceTreeChanged(PathBuf),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStatSnapshot {
    pub modified: SystemTime,
    pub len: u64,
}

impl FileStatSnapshot {
    pub fn read(path: &Path) -> io::Result<Self> {
        let meta = fs::metadata(path)?;
        let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        Ok(Self {
            modified,
            len: meta.len(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SelfWriteEntry {
    stat: Option<FileStatSnapshot>,
    pending: bool,
    recorded_at: Instant,
}

#[derive(Debug, Clone)]
struct WatchedFileEntry {
    path: PathBuf,
    last_stat: Option<FileStatSnapshot>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct WorkspaceTreeSignature {
    entry_count: usize,
    tree_hash: u64,
}

#[derive(Debug)]
struct WatcherInner {
    enabled: bool,
    watched_files: HashMap<PathBuf, WatchedFileEntry>,
    workspace_roots: HashMap<PathBuf, WorkspaceTreeSignature>,
    self_writes: HashMap<PathBuf, SelfWriteEntry>,
}

impl WatcherInner {
    fn new() -> Self {
        Self {
            enabled: true,
            watched_files: HashMap::new(),
            workspace_roots: HashMap::new(),
            self_writes: HashMap::new(),
        }
    }

    fn prune_expired_self_writes(&mut self, now: Instant) {
        self.self_writes
            .retain(|_, entry| now.duration_since(entry.recorded_at) <= SELF_WRITE_TTL);
    }

    fn poll_once(&mut self, stop_flag: Option<&AtomicBool>) -> Vec<FileWatchEvent> {
        if !self.enabled {
            return Vec::new();
        }
        let stopped = || stop_flag.is_some_and(|flag| flag.load(Ordering::Acquire));
        let now = Instant::now();
        self.prune_expired_self_writes(now);

        let mut events = Vec::new();

        for (norm_path, entry) in &mut self.watched_files {
            if stopped() {
                return events;
            }
            match FileStatSnapshot::read(&entry.path) {
                Ok(curr_stat) => {
                    let changed = match entry.last_stat {
                        Some(prev) => prev != curr_stat,
                        None => true,
                    };
                    if changed {
                        let suppressed = self
                            .self_writes
                            .get(norm_path)
                            .is_some_and(|sw| sw.pending || sw.stat == Some(curr_stat));
                        if suppressed {
                            if self
                                .self_writes
                                .get(norm_path)
                                .is_some_and(|sw| !sw.pending)
                            {
                                self.self_writes.remove(norm_path);
                            }
                        } else {
                            events.push(FileWatchEvent::ModifiedOnDisk(entry.path.clone()));
                        }
                        entry.last_stat = Some(curr_stat);
                    }
                }
                Err(err) if err.kind() == io::ErrorKind::NotFound => {
                    if entry.last_stat.is_some() {
                        let suppressed = self
                            .self_writes
                            .get(norm_path)
                            .is_some_and(|sw| sw.pending || sw.stat.is_none());
                        if suppressed {
                            if self
                                .self_writes
                                .get(norm_path)
                                .is_some_and(|sw| !sw.pending)
                            {
                                self.self_writes.remove(norm_path);
                            }
                        } else {
                            events.push(FileWatchEvent::DeletedOnDisk(entry.path.clone()));
                        }
                        entry.last_stat = None;
                    }
                }
                Err(_) => {}
            }
        }

        for (root, prev_sig) in &mut self.workspace_roots {
            if stopped() {
                return events;
            }
            let Some(curr_sig) = scan_workspace_tree_signature(root, stop_flag) else {
                return events;
            };
            if curr_sig != *prev_sig {
                *prev_sig = curr_sig;
                events.push(FileWatchEvent::WorkspaceTreeChanged(root.clone()));
            }
        }

        events
    }
}

pub struct FileWatcher {
    inner: Arc<Mutex<WatcherInner>>,
    stop_flag: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for FileWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileWatcher")
            .field("running", &self.thread.is_some())
            .finish()
    }
}

impl FileWatcher {
    pub fn start(poll_interval: Duration) -> (Self, mpsc::Receiver<FileWatchEvent>) {
        let (tx, rx) = mpsc::channel();
        let watcher = Self::start_with_callback(poll_interval, move |ev| {
            let _ = tx.send(ev);
        });
        (watcher, rx)
    }

    pub fn start_with_callback<F>(poll_interval: Duration, mut callback: F) -> Self
    where
        F: FnMut(FileWatchEvent) + Send + 'static,
    {
        let inner = Arc::new(Mutex::new(WatcherInner::new()));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(false), Condvar::new()));

        let interval = if poll_interval.is_zero() {
            Duration::from_millis(50)
        } else {
            poll_interval
        };

        let inner_bg = Arc::clone(&inner);
        let stop_bg = Arc::clone(&stop_flag);
        let wake_bg = Arc::clone(&wake);

        let handle = thread::Builder::new()
            .name("lumen-file-watcher".to_string())
            .spawn(move || {
                loop {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }

                    let events = {
                        let mut guard = match inner_bg.lock() {
                            Ok(g) => g,
                            Err(poisoned) => poisoned.into_inner(),
                        };
                        guard.poll_once(Some(&stop_bg))
                    };
                    for ev in events {
                        callback(ev);
                    }

                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let (lock, cvar) = &*wake_bg;
                    let mut signaled = match lock.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if !*signaled {
                        let (guard, _) = cvar
                            .wait_timeout(signaled, interval)
                            .unwrap_or_else(|e| e.into_inner());
                        signaled = guard;
                    }
                    *signaled = false;
                }
            })
            .ok();

        Self {
            inner,
            stop_flag,
            wake,
            thread: handle,
        }
    }

    pub fn new_manual() -> Self {
        Self {
            inner: Arc::new(Mutex::new(WatcherInner::new())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            wake: Arc::new((Mutex::new(false), Condvar::new())),
            thread: None,
        }
    }

    pub fn set_enabled(&self, enabled: bool) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.enabled = enabled;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.inner.lock().map(|g| g.enabled).unwrap_or(true)
    }

    pub fn watch_file(&self, path: &Path) {
        let norm = normalize_path(path);
        let stat = FileStatSnapshot::read(path).ok();
        if let Ok(mut guard) = self.inner.lock() {
            guard.watched_files.insert(
                norm,
                WatchedFileEntry {
                    path: path.to_path_buf(),
                    last_stat: stat,
                },
            );
        }
    }

    pub fn unwatch_file(&self, path: &Path) {
        let norm = normalize_path(path);
        if let Ok(mut guard) = self.inner.lock() {
            guard.watched_files.remove(&norm);
        }
    }

    pub fn set_watched_files(&self, paths: &[PathBuf]) {
        let mut next = HashMap::with_capacity(paths.len());
        let existing_stats: HashMap<PathBuf, Option<FileStatSnapshot>> = self
            .inner
            .lock()
            .map(|g| {
                g.watched_files
                    .iter()
                    .map(|(k, v)| (k.clone(), v.last_stat))
                    .collect()
            })
            .unwrap_or_default();

        for path in paths {
            let norm = normalize_path(path);
            let last_stat = match existing_stats.get(&norm) {
                Some(prev) => *prev,
                None => FileStatSnapshot::read(path).ok(),
            };
            next.insert(
                norm,
                WatchedFileEntry {
                    path: path.clone(),
                    last_stat,
                },
            );
        }

        if let Ok(mut guard) = self.inner.lock() {
            guard.watched_files = next;
        }
    }

    pub fn watch_workspace_root(&self, root: &Path) {
        let sig = scan_workspace_tree_signature(root, None).unwrap_or(WorkspaceTreeSignature {
            entry_count: 0,
            tree_hash: 0,
        });
        if let Ok(mut guard) = self.inner.lock() {
            guard.workspace_roots.insert(root.to_path_buf(), sig);
        }
    }

    pub fn set_workspace_roots(&self, roots: &[PathBuf]) {
        let mut next = HashMap::with_capacity(roots.len());
        let existing_sigs: HashMap<PathBuf, WorkspaceTreeSignature> = self
            .inner
            .lock()
            .map(|g| g.workspace_roots.clone())
            .unwrap_or_default();

        for root in roots {
            let sig = existing_sigs.get(root).copied().unwrap_or_else(|| {
                scan_workspace_tree_signature(root, None).unwrap_or(WorkspaceTreeSignature {
                    entry_count: 0,
                    tree_hash: 0,
                })
            });
            next.insert(root.clone(), sig);
        }

        if let Ok(mut guard) = self.inner.lock() {
            guard.workspace_roots = next;
        }
    }

    pub fn begin_self_write(&self, path: &Path) {
        let norm = normalize_path(path);
        if let Ok(mut guard) = self.inner.lock() {
            guard.self_writes.insert(
                norm,
                SelfWriteEntry {
                    stat: None,
                    pending: true,
                    recorded_at: Instant::now(),
                },
            );
        }
    }

    pub fn record_self_write(&self, path: &Path) {
        let norm = normalize_path(path);
        let stat = FileStatSnapshot::read(path).ok();
        if let Ok(mut guard) = self.inner.lock() {
            guard.self_writes.insert(
                norm,
                SelfWriteEntry {
                    stat,
                    pending: false,
                    recorded_at: Instant::now(),
                },
            );
        }
    }

    pub fn record_self_write_stat(&self, path: &Path, modified: SystemTime, len: u64) {
        let norm = normalize_path(path);
        if let Ok(mut guard) = self.inner.lock() {
            guard.self_writes.insert(
                norm,
                SelfWriteEntry {
                    stat: Some(FileStatSnapshot { modified, len }),
                    pending: false,
                    recorded_at: Instant::now(),
                },
            );
        }
    }

    pub fn record_self_delete(&self, path: &Path) {
        let norm = normalize_path(path);
        if let Ok(mut guard) = self.inner.lock() {
            guard.self_writes.insert(
                norm,
                SelfWriteEntry {
                    stat: None,
                    pending: false,
                    recorded_at: Instant::now(),
                },
            );
        }
    }

    pub fn self_write_count(&self) -> usize {
        self.inner.lock().map(|g| g.self_writes.len()).unwrap_or(0)
    }

    pub fn poll_once(&self) -> Vec<FileWatchEvent> {
        match self.inner.lock() {
            Ok(mut guard) => guard.poll_once(Some(&self.stop_flag)),
            Err(poisoned) => poisoned.into_inner().poll_once(Some(&self.stop_flag)),
        }
    }

    pub fn wake_now(&self) {
        let (lock, cvar) = &*self.wake;
        if let Ok(mut signaled) = lock.lock() {
            *signaled = true;
            cvar.notify_one();
        }
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.wake_now();
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        self.stop();
    }
}

fn scan_workspace_tree_signature(
    root: &Path,
    stop_flag: Option<&AtomicBool>,
) -> Option<WorkspaceTreeSignature> {
    if !root.is_dir() {
        return Some(WorkspaceTreeSignature {
            entry_count: 0,
            tree_hash: 0,
        });
    }

    let stopped = || stop_flag.is_some_and(|flag| flag.load(Ordering::Acquire));
    let mut stack = vec![root.to_path_buf()];
    let mut entry_count = 0usize;
    let mut xor_hash = 0u64;

    while let Some(dir) = stack.pop() {
        if stopped() {
            return None;
        }
        let Ok(read_dir) = fs::read_dir(&dir) else {
            continue;
        };
        for entry_res in read_dir {
            if stopped() {
                return None;
            }
            if entry_count >= MAX_TREE_SCAN_ENTRIES {
                break;
            }
            let Ok(entry) = entry_res else {
                continue;
            };
            let name = entry.file_name();
            let name_lossy = name.to_string_lossy();
            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };
            let is_dir = ft.is_dir();
            if is_dir && matches!(name_lossy.as_ref(), ".git" | "target" | "node_modules") {
                continue;
            }

            let full_path = entry.path();
            let rel = full_path.strip_prefix(root).unwrap_or(&full_path);

            let mut hasher = DefaultHasher::new();
            rel.hash(&mut hasher);
            is_dir.hash(&mut hasher);
            xor_hash ^= hasher.finish();
            entry_count += 1;

            if is_dir && !ft.is_symlink() {
                stack.push(full_path);
            }
        }
    }

    Some(WorkspaceTreeSignature {
        entry_count,
        tree_hash: xor_hash,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_scan_aborts_when_stop_flag_is_set() {
        let stop = AtomicBool::new(true);
        let sig = scan_workspace_tree_signature(Path::new("."), Some(&stop));
        assert!(sig.is_none());
    }
}
