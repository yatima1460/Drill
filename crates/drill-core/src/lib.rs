#![forbid(unsafe_code)]
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::SystemTime;
#[cfg(any(windows, test))]
mod windows_startup;
pub use drill_query::{matches, MatchKind, SearchQuery};
#[cfg(windows)]
pub use windows_startup::WindowsSearch;

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub is_dir: bool,
}

// The platform root files are embedded, so running a binary from another directory works.
pub fn default_roots() -> Vec<PathBuf> {
    default_roots_with_cancel(&AtomicBool::new(false))
}

/// Discovers platform roots, checking cancellation between filesystem operations.
pub fn default_roots_with_cancel(cancel: &AtomicBool) -> Vec<PathBuf> {
    let config = if cfg!(target_os = "windows") {
        include_str!("../../../src/assets/roots_windows.txt")
    } else if cfg!(target_os = "macos") {
        include_str!("../../../src/assets/roots_mac.txt")
    } else {
        include_str!("../../../src/assets/roots_linux.txt")
    };
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let mut roots = Vec::new();
    for line in config
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut expanded = line.to_string();
        if expanded.starts_with('~') {
            expanded = format!("{}{}", home.to_string_lossy(), &expanded[1..]);
        }
        for (key, value) in std::env::vars_os() {
            if let (Some(key), Some(value)) = (key.to_str(), value.to_str()) {
                expanded = expanded.replace(&format!("%{key}%"), value);
            }
        }
        let candidates: Vec<PathBuf> = if let Some(suffix) = expanded.strip_prefix("*:") {
            ('C'..='Z')
                .map(|drive| PathBuf::from(format!("{drive}:{suffix}")))
                .collect()
        } else {
            vec![PathBuf::from(expanded)]
        };
        for path in candidates {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let path_text = path.to_string_lossy();
            if let Some(prefix) = path_text.strip_suffix('*') {
                let directory_wildcard = prefix.ends_with('/') || prefix.ends_with('\\');
                let parent = if directory_wildcard {
                    Path::new(prefix)
                } else {
                    Path::new(prefix).parent().unwrap_or(Path::new(prefix))
                };
                let name_prefix = if directory_wildcard {
                    "".into()
                } else {
                    Path::new(prefix)
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                };
                if let Ok(entries) = fs::read_dir(parent) {
                    roots.extend(
                        entries
                            .flatten()
                            .take_while(|_| !cancel.load(Ordering::Relaxed))
                            .filter(|e| {
                                e.file_name()
                                    .to_string_lossy()
                                    .starts_with(name_prefix.as_ref())
                                    && e.path().is_dir()
                            })
                            .map(|e| e.path()),
                    );
                }
            } else if path.is_dir() {
                roots.push(path);
            }
        }
    }
    #[cfg(target_os = "linux")]
    if !cancel.load(Ordering::Relaxed) {
        let candidates = desktop_roots(
            &home,
            std::env::var_os("XDG_DATA_HOME").as_deref(),
            std::env::var_os("XDG_DATA_DIRS").as_deref(),
        );
        roots.extend(
            candidates
                .into_iter()
                .take_while(|_| !cancel.load(Ordering::Relaxed))
                .filter(|dir| dir.is_dir()),
        );
    }
    if roots.is_empty() && !cancel.load(Ordering::Relaxed) {
        roots.push(home);
    }
    roots.sort();
    roots.dedup();
    roots
}

#[cfg(target_os = "linux")]
fn desktop_roots(
    home: &Path,
    data_home: Option<&std::ffi::OsStr>,
    data_dirs: Option<&std::ffi::OsStr>,
) -> Vec<PathBuf> {
    let user_dir = data_home
        .map(Path::new)
        .filter(|dir| dir.is_absolute())
        .map(Path::to_owned)
        .unwrap_or_else(|| home.join(".local/share"));
    let system_dirs = data_dirs
        .filter(|dirs| !dirs.is_empty())
        .unwrap_or(std::ffi::OsStr::new("/usr/local/share:/usr/share"));
    std::iter::once(user_dir)
        .chain(std::env::split_paths(system_dirs).filter(|dir| dir.is_absolute()))
        .map(|dir| dir.join("applications"))
        .collect()
}

mod file_filter;
pub use file_filter::FileFilter;

impl FileFilter {
    fn accepts(self, path: &Path, kind: fs::FileType) -> bool {
        self.accepts_extension(
            path.extension().unwrap_or_default(),
            kind.is_dir(),
            kind.is_file(),
        )
    }
}

type Priority = Reverse<(bool, bool, usize, usize, Reverse<u64>, PathBuf)>;

fn priority(path: PathBuf, metadata: Option<&fs::Metadata>) -> Priority {
    static DICTIONARY: OnceLock<HashSet<&'static str>> = OnceLock::new();
    let words = DICTIONARY.get_or_init(|| {
        include_str!("../../../src/assets/wordsalpha.txt")
            .lines()
            .collect()
    });
    let name = path
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    let text = path.to_string_lossy();
    #[cfg(windows)]
    let system_attribute = metadata.is_some_and(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x6 != 0
    });
    #[cfg(not(windows))]
    let system_attribute = false;
    let hidden = system_attribute
        || name.starts_with('.')
        || name.ends_with('~')
        || name.ends_with(".app")
        || [
            "/System",
            "/Library",
            "/private",
            "/usr",
            "/bin",
            "/sbin",
            "C:\\Windows",
            "C:\\ProgramData",
        ]
        .iter()
        .any(|p| text.starts_with(p));
    let depth = path.components().count();
    let len = text.len();
    let modified = metadata
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Reverse((
        !words.contains(name.as_str()),
        hidden,
        depth,
        len,
        Reverse(modified),
        path,
    ))
}

#[derive(Eq, PartialEq)]
struct QueuedDir {
    rank: Priority,
    canonical: PathBuf,
}

impl QueuedDir {
    fn new(path: PathBuf, canonical: PathBuf, metadata: Option<&fs::Metadata>) -> Self {
        Self {
            rank: priority(path, metadata),
            canonical,
        }
    }

    fn into_paths(self) -> (PathBuf, PathBuf) {
        let Reverse((_, _, _, _, _, path)) = self.rank;
        (path, self.canonical)
    }
}

impl Ord for QueuedDir {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.rank
            .cmp(&other.rank)
            .then_with(|| self.canonical.cmp(&other.canonical))
    }
}

impl PartialOrd for QueuedDir {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

// Resolve the containing directory so overlapping roots agree, while keeping a
// distinct directory entry for links to the same file.
fn entry_key(path: &Path) -> Option<PathBuf> {
    Some(
        fs::canonicalize(path.parent()?)
            .ok()?
            .join(path.file_name()?),
    )
}

// Keep only a bounded window of ordinary exact hits while a system lookup is
// outstanding. Once there are already many exact hits, the walk owns all new ones.
#[derive(Default)]
struct PreviewPaths {
    early: HashSet<PathBuf>,
    walked: HashSet<PathBuf>,
    finished: bool,
}
impl PreviewPaths {
    fn admit_walk(shared: &Mutex<Self>, path: &Path) -> bool {
        {
            let state = shared.lock().unwrap();
            if state.finished && state.early.is_empty() {
                return true;
            }
        }
        let Some(key) = entry_key(path) else {
            return true;
        };
        let mut state = shared.lock().unwrap();
        let already_sent = state.early.remove(&key);
        if !state.finished {
            state.walked.insert(key);
            if state.walked.len() >= 32 {
                state.finished = true;
                state.walked.clear();
            }
        }
        !already_sent
    }
}

struct Work {
    queue: BinaryHeap<QueuedDir>,
    outstanding: usize,
    visited: HashSet<PathBuf>,
}

enum SendStatus {
    Sent,
    Aborted,
}

struct ScanContext<'a> {
    query: &'a SearchQuery,
    filter: FileFilter,
    previews: Option<&'a Arc<Mutex<PreviewPaths>>>,
    tx: &'a mpsc::SyncSender<(MatchKind, Entry)>,
    paused: &'a AtomicBool,
    cancel: &'a AtomicBool,
    work: &'a (Mutex<Work>, Condvar),
}

fn send_hit(
    tx: &mpsc::SyncSender<(MatchKind, Entry)>,
    mut hit: (MatchKind, Entry),
    paused: &AtomicBool,
    cancel: &AtomicBool,
    work: &(Mutex<Work>, Condvar),
) -> SendStatus {
    loop {
        wait_while_paused(paused, cancel, work);
        if cancel.load(Ordering::Relaxed) {
            return SendStatus::Aborted;
        }
        match tx.try_send(hit) {
            Ok(()) => return SendStatus::Sent,
            Err(mpsc::TrySendError::Full(returned)) => {
                hit = returned;
                thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(mpsc::TrySendError::Disconnected(_)) => return SendStatus::Aborted,
        }
    }
}

fn scan_directory(
    dir: &Path,
    canonical_dir: &Path,
    ctx: &ScanContext<'_>,
) -> Option<Vec<QueuedDir>> {
    let mut pending_subdirs = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return Some(pending_subdirs);
    };
    for item in entries.flatten() {
        wait_while_paused(ctx.paused, ctx.cancel, ctx.work);
        if ctx.cancel.load(Ordering::Relaxed) {
            return None;
        }
        let Ok(kind) = item.file_type() else {
            continue;
        };
        let file_name = item.file_name();
        let file_path = Path::new(&file_name);
        let accepted = ctx.filter.accepts(file_path, kind);
        let is_subdir = kind.is_dir()
            && !kind.is_symlink()
            && !(ctx.filter == FileFilter::MacBundles && accepted);
        if !accepted && !is_subdir {
            continue;
        }
        let subdir_path = is_subdir.then(|| dir.join(&file_name));
        #[cfg(windows)]
        let dir_metadata = if is_subdir {
            item.metadata().ok()
        } else {
            None
        };
        #[cfg(not(windows))]
        // Skip per-directory stat() on Unix unless the directory itself is a search hit.
        let mut dir_metadata: Option<fs::Metadata> = None;

        if accepted {
            let name = file_name.to_string_lossy();
            let rank = if ctx.filter != FileFilter::All
                && file_path
                    .file_stem()
                    .is_some_and(|stem| ctx.query.exact_stem(&stem.to_string_lossy()))
            {
                Some(MatchKind::Exact)
            } else {
                ctx.query.classify(name.as_ref())
            };
            if let Some(rank) = rank {
                let entry_path = subdir_path.clone().unwrap_or_else(|| dir.join(&file_name));
                let admit = rank != MatchKind::Exact
                    || ctx
                        .previews
                        .is_none_or(|p| PreviewPaths::admit_walk(p, &entry_path));
                if admit {
                    #[cfg(windows)]
                    let hit_metadata = if is_subdir {
                        dir_metadata.clone()
                    } else {
                        item.metadata().ok()
                    };
                    #[cfg(not(windows))]
                    let hit_metadata = {
                        let m = item.metadata().ok();
                        if is_subdir {
                            dir_metadata = m.clone();
                        }
                        m
                    };
                    let entry = Entry {
                        path: entry_path,
                        name: name.into_owned(),
                        size: hit_metadata.as_ref().map(|m| m.len()),
                        modified: hit_metadata.and_then(|m| m.modified().ok()),
                        is_dir: kind.is_dir(),
                    };
                    if matches!(
                        send_hit(ctx.tx, (rank, entry), ctx.paused, ctx.cancel, ctx.work),
                        SendStatus::Aborted
                    ) {
                        return None;
                    }
                }
            }
        }
        if let Some(path) = subdir_path {
            pending_subdirs.push(QueuedDir::new(
                path,
                canonical_dir.join(&file_name),
                dir_metadata.as_ref(),
            ));
        }
    }
    Some(pending_subdirs)
}

fn enqueue_subdirs(state: &mut Work, pending_subdirs: Vec<QueuedDir>) -> usize {
    let mut added = 0_usize;
    for queued in pending_subdirs {
        if state.visited.insert(queued.canonical.clone()) {
            state.queue.push(queued);
            added += 1;
        }
    }
    added
}
// Pause only at cancellation-safe points, without holding the directory queue lock.
fn wait_while_paused(paused: &AtomicBool, cancel: &AtomicBool, work: &(Mutex<Work>, Condvar)) {
    if paused.load(Ordering::Relaxed) {
        let guard = work.0.lock().unwrap();
        drop(
            work.1
                .wait_while(guard, |_| {
                    paused.load(Ordering::Relaxed) && !cancel.load(Ordering::Relaxed)
                })
                .unwrap(),
        );
    }
}

pub struct Search {
    receiver: mpsc::Receiver<(MatchKind, Entry)>,
    paused: Arc<AtomicBool>,
    cancel: Arc<AtomicBool>,
    work: Arc<(Mutex<Work>, Condvar)>,
    workers: Vec<JoinHandle<()>>,
}
impl Search {
    pub fn start(query: String, roots: Vec<PathBuf>) -> Self {
        Self::start_with_cancel(query, roots, Arc::new(AtomicBool::new(false)))
    }

    /// Cancels startup when the token is set. After startup, call `stop` instead.
    /// An in-flight filesystem call may finish before startup stops.
    pub fn start_with_cancel(
        query: String,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
    ) -> Self {
        Self::start_prepared_with_cancel(SearchQuery::parse(&query), roots, startup_cancel)
    }

    pub fn start_prepared_with_cancel(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
    ) -> Self {
        Self::start_filtered(query, roots, startup_cancel, FileFilter::All)
    }

    pub fn start_filtered(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
    ) -> Self {
        Self::start_remaining(query, roots, startup_cancel, filter, None)
    }

    fn start_remaining(
        query: SearchQuery,
        roots: Vec<PathBuf>,
        startup_cancel: Arc<AtomicBool>,
        filter: FileFilter,
        previews: Option<Arc<Mutex<PreviewPaths>>>,
    ) -> Self {
        let roots = if query.error().is_some() {
            Vec::new()
        } else {
            roots
        };
        let query = Arc::new(query);
        let paused = Arc::new(AtomicBool::new(false));
        let (tx, receiver) = mpsc::sync_channel(512);
        let cancel = Arc::new(AtomicBool::new(false));
        let mut visited = HashSet::new();
        let mut queue = BinaryHeap::new();
        for path in roots {
            if startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            let Ok(canonical) = fs::canonicalize(&path) else {
                continue;
            };
            if visited.insert(canonical.clone()) {
                let metadata = fs::metadata(&path).ok();
                queue.push(QueuedDir::new(path, canonical, metadata.as_ref()));
            }
        }
        let outstanding = queue.len();
        let work = Arc::new((
            Mutex::new(Work {
                queue,
                outstanding,
                visited,
            }),
            Condvar::new(),
        ));
        let count = thread::available_parallelism()
            .map_or(4, |v| v.get())
            .clamp(1, 16);
        let mut workers = Vec::new();
        for _ in 0..count {
            if outstanding == 0 || startup_cancel.load(Ordering::Relaxed) {
                break;
            }
            let (tx, cancel, work, query) =
                (tx.clone(), cancel.clone(), work.clone(), query.clone());
            let paused = paused.clone();
            let previews = previews.clone();
            workers.push(thread::spawn(move || {
                let ctx = ScanContext {
                    query: &query,
                    filter,
                    previews: previews.as_ref(),
                    tx: &tx,
                    paused: &paused,
                    cancel: &cancel,
                    work: &work,
                };
                loop {
                    let (dir, canonical_dir) = {
                        let (lock, cv) = &*work;
                        let mut state = lock.lock().unwrap();
                        loop {
                            if cancel.load(Ordering::Relaxed) || state.outstanding == 0 {
                                return;
                            }
                            if !paused.load(Ordering::Relaxed) {
                                if let Some(queued) = state.queue.pop() {
                                    break queued.into_paths();
                                }
                            }
                            state = cv.wait(state).unwrap();
                        }
                    };
                    let mut pending_subdirs = scan_directory(&dir, &canonical_dir, &ctx);
                    let cancelled_now;
                    {
                        let (lock, cv) = &*work;
                        let mut state = lock.lock().unwrap();
                        cancelled_now = pending_subdirs.is_none() || cancel.load(Ordering::Relaxed);
                        let added = if !cancelled_now {
                            enqueue_subdirs(&mut state, pending_subdirs.take().unwrap())
                        } else {
                            0
                        };
                        state.outstanding = state.outstanding + added - 1;
                        if state.outstanding == 0 || added > 1 {
                            cv.notify_all();
                        } else if added == 1 && state.queue.len() > 1 {
                            cv.notify_one();
                        }
                    }
                    drop(pending_subdirs);
                    if cancelled_now {
                        return;
                    }
                }
            }));
        }
        let search = Self {
            receiver,
            paused,
            cancel,
            work,
            workers,
        };
        if startup_cancel.load(Ordering::Relaxed) {
            search.stop();
        }
        search
    }
    pub fn try_recv(&self) -> Result<Entry, mpsc::TryRecvError> {
        self.try_recv_hit().map(|(_, entry)| entry)
    }
    pub fn try_recv_hit(&self) -> Result<(MatchKind, Entry), mpsc::TryRecvError> {
        self.receiver.try_recv()
    }
    pub fn set_paused(&self, paused: bool) {
        let _guard = self.work.0.lock().unwrap();
        self.paused.store(paused, Ordering::Relaxed);
        if !paused {
            self.work.1.notify_all();
        }
    }
    pub fn pending(&self) -> usize {
        self.work.0.lock().unwrap().outstanding
    }
    pub fn done(&self) -> bool {
        self.workers.iter().all(JoinHandle::is_finished)
    }
    pub fn stop(&self) {
        let _guard = self.work.0.lock().unwrap();
        self.cancel.store(true, Ordering::Relaxed);
        self.work.1.notify_all();
    }
}
impl Drop for Search {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod test_directory;

#[cfg(test)]
mod tests {
    use super::test_directory::private_temp_dir;
    use super::*;
    #[test]
    fn invalid_patterns_never_start_a_walk_or_match_their_own_text() {
        for text in [
            "regex:",
            "glob:",
            "regex:(",
            "glob:bad[",
            "glob:{{{{{{{{{a,b}}}}}}}}}",
        ] {
            let query = SearchQuery::parse(text);
            assert!(query.error().is_some(), "{text}");
            assert_eq!(query.classify(text), None);
            let search = Search::start(text.into(), vec![std::env::temp_dir()]);
            assert!(search.done());
            assert_eq!(search.pending(), 0);
        }
    }

    #[test]
    fn app_filters_use_file_type_and_ignore_case_before_delivering_results() {
        let root = private_temp_dir();
        for dir in ["Real.APP/Contents/Nested.app", "fake.exe"] {
            fs::create_dir_all(root.path().join(dir)).unwrap();
        }
        for file in ["fake.app", "Real.EXE", "Real.exe.bak"] {
            fs::write(root.path().join(file), []).unwrap();
        }
        for (filter, expected) in [
            (FileFilter::MacBundles, "Real.APP"),
            (FileFilter::WindowsExecutables, "Real.EXE"),
        ] {
            for (text, rank) in [
                ("", MatchKind::Partial),
                ("real", MatchKind::Exact),
                (expected, MatchKind::Exact),
                ("real.*", MatchKind::Partial),
                ("regex:^real[.]", MatchKind::Partial),
            ] {
                let search = Search::start_filtered(
                    SearchQuery::parse(text),
                    vec![root.path().into()],
                    Arc::new(AtomicBool::new(false)),
                    filter,
                );
                let (kind, item) = search
                    .receiver
                    .recv_timeout(std::time::Duration::from_secs(5))
                    .unwrap();
                assert_eq!((kind, item.name.as_str()), (rank, expected));
                assert!(matches!(
                    search
                        .receiver
                        .recv_timeout(std::time::Duration::from_secs(5)),
                    Err(mpsc::RecvTimeoutError::Disconnected)
                ));
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_files_follow_xdg_search_directories() {
        let dirs = desktop_roots(
            Path::new("/home/example"),
            Some("/user-data".as_ref()),
            Some("/first:relative:/second".as_ref()),
        );
        assert_eq!(
            dirs,
            [
                Path::new("/user-data/applications"),
                Path::new("/first/applications"),
                Path::new("/second/applications")
            ]
        );
        let defaults = desktop_roots(Path::new("/home/example"), None, Some("".as_ref()));
        assert!(defaults.contains(&PathBuf::from("/usr/share/applications")));
        assert!(defaults.contains(&PathBuf::from("/home/example/.local/share/applications")));
    }

    #[test]
    fn priorities_favor_dictionary_and_visible_directories() {
        let dictionary = priority(PathBuf::from("/home/user/music"), None);
        let nondictionary = priority(PathBuf::from("/home/user/zzzzqxyz"), None);
        assert!(dictionary > nondictionary);
        let visible = priority(PathBuf::from("/home/user/zzzzqxyz"), None);
        let hidden = priority(PathBuf::from("/home/user/.zzzzqxyz"), None);
        assert!(visible > hidden);
    }
    fn stop_and_wait(search: &Search, context: &str) {
        search.stop();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !search.done() && std::time::Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(search.done(), "cancelled search did not stop ({context})");
    }

    fn collect_entries(search: &Search) -> Vec<Entry> {
        let mut entries = Vec::new();
        loop {
            match search
                .receiver
                .recv_timeout(std::time::Duration::from_secs(5))
            {
                Ok((_, entry)) => entries.push(entry),
                Err(mpsc::RecvTimeoutError::Disconnected) => return entries,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("search did not complete within five seconds")
                }
            }
        }
    }

    #[test]
    fn cancellation_completes_even_when_results_are_not_consumed() {
        let directory = private_temp_dir();
        let root = directory.path();
        for n in 0..700 {
            fs::write(root.join(format!("match-{n}")), "x").unwrap();
        }
        for paused in [false, true] {
            let search = Search::start("match".into(), vec![root.to_path_buf()]);
            if paused {
                search.set_paused(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
            stop_and_wait(&search, &format!("paused={paused}"));
        }
    }
    #[test]
    fn scan_finishes_and_finds_files_and_directories() {
        let directory = private_temp_dir();
        let root = directory.path();
        fs::create_dir_all(root.join("needle-folder")).unwrap();
        fs::write(root.join("needle-file.txt"), "x").unwrap();
        let search = Search::start(
            "needle".into(),
            vec![root.to_path_buf(), root.join("needle-folder")],
        );
        let names: Vec<String> = collect_entries(&search)
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.contains(&"needle-file.txt".to_string()));
        assert!(names.contains(&"needle-folder".to_string()));
    }

    fn create_nested_target_tree(root: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let real = root.join("real");
        let nested = real.join("nested");
        let deep = nested.join("deep");
        fs::create_dir_all(&deep).unwrap();
        fs::write(real.join("top-target.txt"), "x").unwrap();
        fs::write(nested.join("child-target.txt"), "x").unwrap();
        fs::write(deep.join("deep-target.txt"), "x").unwrap();
        (real, nested, deep)
    }

    fn assert_deduped_target_paths(roots: Vec<PathBuf>, mut expected: Vec<PathBuf>) {
        let search = Search::start("target".into(), roots);
        let hits = collect_entries(&search);
        assert_eq!(search.pending(), 0);
        let mut paths: Vec<PathBuf> = hits.into_iter().map(|entry| entry.path).collect();
        paths.sort();
        expected.sort();
        assert_eq!(paths, expected);
    }

    #[test]
    fn overlapping_nested_roots_deduplicate_cross_platform() {
        let directory = private_temp_dir();
        let (real, nested, deep) = create_nested_target_tree(directory.path());
        assert_deduped_target_paths(
            vec![nested.clone(), real.clone()],
            vec![
                nested.join("child-target.txt"),
                deep.join("deep-target.txt"),
                real.join("top-target.txt"),
            ],
        );
    }

    #[cfg(unix)]
    #[test]
    fn overlapping_symlinked_and_nested_roots_deduplicate_and_preserve_prefix() {
        let directory = private_temp_dir();
        let root = directory.path();
        let (real, nested, _) = create_nested_target_tree(root);
        let alias = root.join("alias");
        std::os::unix::fs::symlink(&nested, &alias).unwrap();
        assert_deduped_target_paths(
            vec![alias.clone(), real.clone()],
            vec![
                alias.join("child-target.txt"),
                alias.join("deep/deep-target.txt"),
                real.join("top-target.txt"),
            ],
        );
    }

    #[test]
    fn pause_and_cancel_with_many_subdirs_and_full_channel_never_leaks_pending() {
        let directory = private_temp_dir();
        let root = directory.path();
        for n in 0..650 {
            fs::write(root.join(format!("match-file-{n}.txt")), "x").unwrap();
        }
        for i in 0..64 {
            let sub = root.join(format!("sub-{i}"));
            fs::create_dir(&sub).unwrap();
            fs::write(sub.join("match-inner.txt"), "x").unwrap();
        }
        for pause_immediately in [false, true] {
            let search = Search::start("match".into(), vec![root.to_path_buf()]);
            if pause_immediately {
                search.set_paused(true);
            } else {
                std::thread::sleep(std::time::Duration::from_millis(50));
                search.set_paused(true);
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
            stop_and_wait(&search, &format!("pause_immediately={pause_immediately}"));
            let state = search.work.0.lock().unwrap();
            assert_eq!(state.outstanding, state.queue.len());
        }

        let search = Search::start("match".into(), vec![root.to_path_buf()]);
        let count = collect_entries(&search).len();
        assert_eq!(count, 650 + 64);
        assert_eq!(search.pending(), 0);
    }

    #[test]
    fn pause_and_resume_flushes_batched_subdirs_without_losing_hits() {
        let directory = private_temp_dir();
        let root = directory.path();
        for n in 0..600 {
            fs::write(root.join(format!("match-root-{n}.txt")), "x").unwrap();
        }
        for i in 0..20 {
            let sub = root.join(format!("sub-{i}"));
            fs::create_dir(&sub).unwrap();
            for j in 0..5 {
                fs::write(sub.join(format!("match-sub-{j}.txt")), "x").unwrap();
            }
        }

        let search = Search::start("match".into(), vec![root.to_path_buf()]);
        let (_, first) = search
            .receiver
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        search.set_paused(true);
        std::thread::sleep(std::time::Duration::from_millis(50));
        search.set_paused(false);

        let mut paths: HashSet<PathBuf> = collect_entries(&search)
            .into_iter()
            .map(|entry| entry.path)
            .collect();
        paths.insert(first.path);
        assert_eq!(paths.len(), 700);
        assert_eq!(search.pending(), 0);
    }
}
